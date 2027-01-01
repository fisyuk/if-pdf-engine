//! XMP (ISO 16684-1:2012): packet decoding (§7.1), a linear pre-check, `roxmltree` parsing, the
//! property model of the top `rdf:Description` elements with spans (§7.4–7.9), in-place value edit
//! and property removal.
//!
//! Decoding, the pre-check and parsing were moved from `ifpdf-info` without a change of behaviour:
//! the same limits ([`XMP_BUDGET`] … [`XMP_NS_LEN`]) and failure texts. The error is
//! [`ifpdf_cos::Error`]: `Limit` — the pre-check, the node limit and the bounds on the namespace
//! URIs, values and texts of the properties, `Malformed` — encoding and XML, `Unsupported` — a
//! write the packet does not accept. `roxmltree` types do not leave the crate.
//!
//! The offsets `span` and `whole` are in input bytes (with the byte order mark), not in the text
//! after decoding: [`set_text`] and [`remove`] change only these bytes.
#![deny(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing,
        clippy::unreachable,
        clippy::todo,
        clippy::unimplemented
    )
)]

mod decode;
mod edit;
mod model;
mod shape;
mod write;

use std::ops::Range;

pub use ifpdf_cos::{Error, ErrorKind};

pub use edit::{edit, holds, insert, remove, set_text};
pub use shape::{Fault, Shape, Violation, shape};
pub use write::{empty, property, within_model, write};

/// No more than this many decompressed packet bytes (25 × the corpus maximum 637 329).
pub const XMP_BUDGET: usize = 16 << 20;
/// No more than this many `roxmltree` nodes and `<` characters in the packet.
pub const XMP_NODES: u32 = 1 << 20;
/// No more than this many bytes of namespace URIs in the properties of a packet: 64 for each of
/// [`XMP_NODES`]; those of XMP, PDF/A and PDF/X are shorter.
pub const XMP_URIS: usize = 64 << 20;
/// No more than this many `=` characters in the packet (a reserve for `roxmltree` attributes).
pub const XMP_EQ: usize = 65_536;
/// No more than this many `xmlns` substrings in the packet.
pub const XMP_XMLNS: usize = 256;
/// No more than this many `=` characters outside quotes in one start tag.
pub const XMP_ATTRS: usize = 256;
/// A namespace declaration (`xmlns…="…"`, name and value) is no longer than this, in bytes.
pub const XMP_NS_LEN: usize = 1024;
/// The nesting of model values is no deeper than this: a property value deeper than this level is a
/// `Struct` without fields, and the packet is marked [`Packet::truncated`] (parsing does not fail:
/// a packet with nesting 500 000 is read; the recursion of building and dropping the model stays
/// within the stack).
pub const XMP_DEPTH: usize = 256;

/// The URI of the RDF namespace.
pub const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
/// The URI of the `xml` namespace (`xml:lang`).
pub const XML: &str = "http://www.w3.org/XML/1998/namespace";

/// The packet encoding by the byte order mark (§7.1); without a mark — UTF-8.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Encoding {
    Utf8,
    Utf16Be,
    Utf16Le,
}

/// The packet wrapper (§7.3.2): the pseudo-attributes of the header `<?xpacket begin=… id=…?>` as
/// in the file (`bytes` and `encoding` are obsolete attributes of early XMP editions) and the `end`
/// value of the trailer `<?xpacket end=…?>`, if there is one.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct XPacket {
    pub begin: String,
    pub id: Option<String>,
    pub bytes: Option<String>,
    pub encoding: Option<String>,
    /// `r` or `w` by §7.3.2; any other value — as in the file; no trailer — `None`.
    pub end: Option<String>,
}

/// How the property is written (§7.4, §7.9.2.2): as an element or as an attribute of
/// `rdf:Description`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Form {
    Element,
    Attribute,
}

/// The value of a property in the XMP model (§6.2–6.3, §7.5–7.9).
///
/// - `Text` — a simple value: the element text (character data, entities and CDATA,
///   without comments), the attribute value (§7.9.2.2) or the `rdf:value` of an empty element
///   (§7.9.2.2, §7.9.2.4; Annex C, C.2.12, rule 1).
/// - `Uri` — a simple URI value: `rdf:resource` (§7.5; Annex C, C.2.12, rule 2).
/// - `Seq`, `Bag`, `Alt` — arrays (§7.7); for `Alt`, the `xml:lang` of the `rdf:li` element.
/// - `Struct` — a structure (§7.6): `rdf:parseType="Resource"`, a nested
///   `rdf:Description` or the attribute fields of an empty element (§7.9.2.4; Annex C, C.2.12,
///   rule 4).
///   A qualified value (`rdf:value` with qualifiers, §7.8) is a `Struct` with the field
///   `rdf:value`. Other nested elements are a `Struct` of them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Value {
    Text(String),
    Uri(String),
    Seq(Vec<Value>),
    Bag(Vec<Value>),
    Alt(Vec<(Option<String>, Value)>),
    Struct(Vec<Property>),
}

/// A property: the namespace URI and prefix, the local name, the value, the form and the places.
///
/// - `span` — the value bytes: the element content from the end of the start tag to the start of
///   the end tag; for an attribute, `rdf:value` and `rdf:resource` — the value without quotes; for
///   an empty element `<p/>` — an empty range before `/>`.
/// - `whole` — the whole property: an element from `<` to the end of the closing tag; for an
///   attribute — `name="…"` together with the white-space before it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Property {
    pub uri: String,
    pub prefix: String,
    pub name: String,
    pub value: Value,
    pub form: Form,
    pub span: Range<usize>,
    pub whole: Range<usize>,
}

/// A parsed packet.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Packet {
    encoding: Encoding,
    header: Option<XPacket>,
    namespaces: Vec<(String, String)>,
    properties: Vec<Property>,
    truncated: bool,
    /// What [`insert`] needs; boxed, as few packets are edited.
    rdf: Box<Rdf>,
}

/// The place and the subject of new properties.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Rdf {
    /// Where the last end tag of `rdf:RDF` starts in the bytes of the input; an empty `<rdf:RDF/>`
    /// has none.
    end: Option<usize>,
    /// The first `rdf:about` of the top descriptions; empty when the packet gives none.
    about: String,
}

impl Packet {
    pub fn encoding(&self) -> Encoding {
        self.encoding
    }

    /// The header of the `xpacket` wrapper; no header — `None`.
    pub fn header(&self) -> Option<&XPacket> {
        self.header.as_ref()
    }

    /// The namespace declarations of the packet (prefix, URI) by first appearance; the prefix of
    /// the default namespace is empty; a repeat of the same pair counts once.
    pub fn namespaces(&self) -> &[(String, String)] {
        &self.namespaces
    }

    /// The properties of all top `rdf:Description` elements (direct children of each `rdf:RDF`) in
    /// document order: attributes except `rdf:about`, `rdf:ID`, `rdf:nodeID` and `xml:*`, then
    /// child elements.
    pub fn properties(&self) -> &[Property] {
        &self.properties
    }

    /// The model is incomplete: a value deeper than [`XMP_DEPTH`] was cut to a `Struct` without
    /// fields, and it cannot be told from a legitimate empty structure. A rule set that reads such
    /// a packet gives `unchecked` (the reason is the file), not a conclusion from an incomplete
    /// model.
    pub fn truncated(&self) -> bool {
        self.truncated
    }

    /// The first top property with this namespace URI and local name.
    pub fn get(&self, uri: &str, name: &str) -> Option<&Property> {
        self.properties
            .iter()
            .find(|property| property.uri == uri && property.name == name)
    }
}

/// Parse a packet from the decompressed bytes of a `/Metadata` stream.
pub fn parse(bytes: &[u8]) -> Result<Packet, Error> {
    let decoded = decode::decode(bytes)?;
    decode::precheck(decoded.text.as_bytes())?;
    let options = roxmltree::ParsingOptions {
        allow_dtd: false,
        nodes_limit: XMP_NODES,
        ..roxmltree::ParsingOptions::default()
    };
    let tree = match roxmltree::Document::parse_with_options(&decoded.text, options) {
        Ok(tree) => tree,
        Err(roxmltree::Error::NodesLimitReached) => {
            return Err(Error::new(
                ErrorKind::Limit,
                format!("more than {XMP_NODES} nodes"),
            ));
        }
        Err(error) => {
            return Err(Error::new(
                ErrorKind::Malformed,
                format!("not XML: {error}"),
            ));
        }
    };
    model::build(&tree, &decoded)
}
