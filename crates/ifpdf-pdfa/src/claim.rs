//! The PDF/A claim: `pdfaid:part` and `pdfaid:conformance` in the catalog XMP (ISO 19005-2, 6.6.4;
//! part 1 — 6.7.11) — reading and removal.
use ifpdf_conform::{Carrier, Claim, Error};
use ifpdf_cos::filter::Work;
use ifpdf_cos::{Body, Bytes, Dict, ObjId, Object, Put, Store, Stream, StreamData};
use ifpdf_model::{Batch, Document};
use ifpdf_xmp::{Packet, Value};

use crate::chain::{self, Ends};

/// URI of the `pdfaid` namespace (ISO 19005-1, 6.7.11).
pub const PDFAID: &str = "http://www.aiim.org/pdfa/ns/id/";

/// The `pdfaid` properties that [`drop_pdfaid`] removes.
const PROPERTIES: [&str; 4] = ["part", "conformance", "amd", "corr"];

/// A refusal to remove the claim.
const XMP: &str = "pdfa.xmp";

/// The catalog `/Metadata` stream at the end of its references: the number and the stream.
pub(crate) fn metadata_stream(doc: &Document) -> Option<(ObjId, Stream)> {
    stream_of(chain::get(doc, doc.catalog().get(b"Metadata")?.as_ref_id()?).ok()??)
}

fn stream_of((id, parsed): chain::Held) -> Option<(ObjId, Stream)> {
    match &parsed.body {
        Body::Stream(stream) => Some((id, stream.clone())),
        Body::Object(_) => None,
    }
}

/// Whether an object other than the catalog names the stream `metadata` as its `/Metadata`: a claim
/// written there would be in the packet of that object too. One pass over the objects.
pub(crate) fn shared(doc: &Document, metadata: ObjId) -> bool {
    let store = doc.store();
    let root = store.root();
    let ends = Ends::default();
    (1..store.next_id().num).any(|num| {
        let Some(r#gen) = store.live_gen(num) else {
            return false;
        };
        let id = ObjId { num, r#gen };
        let Ok(Some(parsed)) = store.get(id) else {
            return false;
        };
        let names = |dict: &Dict| {
            let named = dict.get(b"Metadata");
            named.is_some_and(|value| ends.id(store, value) == Some(metadata))
        };
        let mut stack: Vec<&Object> = Vec::new();
        match &parsed.body {
            Body::Stream(Stream { dict, .. }) | Body::Object(Object::Dict(dict)) => {
                // The key of the catalog itself is the one asked about.
                if Some(id) != root && names(dict) {
                    return true;
                }
                stack.extend(dict.iter().map(|(_, value)| value));
            }
            Body::Object(object) => stack.push(object),
        }
        while let Some(value) = stack.pop() {
            match value {
                Object::Array(items) => stack.extend(items),
                Object::Dict(dict) => {
                    if names(dict) {
                        return true;
                    }
                    stack.extend(dict.iter().map(|(_, value)| value));
                }
                _ => {}
            }
        }
        false
    })
}

/// The decompressed packet of a stream; an image filter or a decompression error — `None`.
fn packet_bytes(store: &Store, stream: &Stream) -> Option<Vec<u8>> {
    let budget = ifpdf_xmp::XMP_BUDGET;
    let mut bytes = Vec::new();
    let decoded = store
        .decode(stream, budget, &mut Work::new(budget), |block| {
            bytes.extend_from_slice(block);
        })
        .ok()?;
    decoded.image.is_none().then_some(bytes)
}

/// The simple text value of the top property `pdfaid:<name>`.
fn text<'p>(packet: &'p Packet, name: &str) -> Option<&'p str> {
    match &packet.get(PDFAID, name)?.value {
        Value::Text(text) => Some(text.as_str()),
        _ => None,
    }
}

/// The catalog packet; not read or not parsed — `None`.
fn packet(doc: &Document) -> Option<Packet> {
    let (_, stream) = metadata_stream(doc)?;
    ifpdf_xmp::parse(&packet_bytes(doc.store(), &stream)?).ok()
}

/// The claims of a file: one or none. The packet is not read, not parsed or the values do not form
/// a part of the set — there is no claim (the identification violations are sought by the 6.6.4
/// rules).
pub(crate) fn claims(doc: &Document) -> Vec<Claim> {
    let Some(packet) = packet(doc) else {
        return Vec::new();
    };
    let Some(number) = text(&packet, "part") else {
        return Vec::new();
    };
    let conformance = text(&packet, "conformance");
    let Some(part) = crate::parts::by_claim(number, conformance) else {
        return Vec::new();
    };
    vec![Claim {
        part,
        carrier: Carrier::Xmp,
        value: format!("{}{}", number.trim(), conformance.unwrap_or("")),
    }]
}

/// The claim of a file that names no part of the set, in words: `part "9"`, `part "2" conformance
/// "Z"`; a part that is not simple text — `part`. No `pdfaid:part`, a known claim or a packet
/// that does not parse — `None`.
pub fn unknown_claim(doc: &Document) -> Option<String> {
    let packet = packet(doc)?;
    packet.get(PDFAID, "part")?;
    let Some(number) = text(&packet, "part") else {
        return Some("part".to_owned());
    };
    let conformance = text(&packet, "conformance");
    if crate::parts::by_claim(number, conformance).is_some() {
        return None;
    }
    Some(match conformance {
        Some(level) => format!("part {number:?} conformance {level:?}"),
        None => format!("part {number:?}"),
    })
}

/// Remove the claim that [`unknown_claim`] names, as [`crate::SET`] removes a known one: every
/// `pdfaid` property of the identification; the rest of the packet stays byte for byte.
pub fn drop_unknown_claim(batch: &mut Batch<'_>) -> Result<(), Error> {
    remove(batch)
}

/// Remove the claim: the `pdfaid` properties (`part`, `conformance`, `amd`, `corr`) are deleted in
/// place (`ifpdf_xmp::edit`, the other bytes of the packet — as they were), the `/Metadata`
/// stream is laid down anew without `/Filter` (`StreamData::Encoded`). No properties — nothing
/// changes.
pub(crate) fn drop_pdfaid(batch: &mut Batch<'_>, _claim: &Claim) -> Result<(), Error> {
    remove(batch)
}

fn remove(batch: &mut Batch<'_>) -> Result<(), Error> {
    let store = batch.store();
    let root = store.root().ok_or_else(|| Error::new(XMP, "no catalog"))?;
    let catalog = match batch.get(root)?.as_deref().map(|parsed| &parsed.body) {
        Some(Body::Object(Object::Dict(catalog))) => catalog.clone(),
        _ => return Err(Error::new(XMP, "catalog is not a dictionary").at(root)),
    };
    let held = catalog
        .get(b"Metadata")
        .and_then(Object::as_ref_id)
        .and_then(|id| Ends::default().get(store, id).ok().flatten());
    let Some((id, stream)) = held.and_then(stream_of) else {
        return Err(Error::new(XMP, "no indirect /Metadata stream in the catalog").at(root));
    };
    let mut bytes = packet_bytes(batch.store(), &stream)
        .ok_or_else(|| Error::new(XMP, "/Metadata stream cannot be decompressed").at(id))?;
    let packet = ifpdf_xmp::parse(&bytes)
        .map_err(|failure| Error::new(XMP, format!("XMP: {}", failure.message)).at(id))?;
    let mut doomed: Vec<_> = packet
        .properties()
        .iter()
        .filter(|property| property.uri == PDFAID && PROPERTIES.contains(&&*property.name))
        .collect();
    if doomed.is_empty() {
        return Ok(());
    }
    // One inside another leaves with it.
    doomed.sort_by_key(|property| (property.whole.start, std::cmp::Reverse(property.whole.end)));
    let mut end = 0;
    doomed.retain(|property| {
        let apart = property.whole.start >= end;
        if apart {
            end = property.whole.end;
        }
        apart
    });
    let changes: Vec<_> = doomed
        .into_iter()
        .map(|property| (property, None))
        .collect();
    crate::tally::add("packets", 1);
    bytes = ifpdf_xmp::edit(&bytes, &packet, &changes, &[])
        .map_err(|failure| Error::new(XMP, format!("XMP: {}", failure.message)).at(id))?;
    let mut dict = stream.dict.clone();
    for key in [&b"Filter"[..], b"DecodeParms", b"DL", b"Length"] {
        dict.remove(key);
    }
    let length = bytes.len();
    batch.put(
        id,
        Put::Stream {
            dict,
            data: StreamData::Encoded(Bytes::from(bytes).slice(0..length)),
        },
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::tally::testing::{of, open, packet, reset, with_packet};

    /// The packet of `description` without the claim and the packets copied for it.
    fn dropped(description: &str) -> (String, usize) {
        let mut doc = open(&with_packet(description));
        reset();
        crate::convert::batch(&mut doc, super::drop_unknown_claim).expect("drops");
        let copies = of("packets");
        let (_, stream) = super::metadata_stream(&doc).expect("a packet");
        let bytes = super::packet_bytes(doc.store(), &stream).expect("plain");
        (String::from_utf8(bytes).expect("UTF-8"), copies)
    }

    fn described(content: &str) -> String {
        format!(
            "<rdf:Description rdf:about=\"\" xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\" \
             xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\">{content}\
             <xmp:CreatorTool>t</xmp:CreatorTool></rdf:Description>"
        )
    }

    /// The properties of the claim leave in one pass over the packet, every other byte stays.
    #[test]
    fn claims_leave_in_one_pass() {
        let claims = "<pdfaid:part>2</pdfaid:part>".repeat(300);
        let (left, copies) = dropped(&described(&claims));
        assert_eq!(left, packet(&described("")));
        assert_eq!(copies, 1);
    }

    /// A property of the claim inside another one leaves with it. Catches places that no longer fit
    /// once the inner one is gone.
    #[test]
    fn a_claim_inside_a_claim_leaves_with_it() {
        let inner = "<rdf:RDF><rdf:Description rdf:about=\"\"><pdfaid:conformance>B\
                     </pdfaid:conformance></rdf:Description></rdf:RDF>";
        let (left, _) = dropped(&described(&format!("<pdfaid:part>{inner}</pdfaid:part>")));
        assert_eq!(left, packet(&described("")));
    }
}
