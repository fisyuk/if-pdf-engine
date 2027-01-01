//! Maintenance (T31) and removal (T35) of a PDF/X claim in a transaction of the mechanism.
//!
//!
//! Reading is only through `Batch`: with two claims the second call sees the edits of the first.
//! Only the properties and keys that already exist are written; the XMP packet is edited in place
//! (`ifpdf_xmp::set_text`, `ifpdf_xmp::remove`) and put without a filter. The code of all refusals
//! is [`CODE`]; a refusal rolls back the `batch` (the mechanism).
use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::sync::Arc;

use ifpdf_conform::{Claim, Date, Edit, Error, Part};
use ifpdf_model::filter::Work;
use ifpdf_model::{Batch, Body, Bytes, Dict, Name, ObjId, Object, Parsed, Put, StreamData};
use ifpdf_xmp::{Packet, Property, Value};

use crate::facts::{PDFXID, XMP, text_of};
use crate::{X4, X4p, X5g, X5n, X5pg};

/// The code of a maintenance and removal refusal.
pub(crate) const CODE: &str = "pdfx.maintain";

/// The Acrobat mirror namespace `pdfx:` (T35).
const MIRROR: &str = "http://ns.adobe.com/pdfx/1.3/";

/// The PDF/A identification namespace (ISO 19005-1, 6.7.11): `ifpdf_pdfa::PDFAID`, which this
/// crate cannot use, since `ifpdf-pdfa` depends on it.
const PDFAID: &str = "http://www.aiim.org/pdfa/ns/id/";

const VERSION: &str = "GTS_PDFXVersion";
const CONFORMANCE: &str = "GTS_PDFXConformance";

fn fail(text: impl Into<String>) -> Error {
    Error::new(CODE, text)
}

/// What is maintained (T31, by part): X-4, X-4p, X-5* — `/Info ModDate`, `xmp:ModifyDate` and
/// `xmp:MetadataDate` on a content edit, only `xmp:MetadataDate` on a metadata edit (ISO 15930-7
/// §6.10.5); old parts — all three always (ISO 15930-4 §6.7). The claim carrier does not change the
/// columns.
struct Columns {
    mod_date: bool,
    modify_date: bool,
    metadata_date: bool,
}

fn columns(part: &Part, edit: Edit) -> Columns {
    let x4 = [&X4, &X4p, &X5g, &X5pg, &X5n]
        .iter()
        .any(|own| **own == *part);
    let content = !x4 || edit == Edit::Content;
    Columns {
        mod_date: content,
        modify_date: content,
        metadata_date: true,
    }
}

/// The catalog `/Metadata` stream: number, dictionary, decompressed bytes and parse.
pub(crate) struct Metadata {
    pub(crate) id: ObjId,
    dict: Dict,
    pub(crate) bytes: Vec<u8>,
    pub(crate) packet: Packet,
}

/// Packet parse; unreadable or cut by depth — a refusal.
fn parse(bytes: &[u8], id: ObjId) -> Result<Packet, Error> {
    let packet = ifpdf_xmp::parse(bytes)
        .map_err(|error| fail(format!("XMP packet is not read: {}", error.message)).at(id))?;
    if packet.truncated() {
        return Err(fail("XMP packet is not read: nesting deeper than the model limit").at(id));
    }
    Ok(packet)
}

/// Where a reference chain read through `batch` ends (ISO 32000-2 §7.3.10).
enum Reached {
    /// The object at the chain's end, whose value is no reference: its id and value, `None` for an
    /// undefined object.
    End(ObjId, Option<Arc<Parsed>>),
    /// The chain loops at this object, the one the walk meets a second time.
    Loop(ObjId),
}

/// Follow the reference to `id` past a reference chain, objects whose value is a reference (ISO
/// 32000-2 §7.3.10), by the walk rule of the document model (`Document::follow`) over `Batch::get`,
/// so the edits of the transaction count: while the object's value is a reference, go to it; stop
/// at an object whose value is no reference, an undefined object or an object met a second time (a
/// loop). A failed read is its error, with the object whose read failed.
fn follow(batch: &Batch<'_>, id: ObjId) -> Result<Reached, (ObjId, ifpdf_model::Error)> {
    let mut met = BTreeSet::new();
    let mut at = id;
    loop {
        if !met.insert(at) {
            return Ok(Reached::Loop(at));
        }
        let parsed = batch.get(at).map_err(|error| (at, error))?;
        match parsed.as_deref().map(|parsed| &parsed.body) {
            Some(Body::Object(Object::Ref(next))) => at = *next,
            _ => return Ok(Reached::End(at, parsed)),
        }
    }
}

/// The catalog XMP packet. The catalog is not read — a refusal. No key, `null` or a reference to a
/// missing object — `None`; not a stream, a read or decompression error, an image filter, an
/// unparseable packet — `Some(Err(…))`: maintenance refuses, removal leaves the packet alone.
/// `/Metadata` is read past a reference chain ([`follow`]; ISO 32000-2 §7.3.10): the packet is the
/// stream at the chain's end, a `null` or undefined end is `None`, a chain that loops is
/// `Some(Err(…))` at the catalog; the links are not touched.
pub(crate) fn metadata(batch: &Batch<'_>) -> Result<Option<Result<Metadata, Error>>, Error> {
    let store = batch.store();
    let root = store
        .root()
        .ok_or_else(|| fail("no catalog: /Root of the trailer"))?;
    let catalog = batch
        .get(root)
        .map_err(|error| fail(format!("catalog is unreadable: {error}")).at(root))?;
    let Some(Body::Object(Object::Dict(catalog))) = catalog.as_deref().map(|parsed| &parsed.body)
    else {
        return Err(fail("the catalog is not a dictionary").at(root));
    };
    Ok(match catalog.get(b"Metadata") {
        None | Some(Object::Null) => None,
        Some(Object::Ref(id)) => match follow(batch, *id) {
            Ok(Reached::End(end, parsed)) => packet(batch, end, parsed).transpose(),
            Ok(Reached::Loop(at)) => Some(Err(fail(format!(
                "XMP packet is not read: object {} {}: a reference chain that loops at object {} {}",
                id.num, id.r#gen, at.num, at.r#gen
            ))
            .at(root))),
            Err((at, error)) => Some(Err(
                fail(format!("XMP packet is not read: {error}")).at(at)
            )),
        },
        Some(_) => Some(Err(fail(
            "XMP packet is not read: /Metadata is not a stream",
        )
        .at(root))),
    })
}

/// The XMP packet stream `id`, whose value `batch` read as `parsed`. No object or `null` — `None`;
/// not a stream, a decompression error, an image filter, an unparseable packet — a refusal.
fn packet(
    batch: &Batch<'_>,
    id: ObjId,
    parsed: Option<Arc<Parsed>>,
) -> Result<Option<Metadata>, Error> {
    let store = batch.store();
    let stream = match parsed.as_deref().map(|parsed| &parsed.body) {
        None | Some(Body::Object(Object::Null)) => return Ok(None),
        Some(Body::Stream(stream)) => stream,
        Some(Body::Object(_)) => {
            return Err(fail("XMP packet is not read: /Metadata is not a stream").at(id));
        }
    };
    let mut bytes = Vec::new();
    let mut work = Work::new(ifpdf_xmp::XMP_BUDGET);
    let decoded = store
        .decode(stream, ifpdf_xmp::XMP_BUDGET, &mut work, |block| {
            bytes.extend_from_slice(block)
        })
        .map_err(|error| fail(format!("XMP packet is not read: {error}")).at(id))?;
    if decoded.image.is_some() {
        return Err(fail("XMP packet is not read: image filter").at(id));
    }
    let packet = parse(&bytes, id)?;
    Ok(Some(Metadata {
        id,
        dict: stream.dict.clone(),
        bytes,
        packet,
    }))
}

/// Write the edited packet: bytes unchanged — nothing; otherwise parse anew and the stream as
/// `StreamData::Encoded` without `/Filter`, `/DecodeParms`, `/DL`, `/Length` — the write puts it
/// as is.
pub(crate) fn write(
    batch: &mut Batch<'_>,
    metadata: &Metadata,
    bytes: Vec<u8>,
) -> Result<(), Error> {
    if bytes == metadata.bytes {
        return Ok(());
    }
    parse(&bytes, metadata.id)?;
    let mut dict = metadata.dict.clone();
    for key in [&b"Filter"[..], b"DecodeParms", b"DL", b"Length"] {
        dict.remove(key);
    }
    let length = bytes.len();
    batch
        .put(
            metadata.id,
            Put::Stream {
                dict,
                data: StreamData::Encoded(Bytes::from(bytes).slice(0..length)),
            },
        )
        .map_err(|error| fail(format!("XMP stream is not written: {error}")).at(metadata.id))
}

/// Where the `/Info` dictionary is: an indirect object or directly in the trailer.
pub(crate) enum InfoAt {
    Object(ObjId),
    Trailer,
}

/// The trailer `/Info` as the document model reads it (`Batch::info`); a read error — a refusal.
pub(crate) fn info(batch: &Batch<'_>) -> Result<Option<(InfoAt, Dict)>, Error> {
    let found = batch
        .info()
        .map_err(|error| fail(format!("/Info is unreadable: {error}")))?;
    Ok(found.map(|(id, dict)| (id.map_or(InfoAt::Trailer, InfoAt::Object), dict)))
}

/// Write the edited `/Info` dictionary if it changed.
pub(crate) fn put_info(
    batch: &mut Batch<'_>,
    at: InfoAt,
    before: &Dict,
    dict: Dict,
) -> Result<(), Error> {
    if *before == dict {
        return Ok(());
    }
    match at {
        InfoAt::Object(id) => batch
            .edit(id, |put| {
                *put = Put::Object(Object::Dict(dict));
                Ok(())
            })
            .map_err(|error| fail(format!("/Info is not written: {error}")).at(id)),
        InfoAt::Trailer => batch
            .put_info(None, dict)
            .map_err(|error| fail(format!("/Info is not written: {error}"))),
    }
}

/// The value of an `/Info` key with dereferencing past a reference chain ([`follow`]; ISO 32000-2
/// §7.3.10): the value of the object at the chain's end; an undefined end and a chain that loops
/// — `None`, as the check reads them (no text).
pub(crate) fn resolved(batch: &Batch<'_>, value: Option<&Object>) -> Result<Option<Object>, Error> {
    match value {
        Some(Object::Ref(id)) => match follow(batch, *id) {
            Ok(Reached::End(_, parsed)) => Ok(match parsed.as_deref().map(|parsed| &parsed.body) {
                Some(Body::Object(object)) => Some(object.clone()),
                _ => None,
            }),
            Ok(Reached::Loop(_)) => Ok(None),
            Err((at, error)) => Err(fail(format!("/Info value is unreadable: {error}")).at(at)),
        },
        other => Ok(other.cloned()),
    }
}

/// Maintenance of the dates of claim `claim`.
pub(crate) fn maintain(
    batch: &mut Batch<'_>,
    claim: &Claim,
    edit: Edit,
    date: &Date,
) -> Result<(), Error> {
    let columns = columns(claim.part, edit);
    if let Some(metadata) = metadata(batch)?.transpose()? {
        let stamp = date.xmp()?;
        let mut targets: Vec<&Property> = Vec::new();
        for property in metadata.packet.properties() {
            let wanted = property.uri == XMP
                && match property.name.as_str() {
                    "ModifyDate" => columns.modify_date,
                    "MetadataDate" => columns.metadata_date,
                    _ => false,
                };
            if !wanted {
                continue;
            }
            match &property.value {
                Value::Text(text) if text.is_empty() => {}
                Value::Text(_) => targets.push(property),
                _ => {
                    return Err(fail(format!(
                        "{}:{} is not a simple value (ISO 16684-1, C.2.12): the date cannot be written in",
                        property.prefix, property.name
                    ))
                    .at(metadata.id));
                }
            }
        }
        crate::tally::add("packets", 1);
        let changes: Vec<_> = targets
            .into_iter()
            .map(|property| (property, Some(stamp.as_str())))
            .collect();
        let bytes = ifpdf_xmp::edit(&metadata.bytes, &metadata.packet, &changes, &[])
            .map_err(|error| fail(format!("XMP packet: {}", error.message)).at(metadata.id))?;
        write(batch, &metadata, bytes)?;
    }
    if columns.mod_date
        && let Some((at, before)) = info(batch)?
    {
        let current = resolved(batch, before.get(b"ModDate"))?;
        if matches!(current, Some(Object::Str(ref text)) if !text.is_empty()) {
            let mut dict = before.clone();
            dict.insert(Name::new("ModDate"), Object::Str(date.pdf()?));
            put_info(batch, at, &before, dict)?;
        }
    }
    Ok(())
}

/// Remove `doomed` from the packet by their spans and write it.
fn remove(
    batch: &mut Batch<'_>,
    metadata: &Metadata,
    mut doomed: Vec<&Property>,
) -> Result<(), Error> {
    // A property inside another one that goes is taken along by it.
    doomed.sort_by_key(|property| (property.whole.start, Reverse(property.whole.end)));
    let mut end = 0;
    doomed.retain(|property| {
        let outer = property.whole.end > end;
        end = end.max(property.whole.end);
        outer
    });
    crate::tally::add("packets", 1);
    let changes: Vec<_> = doomed
        .into_iter()
        .map(|property| (property, None))
        .collect();
    let bytes = ifpdf_xmp::edit(&metadata.bytes, &metadata.packet, &changes, &[])
        .map_err(|error| fail(format!("XMP packet: {}", error.message)).at(metadata.id))?;
    write(batch, metadata, bytes)
}

/// Removal of the PDF/A identification of the catalog packet: `part`, `conformance`, `amd` and
/// `corr` of `pdfaid`. Whether there was one; a packet that is not read is not touched, as by
/// [`drop_claim`].
pub(crate) fn drop_pdfa(batch: &mut Batch<'_>) -> Result<bool, Error> {
    let Some(Ok(metadata)) = metadata(batch)? else {
        return Ok(false);
    };
    let own = |property: &&Property| {
        let name = property.name.as_str();
        property.uri == PDFAID && matches!(name, "part" | "conformance" | "amd" | "corr")
    };
    let doomed: Vec<&Property> = metadata.packet.properties().iter().filter(own).collect();
    if doomed.is_empty() {
        return Ok(false);
    }
    remove(batch, &metadata, doomed)?;
    Ok(true)
}

/// Removal of claim `claim`: every occurrence of the carrier with value `claim.value` —
/// `pdfxid:GTS_PDFXVersion`, the mirror `pdfx:GTS_PDFXVersion` (and with it
/// `pdfx:GTS_PDFXConformance` of the same packet), `/Info GTS_PDFXVersion` (and with it `/Info
/// GTS_PDFXConformance`). Dates and output intents are not touched; nothing to remove — no edits. A
/// packet that is not read (not a stream, a read or decompression error, an image filter, does not
/// parse or is cut by nesting) — the packet is not touched, `/Info` is removed: there is no claim
/// in such a packet, also for `identify`. An unreadable catalog — a refusal.
pub(crate) fn drop_claim(batch: &mut Batch<'_>, claim: &Claim) -> Result<(), Error> {
    if let Some(Ok(metadata)) = metadata(batch)? {
        let claimed = |property: &Property| {
            property.name == VERSION
                && matches!(&property.value, Value::Text(text) if *text == claim.value)
        };
        let properties = metadata.packet.properties();
        let mirror = properties
            .iter()
            .any(|property| property.uri == MIRROR && claimed(property));
        let doomed: Vec<&Property> = properties
            .iter()
            .filter(|property| {
                ((property.uri == PDFXID || property.uri == MIRROR) && claimed(property))
                    || (mirror && property.uri == MIRROR && property.name == CONFORMANCE)
            })
            .collect();
        remove(batch, &metadata, doomed)?;
    }
    if let Some((at, before)) = info(batch)? {
        let version = resolved(batch, before.get(VERSION.as_bytes()))?;
        if text_of(version.as_ref()).as_deref() == Some(claim.value.as_str()) {
            let mut dict = before.clone();
            dict.remove(VERSION.as_bytes());
            dict.remove(CONFORMANCE.as_bytes());
            put_info(batch, at, &before, dict)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tally::{counting, open, pages};

    const SPACES: &str = "xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\" \
        xmlns:pdfxid=\"http://www.npes.org/pdfx/ns/id/\" \
        xmlns:pdfx=\"http://ns.adobe.com/pdfx/1.3/\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\"";

    fn packet(inner: &str) -> String {
        format!(
            "<rdf:RDF {SPACES}><rdf:Description rdf:about=\"\">{inner}</rdf:Description></rdf:RDF>"
        )
    }

    /// The packet with `inner` after `edit`.
    fn after(inner: &str, edit: impl Fn(&mut Batch<'_>) -> Result<(), Error>) -> String {
        let packet = packet(inner);
        let mut bodies = pages("/Metadata 3 0 R", 4, 1, "");
        bodies[2] = format!(
            "<< /Type /Metadata /Subtype /XML /Length {} >>\nstream\n{packet}\nendstream",
            packet.len()
        );
        let mut doc = open(&bodies);
        doc.batch(|batch| {
            edit(batch).expect("the packet is written");
            Ok(())
        })
        .expect("a batch");
        let mut out = String::new();
        doc.batch(|batch| {
            let read = metadata(batch)
                .ok()
                .flatten()
                .expect("a packet")
                .expect("read");
            out = String::from_utf8_lossy(&read.bytes).into_owned();
            Ok(())
        })
        .expect("a batch");
        out
    }

    fn claim() -> Claim {
        Claim {
            part: &X4,
            carrier: ifpdf_conform::Carrier::Xmp,
            value: "PDF/X-4".to_string(),
        }
    }

    #[test]
    fn claims_leave_in_one_pass() {
        let version = "<pdfxid:GTS_PDFXVersion>PDF/X-4</pdfxid:GTS_PDFXVersion>";
        let kept = "<xmp:CreatorTool>tool</xmp:CreatorTool>";
        let inner = format!("{}{kept}", version.repeat(300));
        let drop = |batch: &mut Batch<'_>| drop_claim(batch, &claim());
        let (out, copies) = counting("packets", || after(&inner, drop));
        assert_eq!(out, packet(kept));
        assert_eq!(copies, 1);
        // A property inside another one that goes.
        let nested = "<pdfx:GTS_PDFXConformance><rdf:RDF><rdf:Description rdf:about=\"\">\
            <pdfx:GTS_PDFXVersion>PDF/X-4</pdfx:GTS_PDFXVersion></rdf:Description></rdf:RDF>\
            </pdfx:GTS_PDFXConformance>";
        assert_eq!(after(&format!("{nested}{kept}"), drop), packet(kept));
        let dates = |modify: &str, metadata: &str| {
            format!(
                "<xmp:ModifyDate>{modify}</xmp:ModifyDate>{kept}\
                 <xmp:MetadataDate>{metadata}</xmp:MetadataDate>"
            )
        };
        let date = Date::parse_xmp("2026-12-31T10:00:00Z").expect("a date");
        let edit = |batch: &mut Batch<'_>| maintain(batch, &claim(), Edit::Content, &date);
        let (out, copies) = counting("packets", || after(&dates("2001", "2001-02-03"), edit));
        let new = date.xmp().expect("a date");
        assert_eq!(out, packet(&dates(&new, &new)));
        assert_eq!(copies, 1);
    }
}
