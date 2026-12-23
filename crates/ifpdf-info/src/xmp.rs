//! XMP packet of the catalog `/Metadata`: a wrapper over `ifpdf-xmp`. Encoding, pre-check and
//! parsing — `ifpdf_xmp::parse`; here — the properties [`PROPERTIES`] of the top `rdf:Description`
//! and notes with the former codes and texts: a `Limit` refusal — note `info.limit`, any other —
//! `info.value`.
use ifpdf_model::ErrorKind;
use ifpdf_xmp::{Packet, Value};

use crate::data::MetadataData;
use crate::doc::{TEXT, cut};
use crate::pages::LIMIT;
use crate::read::VALUE;

/// Decompressed bytes of the packet — at most this (`ifpdf_xmp::XMP_BUDGET`).
pub use ifpdf_xmp::XMP_BUDGET;

/// Properties in the order of the fields of `MetadataData`: namespace URI, local name, name in
/// notes.
const PROPERTIES: [(&str, &str, &str); 2] = [
    (
        "http://www.npes.org/pdfx/ns/id/",
        "GTS_PDFXVersion",
        "pdfxid:GTS_PDFXVersion",
    ),
    ("http://ns.adobe.com/pdf/1.3/", "Trapped", "pdf:Trapped"),
];

/// A note: code and text.
pub type Raw = (&'static str, String);

/// Empty result: the packet is not read.
pub fn unread() -> MetadataData {
    MetadataData {
        read: false,
        gts_pdfx_version: None,
        trapped: None,
    }
}

/// A packet from decompressed bytes: properties and notes (texts begin with 'XMP: ').
pub fn read(bytes: &[u8], notes: &mut Vec<Raw>) -> MetadataData {
    let packet = match ifpdf_xmp::parse(bytes) {
        Ok(packet) => packet,
        Err(error) => {
            let code = if error.kind == ErrorKind::Limit {
                LIMIT
            } else {
                VALUE
            };
            notes.push((code, format!("XMP: {}", error.message)));
            return unread();
        }
    };
    let [gts_pdfx_version, trapped] = properties(&packet, notes);
    MetadataData {
        read: true,
        gts_pdfx_version,
        trapped,
    }
}

/// Properties [`PROPERTIES`] in document order: simple text (`Value::Text`) — the value; anything
/// else — the note 'not simple text'. The first occurrence; the next one with a different value — a
/// note.
fn properties(packet: &Packet, notes: &mut Vec<Raw>) -> [Option<String>; 2] {
    let mut found: [Option<String>; 2] = [None, None];
    for property in packet.properties() {
        let Some(index) = PROPERTIES
            .iter()
            .position(|&(uri, name, _)| property.uri == uri && property.name == name)
        else {
            continue;
        };
        let Some(&(_, _, label)) = PROPERTIES.get(index) else {
            continue;
        };
        let Value::Text(value) = &property.value else {
            notes.push((VALUE, format!("XMP: {label} is not a simple value")));
            continue;
        };
        let (value, long) = cut(value.clone());
        let Some(slot) = found.get_mut(index) else {
            continue;
        };
        match slot {
            None => {
                if long {
                    notes.push((
                        VALUE,
                        format!("XMP: {label} is longer than {TEXT} characters"),
                    ));
                }
                *slot = Some(value);
            }
            Some(first) if *first != value => {
                notes.push((
                    VALUE,
                    format!("XMP: {label} is repeated with another value"),
                ));
            }
            Some(_) => {}
        }
    }
    found
}
