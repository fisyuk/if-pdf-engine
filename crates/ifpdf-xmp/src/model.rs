//! The model of a packet from a `roxmltree` tree: the wrapper (§7.3.2), namespace declarations,
//! properties of the top `rdf:Description` elements (§7.4) and their values (§7.5–7.9), places in
//! the bytes of the input.
use std::ops::Range;

use roxmltree::{Attribute, Document, Node};

use crate::decode::Decoded;
use crate::{
    Encoding, Error, ErrorKind, Form, Packet, Property, RDF, Value, XML, XMP_BUDGET, XMP_DEPTH,
    XMP_EQ, XMP_NODES, XMP_URIS, XPacket,
};

/// How much of one kind the properties may still hold.
struct Room {
    left: usize,
    most: usize,
    of: &'static str,
}

impl Room {
    fn new(most: usize, of: &'static str) -> Self {
        let left = most;
        Self { left, most, of }
    }

    /// `n` more, before they are made.
    fn take(&mut self, n: usize) -> Result<(), Error> {
        let Some(left) = self.left.checked_sub(n) else {
            let text = format!("more than {} {}", self.most, self.of);
            return Err(Error::new(ErrorKind::Limit, text));
        };
        self.left = left;
        Ok(())
    }
}

/// What the walk of the properties has met and may still hold. An `rdf:RDF` inside a property is
/// walked for each one around it, so what is made can be more than the packet has.
struct Bounds {
    /// A value was cut at [`XMP_DEPTH`].
    cut: bool,
    /// The bytes of namespace URIs.
    uris: Room,
    /// Values: of a property, an array item, an attribute.
    values: Room,
    /// The bytes of prefixes, names and values.
    texts: Room,
    /// The bound that was passed first: the walk ends, what it made is dropped. A field, not the
    /// result of each call, which would take more of the stack at each of [`XMP_DEPTH`] levels.
    refused: Option<Error>,
}

impl Bounds {
    /// The bounds of a packet of `length` bytes. One walk makes at most a value for each node and
    /// each attribute, and at most `length` bytes of texts: a packet walked once is within them.
    fn new(length: usize) -> Self {
        let values = (XMP_NODES as usize).saturating_add(XMP_EQ);
        Self {
            cut: false,
            uris: Room::new(XMP_URIS, "bytes of namespace URIs"),
            values: Room::new(values, "values of properties"),
            texts: Room::new(length.max(4 * XMP_BUDGET), "bytes of names and values"),
            refused: None,
        }
    }

    /// Whether the walk goes on after `taken`.
    fn goes_on(&mut self, taken: Result<(), Error>) -> bool {
        if self.refused.is_none() {
            self.refused = taken.err();
        }
        self.refused.is_none()
    }

    /// One value more.
    fn value(&mut self) -> bool {
        let taken = self.values.take(1);
        self.goes_on(taken)
    }

    /// The namespace URI of a property.
    fn uri(&mut self, uri: &str) -> String {
        let taken = self.uris.take(uri.len());
        if self.goes_on(taken) {
            uri.to_string()
        } else {
            String::new()
        }
    }

    /// A prefix, a name or a value.
    fn text(&mut self, text: &str) -> String {
        let taken = self.texts.take(text.len());
        if self.goes_on(taken) {
            text.to_string()
        } else {
            String::new()
        }
    }
}

pub(crate) fn build(tree: &Document<'_>, decoded: &Decoded<'_>) -> Result<Packet, Error> {
    build_within(tree, decoded, &mut Bounds::new(decoded.text.len()))
}

/// [`build`] with properties within `bounds`.
fn build_within(
    tree: &Document<'_>,
    decoded: &Decoded<'_>,
    bounds: &mut Bounds,
) -> Result<Packet, Error> {
    let text: &str = &decoded.text;
    let mut properties = Vec::new();
    let mut rdf_end = None;
    let mut about = None;
    for rdf in tree.descendants().filter(|node| is_rdf(node, "RDF")) {
        for description in rdf.children().filter(|node| is_rdf(node, "Description")) {
            fields(description, text, 0, bounds, &mut properties);
            if let Some(error) = bounds.refused.take() {
                return Err(error);
            }
            about = about
                .or_else(|| rdf_attribute(&description, "about").map(|a| a.value().to_string()));
        }
        if !start_tag(text, rdf.range().start).1 {
            // The last end, not the end of the last one: an `rdf:RDF` may hold another.
            rdf_end = rdf_end.max(Some(content(&rdf, text).end));
        }
    }
    translate(&mut properties, &mut rdf_end, decoded);
    Ok(Packet {
        encoding: decoded.encoding,
        header: xpacket(tree),
        namespaces: namespaces(tree, text),
        properties,
        truncated: bounds.cut,
        rdf: Box::new(crate::Rdf {
            end: rdf_end,
            about: about.unwrap_or_default(),
        }),
    })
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

/// The fields of `rdf:Description` (top or nested): attributes, then child elements. `bounds`
/// gets the flag of a nesting cut and pays for what is made.
fn fields(
    description: Node<'_, '_>,
    text: &str,
    depth: usize,
    bounds: &mut Bounds,
    out: &mut Vec<Property>,
) {
    for attribute in description.attributes().filter(|a| !service(a)) {
        if bounds.refused.is_some() {
            return;
        }
        out.push(attribute_property(&attribute, text, bounds));
    }
    elements(description, text, depth, bounds, out);
}

/// The child elements of `node` as fields.
fn elements(
    node: Node<'_, '_>,
    text: &str,
    depth: usize,
    bounds: &mut Bounds,
    out: &mut Vec<Property>,
) {
    for child in node.children().filter(Node::is_element) {
        if bounds.refused.is_some() {
            return;
        }
        out.push(element_property(child, text, depth, bounds));
    }
}

/// The prefix of the name `qname` (`p:name` → `p`; without a colon it is empty).
fn prefix(qname: &str) -> &str {
    qname.split_once(':').map_or("", |(prefix, _)| prefix)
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

fn attribute_property(attribute: &Attribute<'_, '_>, text: &str, bounds: &mut Bounds) -> Property {
    bounds.value();
    let range = attribute.range();
    let qname = text.get(attribute.range_qname()).unwrap_or_default();
    Property {
        uri: bounds
            .uri(rdf_name(attribute).map_or(attribute.namespace().unwrap_or_default(), |_| RDF)),
        prefix: bounds.text(prefix(qname)),
        name: bounds.text(attribute.name()),
        value: Value::Text(bounds.text(attribute.value())),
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

fn element_property(node: Node<'_, '_>, text: &str, depth: usize, bounds: &mut Bounds) -> Property {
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
    let (value, span) = value_of(node, text, depth, bounds);
    Property {
        uri: bounds.uri(node.tag_name().namespace().unwrap_or_default()),
        prefix: bounds.text(prefix(qname)),
        name: bounds.text(node.tag_name().name()),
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
fn value_of(
    node: Node<'_, '_>,
    text: &str,
    depth: usize,
    bounds: &mut Bounds,
) -> (Value, Range<usize>) {
    let span = content(&node, text);
    let held = bounds.value();
    if depth >= XMP_DEPTH {
        bounds.cut = true;
    }
    if !held || depth >= XMP_DEPTH {
        return (Value::Struct(Vec::new()), span);
    }
    let mut inner = node.children().filter(Node::is_element);
    let (first, more) = (inner.next(), inner.next().is_some());
    let resource = rdf_attribute(&node, "parseType").map(|kind| kind.value()) == Some("Resource");
    let mut out = Vec::new();
    if let Some(first) = first.filter(|_| !resource && !more) {
        if is_rdf(&first, "Seq") || is_rdf(&first, "Bag") || is_rdf(&first, "Alt") {
            return (array(first, text, depth + 1, bounds), span);
        }
        if is_rdf(&first, "Description") {
            fields(first, text, depth + 1, bounds, &mut out);
            return (Value::Struct(out), span);
        }
    }
    if first.is_none() && !resource {
        return simple(node, text, span, bounds);
    }
    elements(node, text, depth + 1, bounds, &mut out);
    (Value::Struct(out), span)
}

/// [`value_of`] an element without elements inside; apart from it, for the stack.
fn simple(
    node: Node<'_, '_>,
    text: &str,
    span: Range<usize>,
    bounds: &mut Bounds,
) -> (Value, Range<usize>) {
    let texts = || {
        let texts = node.children().filter(Node::is_text);
        texts.filter_map(|child| child.text())
    };
    let taken = bounds.texts.take(texts().map(str::len).sum());
    if !bounds.goes_on(taken) {
        return (Value::Struct(Vec::new()), span);
    }
    let value: String = texts().collect();
    if value.is_empty()
        && let Some(simple) = node.attribute_node((RDF, "value"))
    {
        return (
            Value::Text(bounds.text(simple.value())),
            simple.range_value(),
        );
    }
    if let Some(resource) = rdf_attribute(&node, "resource") {
        return (
            Value::Uri(bounds.text(resource.value())),
            resource.range_value(),
        );
    }
    if value.is_empty() {
        let mut fields = Vec::new();
        for attribute in node.attributes() {
            if bounds.refused.is_some() {
                break;
            }
            if !service(&attribute) && rdf_name(&attribute) != Some("parseType") {
                fields.push(attribute_property(&attribute, text, bounds));
            }
        }
        if !fields.is_empty() {
            return (Value::Struct(fields), span);
        }
    }
    (Value::Text(value), span)
}

/// An array (§7.7): the `rdf:li` elements in order; for `Alt`, the `xml:lang` of the element.
fn array(list: Node<'_, '_>, text: &str, depth: usize, bounds: &mut Bounds) -> Value {
    let (mut values, mut languages) = (Vec::new(), Vec::new());
    let alt = is_rdf(&list, "Alt");
    for item in list.children().filter(|node| is_rdf(node, "li")) {
        if bounds.refused.is_some() {
            break;
        }
        if alt {
            let lang = item.attribute((XML, "lang"));
            languages.push(lang.map(|lang| bounds.text(lang)));
        }
        values.push(value_of(item, text, depth, bounds).0);
    }
    if alt {
        Value::Alt(languages.into_iter().zip(values).collect())
    } else if is_rdf(&list, "Seq") {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The URIs of the properties are bounded, whatever way a property is written.
    #[test]
    fn namespace_texts_are_bounded() {
        let uri = "u".repeat(100);
        let built = |count: usize, head: &str, each: &dyn Fn(usize) -> String, tail: &str| {
            let properties: String = (0..count).map(each).collect();
            let text = format!(
                "<rdf:RDF xmlns:rdf=\"{RDF}\" xmlns:q=\"{uri}\">\
                 <rdf:Description rdf:about=\"\"{head}{properties}{tail}</rdf:RDF>"
            );
            let decoded = crate::decode::decode(text.as_bytes()).expect("decodes");
            let tree = Document::parse(&decoded.text).expect("parses");
            let mut bounds = Bounds::new(text.len());
            bounds.uris = Room::new(10_000, "bytes");
            let values = bounds.values.left;
            let built = build_within(&tree, &decoded, &mut bounds);
            (built, values - bounds.values.left)
        };
        let element = |at: usize| format!("<q:p{at}>1</q:p{at}>");
        let attribute = |at: usize| format!(" q:p{at}=\"1\"");
        type Way<'w> = (
            &'w str,
            usize,
            &'w str,
            &'w dyn Fn(usize) -> String,
            &'w str,
        );
        // The structures take one property of their own.
        let ways: [Way<'_>; 5] = [
            ("elements", 0, ">", &element, "</rdf:Description>"),
            ("attributes", 0, "", &attribute, "/>"),
            (
                "fields of a resource",
                1,
                "><q:s rdf:parseType=\"Resource\">",
                &element,
                "</q:s></rdf:Description>",
            ),
            (
                "fields of a description",
                1,
                "><q:s><rdf:Description>",
                &element,
                "</rdf:Description></q:s></rdf:Description>",
            ),
            (
                "fields as attributes",
                1,
                "><q:s",
                &attribute,
                "/></rdf:Description>",
            ),
        ];
        for (name, own, head, each, tail) in ways {
            let (held, _) = built(100 - own, head, each, tail);
            assert!(held.is_ok(), "{name}: {held:?}");
            // The walk ends at the first property past the bound.
            let (over, met) = built(1_000, head, each, tail);
            assert_eq!(over.expect_err(name).kind, ErrorKind::Limit, "{name}");
            assert_eq!(met, 101 + own, "{name}");
        }
    }

    /// The values of `properties` and the bytes of the texts they hold.
    fn held(properties: &[Property]) -> (usize, usize) {
        fn value(of: &Value) -> (usize, usize) {
            let all = |parts: Vec<(usize, usize)>| {
                let sum =
                    |sum: (usize, usize), part: (usize, usize)| (sum.0 + part.0, sum.1 + part.1);
                parts.into_iter().fold((1, 0), sum)
            };
            match of {
                Value::Text(text) | Value::Uri(text) => (1, text.len()),
                Value::Struct(fields) => {
                    let (values, texts) = held(fields);
                    (1 + values, texts)
                }
                Value::Seq(items) | Value::Bag(items) => all(items.iter().map(value).collect()),
                Value::Alt(items) => all(items.iter().map(|(_, item)| value(item)).collect()),
            }
        }
        properties.iter().fold((0, 0), |(values, texts), property| {
            let (more, text) = value(&property.value);
            let names = property.prefix.len() + property.name.len();
            (values + more, texts + text + names)
        })
    }

    /// An `rdf:RDF` inside a property is read for each one around it; what the properties
    /// hold is bounded over all of them.
    #[test]
    fn nested_packets_are_bounded() {
        let nested = |deep: usize, inner: &str| {
            let (open, close) = (
                "<s><rdf:RDF><rdf:Description>",
                "</rdf:Description></rdf:RDF></s>",
            );
            format!(
                "<rdf:RDF xmlns:rdf=\"{RDF}\"><rdf:Description>{}{inner}{}</rdf:Description></rdf:RDF>",
                open.repeat(deep),
                close.repeat(deep)
            )
        };
        let (values, texts) = (2_000, 20_000);
        let items = "<rdf:li>1</rdf:li>".repeat(500);
        let mut over = Vec::new();
        for (name, inner) in [
            ("properties", "<p>1</p>".repeat(500)),
            (
                "attributes",
                "<p a=\"1\" b=\"2\" c=\"3\" d=\"4\"/>".repeat(100),
            ),
            ("items", format!("<p><rdf:Seq>{items}</rdf:Seq></p>")),
            ("one text", format!("<p>{}</p>", "t".repeat(5_000))),
            (
                "one attribute",
                format!("<p rdf:value=\"{}\"/>", "t".repeat(5_000)),
            ),
            (
                "one reference",
                format!("<p rdf:resource=\"{}\"/>", "t".repeat(5_000)),
            ),
        ] {
            for deep in [0, 10] {
                let text = nested(deep, &inner);
                let decoded = crate::decode::decode(text.as_bytes()).expect("decodes");
                let tree = Document::parse(&decoded.text).expect("parses");
                let mut bounds = Bounds::new(text.len());
                bounds.values = Room::new(values, "values");
                bounds.texts = Room::new(texts, "bytes");
                let built = build_within(&tree, &decoded, &mut bounds);
                let refused = built.as_ref().err().map(|error| error.kind);
                assert_eq!(refused, (deep > 0).then_some(ErrorKind::Limit), "{name}");
                let (made, bytes) = built.map_or((0, 0), |packet| held(&packet.properties));
                if made > values || bytes > texts {
                    over.push(format!("{name}, {deep} deep: {made} values, {bytes} bytes"));
                }
            }
        }
        assert!(over.is_empty(), "{over:#?}");
    }
}
