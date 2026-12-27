//! The XMP extension descriptions (row 45): the check of the descriptions by the tables of ISO
//! 19005-2, 6.6.2.3.3 (part 1 — Cor.1, 6.7.8) and the description indexes by
//! `pdfaSchema:namespaceURI`. Calls `xmp::objects` on the packet already parsed for row 44.
//!
//!
//! '`valueType` is defined' (6.6.2.3.3-8, -17; part 1 — 6.7.8-9, -18): the record is parsed by
//! `value_type::parse` by the edition of the XMP text of the part and the own types of the same
//! schema (T39). `pdfaSchema:valueType` and `pdfaType:field` are optional, the fields of the
//! ValueType and Field instances are not empty — A029 (TN 0010; T39).
use std::collections::BTreeMap;
use std::ops::Range;

use ifpdf_conform::{Cause, Place};
use ifpdf_cos::ObjId;
use ifpdf_host::Cancel;
use ifpdf_xmp::{Encoding, Packet, Property, RDF, Value};

use super::Ctx;
use super::xmp::State;
use crate::predefined::{EXTENSION, EXTENSION_PREFIX, Kind, SCHEMAS, Struct, edition, structure};
use crate::value_type::{self, Origin, Type};

/// The checks '`valueType` is defined': the `valueType` field of a property and of a field.
const VALUE_TYPE: [u8; 2] = [8, 17];

/// The field rule with check number `check` (parts 2/3 — 6.6.2.3.3; part 1 — one more in 6.7.8).
fn field_rule(number: u8, check: u8) -> String {
    if number == 1 {
        format!("6.7.8-{}", check + 1)
    } else {
        format!("6.6.2.3.3-{check}")
    }
}

/// An extra field: 6.6.2.3.2-1 (part 1 — 6.7.8-1).
fn extra_rule(number: u8) -> &'static str {
    if number == 1 {
        "6.7.8-1"
    } else {
        "6.6.2.3.2-1"
    }
}

/// The container: 6.6.2.3.3-1 (part 1 — 6.7.8-2).
fn container_rule(number: u8) -> &'static str {
    if number == 1 {
        "6.7.8-2"
    } else {
        "6.6.2.3.3-1"
    }
}

/// The description rules (P2b-1 and '`valueType` is defined' of P2b-2) of part `number`.
pub(super) fn rules(number: u8) -> Vec<String> {
    let mut out = vec![
        extra_rule(number).to_owned(),
        container_rule(number).to_owned(),
    ];
    out.extend((2..=18).map(|check| field_rule(number, check)));
    out
}

/// All the P2b-1 rules of the part are 'unchecked'.
pub(super) fn unchecked(cx: &mut Ctx<'_>, reason: &str, cause: Cause) {
    for rule in rules(cx.number) {
        cx.unchecked(&rule, reason, cause);
    }
}

/// The description rules for the packet of stream `id` by its state; `index` — the descriptions
/// applicable to the stream (T40), for '`valueType` is defined'.
///
pub(super) fn check(
    cx: &mut Ctx<'_>,
    id: ObjId,
    state: &State,
    bytes: Option<&[u8]>,
    index: &Layered<'_>,
) {
    match state {
        State::Stopped(stop) => unchecked(cx, &stop.reason, stop.cause),
        State::Malformed(_) => {}
        State::Parsed(shape) if shape.packet.truncated() => unchecked(
            cx,
            &format!(
                "XMP packet model cut off deeper than {}",
                ifpdf_xmp::XMP_DEPTH
            ),
            Cause::Engine,
        ),
        State::Parsed(shape) => descriptions(cx, id, &shape.packet, bytes, index),
    }
}

/// The place of a finding: the stream and the bytes of the packet property.
fn place(id: ObjId, span: &Range<usize>) -> Place {
    Place {
        object: Some(id),
        span: Some(span.clone()),
        ..Place::default()
    }
}

/// A simple value: `Value::Text`, `Value::Uri` (ISO 16684-1, 7.5) or the `rdf:value` of a qualified
/// value (7.8).
pub(super) fn simple(value: &Value) -> Option<&str> {
    match value {
        Value::Text(text) | Value::Uri(text) => Some(text),
        Value::Struct(fields) => fields
            .iter()
            .find(|field| field.uri == RDF && field.name == "value")
            .and_then(|field| simple(&field.value)),
        _ => None,
    }
}

/// The elements of an array of any kind.
fn list(value: &Value) -> Vec<&Value> {
    match value {
        Value::Seq(items) | Value::Bag(items) => items.iter().collect(),
        Value::Alt(items) => items.iter().map(|(_, item)| item).collect(),
        _ => Vec::new(),
    }
}

/// The structure elements of an array of any kind (the index: a non-structure has no names).
fn items(value: &Value) -> Vec<&[Property]> {
    list(value)
        .into_iter()
        .filter_map(|item| match item {
            Value::Struct(fields) => Some(fields.as_slice()),
            _ => None,
        })
        .collect()
}

/// The elements of an array as structures for the field check: an element that is not a structure
/// is a structure without fields (all the table's fields are absent; the kind of the element itself
/// is the array rule).
fn checked_items(value: &Value) -> Vec<&[Property]> {
    list(value)
        .into_iter()
        .map(|item| match item {
            Value::Struct(fields) => fields.as_slice(),
            _ => &[],
        })
        .collect()
}

/// The field `name` of structure `which` (by the field URI and name) — the first one.
fn get<'p>(fields: &'p [Property], which: Struct, name: &str) -> Option<&'p Property> {
    let uri = structure(which).uri;
    fields
        .iter()
        .find(|field| field.uri == uri && field.name == name)
}

/// The description containers of a packet: all the repeats of `pdfaExtension:schemas` (T39).
fn containers(packet: &Packet) -> impl Iterator<Item = &Property> {
    packet
        .properties()
        .iter()
        .filter(|property| property.uri == EXTENSION && property.name == SCHEMAS)
}

/// The values of the attributes with the local name `local` with any prefix in the text `text`.
pub(super) fn attribute_values<'t>(text: &'t str, local: &str) -> Vec<&'t str> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = text.get(from..).and_then(|rest| rest.find(local)) {
        let start = from + at;
        from = start + local.len();
        let before = text.get(..start).and_then(|head| head.chars().next_back());
        if !before.is_some_and(|symbol| symbol == ':' || symbol.is_whitespace()) {
            continue;
        }
        let Some(rest) = text.get(from..).map(str::trim_start) else {
            break;
        };
        let Some(rest) = rest.strip_prefix('=').map(str::trim_start) else {
            continue;
        };
        let Some(quote) = rest.chars().next().filter(|q| *q == '"' || *q == '\'') else {
            continue;
        };
        let Some(value) = rest.get(1..) else {
            continue;
        };
        if let Some(close) = value.find(quote)
            && let Some(value) = value.get(..close)
        {
            out.push(value);
        }
    }
    out
}

/// The text of property `whole` in the encoding of the packet.
pub(super) fn text_of(bytes: &[u8], encoding: Encoding, whole: &Range<usize>) -> Option<String> {
    let slice = bytes.get(whole.clone())?;
    Some(match encoding {
        Encoding::Utf8 => String::from_utf8_lossy(slice).into_owned(),
        Encoding::Utf16Be | Encoding::Utf16Le => {
            let units = slice.as_chunks::<2>().0.iter().map(|pair| {
                if encoding == Encoding::Utf16Be {
                    u16::from_be_bytes(*pair)
                } else {
                    u16::from_le_bytes(*pair)
                }
            });
            char::decode_utf16(units)
                .map(|symbol| symbol.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect()
        }
    })
}

/// The value kind outside the `ifpdf-xmp` model — the `parseType` attributes (not `Resource`)
/// and `datatype` with any prefix in the text of property `whole` in the encoding of the packet.
///
pub(super) fn unmodelled(bytes: &[u8], encoding: Encoding, whole: &Range<usize>) -> Option<String> {
    let text = text_of(bytes, encoding, whole)?;
    if let Some(kind) = attribute_values(&text, "parseType")
        .into_iter()
        .find(|kind| *kind != "Resource")
    {
        return Some(format!("rdf:parseType=\"{kind}\""));
    }
    if !attribute_values(&text, "datatype").is_empty() {
        return Some("rdf:datatype".to_owned());
    }
    None
}

/// The descriptions of a packet (T39).
fn descriptions(
    cx: &mut Ctx<'_>,
    id: ObjId,
    packet: &Packet,
    bytes: Option<&[u8]>,
    index: &Layered<'_>,
) {
    let number = cx.number;
    for property in containers(packet) {
        if let Some(bytes) = bytes
            && let Some(why) = unmodelled(bytes, packet.encoding(), &property.whole)
        {
            unchecked(
                cx,
                &format!(
                    "extension descriptions in stream {} {}: {why}: the value kind is outside the engine's XMP model",
                    id.num, id.r#gen
                ),
                Cause::Engine,
            );
            continue;
        }
        let at = place(id, &property.whole);
        let rule = container_rule(number);
        if property.prefix != EXTENSION_PREFIX {
            cx.fail(
                rule,
                at.clone(),
                format!(
                    "description container with prefix '{}', not {EXTENSION_PREFIX}",
                    property.prefix
                ),
            );
        }
        match &property.value {
            Value::Bag(list) if list.iter().all(|item| matches!(item, Value::Struct(_))) => {}
            Value::Bag(_) => cx.fail(
                rule,
                at.clone(),
                "pdfaExtension:schemas element is not a structure",
            ),
            _ => cx.fail(rule, at.clone(), "pdfaExtension:schemas is not rdf:Bag"),
        }
        for fields in checked_items(&property.value) {
            let scope = Scope { index, uri: None };
            fields_of(cx, id, Struct::Schema, fields, &property.whole, &scope);
        }
    }
}

/// The value kind of a field is wrong — the reason.
fn wrong_kind(kind: Kind, value: &Value) -> Option<&'static str> {
    match kind {
        Kind::Text | Kind::Uri => simple(value).is_none().then_some("not a simple value"),
        Kind::Category => match simple(value) {
            None => Some("not a simple value"),
            Some("internal" | "external") => None,
            Some(_) => Some("neither internal nor external"),
        },
        Kind::Seq(_) => match value {
            Value::Seq(list) if list.iter().all(|item| matches!(item, Value::Struct(_))) => None,
            Value::Seq(_) => Some("rdf:Seq element is not a structure"),
            _ => Some("not rdf:Seq"),
        },
    }
}

/// Where a type record is parsed: the descriptions applicable to the stream and the
/// `pdfaSchema:namespaceURI` of the description that holds the structure ('the same schema', T39).
struct Scope<'s, 'c> {
    index: &'s Layered<'c>,
    uri: Option<&'s str>,
}

/// '`valueType` is defined' (-8, -17; part 1 — -9, -18): the record `written` is parsed by the
/// edition of the XMP text of the part and the own types of the same schema (T39). Not defined — a
/// violation; the index is incomplete (the catalog is not read) — 'unchecked' with its reason.
fn defined_type(cx: &mut Ctx<'_>, rule: &str, at: Place, name: &str, written: &str, scope: &Scope) {
    let custom = |kind: &str| {
        scope
            .uri
            .is_some_and(|uri| scope.index.value_type(uri, kind).is_some())
    };
    if value_type::parse(written, edition(cx.number), Origin::Description, &custom) != Type::Unknown
    {
        return;
    }
    match scope.index.incomplete() {
        Some((reason, cause)) => cx.unchecked(rule, reason.clone(), *cause),
        None => cx.fail(
            rule,
            at,
            format!("field {name}: type '{written}' is not defined (neither in the XMP text nor in pdfaType of the same schema)"),
        ),
    }
}

/// The fields of structure `which` (T39): no field, a repeat, a prefix, a value kind — a field
/// rule; a field outside the table — 6.6.2.3.2-1 (part 1 — 6.7.8-1), one per structure. `span` —
/// the bytes of the nearest packet property (a container or an array field).
fn fields_of(
    cx: &mut Ctx<'_>,
    id: ObjId,
    which: Struct,
    fields: &[Property],
    span: &Range<usize>,
    scope: &Scope,
) {
    if cx.stopped() {
        return;
    }
    let number = cx.number;
    let def = structure(which);
    let own;
    let scope = if which == Struct::Schema {
        own = Scope {
            index: scope.index,
            uri: get(fields, Struct::Schema, "namespaceURI").and_then(|f| simple(&f.value)),
        };
        &own
    } else {
        scope
    };
    for field in def.fields {
        let found: Vec<&Property> = fields
            .iter()
            .filter(|item| item.uri == def.uri && item.name == field.name)
            .collect();
        if let Kind::Seq(inner) = field.kind {
            for item in &found {
                for nested in checked_items(&item.value) {
                    fields_of(cx, id, inner, nested, &item.whole, scope);
                }
            }
        }
        let rule = field_rule(number, field.check);
        let name = format!("{}:{}", def.prefix, field.name);
        match found.as_slice() {
            // A029 (TN 0010, a resolution of the ISO working group; T39): `pdfaSchema:valueType`
            // and `pdfaType:field` may be absent — an empty array.
            [] if (which == Struct::Schema && field.name == "valueType")
                || (which == Struct::ValueType && field.name == "field") => {}
            [] => cx.fail(&rule, place(id, span), format!("no field {name}")),
            [one] => {
                if one.prefix != def.prefix {
                    cx.fail(
                        &rule,
                        place(id, &one.whole),
                        format!("field {name} with prefix '{}'", one.prefix),
                    );
                }
                if let Some(why) = wrong_kind(field.kind, &one.value) {
                    cx.fail(
                        &rule,
                        place(id, &one.whole),
                        format!("field {name}: {why} (type {})", field.written),
                    );
                } else if matches!(which, Struct::ValueType | Struct::Field)
                    && simple(&one.value) == Some("")
                {
                    // A029: the fields of the ValueType and Field instances — 'present and not
                    // empty'.
                    cx.fail(
                        &rule,
                        place(id, &one.whole),
                        format!("field {name} is empty (TN 0010, A029)"),
                    );
                } else if VALUE_TYPE.contains(&field.check)
                    && let Some(written) = simple(&one.value)
                {
                    defined_type(cx, &rule, place(id, &one.whole), &name, written, scope);
                }
            }
            many => cx.fail(
                &rule,
                place(id, span),
                format!("field {name} repeated ({} times)", many.len()),
            ),
        }
    }
    let extra: Vec<String> = fields
        .iter()
        .filter(|item| !(item.uri == def.uri && def.fields.iter().any(|f| f.name == item.name)))
        .map(|item| format!("{}:{}", item.prefix, item.name))
        .collect();
    if let Some(first) = extra.first() {
        cx.fail(
            extra_rule(number),
            place(id, span),
            format!(
                "field outside the table in structure {}: {first} (such fields: {})",
                def.prefix,
                extra.len()
            ),
        );
    }
}

/// An own description type: the field namespace and the fields (name → `pdfaField:valueType`).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Defined {
    pub namespace: Option<String>,
    pub fields: BTreeMap<String, Option<String>>,
}

/// The description of one schema: the properties (name → `pdfaProperty:valueType`) and the own
/// types.
#[derive(Debug, Default)]
struct Described {
    properties: BTreeMap<String, Option<String>>,
    types: BTreeMap<String, Defined>,
}

/// The description index of one packet by `pdfaSchema:namespaceURI` (T40): the union of the
/// descriptions of the same URI from all containers of the packet (the first name prevails). The
/// packet is not read — the index is 'incomplete' with a reason.
#[derive(Debug, Default)]
pub(crate) struct Index {
    schemas: BTreeMap<String, Described>,
    incomplete: Option<(String, Cause)>,
}

impl Index {
    /// The packet index by state: no packet and `Malformed` — empty; not read or cut off
    /// — 'incomplete'.
    pub(crate) fn of(state: Option<&State>, cancel: &Cancel) -> Index {
        match state {
            None | Some(State::Malformed(_)) => Index::default(),
            Some(State::Stopped(stop)) => Index {
                incomplete: Some((stop.reason.clone(), stop.cause)),
                ..Index::default()
            },
            Some(State::Parsed(shape)) if shape.packet.truncated() => Index {
                incomplete: Some((
                    format!(
                        "XMP packet model cut off deeper than {}",
                        ifpdf_xmp::XMP_DEPTH
                    ),
                    Cause::Engine,
                )),
                ..Index::default()
            },
            Some(State::Parsed(shape)) => Index::build(&shape.packet, cancel),
        }
    }

    /// The index of a parsed packet; descriptions with T39 defects describe too (T40).
    /// Cut where it stands once `cancel` is set.
    pub(crate) fn build(packet: &Packet, cancel: &Cancel) -> Index {
        let mut index = Index::default();
        for container in containers(packet) {
            for schema in items(&container.value) {
                if cancel.is_cancelled() {
                    return index;
                }
                let Some(uri) = get(schema, Struct::Schema, "namespaceURI")
                    .and_then(|field| simple(&field.value))
                else {
                    continue;
                };
                let described = index.schemas.entry(uri.to_owned()).or_default();
                for field in schema.iter().filter(|field| {
                    field.uri == structure(Struct::Schema).uri && field.name == "property"
                }) {
                    for property in items(&field.value) {
                        if cancel.is_cancelled() {
                            return index;
                        }
                        let Some(name) =
                            get(property, Struct::Property, "name").and_then(|f| simple(&f.value))
                        else {
                            continue;
                        };
                        let kind = get(property, Struct::Property, "valueType")
                            .and_then(|f| simple(&f.value))
                            .map(str::to_owned);
                        described.properties.entry(name.to_owned()).or_insert(kind);
                    }
                }
                for field in schema.iter().filter(|field| {
                    field.uri == structure(Struct::Schema).uri && field.name == "valueType"
                }) {
                    for kind in items(&field.value) {
                        if cancel.is_cancelled() {
                            return index;
                        }
                        let Some(name) =
                            get(kind, Struct::ValueType, "type").and_then(|f| simple(&f.value))
                        else {
                            continue;
                        };
                        let mut defined = Defined {
                            namespace: get(kind, Struct::ValueType, "namespaceURI")
                                .and_then(|f| simple(&f.value))
                                .map(str::to_owned),
                            fields: BTreeMap::new(),
                        };
                        for list in kind.iter().filter(|f| {
                            f.uri == structure(Struct::ValueType).uri && f.name == "field"
                        }) {
                            for item in items(&list.value) {
                                if cancel.is_cancelled() {
                                    return index;
                                }
                                let Some(field_name) =
                                    get(item, Struct::Field, "name").and_then(|f| simple(&f.value))
                                else {
                                    continue;
                                };
                                let field_type = get(item, Struct::Field, "valueType")
                                    .and_then(|f| simple(&f.value))
                                    .map(str::to_owned);
                                defined
                                    .fields
                                    .entry(field_name.to_owned())
                                    .or_insert(field_type);
                            }
                        }
                        described.types.entry(name.to_owned()).or_insert(defined);
                    }
                }
            }
        }
        index
    }

    /// The reason why the index is incomplete.
    pub(crate) fn incomplete(&self) -> Option<&(String, Cause)> {
        self.incomplete.as_ref()
    }

    /// The property `name` of schema `uri`: `Some(type)` — described (the type may be unset).
    fn property(&self, uri: &str, name: &str) -> Option<&Option<String>> {
        self.schemas.get(uri)?.properties.get(name)
    }

    /// The own type `name` of schema `uri`.
    fn value_type(&self, uri: &str, name: &str) -> Option<&Defined> {
        self.schemas.get(uri)?.types.get(name)
    }
}

/// The index of a stream outside the catalog over the catalog one (T40, ISO 19005-2, 6.6.2.3.2): a
/// schema is the union of the descriptions of the same URI, an own (URI, name) displaces the
/// catalog one. The catalog index is built once per check and only read.
pub(crate) struct Layered<'c> {
    catalog: &'c Index,
    own: Index,
}

impl<'c> Layered<'c> {
    pub(crate) fn new(catalog: &'c Index, own: Index) -> Self {
        Layered { catalog, own }
    }

    pub(crate) fn property(&self, uri: &str, name: &str) -> Option<&Option<String>> {
        self.own
            .property(uri, name)
            .or_else(|| self.catalog.property(uri, name))
    }

    pub(crate) fn value_type(&self, uri: &str, name: &str) -> Option<&Defined> {
        self.own
            .value_type(uri, name)
            .or_else(|| self.catalog.value_type(uri, name))
    }

    /// The own index or the catalog one is incomplete — the reason (the own first).
    pub(crate) fn incomplete(&self) -> Option<&(String, Cause)> {
        self.own.incomplete().or_else(|| self.catalog.incomplete())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::Stop;

    const NS: &str = "http://example.com/ns/";

    /// A packet with one description of schema `NS`: the properties (name, type) and the own types
    /// (name).
    fn packet(properties: &[(&str, &str)], types: &[&str]) -> Packet {
        let properties: String = properties
            .iter()
            .map(|(name, kind)| {
                format!(
                    "<rdf:li rdf:parseType=\"Resource\"><pdfaProperty:name>{name}</pdfaProperty:name>\
                     <pdfaProperty:valueType>{kind}</pdfaProperty:valueType>\
                     <pdfaProperty:category>external</pdfaProperty:category>\
                     <pdfaProperty:description>d</pdfaProperty:description></rdf:li>"
                )
            })
            .collect();
        let types: String = types
            .iter()
            .map(|name| {
                format!(
                    "<rdf:li rdf:parseType=\"Resource\"><pdfaType:type>{name}</pdfaType:type>\
                     <pdfaType:namespaceURI>{NS}t#</pdfaType:namespaceURI>\
                     <pdfaType:prefix>t</pdfaType:prefix>\
                     <pdfaType:description>d</pdfaType:description>\
                     <pdfaType:field><rdf:Seq><rdf:li rdf:parseType=\"Resource\">\
                     <pdfaField:name>f</pdfaField:name><pdfaField:valueType>Text</pdfaField:valueType>\
                     <pdfaField:description>d</pdfaField:description></rdf:li></rdf:Seq>\
                     </pdfaType:field></rdf:li>"
                )
            })
            .collect();
        let text = format!(
            "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF \
             xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description rdf:about=\"\" \
             xmlns:pdfaExtension=\"http://www.aiim.org/pdfa/ns/extension/\" \
             xmlns:pdfaSchema=\"http://www.aiim.org/pdfa/ns/schema#\" \
             xmlns:pdfaProperty=\"http://www.aiim.org/pdfa/ns/property#\" \
             xmlns:pdfaType=\"http://www.aiim.org/pdfa/ns/type#\" \
             xmlns:pdfaField=\"http://www.aiim.org/pdfa/ns/field#\">\
             <pdfaExtension:schemas><rdf:Bag><rdf:li rdf:parseType=\"Resource\">\
             <pdfaSchema:schema>s</pdfaSchema:schema>\
             <pdfaSchema:namespaceURI>{NS}</pdfaSchema:namespaceURI>\
             <pdfaSchema:prefix>ex</pdfaSchema:prefix>\
             <pdfaSchema:property><rdf:Seq>{properties}</rdf:Seq></pdfaSchema:property>\
             <pdfaSchema:valueType><rdf:Seq>{types}</rdf:Seq></pdfaSchema:valueType>\
             </rdf:li></rdf:Bag></pdfaExtension:schemas></rdf:Description></rdf:RDF></x:xmpmeta>"
        );
        ifpdf_xmp::parse(text.as_bytes()).expect("packet")
    }

    /// The type of a catalog description of the same schema is visible to a page stream; an own
    /// (URI, name) displaces the catalog one (T40).
    #[test]
    fn catalog_type_is_seen_by_page() {
        let catalog = Index::build(&packet(&[("p", "Text")], &["Mine"]), &Cancel::new());
        let page = Index::build(
            &packet(&[("p", "Mine"), ("q", "Integer")], &[]),
            &Cancel::new(),
        );
        let layered = Layered::new(&catalog, page);
        let mine = layered.value_type(NS, "Mine").expect("catalog type");
        assert_eq!(mine.namespace.as_deref(), Some("http://example.com/ns/t#"));
        assert_eq!(mine.fields.get("f"), Some(&Some("Text".to_owned())));
        assert_eq!(layered.property(NS, "p"), Some(&Some("Mine".to_owned())));
        assert_eq!(layered.property(NS, "q"), Some(&Some("Integer".to_owned())));
        assert_eq!(layered.property(NS, "r"), None);
        assert_eq!(layered.property("http://other/", "p"), None);
        assert!(layered.incomplete().is_none());
    }

    /// The catalog packet is not decompressed (a filter error) — the catalog index is 'incomplete'
    /// (`File`), and the page index over it too; `Malformed` and 'no packet' — empty and complete.
    #[test]
    fn unread_catalog_is_incomplete() {
        let stopped = State::Stopped(Stop {
            reason: "stream 4 0: not decompressed".into(),
            cause: Cause::File,
        });
        let catalog = Index::of(Some(&stopped), &Cancel::new());
        assert_eq!(
            catalog.incomplete().map(|(_, cause)| *cause),
            Some(Cause::File)
        );
        let layered = Layered::new(
            &catalog,
            Index::build(&packet(&[("p", "Text")], &[]), &Cancel::new()),
        );
        assert_eq!(
            layered.incomplete().map(|(_, cause)| *cause),
            Some(Cause::File)
        );
        assert!(layered.property(NS, "p").is_some());
        assert!(
            Index::of(Some(&State::Malformed("x".into())), &Cancel::new())
                .incomplete()
                .is_none()
        );
        assert!(Index::of(None, &Cancel::new()).incomplete().is_none());
    }

    /// Rollback 1: `parseType` other than `Resource` and `datatype` with any prefix — outside the
    /// model.
    #[test]
    fn unmodelled_attributes() {
        let text = "<a rdf:parseType=\"Resource\"><b x:parseType = 'Literal'/></a>";
        let whole = 0..text.len();
        assert!(unmodelled(text.as_bytes(), Encoding::Utf8, &whole).is_some());
        let text = "<a rdf:parseType=\"Resource\"><b>parseType=\"Literal\"</b></a>";
        assert!(unmodelled(text.as_bytes(), Encoding::Utf8, &(0..text.len())).is_none());
        let text = "<a q:datatype=\"x\"/>";
        assert!(unmodelled(text.as_bytes(), Encoding::Utf8, &(0..text.len())).is_some());
    }
}
