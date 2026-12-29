//! XMP steps of `convert` and the claim of `write`: the packet is written anew from its model,
//! part 1 `/Info` and XMP are brought together, the dates of the `date` field.
//!
use ifpdf_conform::{Date, Error};
use ifpdf_cos::filter::Work;
use ifpdf_cos::{
    Body, Bytes, Dict, ErrorKind, Name, ObjId, Object, Put, Store, Stream, StreamData,
};
use ifpdf_model::{Batch, Document};
use ifpdf_xmp::{Packet, Property, Value};

use crate::chain::{self, Ends};

/// Error code of an XMP step.
const XMP: &str = "pdfa.xmp_rewrite";

const DC: &str = "http://purl.org/dc/elements/1.1/";
const XMP_NS: &str = "http://ns.adobe.com/xap/1.0/";
const PDF: &str = "http://ns.adobe.com/pdf/1.3/";

/// `/Info` keys and their XMP properties (ISO 19005-1, 6.7.3, Table 1; the same list as the
/// check of row 46).
const INFO: [(&str, &str, &str, &str); 8] = [
    ("CreationDate", XMP_NS, "xmp", "CreateDate"),
    ("Title", DC, "dc", "title"),
    ("Author", DC, "dc", "creator"),
    ("Subject", DC, "dc", "description"),
    ("Keywords", PDF, "pdf", "Keywords"),
    ("Creator", XMP_NS, "xmp", "CreatorTool"),
    ("Producer", PDF, "pdf", "Producer"),
    ("ModDate", XMP_NS, "xmp", "ModifyDate"),
];

/// The catalog packet as the model sees it (T105).
#[derive(Clone, Debug)]
pub(crate) enum State {
    /// No `/Metadata` stream in the catalog: a packet is made from `/Info`.
    Missing,
    /// The model holds the whole packet: it can be written anew.
    Within { id: ObjId, packet: Box<Packet> },
    /// The packet parses, but the model does not hold all of it: its fixes and the claim are
    /// class `Cannot`.
    Outside { reason: String },
    /// The stream cannot be read or the packet does not parse: class `Remove` (row 44), a
    /// new packet from `/Info`, foreign properties lost.
    Broken { id: Option<ObjId>, reason: String },
}

/// Decoded bytes of a metadata stream, within the XMP budget.
fn decoded(store: &Store, stream: &Stream) -> Result<Vec<u8>, String> {
    let budget = ifpdf_xmp::XMP_BUDGET;
    let mut bytes = Vec::new();
    let done = store
        .decode(stream, budget, &mut Work::new(budget), |block| {
            bytes.extend_from_slice(block);
        })
        .map_err(|error| error.message.clone())?;
    if done.image.is_some() {
        return Err("the stream has an image filter".into());
    }
    Ok(bytes)
}

/// The state of a metadata stream `id`.
fn stream_state(store: &Store, id: ObjId, stream: &Stream) -> State {
    let bytes = match decoded(store, stream) {
        Ok(bytes) => bytes,
        Err(reason) => {
            return State::Broken {
                id: Some(id),
                reason: format!("the metadata stream cannot be decoded: {reason}"),
            };
        }
    };
    match ifpdf_xmp::within_model(&bytes) {
        Ok(packet) => State::Within {
            id,
            packet: Box::new(packet),
        },
        Err(error) if error.kind == ErrorKind::Malformed => State::Broken {
            id: Some(id),
            reason: format!("the XMP packet does not parse: {}", error.message),
        },
        Err(error) => State::Outside {
            reason: format!("the XMP packet is outside the model: {}", error.message),
        },
    }
}

/// `packet` without the descriptions `gone` and the properties `drop`, a repeated property written
/// once. Repeats that differ are an error, nothing says which is right; those of the claim leave
/// with it.
pub(crate) fn single(
    packet: &Packet,
    gone: &[super::schemas::Description],
    drop: &[(String, String)],
) -> Result<Packet, ifpdf_xmp::Error> {
    let mut packet = packet.clone();
    super::schemas::apply(&mut packet, gone)?;
    for (uri, name) in drop {
        packet.remove_property(uri, name);
    }
    packet.single(crate::PDFAID)?;
    Ok(packet)
}

/// The state of the catalog packet.
pub(crate) fn state(doc: &Document) -> State {
    let Some(value) = doc.catalog().get(b"Metadata") else {
        return State::Missing;
    };
    let Object::Ref(id) = value else {
        return State::Broken {
            id: None,
            reason: "/Metadata of the catalog is not a reference".into(),
        };
    };
    match chain::get(doc, *id) {
        Ok(Some((id, parsed))) => match &parsed.body {
            Body::Stream(stream) => stream_state(doc.store(), id, stream),
            Body::Object(_) => State::Broken {
                id: Some(id),
                reason: "/Metadata of the catalog is not a stream".into(),
            },
        },
        Ok(None) => State::Missing,
        Err((id, error)) => State::Broken {
            id: Some(id),
            reason: format!("/Metadata cannot be read: {}", error.message),
        },
    }
}

/// The state of another metadata stream `id` (a page, an image).
pub(crate) fn other_state(doc: &Document, id: ObjId) -> State {
    match doc.get(id) {
        Ok(Some(parsed)) => match &parsed.body {
            Body::Stream(stream) => stream_state(doc.store(), id, stream),
            Body::Object(_) => State::Outside {
                reason: format!("object {} {} is not a stream", id.num, id.r#gen),
            },
        },
        _ => State::Outside {
            reason: format!("object {} {} cannot be read", id.num, id.r#gen),
        },
    }
}

/// `/Info` as a dictionary and its number, when indirect.
fn info(batch: &Batch<'_>, ends: &Ends) -> (Option<ObjId>, Option<Dict>) {
    let store = batch.store();
    match store.trailer().get(b"Info") {
        Some(Object::Ref(id)) => match ends.get(store, *id) {
            Ok(Some((id, parsed))) => match &parsed.body {
                Body::Object(Object::Dict(dict)) => (Some(id), Some(dict.clone())),
                _ => (Some(id), None),
            },
            _ => (Some(*id), None),
        },
        Some(Object::Dict(dict)) => (None, Some(dict.clone())),
        _ => (None, None),
    }
}

/// A text string of `/Info` (ISO 32000-1, 7.9.2.2): `FE FF` — UTF-16BE, else
/// PDFDocEncoding byte by byte.
fn info_text(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFE, 0xFF]) {
        return ifpdf_info::text(bytes);
    }
    bytes
        .iter()
        .map(|byte| ifpdf_info::text(std::slice::from_ref(byte)))
        .collect()
}

/// A text string for `/Info`: printable ASCII as is (the same bytes in PDFDocEncoding),
/// anything else UTF-16BE with its mark (ISO 32000-1, 7.9.2.2).
fn info_string(text: &str) -> Vec<u8> {
    if text.bytes().all(|byte| (0x20..0x7F).contains(&byte)) {
        return text.as_bytes().to_vec();
    }
    let mut bytes = vec![0xFE, 0xFF];
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_be_bytes());
    }
    bytes
}

/// The text of an XMP property by its `/Info` key (the reading of the row 46 check):
/// `dc:title`, `dc:description` — the `x-default` item; `dc:creator` — a `rdf:Seq` of one
/// text item; the others — a simple text.
fn property_text<'p>(value: &'p Value, key: &str) -> Option<&'p str> {
    match (key, value) {
        ("Title" | "Subject", Value::Alt(items)) => items
            .iter()
            .find(|(lang, _)| lang.as_deref() == Some("x-default"))
            .and_then(|(_, value)| match value {
                Value::Text(text) => Some(text.as_str()),
                _ => None,
            }),
        ("Author", Value::Seq(items)) => match items.as_slice() {
            [Value::Text(text)] => Some(text),
            _ => None,
        },
        ("Title" | "Subject" | "Author", _) => None,
        (_, Value::Text(text)) => Some(text),
        _ => None,
    }
}

/// The XMP value of an `/Info` key with this text.
fn property_value(key: &str, text: &str) -> Value {
    match key {
        "Title" | "Subject" => Value::Alt(vec![(
            Some("x-default".to_owned()),
            Value::Text(text.to_owned()),
        )]),
        "Author" => Value::Seq(vec![Value::Text(text.to_owned())]),
        _ => Value::Text(text.to_owned()),
    }
}

/// Set a property: replace its value or add it; one that repeats is written once.
fn set(
    packet: &mut Packet,
    uri: &str,
    prefix: &str,
    name: &str,
    value: Value,
) -> Result<(), Error> {
    let same = packet.properties().iter();
    let count = same.filter(|found| found.uri == uri && found.name == name);
    let done = if count.count() == 1 {
        packet.replace(uri, name, value)
    } else {
        packet.remove_property(uri, name);
        packet.add(ifpdf_xmp::property(uri, prefix, name, value))
    };
    done.map_err(|error| Error::new(XMP, format!("XMP: {}", error.message)))
}

/// One `/Info` key and its XMP property brought to one value: `xmp_first` — the XMP text wins where
/// there is one; `raw` — the value of the key at the end of its references. Dates are compared and
/// written as dates.
fn bring_together(
    packet: &mut Packet,
    dict: &mut Dict,
    raw: Option<Object>,
    (key, uri, prefix, name): (&'static str, &str, &str, &str),
    xmp_first: bool,
) -> Result<bool, Error> {
    let Some(Object::Str(raw)) = raw else {
        return Ok(false);
    };
    let info = info_text(&raw);
    let xmp = packet
        .get(uri, name)
        .and_then(|property| property_text(&property.value, key))
        .map(str::to_owned);
    if matches!(key, "CreationDate" | "ModDate") {
        let from_info = Date::parse_pdf(info.as_bytes()).ok();
        let from_xmp = xmp.as_deref().and_then(|text| Date::parse_xmp(text).ok());
        match (from_info, from_xmp) {
            (Some(a), Some(b)) if a.same(&b) => return Ok(false),
            (Some(_), Some(b)) if xmp_first => {
                dict.insert(Name::new(key), Object::Str(b.pdf()?));
                return Ok(true);
            }
            (None, Some(b)) => {
                dict.insert(Name::new(key), Object::Str(b.pdf()?));
                return Ok(true);
            }
            (Some(a), _) => set(packet, uri, prefix, name, Value::Text(a.xmp()?))?,
            (None, None) => {
                dict.remove(key.as_bytes());
                return Ok(true);
            }
        }
        return Ok(false);
    }
    match xmp {
        Some(xmp) if xmp == info => Ok(false),
        Some(xmp) if xmp_first => {
            dict.insert(Name::new(key), Object::Str(info_string(&xmp)));
            Ok(true)
        }
        _ => {
            set(packet, uri, prefix, name, property_value(key, &info))?;
            Ok(false)
        }
    }
}

/// What the XMP step does to the catalog packet.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Edits<'a> {
    /// Part 1: `/Info` and XMP brought together.
    pub reconcile: bool,
    /// `/ModDate`, `xmp:ModifyDate`, `xmp:MetadataDate` set to one value.
    pub date: Option<&'a Date>,
    /// `pdfaid:part` and `pdfaid:conformance` added (the claim of `write`).
    pub claim: Option<(&'a str, &'a str)>,
    /// The packet goes to a new stream of the catalog: another object names the old one.
    pub apart: bool,
    /// Top properties without a description removed, by namespace URI and name (T106).
    pub drop: &'a [(String, String)],
    /// Wrong extension schema descriptions removed (row 45).
    pub schemas: &'a [super::schemas::Description],
}

/// Lay a packet into a metadata stream: `StreamData::Encoded` without `/Filter`, `/Type
/// /Metadata /Subtype /XML` (ISO 19005-2, 6.6.2.1). `id` — the stream to replace, else a new
/// one is added and the catalog gets `/Metadata`.
fn lay(batch: &mut Batch<'_>, id: Option<ObjId>, bytes: Vec<u8>) -> Result<ObjId, Error> {
    let mut dict = match id.map(|id| batch.get(id)) {
        Some(Ok(Some(parsed))) => match &parsed.body {
            Body::Stream(stream) => stream.dict.clone(),
            Body::Object(_) => Dict::default(),
        },
        _ => Dict::default(),
    };
    for key in [
        &b"Filter"[..],
        b"DecodeParms",
        b"DL",
        b"Length",
        b"F",
        b"FFilter",
        b"FDecodeParms",
    ] {
        dict.remove(key);
    }
    dict.insert(Name::new("Type"), Object::Name(Name::new("Metadata")));
    dict.insert(Name::new("Subtype"), Object::Name(Name::new("XML")));
    let length = bytes.len();
    let data = StreamData::Encoded(Bytes::from(bytes).slice(0..length));
    let put = Put::Stream { dict, data };
    match id {
        Some(id) => {
            batch.put(id, put)?;
            Ok(id)
        }
        None => Ok(batch.add(put)?),
    }
}

/// Write the packet of a metadata stream other than the catalog's anew (fixes of row 44).
pub(crate) fn rewrite_other(
    batch: &mut Batch<'_>,
    id: ObjId,
    packet: &Packet,
) -> Result<(), Error> {
    let bytes = single(packet, &[], &[])
        .and_then(|packet| ifpdf_xmp::write(&packet))
        .map_err(|error| Error::new(XMP, format!("XMP: {}", error.message)).at(id))?;
    lay(batch, Some(id), bytes)?;
    Ok(())
}

/// Write the catalog packet anew with `edits`; `state` — the packet before (`Missing` and
/// `Broken` start from an empty model filled from `/Info`). Returns whether `/Info` changed.
pub(crate) fn rewrite_catalog(
    batch: &mut Batch<'_>,
    state: &State,
    one: bool,
    edits: &Edits<'_>,
) -> Result<bool, Error> {
    let (mut packet, id, fresh) = match state {
        State::Within { id, packet } => {
            let packet = single(packet, edits.schemas, edits.drop)
                .map_err(|error| Error::new(XMP, format!("XMP: {}", error.message)))?;
            (packet, (!edits.apart).then_some(*id), false)
        }
        State::Missing => (ifpdf_xmp::empty(), None, true),
        State::Broken { id, .. } => (ifpdf_xmp::empty(), *id, true),
        State::Outside { reason } => return Err(Error::new(XMP, reason.clone())),
    };
    let ends = Ends::default();
    let (info_id, info) = info(batch, &ends);
    let mut dict = info.clone().unwrap_or_default();
    let mut info_changed = false;
    // A new packet takes every key of /Info; part 1 brings the two together (T18): XMP first unless
    // /ModDate is later than xmp:MetadataDate.
    if fresh || (one && edits.reconcile) {
        let text = |dict: &Dict, key: &str| ends.object(batch.store(), dict.get(key.as_bytes())?);
        let xmp_first = !fresh && !info_later(&packet, text(&dict, "ModDate"));
        for entry in INFO {
            let raw = text(&dict, entry.0);
            info_changed |= bring_together(&mut packet, &mut dict, raw, entry, xmp_first)?;
        }
    }
    if let Some(date) = edits.date {
        dict.insert(Name::new("ModDate"), Object::Str(date.pdf()?));
        info_changed = true;
        let text = date.xmp()?;
        set(
            &mut packet,
            XMP_NS,
            "xmp",
            "ModifyDate",
            Value::Text(text.clone()),
        )?;
        set(
            &mut packet,
            XMP_NS,
            "xmp",
            "MetadataDate",
            Value::Text(text),
        )?;
    }
    if let Some((part, conformance)) = edits.claim {
        let uri = crate::PDFAID;
        packet.remove_property(uri, "amd");
        packet.remove_property(uri, "corr");
        set(
            &mut packet,
            uri,
            "pdfaid",
            "part",
            Value::Text(part.to_owned()),
        )?;
        set(
            &mut packet,
            uri,
            "pdfaid",
            "conformance",
            Value::Text(conformance.to_owned()),
        )?;
    }
    let bytes = ifpdf_xmp::write(&packet)
        .map_err(|error| Error::new(XMP, format!("XMP: {}", error.message)))?;
    let stream = lay(batch, id, bytes)?;
    if id != Some(stream) {
        let root = batch
            .store()
            .root()
            .ok_or_else(|| Error::new(XMP, "no catalog"))?;
        batch.edit(root, |put| match put {
            Put::Object(Object::Dict(catalog)) => {
                catalog.insert(Name::new("Metadata"), Object::Ref(stream));
                Ok(())
            }
            _ => Err(ifpdf_cos::Error::new(
                ErrorKind::Malformed,
                "the catalog is not a dictionary",
            )),
        })?;
    }
    if info_changed && info.is_some() {
        let value = Object::Dict(dict);
        match info_id {
            Some(id) => batch.put(id, Put::Object(value))?,
            None => batch.set_trailer(Name::new("Info"), Some(value))?,
        }
    }
    Ok(info_changed)
}

/// `/ModDate` of `/Info` later than `xmp:MetadataDate`: `/Info` is the source.
fn info_later(packet: &Packet, date: Option<Object>) -> bool {
    let Some(Object::Str(raw)) = date else {
        return false;
    };
    let Ok(modified) = Date::parse_pdf(info_text(&raw).as_bytes()) else {
        return false;
    };
    let Some(Property {
        value: Value::Text(text),
        ..
    }) = packet.get(XMP_NS, "MetadataDate")
    else {
        return false;
    };
    Date::parse_xmp(text).is_ok_and(|metadata| modified.seconds() > metadata.seconds())
}
