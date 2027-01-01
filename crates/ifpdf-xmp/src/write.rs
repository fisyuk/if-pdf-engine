//! A packet written anew from its model, model edits and the guard of
//! losslessness.
//!
//! - [`within_model`] parses a packet and refuses one whose model does not hold all of
//!   it: a value cut at [`XMP_DEPTH`](crate::XMP_DEPTH), or input the model drops (a
//!   qualifier such as `xml:lang` outside an `rdf:Alt` item, attributes beside a text
//!   value, a typed node, text beside elements).
//! - Model edits: [`empty`], [`Packet::add`], [`Packet::replace`], [`Packet::remove_property`],
//!   [`Packet::declare`], [`Packet::single`]. Adding a property the packet already has is `Unsupported`.
//! - [`write`] gives the packet in UTF-8, `<?xpacket begin="\u{FEFF}"
//!   id="W5M0MpCehiHzreSzNTczkc9d"?>` without `bytes` and `encoding`, the properties in
//!   model order in one `rdf:Description`, no padding. The same model gives the same
//!   bytes. A re-parse of the written packet must give the model's properties (namespace
//!   URI, name, value); else the model is outside what the writer holds: `Unsupported`.
//!
//! Errors are [`Error`]: `Limit` and `Malformed` as in [`parse`], `Limit` also for a
//! written packet over [`XMP_BUDGET`](crate::XMP_BUDGET), `Unsupported` for a packet or an
//! edit outside the model.
//!
//! Bounds (principle 7): the guard walks at most [`XMP_DEPTH`](crate::XMP_DEPTH) levels
//! and finds `rdf:parseType` as the model does, refusing an element with both
//! spellings; the writer indents at most [`INDENT`] spaces, so its output grows linearly
//! with the model, and stops at [`XMP_BUDGET`](crate::XMP_BUDGET).
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};

use roxmltree::Node;

use crate::model::rdf_attribute;
use crate::{
    Encoding, Error, ErrorKind, Form, Packet, Property, RDF, Value, XML, XMP_BUDGET, XMP_DEPTH,
    XMP_NODES, decode, parse,
};

/// `id` of the `xpacket` header (ISO 16684-1, 7.3.2).
const PACKET_ID: &str = "W5M0MpCehiHzreSzNTczkc9d";
/// URI of the `x:xmpmeta` element (ISO 16684-1, 7.3.3).
const META: &str = "adobe:ns:meta/";
/// Deepest indentation of the writer, in spaces.
const INDENT: usize = 32;

fn unsupported(text: impl Into<String>) -> Error {
    Error::new(ErrorKind::Unsupported, text.into())
}

/// A model with no properties and no declarations (UTF-8): the packet of a file without
/// one, or of a packet that does not parse.
pub fn empty() -> Packet {
    Packet {
        encoding: Encoding::Utf8,
        header: None,
        namespaces: Vec::new(),
        properties: Vec::new(),
        truncated: false,
        rdf: Box::default(),
    }
}

/// A new top property in element form; its byte ranges are empty (it is not in any input).
pub fn property(uri: &str, prefix: &str, name: &str, value: Value) -> Property {
    Property {
        uri: uri.to_owned(),
        prefix: prefix.to_owned(),
        name: name.to_owned(),
        value,
        form: Form::Element,
        span: 0..0,
        whole: 0..0,
    }
}

impl Packet {
    /// Add a top property; one with the same namespace URI and name is already there —
    /// `Unsupported`, not a repeat.
    pub fn add(&mut self, property: Property) -> Result<(), Error> {
        if self.get(&property.uri, &property.name).is_some() {
            return Err(unsupported(format!(
                "property {}{} is already in the packet",
                property.uri, property.name
            )));
        }
        self.properties.push(property);
        Ok(())
    }

    /// Replace the value of every top property with this namespace URI and name; none —
    /// `Unsupported`.
    pub fn replace(&mut self, uri: &str, name: &str, value: Value) -> Result<(), Error> {
        let mut found = false;
        for property in self
            .properties
            .iter_mut()
            .filter(|property| property.uri == uri && property.name == name)
        {
            property.value = value.clone();
            found = true;
        }
        if found {
            Ok(())
        } else {
            Err(unsupported(format!(
                "property {uri}{name} is not in the packet"
            )))
        }
    }

    /// Remove every top property with this namespace URI and name; their number is
    /// returned.
    pub fn remove_property(&mut self, uri: &str, name: &str) -> usize {
        let before = self.properties.len();
        self.properties
            .retain(|property| !(property.uri == uri && property.name == name));
        before - self.properties.len()
    }

    /// Keep the top properties `keep` holds for, in one pass over the packet.
    pub fn retain(&mut self, keep: impl FnMut(&Property) -> bool) {
        self.properties.retain(keep);
    }

    /// Keep the first of equal repeats of a property, a field or a qualifier (one name, one value,
    /// one form), at every level; repeats that differ — `Unsupported`: nothing says which is right.
    /// Top properties of the namespace `free` that differ stay as they are. After an error the packet
    /// is not to be used.
    pub fn single(&mut self, free: &str) -> Result<(), Error> {
        single(&mut self.properties, free)
    }

    /// Declare `prefix` for `uri`: the writer gives `uri` this prefix, whatever other prefixes the
    /// packet binds to it. A binding of the prefix to another URI is taken out where the writer does
    /// not need it: no property or field uses that URI, or it has another named prefix too. Where the
    /// URI is in use under this prefix alone — `Unsupported`, and the packet stays as it was.
    pub fn declare(&mut self, prefix: &str, uri: &str) -> Result<(), Error> {
        let before = self.namespaces.clone();
        let refusal =
            |other: &str| unsupported(format!("prefix {prefix} is bound to {other}, not {uri}"));
        let bound = before.iter().filter(|(known, _)| known == prefix);
        let freed: BTreeSet<&str> = bound.map(|(_, known)| known.as_str()).collect();
        let others = before.iter();
        let others = others.filter(|(known, _)| known != prefix && !known.is_empty());
        let named: BTreeSet<&str> = others.map(|(_, known)| known.as_str()).collect();
        let mut used = Vec::new();
        collect(&self.properties, &mut used);
        let mut used = used.iter().map(|(used, _)| used.as_str());
        let needs = |used: &&str| *used != uri && freed.contains(used) && !named.contains(used);
        if let Some(other) = used.find(needs) {
            return Err(refusal(other));
        }
        // The writer takes the first pair of a URI, so one that loses the prefix keeps a named one.
        self.namespaces.retain(|(known, of)| {
            known != prefix && !(known.is_empty() && freed.contains(of.as_str()))
        });
        let first = self.namespaces.iter().position(|(_, known)| known == uri);
        self.namespaces.insert(
            first.unwrap_or(self.namespaces.len()),
            (prefix.to_owned(), uri.to_owned()),
        );
        let given = Prefixes::of(self);
        let mut taken = given.pairs.iter();
        if let Some((_, other)) = taken.find(|(known, of)| known == prefix && of != uri) {
            let error = refusal(other);
            self.namespaces = before;
            return Err(error);
        }
        Ok(())
    }
}

/// [`Packet::single`] for the fields of one structure.
fn single(fields: &mut Vec<Property>, free: &str) -> Result<(), Error> {
    let mut first: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut kept: Vec<Property> = Vec::with_capacity(fields.len());
    for mut field in std::mem::take(fields) {
        single_inside(&mut field.value)?;
        match first.entry((field.uri.clone(), field.name.clone())) {
            Entry::Vacant(entry) => {
                entry.insert(kept.len());
            }
            Entry::Occupied(entry) => {
                if kept.get(*entry.get()).is_some_and(|one| {
                    one.form == field.form && same_value(&one.value, &field.value)
                }) {
                    continue;
                }
                if field.uri != free {
                    return Err(unsupported(format!(
                        "{}{} is given more than once with different values",
                        field.uri, field.name
                    )));
                }
            }
        }
        kept.push(field);
    }
    *fields = kept;
    Ok(())
}

fn single_inside(value: &mut Value) -> Result<(), Error> {
    match value {
        // No field is free: no namespace has an empty URI (Namespaces in XML 1.0, 2.2).
        Value::Struct(fields) => single(fields, ""),
        Value::Seq(items) | Value::Bag(items) => items.iter_mut().try_for_each(single_inside),
        Value::Alt(items) => {
            let mut items = items.iter_mut();
            items.try_for_each(|(_, item)| single_inside(item))
        }
        Value::Text(_) | Value::Uri(_) => Ok(()),
    }
}

/// Parse a packet that the model holds whole (T105); else `Unsupported` with the reason.
pub fn within_model(bytes: &[u8]) -> Result<Packet, Error> {
    let packet = parse(bytes)?;
    if packet.truncated() {
        return Err(unsupported(format!(
            "a value is nested deeper than {}",
            crate::XMP_DEPTH
        )));
    }
    let decoded = decode::decode(bytes)?;
    let options = roxmltree::ParsingOptions {
        allow_dtd: false,
        nodes_limit: XMP_NODES,
        ..roxmltree::ParsingOptions::default()
    };
    let tree = roxmltree::Document::parse_with_options(&decoded.text, options)
        .map_err(|error| Error::new(ErrorKind::Malformed, format!("not XML: {error}")))?;
    for rdf in tree.descendants().filter(|node| is_rdf(node, "RDF")) {
        for child in rdf.children() {
            if is_rdf(&child, "Description") {
                description(child, 0)?;
            } else {
                not_held(child)?;
            }
        }
    }
    Ok(packet)
}

fn is_rdf(node: &Node<'_, '_>, local: &str) -> bool {
    node.is_element() && node.tag_name().namespace() == Some(RDF) && node.tag_name().name() == local
}

/// The RDF name of an attribute: `rdf:` or one of the bare names RDF/XML reads as `rdf:`
/// (W3C REC-rdf-syntax-grammar-20040210, 6.1.4), as the model reads them.
fn rdf_name<'a>(attribute: &roxmltree::Attribute<'a, '_>) -> Option<&'a str> {
    match attribute.namespace() {
        Some(RDF) => Some(attribute.name()),
        None if ["ID", "about", "resource", "parseType", "type"].contains(&attribute.name()) => {
            Some(attribute.name())
        }
        _ => None,
    }
}

fn place(node: Node<'_, '_>) -> String {
    let name = node.tag_name();
    format!(
        "{}{} at byte {}",
        name.namespace().unwrap_or_default(),
        name.name(),
        node.range().start
    )
}

/// A node the model does not hold: an element, or text other than white space.
fn not_held(node: Node<'_, '_>) -> Result<(), Error> {
    if node.is_element() {
        return Err(unsupported(format!(
            "element {} is outside the model",
            place(node)
        )));
    }
    if node.is_text() && node.text().is_some_and(|text| !text.trim().is_empty()) {
        return Err(unsupported(format!(
            "text beside elements in {} is outside the model",
            node.parent().map(place).unwrap_or_default()
        )));
    }
    Ok(())
}

fn attribute_outside(node: Node<'_, '_>, attribute: &roxmltree::Attribute<'_, '_>) -> Error {
    unsupported(format!(
        "attribute {}{} of {} is outside the model",
        attribute.namespace().unwrap_or_default(),
        attribute.name(),
        place(node)
    ))
}

/// Fields of an `rdf:Description` at value depth `depth`: `rdf:about` is the subject;
/// other attributes are properties (an `xml:` qualifier, `rdf:ID`, `rdf:nodeID` are not
/// held).
fn description(node: Node<'_, '_>, depth: usize) -> Result<(), Error> {
    for attribute in node.attributes() {
        let held = match rdf_name(&attribute) {
            Some("about") => true,
            Some(_) => false,
            None => attribute.namespace() != Some(XML),
        };
        if !held {
            return Err(attribute_outside(node, &attribute));
        }
    }
    elements(node, depth)
}

/// Every child of `node` is an element held by the model (`value` at `depth`), or white
/// space.
fn elements(node: Node<'_, '_>, depth: usize) -> Result<(), Error> {
    for child in node.children() {
        if child.is_element() {
            value(child, false, depth)?;
        } else {
            not_held(child)?;
        }
    }
    Ok(())
}

/// The attributes of `node` but those in `held` are outside the model.
fn only(node: Node<'_, '_>, held: &[&str]) -> Result<(), Error> {
    for attribute in node.attributes() {
        if !rdf_name(&attribute).is_some_and(|name| held.contains(&name)) {
            return Err(attribute_outside(node, &attribute));
        }
    }
    Ok(())
}

/// `rdf:parseType` of `node`, found by the model's own lookup ([`rdf_attribute`]). An
/// element with more than one attribute of the local name `parseType` (both spellings)
/// is outside the model: the guard and the model could walk it differently.
fn parse_type<'a>(node: Node<'a, '_>) -> Result<Option<&'a str>, Error> {
    if node
        .attributes()
        .filter(|attribute| attribute.name() == "parseType")
        .nth(1)
        .is_some()
    {
        return Err(unsupported(format!(
            "{} carries more than one parseType attribute (rdf:parseType and parseType)",
            place(node)
        )));
    }
    Ok(rdf_attribute(&node, "parseType").map(|attribute| attribute.value()))
}

/// A property element or an array item `node` at value depth `depth` (`item` — an item
/// of `rdf:Alt`, whose `xml:lang` the model holds), by the cases of the model in their
/// order. Deeper than [`XMP_DEPTH`] — `Unsupported` (the model cuts there).
fn value(node: Node<'_, '_>, alt_item: bool, depth: usize) -> Result<(), Error> {
    if depth >= XMP_DEPTH {
        return Err(unsupported(format!(
            "a value is nested deeper than {XMP_DEPTH} at {}",
            place(node)
        )));
    }
    let lang = |attribute: &roxmltree::Attribute<'_, '_>| {
        alt_item && attribute.namespace() == Some(XML) && attribute.name() == "lang"
    };
    let check = |held: &[&str]| -> Result<(), Error> {
        for attribute in node.attributes() {
            let ok =
                lang(&attribute) || rdf_name(&attribute).is_some_and(|name| held.contains(&name));
            if !ok {
                return Err(attribute_outside(node, &attribute));
            }
        }
        Ok(())
    };
    let children: Vec<Node<'_, '_>> = node.children().filter(Node::is_element).collect();
    let parse_type = parse_type(node)?;
    if parse_type == Some("Resource") {
        check(&["parseType"])?;
        return elements(node, depth + 1);
    }
    if parse_type.is_some() {
        return Err(unsupported(format!(
            "rdf:parseType of {} is outside the model",
            place(node)
        )));
    }
    if let [one] = children.as_slice() {
        if is_rdf(one, "Seq") || is_rdf(one, "Bag") || is_rdf(one, "Alt") {
            check(&[])?;
            for text in node.children().filter(|child| !child.is_element()) {
                not_held(text)?;
            }
            only(*one, &[])?;
            let alt = is_rdf(one, "Alt");
            for item in one.children() {
                if is_rdf(&item, "li") {
                    value(item, alt, depth + 1)?;
                } else {
                    not_held(item)?;
                }
            }
            return Ok(());
        }
        if is_rdf(one, "Description") {
            check(&[])?;
            for text in node.children().filter(|child| !child.is_element()) {
                not_held(text)?;
            }
            return description(*one, depth + 1);
        }
    }
    if !children.is_empty() {
        check(&[])?;
        return elements(node, depth + 1);
    }
    let text: String = node
        .children()
        .filter(Node::is_text)
        .filter_map(|child| child.text())
        .collect();
    let has = |local: &str| {
        node.attributes()
            .any(|attribute| rdf_name(&attribute) == Some(local))
    };
    if text.is_empty() && node.attribute((RDF, "value")).is_some() {
        // A simple value in `rdf:value`; other attributes are qualifiers the model drops.
        return check(&["value"]);
    }
    if has("resource") {
        if !text.is_empty() {
            return Err(unsupported(format!(
                "text beside rdf:resource in {} is outside the model",
                place(node)
            )));
        }
        return check(&["resource"]);
    }
    if text.is_empty() {
        // Attributes are the fields of a structure, but `xml:` and the RDF names.
        for attribute in node.attributes() {
            if lang(&attribute) {
                continue;
            }
            if rdf_name(&attribute).is_some() || attribute.namespace() == Some(XML) {
                return Err(attribute_outside(node, &attribute));
            }
        }
        return Ok(());
    }
    check(&[])
}

/// Escape text content: `&`, `<`, `>`, and CR (a parser turns a bare CR into LF).
fn escape_text(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\r' => out.push_str("&#xD;"),
            _ => out.push(c),
        }
    }
}

/// Escape an attribute value in double quotes: also `"` and the white space a parser
/// normalizes to a space.
fn escape_attribute(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '"' => out.push_str("&quot;"),
            '\t' => out.push_str("&#x9;"),
            '\n' => out.push_str("&#xA;"),
            '\r' => out.push_str("&#xD;"),
            _ => out.push(c),
        }
    }
}

/// Prefixes of the namespaces the properties use: `rdf` and `x` are the writer's; a
/// namespace keeps the prefix the packet declares for it, else the first one a property
/// gives it; a prefix taken by another URI, empty or `xml…` — `ns1`, `ns2`, … in order.
struct Prefixes {
    pairs: Vec<(String, String)>,
}

impl Prefixes {
    fn of(packet: &Packet) -> Self {
        let mut uris = Vec::new();
        collect(&packet.properties, &mut uris);
        let mut prefixes = Self {
            pairs: vec![
                ("rdf".to_owned(), RDF.to_owned()),
                ("x".to_owned(), META.to_owned()),
            ],
        };
        let mut next = 1usize;
        for (uri, given) in uris {
            if prefixes.of_uri(&uri).is_some() {
                continue;
            }
            let declared = packet
                .namespaces
                .iter()
                .find(|(_, known)| *known == uri)
                .map(|(prefix, _)| prefix.clone());
            let free = |prefix: &str| {
                !prefix.is_empty()
                    && !prefix.to_ascii_lowercase().starts_with("xml")
                    && prefixes.pairs.iter().all(|(known, _)| known != prefix)
            };
            let prefix = match declared.filter(|prefix| free(prefix)) {
                Some(prefix) => prefix,
                None if free(&given) => given,
                None => loop {
                    let candidate = format!("ns{next}");
                    next += 1;
                    if free(&candidate) {
                        break candidate;
                    }
                },
            };
            prefixes.pairs.push((prefix, uri));
        }
        prefixes
    }

    fn of_uri(&self, uri: &str) -> Option<&str> {
        self.pairs
            .iter()
            .find(|(_, known)| known == uri)
            .map(|(prefix, _)| prefix.as_str())
    }
}

/// Namespace URIs of `properties` and their values with the prefix each first gives, in
/// model order.
fn collect(properties: &[Property], out: &mut Vec<(String, String)>) {
    for property in properties {
        if !out.iter().any(|(uri, _)| *uri == property.uri) {
            out.push((property.uri.clone(), property.prefix.clone()));
        }
        collect_value(&property.value, out);
    }
}

fn collect_value(value: &Value, out: &mut Vec<(String, String)>) {
    match value {
        Value::Struct(fields) => collect(fields, out),
        Value::Seq(items) | Value::Bag(items) => {
            for item in items {
                collect_value(item, out);
            }
        }
        Value::Alt(items) => {
            for (_, item) in items {
                collect_value(item, out);
            }
        }
        Value::Text(_) | Value::Uri(_) => {}
    }
}

/// A new line indented by `depth`, at most [`INDENT`] spaces.
fn indent(depth: usize, out: &mut String) {
    out.push('\n');
    for _ in 0..depth.min(INDENT) {
        out.push(' ');
    }
}

/// The packet written so far is over [`XMP_BUDGET`]: `Limit`.
fn budget(out: &str) -> Result<(), Error> {
    if out.len() > XMP_BUDGET {
        return Err(Error::new(
            ErrorKind::Limit,
            format!("the written packet is over {XMP_BUDGET} bytes"),
        ));
    }
    Ok(())
}

/// A property element at `depth`.
fn element(
    property: &Property,
    prefixes: &Prefixes,
    depth: usize,
    out: &mut String,
) -> Result<(), Error> {
    if property.uri.is_empty() || property.name.is_empty() {
        return Err(unsupported(format!(
            "property {} has no namespace or name",
            property.name
        )));
    }
    let prefix = prefixes.of_uri(&property.uri).unwrap_or("rdf");
    let qname = format!("{prefix}:{}", property.name);
    indent(depth, out);
    node(&qname, None, &property.value, prefixes, depth, out)
}

/// The element `qname` (a property or `rdf:li` with `lang`) holding `value`.
fn node(
    qname: &str,
    lang: Option<&str>,
    value: &Value,
    prefixes: &Prefixes,
    depth: usize,
    out: &mut String,
) -> Result<(), Error> {
    budget(out)?;
    out.push('<');
    out.push_str(qname);
    if let Some(lang) = lang {
        out.push_str(" xml:lang=\"");
        escape_attribute(lang, out);
        out.push('"');
    }
    match value {
        Value::Text(text) => {
            out.push('>');
            escape_text(text, out);
        }
        Value::Uri(uri) => {
            out.push_str(" rdf:resource=\"");
            escape_attribute(uri, out);
            out.push_str("\"/>");
            return Ok(());
        }
        Value::Struct(fields) => {
            out.push_str(" rdf:parseType=\"Resource\">");
            for field in fields {
                element(field, prefixes, depth + 1, out)?;
            }
            if !fields.is_empty() {
                indent(depth, out);
            }
        }
        Value::Seq(items) | Value::Bag(items) => {
            let kind = if matches!(value, Value::Seq(_)) {
                "Seq"
            } else {
                "Bag"
            };
            out.push('>');
            indent(depth + 1, out);
            out.push_str(&format!("<rdf:{kind}>"));
            for item in items {
                indent(depth + 2, out);
                node("rdf:li", None, item, prefixes, depth + 2, out)?;
            }
            indent(depth + 1, out);
            out.push_str(&format!("</rdf:{kind}>"));
            indent(depth, out);
        }
        Value::Alt(items) => {
            out.push('>');
            indent(depth + 1, out);
            out.push_str("<rdf:Alt>");
            for (lang, item) in items {
                indent(depth + 2, out);
                node("rdf:li", lang.as_deref(), item, prefixes, depth + 2, out)?;
            }
            indent(depth + 1, out);
            out.push_str("</rdf:Alt>");
            indent(depth, out);
        }
    }
    out.push_str("</");
    out.push_str(qname);
    out.push('>');
    budget(out)
}

/// The same properties by namespace URI, name and value (prefix, form and byte ranges
/// aside).
fn same(left: &[Property], right: &[Property]) -> bool {
    left.len() == right.len()
        && left.iter().zip(right).all(|(left, right)| {
            left.uri == right.uri
                && left.name == right.name
                && same_value(&left.value, &right.value)
        })
}

fn same_value(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Text(left), Value::Text(right)) | (Value::Uri(left), Value::Uri(right)) => {
            left == right
        }
        (Value::Seq(left), Value::Seq(right)) | (Value::Bag(left), Value::Bag(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .zip(right)
                    .all(|(left, right)| same_value(left, right))
        }
        (Value::Alt(left), Value::Alt(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .zip(right)
                    .all(|((one, left), (two, right))| one == two && same_value(left, right))
        }
        (Value::Struct(left), Value::Struct(right)) => same(left, right),
        _ => false,
    }
}

/// The namespace declarations of a description, but those of `rdf` and `x`.
fn declarations(prefixes: &Prefixes, out: &mut String) {
    for (prefix, uri) in prefixes.pairs.iter().skip(2) {
        out.push_str(&format!("\n    xmlns:{prefix}=\""));
        escape_attribute(uri, out);
        out.push('"');
    }
}

/// One `rdf:Description` of `about` with `properties` and every namespace declaration it needs,
/// `rdf` too: it stands in any `rdf:RDF`, whatever prefixes the packet uses.
pub(crate) fn description_of(about: &str, properties: &[Property]) -> Result<String, Error> {
    let mut model = empty();
    model.properties = properties.to_vec();
    let prefixes = Prefixes::of(&model);
    let mut out = format!("<rdf:Description xmlns:rdf=\"{RDF}\" rdf:about=\"");
    escape_attribute(about, &mut out);
    out.push('"');
    declarations(&prefixes, &mut out);
    out.push('>');
    for property in properties {
        element(property, &prefixes, 1, &mut out)?;
    }
    out.push_str("\n</rdf:Description>\n");
    Ok(out)
}

/// The packet written anew from its model (T105): UTF-8, one `rdf:Description`, the
/// properties in model order, no padding. A truncated model, or one whose written packet
/// does not parse back to its properties — `Unsupported`.
pub fn write(packet: &Packet) -> Result<Vec<u8>, Error> {
    if packet.truncated() {
        return Err(unsupported(format!(
            "a value is nested deeper than {XMP_DEPTH}"
        )));
    }
    let prefixes = Prefixes::of(packet);
    let mut out = format!("<?xpacket begin=\"\u{FEFF}\" id=\"{PACKET_ID}\"?>\n");
    out.push_str(&format!("<x:xmpmeta xmlns:x=\"{META}\">\n"));
    out.push_str(&format!(" <rdf:RDF xmlns:rdf=\"{RDF}\">\n"));
    out.push_str("  <rdf:Description rdf:about=\"\"");
    declarations(&prefixes, &mut out);
    out.push('>');
    for property in &packet.properties {
        element(property, &prefixes, 3, &mut out)?;
    }
    out.push_str("\n  </rdf:Description>\n </rdf:RDF>\n</x:xmpmeta>\n<?xpacket end=\"w\"?>");
    budget(&out)?;
    let bytes = out.into_bytes();
    let back = parse(&bytes)
        .map_err(|error| unsupported(format!("the written packet does not parse: {error}")))?;
    if back.truncated() || !same(back.properties(), packet.properties()) {
        return Err(unsupported(
            "the written packet does not give back the properties of the model",
        ));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The guard stops at [`XMP_DEPTH`] whatever depth the model reached: a leaf at the
    /// cap is refused, one level above it held; a chain past the cap ends `Unsupported`.
    #[test]
    fn guard_stops_at_the_depth_cap() {
        let tree =
            roxmltree::Document::parse("<a xmlns:q=\"urn:q\"><q:s>1</q:s></a>").expect("parses");
        let leaf = tree.root_element().first_element_child().expect("leaf");
        assert!(value(leaf, false, XMP_DEPTH - 1).is_ok());
        let refused = value(leaf, false, XMP_DEPTH).expect_err("at the cap");
        assert_eq!(refused.kind, ErrorKind::Unsupported);
        let levels = XMP_DEPTH + 1;
        let deep = format!(
            "<a xmlns:q=\"urn:q\">{}1{}</a>",
            "<q:s>".repeat(levels),
            "</q:s>".repeat(levels)
        );
        let tree = roxmltree::Document::parse(&deep).expect("parses");
        let refused = elements(tree.root_element(), 0).expect_err("past the cap");
        assert_eq!(refused.kind, ErrorKind::Unsupported);
    }
}
