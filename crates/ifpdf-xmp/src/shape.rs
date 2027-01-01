//! The RDF shape of an XMP packet (ISO 16684-1:2012, §7.4, §7.9.2.5): one parse gives both the
//! model [`Packet`] (the same as that of [`crate::parse`]) and the shape violations with a
//! place in the bytes of the input.
//!
//! This is a shape, not the RDF/XML grammar: only the XMP prohibitions at the top level are checked
//! — there is exactly one `rdf:RDF`, it holds only `rdf:Description`, there is no non-whitespace
//! text directly in `rdf:RDF` and in a top `rdf:Description`, the non-empty `rdf:about` of the top
//! `rdf:Description` elements agree (an empty and a missing one are tolerated, §7.4). Names given
//! more than once are added by [`Shape::with_repeats`].
//!
//! The path and the limits are as in [`crate::parse`]; there is one difference: the limits of the
//! engine are separated from a wrong packet. UTF-32 by the byte order mark (§7.1 allows it), UTF-16
//! and UTF-32 without a mark (§7.1: the mark is a 'should' for them; the encoding is seen from the
//! first bytes `<?`, XML 1.0, Annex F.1) and a DTD are `Unsupported`, not `Malformed`.
use std::collections::BTreeSet;
use std::ops::Range;

use ifpdf_cos::{Error, ErrorKind};
use roxmltree::{Document, Node};

use crate::decode::{self, Decoded};
use crate::{Encoding, Packet, Property, RDF, Value, XMP_NODES, model};

/// A violation of the RDF shape.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Fault {
    /// There is not exactly one `rdf:RDF` in the packet (§7.4; Annex C, C.2.2: the element is
    /// required).
    RdfCount,
    /// A child element of `rdf:RDF` is not `rdf:Description`: a typed node or another element
    /// (§7.4, §7.9.2.5).
    TypedNode,
    /// Non-white-space text directly in `rdf:RDF` or in a top `rdf:Description` (§7.4).
    Text,
    /// The top `rdf:Description` elements have different non-empty `rdf:about` (§7.4).
    About,
    /// A property is given a second time in the packet, a field in its structure or a qualifier of
    /// its value (§6.1, §6.3.3, §6.4): the same namespace URI and local name, whatever the prefix,
    /// the form and the value.
    Repeated,
}

/// A shape violation and its place — in input bytes (with the byte order mark).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Violation {
    pub fault: Fault,
    pub at: Range<usize>,
}

/// The result of [`shape`]: the packet model and the shape violations in the order of place.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Shape {
    pub packet: Packet,
    pub violations: Vec<Violation>,
}

impl Shape {
    /// The violations together with the names given more than once ([`Fault::Repeated`]), in the
    /// order of the packet.
    #[must_use]
    pub fn with_repeats(self) -> Shape {
        self.with_repeats_until(&|| false)
    }

    /// [`Shape::with_repeats`] that ends where it stands once `stop` answers `true`: it is asked at
    /// each 1,024th name of a list, the first included.
    #[must_use]
    pub fn with_repeats_until(mut self, stop: &dyn Fn() -> bool) -> Shape {
        // The places of the model are in the bytes of the input already.
        repeated(self.packet.properties(), stop, &mut self.violations);
        self.violations
            .sort_by_key(|violation| (violation.at.start, violation.at.end));
        self
    }
}

/// The starts of `<?` in UTF-32 BE, LE and UTF-16 BE, LE without a mark (XML 1.0, Annex F.1).
const UNMARKED: [&[u8]; 4] = [
    &[0, 0, 0, b'<'],
    &[b'<', 0, 0, 0],
    &[0, b'<', 0, b'?'],
    &[b'<', 0, b'?', 0],
];

/// Parse a packet and check the RDF shape.
///
/// Failures are as for [`crate::parse`] (`Limit` — the pre-check, the node limit and the bounds on
/// the namespace URIs, values and texts of the properties, `Malformed` — encoding and XML), except
/// the engine's restrictions: UTF-32 by mark and DTD — `Unsupported`.
pub fn shape(bytes: &[u8]) -> Result<Shape, Error> {
    if bytes.starts_with(&[0, 0, 0xFE, 0xFF]) || bytes.starts_with(&[0xFF, 0xFE, 0, 0]) {
        return Err(Error::new(ErrorKind::Unsupported, "UTF-32 is unreadable"));
    }
    if UNMARKED.iter().any(|start| bytes.starts_with(start)) {
        return Err(Error::new(
            ErrorKind::Unsupported,
            "UTF-16 and UTF-32 without a byte order mark are unreadable",
        ));
    }
    let decoded = decode::decode(bytes)?;
    decode::precheck(decoded.text.as_bytes())?;
    let options = roxmltree::ParsingOptions {
        allow_dtd: false,
        nodes_limit: XMP_NODES,
        ..roxmltree::ParsingOptions::default()
    };
    let tree = match Document::parse_with_options(&decoded.text, options) {
        Ok(tree) => tree,
        Err(roxmltree::Error::NodesLimitReached) => {
            return Err(Error::new(
                ErrorKind::Limit,
                format!("more than {XMP_NODES} nodes"),
            ));
        }
        Err(roxmltree::Error::DtdDetected) => {
            return Err(Error::new(ErrorKind::Unsupported, "DTD is unreadable"));
        }
        Err(error) => {
            return Err(Error::new(
                ErrorKind::Malformed,
                format!("not XML: {error}"),
            ));
        }
    };
    let packet = model::build(&tree, &decoded)?;
    let mut violations = faults(&tree);
    violations.sort_by_key(|violation| (violation.at.start, violation.at.end));
    locate(&mut violations, &decoded);
    Ok(Shape { packet, violations })
}

fn is_rdf(node: &Node<'_, '_>, local: &str) -> bool {
    node.is_element() && node.tag_name().namespace() == Some(RDF) && node.tag_name().name() == local
}

/// The whitespace characters of XML 1.0 (§2.3, rule [3]).
fn blank(text: &str) -> bool {
    text.bytes()
        .all(|byte| matches!(byte, b' ' | b'\t' | b'\r' | b'\n'))
}

/// Shape violations; the places are in the text after decoding.
fn faults(tree: &Document<'_>) -> Vec<Violation> {
    let mut out = Vec::new();
    let mut found = |fault: Fault, at: Range<usize>| out.push(Violation { fault, at });
    let mut count = 0usize;
    let mut about: Option<&str> = None;
    for rdf in tree.descendants().filter(|node| is_rdf(node, "RDF")) {
        count += 1;
        if count == 2 {
            found(Fault::RdfCount, rdf.range());
        }
        for child in rdf.children() {
            if child.is_text() {
                if !child.text().is_none_or(blank) {
                    found(Fault::Text, child.range());
                }
                continue;
            }
            if !child.is_element() {
                continue;
            }
            if !is_rdf(&child, "Description") {
                found(Fault::TypedNode, child.range());
                continue;
            }
            for inner in child.children().filter(Node::is_text) {
                if !inner.text().is_none_or(blank) {
                    found(Fault::Text, inner.range());
                }
            }
            let value = child.attribute((RDF, "about")).unwrap_or("");
            if value.is_empty() {
                continue;
            }
            match about {
                None => about = Some(value),
                Some(first) if first != value => found(Fault::About, child.range()),
                Some(_) => {}
            }
        }
    }
    if count == 0 {
        found(Fault::RdfCount, tree.root_element().range());
    }
    out
}

/// The repeats of a name among `fields` and in the structures inside their values.
fn repeated(fields: &[Property], stop: &dyn Fn() -> bool, out: &mut Vec<Violation>) {
    let mut names = BTreeSet::new();
    for (at, field) in fields.iter().enumerate() {
        if at.is_multiple_of(1_024) && stop() {
            return;
        }
        if !names.insert((&field.uri, &field.name)) {
            out.push(Violation {
                fault: Fault::Repeated,
                at: field.whole.clone(),
            });
        }
        inside(&field.value, stop, out);
    }
}

fn inside(value: &Value, stop: &dyn Fn() -> bool, out: &mut Vec<Violation>) {
    match value {
        Value::Struct(fields) => repeated(fields, stop, out),
        Value::Seq(items) | Value::Bag(items) => {
            items.iter().for_each(|item| inside(item, stop, out));
        }
        Value::Alt(items) => items.iter().for_each(|(_, item)| inside(item, stop, out)),
        Value::Text(_) | Value::Uri(_) => {}
    }
}

/// The places of the violations (sorted by start): from the text into the bytes of the input.
fn locate(violations: &mut [Violation], decoded: &Decoded<'_>) {
    let bom = decoded.bom;
    if decoded.encoding == Encoding::Utf8 {
        for violation in violations {
            violation.at = violation.at.start + bom..violation.at.end + bom;
        }
        return;
    }
    // UTF-16: the number of units before each offset, in one pass in ascending order.
    let text: &str = &decoded.text;
    let mut offsets: Vec<usize> = violations
        .iter()
        .flat_map(|violation| [violation.at.start, violation.at.end])
        .collect();
    offsets.sort_unstable();
    offsets.dedup();
    let mut mapped = Vec::with_capacity(offsets.len());
    let (mut position, mut units) = (0usize, 0usize);
    for &offset in &offsets {
        if let Some(between) = text.get(position..offset) {
            units += between.encode_utf16().count();
            position = offset;
        }
        mapped.push(bom + 2 * units);
    }
    let map = |at: usize| {
        offsets
            .binary_search(&at)
            .ok()
            .and_then(|index| mapped.get(index).copied())
            .unwrap_or(at)
    };
    for violation in violations {
        violation.at = map(violation.at.start)..map(violation.at.end);
    }
}
