//! XMP steps of `convert` and the claim of `write`: the packet is written anew from its model,
//! part 1 `/Info` and XMP are brought together, the dates of the `date` field.
//! [`info_into_packet`] carries `/Info` keys into a packet in place, outside a conversion.
//!
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_conform::{Date, Error, Finding};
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

/// The top properties of the catalog packet by the bytes they take: a finding names one by them.
pub(crate) struct Places<'s> {
    id: Option<ObjId>,
    properties: BTreeMap<(usize, usize), &'s Property>,
}

impl<'s> Places<'s> {
    pub(crate) fn of(state: &'s State) -> Self {
        let mut places = Self {
            id: None,
            properties: BTreeMap::new(),
        };
        if let State::Within { id, packet } = state {
            places.id = Some(*id);
            for property in packet.properties() {
                crate::tally::add("properties", 1);
                let whole = &property.whole;
                let place = places.properties.entry((whole.start, whole.end));
                place.or_insert(property);
            }
        }
        places
    }

    /// The property at the place of `finding`; none in another stream.
    pub(crate) fn property(&self, finding: &Finding) -> Option<&'s Property> {
        crate::tally::add("properties", 1);
        let span = finding.place.span.as_ref()?;
        if finding.place.object != self.id {
            return None;
        }
        self.properties.get(&(span.start, span.end)).copied()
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
    if !drop.is_empty() {
        let names = drop.iter().map(|(uri, name)| (uri.as_str(), name.as_str()));
        let names: BTreeSet<(&str, &str)> = names.collect();
        crate::tally::add("properties", drop.len() + packet.properties().len());
        packet.retain(|property| !names.contains(&(property.uri.as_str(), property.name.as_str())));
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
fn info(batch: &Batch<'_>) -> (Option<ObjId>, Option<Dict>) {
    match batch.info() {
        Ok(Some((id, dict))) => (id, Some(dict)),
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

/// Whether the packet of `state` binds the prefix of the claim to a namespace of its own. Where none
/// does, no edit of the conversion makes one, and the output needs no look of [`claimable`].
pub(crate) fn taken(state: &State) -> bool {
    let State::Within { packet, .. } = state else {
        return false;
    };
    let mut bound = packet.namespaces().iter();
    bound.any(|(prefix, uri)| prefix == "pdfaid" && uri != crate::PDFAID)
}

/// Whether the claim of `write` can stand in `packet` under the prefix the standard asks for (ISO
/// 19005-2, 6.6.4): the reason why it cannot.
pub(crate) fn claimable(packet: &Packet) -> Result<(), ifpdf_xmp::Error> {
    packet.clone().declare("pdfaid", crate::PDFAID)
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
    let (info_id, info) = info(batch);
    let mut dict = info.clone().unwrap_or_default();
    let mut info_changed = false;
    // A new packet takes every key of /Info; part 1 brings the two together (T18): XMP first unless
    // /ModDate is later than xmp:MetadataDate.
    if fresh || (one && edits.reconcile) {
        // The value itself: it can go into `/Info`.
        let text = |dict: &Dict, key: &str| {
            let value = ends.read(batch.store(), dict.get(key.as_bytes())?)?;
            value.object().cloned()
        };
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
        packet
            .declare("pdfaid", uri)
            .map_err(|error| Error::new(XMP, format!("XMP: {}", error.message)))?;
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
        batch.put_info(info_id, dict)?;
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

/// The bytes of the catalog packet and the number of its stream; `Ok(None)` — the catalog has no
/// `/Metadata`; `Err` — the reason it does not read.
fn catalog_bytes(doc: &Document) -> Result<Option<(ObjId, Vec<u8>)>, String> {
    let Some(value) = doc.catalog().get(b"Metadata") else {
        return Ok(None);
    };
    let Object::Ref(id) = value else {
        return Err("/Metadata of the catalog is not a reference".into());
    };
    match chain::get(doc, *id) {
        Ok(Some((id, parsed))) => match &parsed.body {
            Body::Stream(stream) => Ok(Some((id, decoded(doc.store(), stream)?))),
            Body::Object(_) => Err("/Metadata of the catalog is not a stream".into()),
        },
        Ok(None) => Ok(None),
        Err((_, error)) => Err(format!("/Metadata cannot be read: {}", error.message)),
    }
}

/// The keys of `/Info` whose XMP property the catalog packet holds (the eight keys of ISO 19005-1,
/// 6.7.3, Table 1), whatever its value. A packet that does not read or parse holds none.
pub fn packet_keys(doc: &Document) -> Vec<&'static str> {
    let Ok(Some((_, bytes))) = catalog_bytes(doc) else {
        return Vec::new();
    };
    let Ok(packet) = ifpdf_xmp::parse(&bytes) else {
        return Vec::new();
    };
    INFO.iter()
        .filter(|(_, uri, _, name)| packet.get(uri, name).is_some())
        .map(|(key, ..)| *key)
        .collect()
}

/// The text of an `/Info` value for its XMP property: a date as an XMP date. `None` — XMP cannot
/// hold it: a date that does not parse, a character outside XML 1.0.
fn packet_text(key: &str, raw: &[u8]) -> Option<String> {
    let text = ifpdf_model::text(raw);
    let text = if matches!(key, "CreationDate" | "ModDate") {
        Date::parse_pdf(text.as_bytes()).ok()?.xmp().ok()?
    } else {
        text
    };
    ifpdf_xmp::holds(&text).then_some(text)
}

/// Carry `/Info` keys into the catalog packet in place (ISO 32000-2, 14.3.4: the two hold equal
/// values): `values` — each key once, its string, or `None` for a value that is no string. Of the
/// keys, those of [`packet_keys`]'s table change their property; a value XMP cannot hold removes
/// it, so that no old one stays. Every other byte of the packet stays; `/Metadata` is laid down
/// without `/Filter`. No packet: none is made. The result: why the packet stays as it was.
pub fn info_into_packet(
    doc: &mut Document,
    values: &[(&str, Option<&[u8]>)],
) -> Result<Option<String>, Error> {
    let entries: Vec<_> = INFO
        .iter()
        .filter_map(|entry| {
            let (_, raw) = values.iter().find(|(key, _)| *key == entry.0)?;
            Some((entry, raw.and_then(|raw| packet_text(entry.0, raw))))
        })
        .collect();
    if entries.is_empty() {
        return Ok(None);
    }
    let (id, before) = match catalog_bytes(doc) {
        Ok(Some(held)) => held,
        Ok(None) => return Ok(None),
        Err(reason) => return Ok(Some(reason)),
    };
    let packet = match ifpdf_xmp::parse(&before) {
        Ok(packet) => packet,
        Err(error) => {
            return Ok(Some(format!(
                "the XMP packet does not parse: {}",
                error.message
            )));
        }
    };
    let bytes = match edited(&before, &packet, &entries) {
        Ok(bytes) if bytes.len() > ifpdf_xmp::XMP_BUDGET => {
            return Ok(Some(format!(
                "the XMP packet would be over {} bytes",
                ifpdf_xmp::XMP_BUDGET
            )));
        }
        Ok(bytes) => bytes,
        Err(error) => return Ok(Some(error.message)),
    };
    if bytes != before {
        super::batch(doc, |batch| lay(batch, Some(id), bytes))?;
    }
    Ok(None)
}

/// An entry of [`INFO`] and its new text; `None` removes the property.
type Entry<'e> = (
    &'e (&'static str, &'static str, &'static str, &'static str),
    Option<String>,
);

/// The bytes of `packet` with `entries` in place, in one pass: the old places, and the new
/// properties behind every other.
fn edited(
    before: &[u8],
    packet: &Packet,
    entries: &[Entry<'_>],
) -> Result<Vec<u8>, ifpdf_xmp::Error> {
    let mut new = Vec::new();
    let mut old: Vec<(&Property, Option<&str>)> = Vec::new();
    for ((key, uri, prefix, name), text) in entries {
        let held: Vec<&Property> = packet
            .properties()
            .iter()
            .filter(|p| p.uri == *uri && p.name == *name)
            .collect();
        let value = text.as_deref().map(|text| property_value(key, text));
        if let ([one], Some(Value::Text(_)), Some(text)) =
            (held.as_slice(), &value, text.as_deref())
            && ifpdf_xmp::set_text(before, packet, one, text).is_ok()
        {
            old.push((one, Some(text)));
            continue;
        }
        old.extend(held.into_iter().map(|property| (property, None)));
        new.extend(value.map(|value| ifpdf_xmp::property(uri, prefix, name, value)));
    }
    ifpdf_xmp::edit(before, packet, &old, &new)
}

/// Thread CPU clock of the linearity test, shared with other crates.
#[cfg(test)]
#[allow(unsafe_code)]
#[path = "../../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;

#[cfg(test)]
mod tests {
    use super::*;

    /// A packet the model does not hold whole (the foreign property has a qualifier), with the
    /// creator tool as an attribute, dates, an author, no `dc:title`, and padding.
    const HEAD: &str = "<?xpacket begin='' id='W5M0MpCehiHzreSzNTczkc9d'?><x:xmpmeta \
        xmlns:x='adobe:ns:meta/'><rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'>\
        <rdf:Description rdf:about='' xmlns:dc='http://purl.org/dc/elements/1.1/' \
        xmlns:xmp='http://ns.adobe.com/xap/1.0/' xmlns:q='urn:q'";
    const TOOL: &str = " xmp:CreatorTool='Old tool'>";
    const OWN: &str = "<q:own xml:lang='nl'>A  <!--c--> &#x42;</q:own>";
    const DATE: &str = "<xmp:ModifyDate>2020-01-02T03:04:05Z</xmp:ModifyDate>";
    const AUTHOR: &str = "<dc:creator><rdf:Seq><rdf:li>Old</rdf:li></rdf:Seq></dc:creator>";
    const TITLE: &str =
        "<dc:title><rdf:Alt><rdf:li xml:lang='x-default'>Old</rdf:li></rdf:Alt></dc:title>";
    const END: &str = "</rdf:Description>";
    const TAIL: &str = "</rdf:RDF></x:xmpmeta>      \n      <?xpacket end='w'?>";

    /// A one-page document with this packet, or without `/Metadata`.
    fn document(packet: Option<&str>) -> Document {
        let mut bodies = vec![
            format!(
                "<< /Type /Catalog /Pages 2 0 R{} >>",
                packet.map_or("", |_| " /Metadata 4 0 R")
            ),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>".to_owned(),
        ];
        bodies.extend(packet.map(|packet| {
            format!(
                "<< /Type /Metadata /Subtype /XML /Length {} >>\nstream\n{packet}\nendstream",
                packet.len()
            )
        }));
        let bodies: Vec<Vec<u8>> = bodies.into_iter().map(String::into_bytes).collect();
        let pdf = ifpdf_cos::testing::document(&bodies);
        Document::open(Bytes::from(pdf), &ifpdf_model::Limits::default())
            .expect("the document opens")
    }

    /// The packet after the edit, its bytes as text, and the reason it stayed.
    fn after(packet: &str, values: &[(&str, Option<&[u8]>)]) -> (String, Option<String>) {
        let mut doc = document(Some(packet));
        let reason = super::info_into_packet(&mut doc, values).expect("the edit");
        let (_, bytes) = catalog_bytes(&doc).expect("reads").expect("a packet");
        (String::from_utf8(bytes).expect("UTF-8"), reason)
    }

    fn value(packet: &str, uri: &str, name: &str) -> Option<Value> {
        let packet = ifpdf_xmp::parse(packet.as_bytes()).expect("parses");
        packet.get(uri, name).map(|p| p.value.clone())
    }

    /// T4. Catches an old author left in the file, foreign bytes written anew, UTF-8 of a
    /// marked string read as PDFDocEncoding, a packet made from nothing.
    #[test]
    fn info_into_packet() {
        let packet = [HEAD, TOOL, OWN, DATE, AUTHOR, END, TAIL].concat();
        let text = |raw: &str| Value::Text(raw.to_owned());
        let alt = |raw: &str| Value::Alt(vec![(Some("x-default".to_owned()), text(raw))]);

        // Values in place, a missing title inserted before the end tag: every other byte stays.
        let (all, reason) = after(
            &packet,
            &[
                ("Title", Some(b"\xEF\xBB\xBF\xD0\x96 <&>")),
                ("Creator", Some(b"It's new")),
                ("ModDate", Some(b"D:20210203040506+01'00'")),
                ("Trapped", None),
            ],
        );
        assert_eq!(reason, None);
        let left = [
            HEAD,
            " xmp:CreatorTool='It&apos;s new'>",
            OWN,
            "<xmp:ModifyDate>2021-02-03T04:05:06+01:00</xmp:ModifyDate>",
            AUTHOR,
            END,
        ]
        .concat();
        assert!(all.starts_with(&left), "{all}");
        assert!(all.ends_with(TAIL), "{all}");
        assert_eq!(value(&all, DC, "title"), Some(alt("\u{416} <&>")));

        // `()`: an empty text, and for a date no property; the old author leaves the file.
        let (cleared, _) = after(
            &packet,
            &[
                ("Title", Some(b"")),
                ("Author", Some(b"")),
                ("ModDate", Some(b"")),
            ],
        );
        assert!(cleared.starts_with(&[HEAD, TOOL, OWN, END].concat()));
        assert!(cleared.ends_with(TAIL));
        assert_eq!(value(&cleared, DC, "title"), Some(alt("")));
        assert_eq!(
            value(&cleared, DC, "creator"),
            Some(Value::Seq(vec![text("")]))
        );

        // What XMP cannot hold removes the property and nothing else.
        let titled = [HEAD, TOOL, TITLE, OWN, DATE, END, TAIL].concat();
        let (none, reason) = after(
            &titled,
            &[
                ("Title", Some(b"\xFE\xFF\x00A\x00\x01")),
                ("ModDate", Some(b"yesterday")),
                ("Creator", None),
            ],
        );
        assert_eq!(reason, None);
        assert_eq!(none, [HEAD, ">", OWN, END, TAIL].concat());

        // The keys the packet holds; no packet: none is made; one that does not parse stays.
        assert_eq!(
            packet_keys(&document(Some(&titled))),
            ["Title", "Creator", "ModDate"]
        );
        let mut bare = document(None);
        let title = [("Title", Some(&b"T"[..]))];
        assert_eq!(super::info_into_packet(&mut bare, &title), Ok(None));
        assert!(!bare.catalog().contains_key(b"Metadata"));
        let broken = [HEAD, TOOL, TAIL].concat();
        let (same, reason) = after(&broken, &title);
        assert_eq!(same, broken);
        assert!(reason.is_some_and(|r| r.contains("does not parse")));
        let empty = "<rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'/>";
        let (same, reason) = after(empty, &title);
        assert_eq!(same, empty);
        assert!(reason.is_some_and(|r| r.contains("no end tag")));
    }

    /// A packet with 2n authors is edited in about twice the time of n. Catches a copy of the
    /// packet per place, which makes the growth a square.
    #[test]
    fn repeated_properties_are_edited_in_one_pass() {
        let n = 4096;
        let packets = [n, 2 * n].map(|n| {
            let bytes = [HEAD, TOOL, &AUTHOR.repeat(n), OWN, END, TAIL].concat();
            let packet = ifpdf_xmp::parse(bytes.as_bytes()).expect("parses");
            (bytes, packet)
        });
        let author = INFO
            .iter()
            .find(|entry| entry.0 == "Author")
            .expect("known");
        let entries = [(author, Some("New".to_owned()))];
        cpu_time::assert_ratio_below([n, 2 * n], 3.0, |index| {
            let (bytes, packet) = &packets[index];
            let (spent, after) =
                cpu_time::per_run(|| (), |()| edited(bytes.as_bytes(), packet, &entries));
            let after = String::from_utf8(after.expect("the edit")).expect("UTF-8");
            assert!(after.starts_with(&[HEAD, TOOL, OWN, END].concat()));
            assert_eq!(after.matches("<dc:creator>").count(), 1);
            spent
        });
    }
}
