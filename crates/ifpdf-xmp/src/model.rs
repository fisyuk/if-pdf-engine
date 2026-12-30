//! The model of a packet from a `roxmltree` tree: the wrapper (§7.3.2), namespace declarations,
//! properties of the top `rdf:Description` elements (§7.4) and their values (§7.5–7.9), places in
//! the bytes of the input.
use std::ops::Range;

use roxmltree::{Attribute, Document, Node};

use crate::decode::Decoded;
use crate::{Encoding, Form, Packet, Property, RDF, Value, XML, XMP_DEPTH, XPacket};

pub(crate) fn build(tree: &Document<'_>, decoded: &Decoded<'_>) -> Packet {
    let text: &str = &decoded.text;
    let mut properties = Vec::new();
    let mut truncated = false;
    let mut rdf_end = None;
    let mut about = None;
    for rdf in tree.descendants().filter(|node| is_rdf(node, "RDF")) {
        for description in rdf.children().filter(|node| is_rdf(node, "Description")) {
            fields(description, text, 0, &mut truncated, &mut properties);
            about = about
                .or_else(|| rdf_attribute(&description, "about").map(|a| a.value().to_string()));
        }
        if !start_tag(text, rdf.range().start).1 {
            // The last end, not the end of the last one: an `rdf:RDF` may hold another.
            rdf_end = rdf_end.max(Some(content(&rdf, text).end));
        }
    }
    translate(&mut properties, &mut rdf_end, decoded);
    Packet {
        encoding: decoded.encoding,
        header: xpacket(tree),
        namespaces: namespaces(tree, text),
        properties,
        truncated,
        rdf: Box::new(crate::Rdf {
            end: rdf_end,
            about: about.unwrap_or_default(),
        }),
    }
}

fn is_rdf(node: &Node<'_, '_>, local: &str) -> bool {
    node.is_element() && node.tag_name().namespace() == Some(RDF) && node.tag_name().name() == local
}

/// RDF attributes that are read even without a namespace: unqualified `ID`, `about`, `resource`,
/// `parseType`, `type` are `rdf:` attributes (W3C REC-rdf-syntax-grammar-20040210, 6.1.4); other
/// unqualified ones stay as in the file.
const BARE_RDF: [&str; 5] = ["ID", "about", "resource", "parseType", "type"];

/// The local name of an RDF attribute: `rdf:name` or the unqualified twin from [`BARE_RDF`].
fn rdf_name<'a>(attribute: &Attribute<'a, '_>) -> Option<&'a str> {
    match attribute.namespace() {
        Some(RDF) => Some(attribute.name()),
        None if BARE_RDF.contains(&attribute.name()) => Some(attribute.name()),
        _ => None,
    }
}

/// The RDF attribute `local` of a node: `rdf:local`, otherwise the unqualified twin.
pub(crate) fn rdf_attribute<'a, 'input>(
    node: &Node<'a, 'input>,
    local: &str,
) -> Option<Attribute<'a, 'input>> {
    node.attribute_node((RDF, local)).or_else(|| {
        BARE_RDF
            .contains(&local)
            .then(|| node.attribute_node(local))
            .flatten()
    })
}

/// An attribute of `rdf:Description` that is not a property (§7.4; Annex C, C.2.4).
fn service(attribute: &Attribute<'_, '_>) -> bool {
    attribute.namespace() == Some(XML)
        || matches!(rdf_name(attribute), Some("about" | "ID" | "nodeID"))
}

/// The fields of `rdf:Description` (top or nested): attributes, then child elements. `cut` is the
/// flag of a nesting cut ([`XMP_DEPTH`]).
fn fields(
    description: Node<'_, '_>,
    text: &str,
    depth: usize,
    cut: &mut bool,
    out: &mut Vec<Property>,
) {
    for attribute in description.attributes().filter(|a| !service(a)) {
        out.push(attribute_property(&attribute, text));
    }
    for child in description.children().filter(Node::is_element) {
        out.push(element_property(child, text, depth, cut));
    }
}

/// The prefix of the name `qname` (`p:name` → `p`; without a colon it is empty).
fn prefix(qname: &str) -> String {
    qname
        .split_once(':')
        .map_or(String::new(), |(prefix, _)| prefix.to_string())
}

/// The start of the whitespace characters before `at`.
fn space_before(text: &str, at: usize) -> usize {
    let head = text.as_bytes().get(..at).unwrap_or_default();
    let kept = head
        .iter()
        .rposition(|byte| !matches!(byte, b' ' | b'\t' | b'\r' | b'\n'))
        .map_or(0, |index| index + 1);
    kept.min(at)
}

fn attribute_property(attribute: &Attribute<'_, '_>, text: &str) -> Property {
    let range = attribute.range();
    let qname = text.get(attribute.range_qname()).unwrap_or_default();
    Property {
        uri: rdf_name(attribute)
            .map_or(attribute.namespace().unwrap_or_default(), |_| RDF)
            .to_string(),
        prefix: prefix(qname),
        name: attribute.name().to_string(),
        value: Value::Text(attribute.value().to_string()),
        form: Form::Attribute,
        span: attribute.range_value(),
        whole: space_before(text, range.start)..range.end,
    }
}

/// The end of the start tag of an element with `<` at `start`: the index of `>` outside quotes and
/// the flag of an empty tag `<p/>`.
fn start_tag(text: &str, start: usize) -> (usize, bool) {
    let bytes = text.as_bytes();
    let mut quote = None;
    let mut at = start + 1;
    while let Some(&byte) = bytes.get(at) {
        match quote {
            Some(q) if byte == q => quote = None,
            Some(_) => {}
            None if byte == b'"' || byte == b'\'' => quote = Some(byte),
            None if byte == b'>' => {
                let empty = at > start && bytes.get(at - 1) == Some(&b'/');
                return (at, empty);
            }
            None => {}
        }
        at += 1;
    }
    (bytes.len(), false)
}

/// The content of an element: from the end of the start tag to the start of the end tag; for an
/// empty tag, an empty range before `/>`.
fn content(node: &Node<'_, '_>, text: &str) -> Range<usize> {
    let range = node.range();
    let (gt, empty) = start_tag(text, range.start);
    if empty {
        let at = gt.saturating_sub(1);
        return at..at;
    }
    let start = (gt + 1).min(range.end);
    let end = text
        .as_bytes()
        .get(start..range.end)
        .and_then(|inner| inner.windows(2).rposition(|pair| pair == b"</"))
        .map_or(range.end, |at| start + at);
    start..end
}

fn element_property(node: Node<'_, '_>, text: &str, depth: usize, cut: &mut bool) -> Property {
    let range = node.range();
    let qname: &str = text
        .get(range.start + 1..)
        .and_then(|rest| {
            let end = rest
                .find(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
                .unwrap_or(rest.len());
            rest.get(..end)
        })
        .unwrap_or_default();
    let (value, span) = value_of(node, text, depth, cut);
    Property {
        uri: node.tag_name().namespace().unwrap_or_default().to_string(),
        prefix: prefix(qname),
        name: node.tag_name().name().to_string(),
        value,
        form: Form::Element,
        span,
        whole: range,
    }
}

/// The value of a property element or `rdf:li` and its span (§7.5–7.9). An empty element follows
/// the rules of ISO 16684-1 Annex C, C.2.12, in their order: `rdf:value` is a simple value (rule
/// 1), `rdf:resource` is a URI (rule 2, §7.5), otherwise empty text (rule 3) or attribute fields
/// (rule 4, §7.9.2.4). `rdf:parseType` and `rdf:resource` also without a prefix ([`BARE_RDF`]).
///
fn value_of(node: Node<'_, '_>, text: &str, depth: usize, cut: &mut bool) -> (Value, Range<usize>) {
    let span = content(&node, text);
    if depth >= XMP_DEPTH {
        *cut = true;
        return (Value::Struct(Vec::new()), span);
    }
    let elements: Vec<Node<'_, '_>> = node.children().filter(Node::is_element).collect();
    if rdf_attribute(&node, "parseType").map(|kind| kind.value()) == Some("Resource") {
        let fields = elements
            .into_iter()
            .map(|child| element_property(child, text, depth + 1, cut))
            .collect();
        return (Value::Struct(fields), span);
    }
    if let [only] = elements.as_slice() {
        if is_rdf(only, "Seq") || is_rdf(only, "Bag") || is_rdf(only, "Alt") {
            return (array(*only, text, depth + 1, cut), span);
        }
        if is_rdf(only, "Description") {
            let mut out = Vec::new();
            fields(*only, text, depth + 1, cut, &mut out);
            return (Value::Struct(out), span);
        }
    }
    if !elements.is_empty() {
        let fields = elements
            .into_iter()
            .map(|child| element_property(child, text, depth + 1, cut))
            .collect();
        return (Value::Struct(fields), span);
    }
    let value: String = node
        .children()
        .filter(Node::is_text)
        .filter_map(|child| child.text())
        .collect();
    if value.is_empty()
        && let Some(simple) = node.attribute_node((RDF, "value"))
    {
        return (
            Value::Text(simple.value().to_string()),
            simple.range_value(),
        );
    }
    if let Some(resource) = rdf_attribute(&node, "resource") {
        return (
            Value::Uri(resource.value().to_string()),
            resource.range_value(),
        );
    }
    if value.is_empty() {
        let fields: Vec<Property> = node
            .attributes()
            .filter(|attribute| !service(attribute) && rdf_name(attribute) != Some("parseType"))
            .map(|attribute| attribute_property(&attribute, text))
            .collect();
        if !fields.is_empty() {
            return (Value::Struct(fields), span);
        }
    }
    (Value::Text(value), span)
}

/// An array (§7.7): the `rdf:li` elements in order; for `Alt`, the `xml:lang` of the element.
fn array(list: Node<'_, '_>, text: &str, depth: usize, cut: &mut bool) -> Value {
    let items = list.children().filter(|node| is_rdf(node, "li"));
    if is_rdf(&list, "Alt") {
        return Value::Alt(
            items
                .map(|item| {
                    let lang = item.attribute((XML, "lang")).map(str::to_string);
                    (lang, value_of(item, text, depth, cut).0)
                })
                .collect(),
        );
    }
    let values = items
        .map(|item| value_of(item, text, depth, cut).0)
        .collect();
    if is_rdf(&list, "Seq") {
        Value::Seq(values)
    } else {
        Value::Bag(values)
    }
}

/// The pseudo-attributes of a processing instruction: `name="value"` or `name='value'`.
fn pseudo(value: &str) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    let mut rest = value;
    loop {
        rest = rest.trim_start();
        let Some(eq) = rest.find('=') else {
            return out;
        };
        let (name, tail) = rest.split_at(eq);
        let name = name.trim_end();
        let tail = tail.get(1..).unwrap_or_default().trim_start();
        let Some(quote) = tail.chars().next().filter(|c| *c == '"' || *c == '\'') else {
            return out;
        };
        let body = tail.get(1..).unwrap_or_default();
        let Some(end) = body.find(quote) else {
            return out;
        };
        out.push((name, body.get(..end).unwrap_or_default()));
        rest = body.get(end + 1..).unwrap_or_default();
    }
}

/// The `xpacket` wrapper (§7.3.2): the first header with `begin` and the first trailer with `end`
/// after it.
fn xpacket(tree: &Document<'_>) -> Option<XPacket> {
    let mut header: Option<XPacket> = None;
    for node in tree.descendants() {
        let Some(pi) = node.pi() else { continue };
        if pi.target != "xpacket" {
            continue;
        }
        let attributes = pseudo(pi.value.unwrap_or_default());
        let get = |key: &str| {
            attributes
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| value.to_string())
        };
        match header.as_mut() {
            None => {
                if let Some(begin) = get("begin") {
                    header = Some(XPacket {
                        begin,
                        id: get("id"),
                        bytes: get("bytes"),
                        encoding: get("encoding"),
                        end: None,
                    });
                }
            }
            Some(found) => {
                if let Some(end) = get("end") {
                    found.end = Some(end);
                    break;
                }
            }
        }
    }
    header
}

/// Namespace declarations by first appearance: for elements whose start tag has `xmlns` (no more
/// than [`crate::XMP_XMLNS`] after the pre-check), new pairs of the scope.
fn namespaces(tree: &Document<'_>, text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for node in tree.descendants().filter(Node::is_element) {
        let start = node.range().start;
        let (gt, _) = start_tag(text, start);
        let declares = text
            .as_bytes()
            .get(start..gt)
            .is_some_and(|tag| tag.windows(5).any(|window| window == b"xmlns"));
        if !declares {
            continue;
        }
        for namespace in node.namespaces() {
            let name = namespace.name().unwrap_or_default();
            if name == "xml" {
                continue;
            }
            if !out
                .iter()
                .any(|(prefix, uri)| prefix == name && uri == namespace.uri())
            {
                out.push((name.to_string(), namespace.uri().to_string()));
            }
        }
    }
    out
}

/// Offsets of the model (in the text after decoding) into the bytes of the input.
fn translate(properties: &mut [Property], rdf_end: &mut Option<usize>, decoded: &Decoded<'_>) {
    if decoded.encoding == Encoding::Utf8 {
        let bom = decoded.bom;
        apply(properties, &mut |at| at + bom);
        *rdf_end = rdf_end.map(|at| at + bom);
        return;
    }
    let mut offsets: Vec<usize> = rdf_end.iter().copied().collect();
    collect(properties, &mut offsets);
    offsets.sort_unstable();
    offsets.dedup();
    let text: &str = &decoded.text;
    let mut mapped = Vec::with_capacity(offsets.len());
    let (mut position, mut units) = (0usize, 0usize);
    for &offset in &offsets {
        if let Some(between) = text.get(position..offset) {
            units += between.encode_utf16().count();
            position = offset;
        }
        mapped.push(decoded.bom + 2 * units);
    }
    let mut place = |at| {
        offsets
            .binary_search(&at)
            .ok()
            .and_then(|index| mapped.get(index).copied())
            .unwrap_or(at)
    };
    apply(properties, &mut place);
    *rdf_end = rdf_end.map(place);
}

fn collect(properties: &[Property], out: &mut Vec<usize>) {
    for property in properties {
        out.extend([
            property.span.start,
            property.span.end,
            property.whole.start,
            property.whole.end,
        ]);
        collect_value(&property.value, out);
    }
}

fn collect_value(value: &Value, out: &mut Vec<usize>) {
    match value {
        Value::Struct(fields) => collect(fields, out),
        Value::Seq(items) | Value::Bag(items) => {
            items.iter().for_each(|item| collect_value(item, out));
        }
        Value::Alt(items) => items.iter().for_each(|(_, item)| collect_value(item, out)),
        Value::Text(_) | Value::Uri(_) => {}
    }
}

fn apply(properties: &mut [Property], map: &mut impl FnMut(usize) -> usize) {
    for property in properties {
        property.span = map(property.span.start)..map(property.span.end);
        property.whole = map(property.whole.start)..map(property.whole.end);
        apply_value(&mut property.value, map);
    }
}

fn apply_value(value: &mut Value, map: &mut impl FnMut(usize) -> usize) {
    match value {
        Value::Struct(fields) => apply(fields, map),
        Value::Seq(items) | Value::Bag(items) => {
            items.iter_mut().for_each(|item| apply_value(item, map));
        }
        Value::Alt(items) => items
            .iter_mut()
            .for_each(|(_, item)| apply_value(item, map)),
        Value::Text(_) | Value::Uri(_) => {}
    }
}
