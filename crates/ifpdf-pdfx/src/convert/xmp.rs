//! The catalog XMP packet under `X4` (ISO 15930-7, 6.10, 6.11): the packet is edited through the
//! `ifpdf-xmp` model and laid without a filter; `/Info` and the packet are brought to the same
//! values for the keys of 15930-7 Table 3.
use std::collections::BTreeSet;

use ifpdf_conform::{Date, Error, Limits};
use ifpdf_cos::{Bytes, Dict, Name, ObjId, Object, Put, StreamData};
use ifpdf_model::{Batch, Document};
use ifpdf_xmp::{Packet, Value};
use sha2::{Digest, Sha256};

use super::CANNOT_CONFORM;
use crate::facts::{DATES, DC, PDF, PDFXID, XMP, XMP_MM, pdf_date};
use crate::keep;

fn fail(text: impl Into<String>) -> Error {
    Error::new(CANNOT_CONFORM, text)
}

/// What the `X4` packet takes from the caller (D6).
pub(crate) struct Fields<'a> {
    pub date: Option<&'a Date>,
    pub title: Option<&'a str>,
    pub trapped: Option<bool>,
}

/// Set a property: replace its value or add it.
fn set(
    packet: &mut Packet,
    uri: &str,
    prefix: &str,
    name: &str,
    value: Value,
) -> Result<(), Error> {
    let done = if packet.get(uri, name).is_some() {
        packet.replace(uri, name, value)
    } else {
        packet.add(ifpdf_xmp::property(uri, prefix, name, value))
    };
    done.map_err(|error| fail(format!("XMP: {}", error.message)))
}

/// A simple text value of the packet.
fn text<'p>(packet: &'p Packet, uri: &str, name: &str) -> Option<&'p str> {
    match &packet.get(uri, name)?.value {
        Value::Text(text) => Some(text),
        _ => None,
    }
}

/// The XMP value of a Table 3 text key.
fn alt(text: &str) -> Value {
    Value::Alt(vec![(
        Some("x-default".to_owned()),
        Value::Text(text.to_owned()),
    )])
}

/// `uuid:` from 16 bytes in the 8-4-4-4-12 form of RFC 4122, 3.
fn uuid(bytes: &[u8; 16]) -> String {
    let hex = |range: std::ops::Range<usize>| -> String {
        bytes
            .get(range)
            .unwrap_or_default()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    };
    format!(
        "uuid:{}-{}-{}-{}-{}",
        hex(0..4),
        hex(4..6),
        hex(6..8),
        hex(8..10),
        hex(10..16)
    )
}

/// The first 16 bytes of SHA-256 of `data`.
fn digest(data: &[u8]) -> [u8; 16] {
    let sum = Sha256::digest(data);
    let mut out = [0u8; 16];
    for (slot, byte) in out.iter_mut().zip(sum.iter()) {
        *slot = *byte;
    }
    out
}

/// D6 `xmpMM:DocumentID`: the source's first `/ID` string when it is 16 bytes, else the
/// first 16 bytes of SHA-256 of that string (non-empty), else of the source file's bytes,
/// else of the `xmp:CreateDate` value (principle 5).
fn document_id(batch: &Batch<'_>, create: &str) -> String {
    let store = batch.store();
    let first = match store.trailer().get(b"ID") {
        Some(Object::Array(items)) => match items.first() {
            Some(Object::Str(bytes)) if !bytes.is_empty() => Some(bytes.clone()),
            _ => None,
        },
        _ => None,
    };
    let bytes = match (first, store.file()) {
        (Some(id), _) => match <[u8; 16]>::try_from(&id[..]) {
            Ok(bytes) => bytes,
            Err(_) => digest(&id),
        },
        (None, Some(file)) => digest(file.input()),
        (None, None) => digest(create.as_bytes()),
    };
    uuid(&bytes)
}

/// The value of an `/Info` key past references, as the check reads it; one that is not read is
/// absent.
fn value(batch: &Batch<'_>, dict: &Dict, key: &str) -> Option<Object> {
    let value = keep::resolved(batch, dict.get(key.as_bytes()));
    value.ok().flatten()
}

/// An `/Info` date as the XMP text. One without a zone stays without (ISO 16684-1, 8.2.1.2: the
/// designator need not be present): the zone is unknown, and [`Date::same`] compares such dates by
/// their components.
fn info_date(batch: &Batch<'_>, dict: &Dict, key: &str) -> Option<String> {
    let Some(Object::Str(raw)) = value(batch, dict, key) else {
        return None;
    };
    let date = pdf_date(&raw).ok()?;
    if date.zone.is_some() {
        return date.xmp().ok();
    }
    Some(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        date.year, date.month, date.day, date.hour, date.minute, date.second
    ))
}

/// The first text of `dc:title` that is not empty, `x-default` before the other languages, and
/// whether it is `x-default`.
fn title(packet: &Packet) -> Option<(String, bool)> {
    let Value::Alt(items) = &packet.get(DC, "title")?.value else {
        return Some((text(packet, DC, "title")?.to_owned(), false)).filter(|(t, _)| !t.is_empty());
    };
    let mut texts: Vec<(String, bool)> = items
        .iter()
        .filter_map(|(language, value)| match value {
            Value::Text(text) if !text.is_empty() => {
                Some((text.clone(), language.as_deref() == Some("x-default")))
            }
            _ => None,
        })
        .collect();
    texts.sort_by_key(|(_, default)| !default);
    texts.into_iter().next()
}

/// The date keys of `/Info` the author has to give when no date of the edit can be told from the
/// file. A key of `/Info` that is there and no date is one of them.
///
/// Where the packet has a date that is none, `/DOCINFO` mends `xmp:CreateDate` and
/// `xmp:ModifyDate` by their keys, so a key that is absent joins where its property is absent or no
/// date; nothing mends `xmp:MetadataDate`, and where it is absent or no date no key helps. Else,
/// with no date at all, `/CreationDate`.
pub(crate) fn undated(batch: &Batch<'_>) -> Result<Vec<&'static str>, Error> {
    // By [`DATES`]: absent, or whether every one given is a date.
    let mut dates: [Option<bool>; 3] = [None; 3];
    if let Some(Ok(metadata)) = keep::metadata(batch)? {
        for property in metadata.packet.properties() {
            let at = DATES.iter().position(|name| property.name == *name);
            if let Some(date) = at.and_then(|at| dates.get_mut(at))
                && property.uri == XMP
            {
                let good =
                    matches!(&property.value, Value::Text(text) if Date::parse_xmp(text).is_ok());
                *date = Some(good && *date != Some(false));
            }
        }
    }
    let [create, modify, own] = dates;
    let broken = dates.contains(&Some(false));
    if broken && own != Some(true) {
        return Ok(Vec::new());
    }
    let mut found = dates.contains(&Some(true));
    let info = keep::info(batch)?.map(|(_, dict)| dict).unwrap_or_default();
    let mut bad = Vec::new();
    for (key, shown, date) in [
        ("CreationDate", "/CreationDate", create),
        ("ModDate", "/ModDate", modify),
    ] {
        match keep::resolved(batch, info.get(key.as_bytes())) {
            Ok(None | Some(Object::Null)) if broken && date != Some(true) => bad.push(shown),
            Ok(None | Some(Object::Null)) => {}
            Ok(Some(Object::Str(raw))) if pdf_date(&raw).is_ok() => found = true,
            _ => bad.push(shown),
        }
    }
    if bad.is_empty() && !found {
        bad.push("/CreationDate");
    }
    Ok(bad)
}

/// Write the packet bytes into the catalog `/Metadata` (`id`) or a new stream.
fn lay(batch: &mut Batch<'_>, at: Option<&keep::Metadata>, bytes: Vec<u8>) -> Result<(), Error> {
    if let Some(metadata) = at {
        return keep::write(batch, metadata, bytes);
    }
    let mut dict = Dict::default();
    dict.insert(Name::new("Type"), Object::Name(Name::new("Metadata")));
    dict.insert(Name::new("Subtype"), Object::Name(Name::new("XML")));
    let length = bytes.len();
    let data = StreamData::Encoded(Bytes::from(bytes).slice(0..length));
    let stream = batch.add(Put::Stream { dict, data })?;
    let root: ObjId = batch
        .store()
        .root()
        .ok_or_else(|| fail("no catalog: /Root of the trailer"))?;
    batch.edit(root, |put| match put {
        Put::Object(Object::Dict(catalog)) => {
            catalog.insert(Name::new("Metadata"), Object::Ref(stream));
            Ok(())
        }
        _ => Err(ifpdf_cos::Error::new(
            ifpdf_cos::ErrorKind::Malformed,
            "the catalog is not a dictionary",
        )),
    })?;
    Ok(())
}

/// The packet of the catalog: the edited model of the one there, or an empty one.
fn packet(batch: &Batch<'_>) -> Result<(Option<keep::Metadata>, Packet), Error> {
    match keep::metadata(batch)? {
        None => Ok((None, ifpdf_xmp::empty())),
        Some(Ok(metadata)) => {
            let packet = ifpdf_xmp::within_model(&metadata.bytes).map_err(|error| {
                fail(format!(
                    "the XMP packet is outside the model the engine writes: {}",
                    error.message
                ))
                .at(metadata.id)
            })?;
            Ok((Some(metadata), packet))
        }
        Some(Err(error)) => {
            let out = fail(error.message);
            Err(match error.object {
                Some(id) => out.at(id),
                None => out,
            })
        }
    }
}

/// The name of the claim property of the packet.
const VERSION: &str = "GTS_PDFXVersion";

/// The values the metadata step takes out of a packet that states `pdfxid:GTS_PDFXVersion` more than
/// once: all but that of PDF/X-4. A packet that states it once keeps its value.
pub(crate) fn taken(doc: &Document, limits: &Limits) -> BTreeSet<String> {
    let crate::facts::Xmp::Read(read) = crate::facts::metadata(doc, limits) else {
        return BTreeSet::new();
    };
    let mut stated = 0;
    let mut values = BTreeSet::new();
    for property in read.packet.properties() {
        if property.uri != PDFXID || property.name != VERSION {
            continue;
        }
        stated += 1;
        if let Value::Text(value) = &property.value
            && value != crate::X4.name
        {
            values.insert(value.clone());
        }
    }
    if stated > 1 { values } else { BTreeSet::new() }
}

/// The bytes of `packet`, each name once. An attribute and an element are two forms of one property
/// (ISO 16684-1, 7.9.2.2), and the writer gives every one as an element, so equal repeats are found
/// in the packet read again. Where the repeats differ the packet stays as it is: nothing says which
/// value is right, and the check after the conversion finds them.
fn once(packet: &Packet) -> Result<Vec<u8>, ifpdf_xmp::Error> {
    let bytes = ifpdf_xmp::write(packet)?;
    let single = ifpdf_xmp::within_model(&bytes).and_then(|mut packet| {
        packet.single("")?;
        ifpdf_xmp::write(&packet)
    });
    Ok(single.unwrap_or(bytes))
}

/// D6: the properties of the `X4` packet and the `/Info` keys brought to the same values.
/// Returns the number of objects written (the packet and `/Info`).
pub(crate) fn metadata(batch: &mut Batch<'_>, fields: &Fields<'_>) -> Result<usize, Error> {
    let (at, mut packet) = packet(batch)?;
    let before = ifpdf_xmp::write(&packet).ok();
    let info = keep::info(batch)?;
    let mut dict = info
        .as_ref()
        .map(|(_, dict)| dict.clone())
        .unwrap_or_default();
    // Table 3 text keys of `/Info` win over the packet: `/Info` carries the definition
    // file's `/DOCINFO`, the latest edit.
    let mut untitled = false;
    for (key, uri, prefix, name) in [
        ("Title", DC, "dc", "title"),
        ("Author", DC, "dc", "creator"),
        ("Subject", DC, "dc", "description"),
        ("Keywords", PDF, "pdf", "Keywords"),
        ("Creator", XMP, "xmp", "CreatorTool"),
        ("Producer", PDF, "pdf", "Producer"),
    ] {
        let Some(value) = crate::facts::text_of(value(batch, &dict, key).as_ref()) else {
            continue;
        };
        if key == "Title" && value.is_empty() {
            untitled = true;
            continue;
        }
        let value = match key {
            "Title" | "Subject" => alt(&value),
            "Author" => Value::Seq(vec![Value::Text(value)]),
            _ => Value::Text(value),
        };
        set(&mut packet, uri, prefix, name, value)?;
    }
    // An empty title is none (6.10.2): the packet's, else the caller's, on both sides.
    let found = title(&packet);
    let vacant = match packet.get(DC, "title").map(|property| &property.value) {
        None | Some(Value::Text(_) | Value::Alt(_)) => found.is_none(),
        Some(_) => untitled,
    };
    let given = fields.title.filter(|title| !title.is_empty());
    if vacant && let Some(title) = given {
        set(&mut packet, DC, "dc", "title", alt(title))?;
    }
    if untitled && let Some(title) = found.as_ref().map(|(title, _)| title.as_str()).or(given) {
        if found.as_ref().is_some_and(|(_, default)| !default) {
            set(&mut packet, DC, "dc", "title", alt(title))?;
        }
        dict.insert(Name::new("Title"), crate::output_intents::text(title));
    }
    // A date in UTF-16BE or UTF-8 is laid as its text, which is ASCII: right by "text string" (ISO
    // 32000-2, 7.9.4) and by "ASCII string" (Table 35) alike.
    for key in ["CreationDate", "ModDate"] {
        if let Some(Object::Str(raw)) = value(batch, &dict, key)
            && Date::parse_pdf(&raw).is_err()
            && pdf_date(&raw).is_ok()
        {
            let text = ifpdf_info::text(&raw).into_bytes();
            dict.insert(Name::new(key), Object::Str(text));
        }
    }
    // Dates: CreateDate from `/Info`, else the date; ModifyDate and MetadataDate by T31
    // (the content was edited) with the date; `/ModDate` only when present.
    let stamp = fields.date.map(Date::xmp).transpose()?;
    if let Some(created) = info_date(batch, &dict, "CreationDate").or_else(|| {
        text(&packet, XMP, "CreateDate")
            .is_none_or(|text| Date::parse_xmp(text).is_err())
            .then(|| stamp.clone())
            .flatten()
    }) {
        set(&mut packet, XMP, "xmp", "CreateDate", Value::Text(created))?;
    }
    match (&stamp, fields.date) {
        (Some(stamp), Some(date)) => {
            set(
                &mut packet,
                XMP,
                "xmp",
                "ModifyDate",
                Value::Text(stamp.clone()),
            )?;
            set(
                &mut packet,
                XMP,
                "xmp",
                "MetadataDate",
                Value::Text(stamp.clone()),
            )?;
            if dict.get(b"ModDate").is_some() {
                dict.insert(Name::new("ModDate"), Object::Str(date.pdf()?));
            }
        }
        _ => {
            if let Some(modified) = info_date(batch, &dict, "ModDate") {
                set(&mut packet, XMP, "xmp", "ModifyDate", Value::Text(modified))?;
            }
        }
    }
    // Trapped (6.10.2, 6.9): `/Info` first, else the packet, else the caller; both ways.
    let own = match value(batch, &dict, "Trapped") {
        Some(Object::Name(name)) => Some(String::from_utf8_lossy(name.as_bytes()).into_owned()),
        _ => None,
    };
    let stated = own.is_some();
    let trapped = own.or_else(|| {
        text(&packet, PDF, "Trapped")
            .map(str::to_owned)
            .or_else(|| {
                fields
                    .trapped
                    .map(|on| if on { "True" } else { "False" }.to_owned())
            })
    });
    if let Some(trapped) = trapped {
        set(
            &mut packet,
            PDF,
            "pdf",
            "Trapped",
            Value::Text(trapped.clone()),
        )?;
        if info.is_some() && !stated {
            dict.insert(
                Name::new("Trapped"),
                Object::Name(Name::new(trapped.as_str())),
            );
        }
    }
    // Identification (6.10.4).
    if packet.get(XMP_MM, "DocumentID").is_none() {
        let create = text(&packet, XMP, "CreateDate")
            .unwrap_or_default()
            .to_owned();
        let id = document_id(batch, &create);
        set(&mut packet, XMP_MM, "xmpMM", "DocumentID", Value::Text(id))?;
    }
    if packet.get(XMP_MM, "VersionID").is_none() {
        set(
            &mut packet,
            XMP_MM,
            "xmpMM",
            "VersionID",
            Value::Text("1".into()),
        )?;
    }
    if packet.get(XMP_MM, "RenditionClass").is_none() {
        set(
            &mut packet,
            XMP_MM,
            "xmpMM",
            "RenditionClass",
            Value::Text("default".into()),
        )?;
    }
    // One `GTS_PDFXVersion` (6.10.2): of several only that of PDF/X-4 stays.
    let mut versions = 0;
    let mut own = false;
    for property in packet.properties() {
        if property.uri == PDFXID && property.name == VERSION {
            versions += 1;
            own |= matches!(&property.value, Value::Text(value) if value == crate::X4.name);
        }
    }
    if versions > 1 {
        packet.remove_property(PDFXID, VERSION);
        if own {
            let name = Value::Text(crate::X4.name.to_owned());
            set(&mut packet, PDFXID, "pdfxid", VERSION, name)?;
        }
    }
    let bytes = once(&packet).map_err(|error| fail(format!("XMP: {}", error.message)))?;
    let mut written = 0;
    if before.as_ref() != Some(&bytes) || at.is_none() {
        lay(batch, at.as_ref(), bytes)?;
        written += 1;
    }
    if let Some((info_at, old)) = info
        && old != dict
    {
        keep::put_info(batch, info_at, &old, dict)?;
        written += 1;
    }
    Ok(written)
}

/// T307: the claim `pdfxid:GTS_PDFXVersion` `name` in the catalog packet.
pub(crate) fn claim(batch: &mut Batch<'_>, name: &str) -> Result<(), Error> {
    let (at, mut packet) = packet(batch)?;
    set(
        &mut packet,
        PDFXID,
        "pdfxid",
        VERSION,
        Value::Text(name.to_owned()),
    )?;
    let bytes =
        ifpdf_xmp::write(&packet).map_err(|error| fail(format!("XMP: {}", error.message)))?;
    lay(batch, at.as_ref(), bytes)
}
