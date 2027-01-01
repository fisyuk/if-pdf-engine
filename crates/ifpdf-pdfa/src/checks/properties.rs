//! The top-level XMP properties (T40, T41): 'the property is predefined or described' —
//! 6.6.2.3.1-1 (part 1 — 6.7.9-2), the value type — 6.6.2.3.1-2 (part 1 — 6.7.9-3). Calls
//! `xmp::objects` on the packet already parsed for row 44, with the descriptions applicable to
//! the stream (`Layered`, T40).
use std::ops::Range;

use ifpdf_conform::{Cause, Date, Place};
use ifpdf_cos::ObjId;
use ifpdf_xmp::{Encoding, Packet, Property, RDF, Value};

use super::Ctx;
use super::objects::text;
use super::schemas::{Layered, attribute_values, simple, text_of, unmodelled};
use super::xmp::State;
use crate::predefined::{EXTENSION, SCHEMAS, edition, predefined_type};
use crate::value_type::{self, Array, Origin, Type};

/// The property rules of part `number`: 'described', the value type.
pub(super) fn rules(number: u8) -> [&'static str; 2] {
    if number == 1 {
        ["6.7.9-2", "6.7.9-3"]
    } else {
        ["6.6.2.3.1-1", "6.6.2.3.1-2"]
    }
}

/// All the property rules of the part are 'unchecked'.
pub(super) fn unchecked(cx: &mut Ctx<'_>, reason: &str, cause: Cause) {
    for rule in rules(cx.number) {
        cx.unchecked(rule, reason, cause);
    }
}

/// The property rules for the packet of stream `id` by its state (as for the descriptions,
/// `schemas::check`).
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
        State::Parsed(shape) => properties(cx, id, &shape.packet, bytes, index),
    }
}

/// Each top-level property: predefined (T17) or described (T40); otherwise one -1 finding with the
/// place `whole` of the property. The catalog is 'incomplete', and the property is not described by
/// the own packet — -1 and -2 are 'unchecked' with the catalog's reason. The value type (T41) — for
/// a property with a defined type, except `pdfaExtension:schemas`: one -2 finding per property.
fn properties(
    cx: &mut Ctx<'_>,
    id: ObjId,
    packet: &Packet,
    bytes: Option<&[u8]>,
    index: &Layered<'_>,
) {
    let number = cx.number;
    let [described, typed] = rules(number);
    for property in packet.properties() {
        if !cx.spend(1) {
            cx.exhausted(&rules(number), "XMP properties");
            return;
        }
        let (uri, name) = (property.uri.as_str(), property.name.as_str());
        let at = Place {
            object: Some(id),
            span: Some(property.whole.clone()),
            ..Place::default()
        };
        let kind = if let Some(written) = predefined_type(number, uri, name) {
            value_type::parse(written, edition(number), Origin::Text, &|_| false)
        } else if let Some(written) = index.property(uri, name) {
            let custom = |kind: &str| index.value_type(uri, kind).is_some();
            match written {
                Some(written) => {
                    value_type::parse(written, edition(number), Origin::Description, &custom)
                }
                None => Type::Unknown,
            }
        } else {
            if let Some((reason, cause)) = index.incomplete() {
                cx.unchecked(described, reason.clone(), *cause);
                cx.unchecked(typed, reason.clone(), *cause);
                continue;
            }
            cx.fail(
                described,
                at,
                format!(
                    "property {}:{} ({}) is neither predefined nor described",
                    property.prefix,
                    text(name.as_bytes()),
                    text(uri.as_bytes())
                ),
            );
            continue;
        };
        if uri == EXTENSION && name == SCHEMAS {
            continue;
        }
        if kind == Type::Unknown {
            // The type is not defined — rule -8 (-17; T39), there is no -2 for the property.
            if let Some((reason, cause)) = index.incomplete() {
                cx.unchecked(typed, reason.clone(), *cause);
            }
            continue;
        }
        let model = Model {
            bytes,
            encoding: packet.encoding(),
            whole: &property.whole,
            uri,
            index,
            number,
        };
        if let Some(why) =
            bytes.and_then(|bytes| unmodelled(bytes, packet.encoding(), &property.whole))
        {
            cx.unchecked(
                typed,
                format!(
                    "property {}:{name}: {why}: the value kind is outside the engine's XMP model",
                    property.prefix
                ),
                Cause::Engine,
            );
            continue;
        }
        match conforms(cx, &property.value, &kind, &model) {
            Verdict::Fits => {}
            Verdict::Wrong(why) => cx.fail(
                typed,
                at,
                format!("property {}:{name}: {why}", property.prefix),
            ),
            Verdict::Unmodelled(why) => cx.unchecked(
                typed,
                format!("property {}:{name}: {why}", property.prefix),
                Cause::Engine,
            ),
            Verdict::Exhausted => {
                cx.exhausted(&rules(number), "XMP property values");
                return;
            }
        }
    }
}

/// The result of checking a value by type.
enum Verdict {
    Fits,
    Wrong(String),
    /// Rollback 1: the language on an ancestor of a Lang Alt element — the model does not see it.
    Unmodelled(String),
    /// The step budget ran out.
    Exhausted,
}

/// Where the field types and the own types are parsed: the packet, the property, its schema and the
/// descriptions.
struct Model<'m, 'c> {
    bytes: Option<&'m [u8]>,
    encoding: Encoding,
    whole: &'m Range<usize>,
    uri: &'m str,
    index: &'m Layered<'c>,
    number: u8,
}

/// `xml:lang` (the attribute `lang` with any prefix) on an element that is neither `rdf:li` nor
/// `rdf:Alt`, in the text of the property (T41, rollback 1): the default language of the array
/// elements.
fn lang_on_holder(model: &Model) -> bool {
    let Some(text) = model
        .bytes
        .and_then(|bytes| text_of(bytes, model.encoding, model.whole))
    else {
        return false;
    };
    text.split('<').skip(1).any(|tag| {
        let head = tag.split('>').next().unwrap_or_default();
        let name = head
            .split(|symbol: char| symbol.is_whitespace() || symbol == '/')
            .next()
            .unwrap_or_default();
        let local = name.rsplit(':').next().unwrap_or_default();
        !name.is_empty()
            && !name.starts_with(['/', '?', '!'])
            && local != "li"
            && local != "Alt"
            && !attribute_values(head, "lang").is_empty()
    })
}

/// The record of a simple type `name` (T41, A020): `Boolean`, `Integer`, `Real`, `Date`, `MIMEType`
/// — by the record; the others — any string.
fn simple_fits(name: &str, text: &str) -> bool {
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    match name {
        "Boolean" => text.eq_ignore_ascii_case("True") || text.eq_ignore_ascii_case("False"),
        "Integer" => !unsigned.is_empty() && unsigned.bytes().all(|byte| byte.is_ascii_digit()),
        "Real" => {
            unsigned.bytes().any(|byte| byte.is_ascii_digit())
                && unsigned
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || byte == b'.')
                && unsigned.bytes().filter(|byte| *byte == b'.').count() <= 1
        }
        "Date" => Date::parse_xmp(text).is_ok(),
        "MIMEType" => {
            // RFC 2046: `type/subtype`, both parts are RFC 2045 tokens, 5.1; a tail after `;` — no.
            let head = text.split(';').next().unwrap_or_default().trim();
            let token = |part: &str| {
                !part.is_empty()
                    && part.bytes().all(|byte| {
                        byte.is_ascii_graphic() && !b"()<>@,;:\\\"/[]?=".contains(&byte)
                    })
            };
            head.split_once('/')
                .is_some_and(|(kind, sub)| token(kind) && token(sub))
        }
        _ => true,
    }
}

/// The value of a qualified property — by `rdf:value` (ISO 16684-1, 7.8).
fn unqualified(value: &Value) -> &Value {
    match value {
        Value::Struct(fields) => fields
            .iter()
            .find(|field| field.uri == RDF && field.name == "value")
            .map_or(value, |field| unqualified(&field.value)),
        _ => value,
    }
}

/// The value `value` of type `kind` (T41); the recursion — by value, a step per node.
fn conforms(cx: &mut Ctx<'_>, value: &Value, kind: &Type, model: &Model) -> Verdict {
    if !cx.spend(1) {
        return Verdict::Exhausted;
    }
    let value = unqualified(value);
    match kind {
        Type::Unknown => Verdict::Fits,
        Type::Simple(name) => match simple(value) {
            None => Verdict::Wrong(format!("type {name}, but the value is not simple")),
            Some(text) if simple_fits(name, text) => Verdict::Fits,
            Some(text) => Verdict::Wrong(format!("'{text}' is not {name}")),
        },
        Type::LangAlt => {
            let Value::Alt(items) = value else {
                return Verdict::Wrong("type Lang Alt, but the value is not rdf:Alt".to_owned());
            };
            for (lang, item) in items {
                if !cx.spend(1) {
                    return Verdict::Exhausted;
                }
                if simple(unqualified(item)).is_none() {
                    return Verdict::Wrong("Lang Alt element is not a simple value".to_owned());
                }
                if lang.is_none() {
                    if lang_on_holder(model) {
                        return Verdict::Unmodelled(
                            "language of an ancestor: the model does not see it".to_owned(),
                        );
                    }
                    return Verdict::Wrong("Lang Alt element without xml:lang".to_owned());
                }
            }
            Verdict::Fits
        }
        Type::Array(array, item) => {
            let items: Vec<&Value> = match (array, value) {
                (Array::Seq, Value::Seq(items)) | (Array::Bag, Value::Bag(items)) => {
                    items.iter().collect()
                }
                (Array::Alt, Value::Alt(items)) => items.iter().map(|(_, item)| item).collect(),
                _ => {
                    return Verdict::Wrong(format!(
                        "type {array:?} array, but the value is of another kind"
                    ));
                }
            };
            let Some(item) = item else {
                return Verdict::Fits;
            };
            for one in items {
                match conforms(cx, one, item, model) {
                    Verdict::Fits => {}
                    other => return other,
                }
            }
            Verdict::Fits
        }
        Type::Structure(listed) => {
            let Value::Struct(fields) = value else {
                return Verdict::Wrong(format!(
                    "type {}, but the value is not a structure",
                    listed.name
                ));
            };
            let ed = edition(model.number);
            for field in fields {
                if !listed.uris.is_empty() && !listed.uris.contains(&field.uri.as_str()) {
                    return Verdict::Wrong(format!(
                        "field {}:{} is not from the field namespace {}",
                        field.prefix, field.name, listed.name
                    ));
                }
                let Some(def) = ed
                    .fields(listed.name)
                    .iter()
                    .find(|def| def.name == field.name)
                else {
                    return Verdict::Wrong(format!(
                        "field {}:{} is outside the type {}",
                        field.prefix, field.name, listed.name
                    ));
                };
                let inner = value_type::parse(def.written, ed, Origin::Text, &|_| false);
                match conforms(cx, &field.value, &inner, model) {
                    Verdict::Fits => {}
                    other => return other,
                }
            }
            Verdict::Fits
        }
        Type::Custom(name) => custom(cx, value, name, model),
    }
}

/// An own type `name` of the same schema: without fields — a simple value (T41), otherwise a
/// structure of the fields of its namespace.
fn custom(cx: &mut Ctx<'_>, value: &Value, name: &str, model: &Model) -> Verdict {
    let Some(defined) = model.index.value_type(model.uri, name) else {
        return Verdict::Fits;
    };
    if defined.fields.is_empty() {
        return match simple(value) {
            Some(_) => Verdict::Fits,
            None => Verdict::Wrong(format!(
                "own type {name} without fields, but the value is not simple"
            )),
        };
    }
    let Value::Struct(fields) = value else {
        return Verdict::Wrong(format!("own type {name}, but the value is not a structure"));
    };
    let ed = edition(model.number);
    let scope = |kind: &str| model.index.value_type(model.uri, kind).is_some();
    for field in fields {
        let field: &Property = field;
        let foreign = defined
            .namespace
            .as_deref()
            .is_some_and(|namespace| namespace != field.uri);
        let Some(written) = defined.fields.get(&field.name).filter(|_| !foreign) else {
            return Verdict::Wrong(format!(
                "field {}:{} is outside its own type {name}",
                field.prefix, field.name
            ));
        };
        let inner = written.as_deref().map_or(Type::Unknown, |written| {
            value_type::parse(written, ed, Origin::Description, &scope)
        });
        match conforms(cx, &field.value, &inner, model) {
            Verdict::Fits => {}
            other => return other,
        }
    }
    Verdict::Fits
}
