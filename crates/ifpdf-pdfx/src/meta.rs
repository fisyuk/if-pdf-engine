//! The rules of recognition, metadata, trapping and trailer of X-4/X-4p (15930-7 §6.9–6.11, 6.15,
//! Annex A.3).
use ifpdf_conform::date::Date;
use ifpdf_conform::{Cause, Collector, Level, Place};
use ifpdf_model::{Body, ObjId, Object};
use ifpdf_xmp::{Fault, Property, Value};

use crate::facts::{
    DATES, DC, Facts, Got, PDF, PDFXID, XMP, XMP_MM, XMP_RIGHTS, Xmp, XmpRead, got, named, pdf_date,
};

/// `/Info` ↔ XMP pairs (15930-7 Table 3): key, URI, property, value kind.
#[derive(Clone, Copy)]
enum Kind {
    /// Plain text.
    Text,
    /// `x-default` of an `rdf:Alt`.
    Alt,
    /// The first element of the array.
    First,
    Date,
    /// An `/Info` name ↔ text.
    Name,
}

const TABLE3: [(&str, &str, &str, Kind); 10] = [
    ("Title", DC, "title", Kind::Alt),
    ("Author", DC, "creator", Kind::First),
    ("Subject", DC, "description", Kind::Alt),
    ("Keywords", PDF, "Keywords", Kind::Text),
    ("Creator", XMP, "CreatorTool", Kind::Text),
    ("Producer", PDF, "Producer", Kind::Text),
    ("CreationDate", XMP, "CreateDate", Kind::Date),
    ("ModDate", XMP, "ModifyDate", Kind::Date),
    ("Trapped", PDF, "Trapped", Kind::Name),
    ("GTS_PDFXVersion", PDFXID, "GTS_PDFXVersion", Kind::Text),
];

/// The prefixes of Table 2 (15930-7 §6.10.1).
const TABLE2: [(&str, &str); 5] = [
    (DC, "dc"),
    (PDF, "pdf"),
    (XMP, "xmp"),
    (XMP_MM, "xmpMM"),
    (PDFXID, "pdfxid"),
];

/// A packet for a rule: `Some(Some)` — read, `Some(None)` — no packet (no properties), `None` — not
/// read, `unchecked` already recorded.
fn packet<'f>(
    facts: &'f Facts<'_>,
    out: &mut Collector,
    rule: &'static str,
) -> Option<Option<&'f XmpRead>> {
    match &facts.xmp {
        Xmp::Read(read) => Some(Some(read)),
        Xmp::Absent | Xmp::NotStream(_) => Some(None),
        Xmp::Unread { reason, cause } => {
            out.unchecked(rule, reason.clone(), *cause);
            None
        }
        Xmp::Malformed { reason, .. } => {
            out.unchecked(rule, format!("XMP is not parsed: {reason}"), Cause::File);
            None
        }
    }
}

fn place(read: Option<&XmpRead>, property: Option<&Property>, key: &str) -> Place {
    Place {
        page: None,
        object: read.and_then(|read| read.object),
        span: property.map(|property| property.span.clone()),
        key: Some(key.to_string()),
    }
}

fn info_place(key: &str) -> Place {
    Place {
        key: Some(format!("/Info /{key}")),
        ..Place::default()
    }
}

fn text(property: Option<&Property>) -> Option<&str> {
    match &property?.value {
        Value::Text(text) => Some(text),
        _ => None,
    }
}

fn get<'p>(read: Option<&'p XmpRead>, uri: &str, name: &str) -> Option<&'p Property> {
    read?.packet.get(uri, name)
}

/// A value of `/Info` for the old parts (T26–T28).
enum InfoValue {
    /// No `/Info` or no key.
    Missing,
    Broken(String),
    /// A string, decoded as a text string.
    Text(String),
    Name(Vec<u8>),
    Other,
}

fn info_value(facts: &Facts<'_>, key: &[u8]) -> InfoValue {
    let Some(info) = facts.doc.info() else {
        return InfoValue::Missing;
    };
    let found = got(facts.doc, info.get(key));
    match (&found, found.object()) {
        (Got::Missing, _) => InfoValue::Missing,
        (Got::Broken(reason), _) => InfoValue::Broken(reason.clone()),
        (_, Some(Object::Str(bytes))) => InfoValue::Text(ifpdf_info::text(bytes)),
        (_, Some(Object::Name(name))) => InfoValue::Name(name.as_bytes().to_vec()),
        _ => InfoValue::Other,
    }
}

/// The old parts (T1, T28): `/Info GTS_PDFXVersion` is a string whose decoded text equals the
/// part's version (X-1a:2001 carries `PDF/X-1:2001`, 15930-1 §6.13).
fn id_version_old(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.id.version";
    let want = if *facts.part == crate::X1a2001 {
        crate::X1_2001.name
    } else {
        facts.part.name
    };
    let problem = match info_value(facts, b"GTS_PDFXVersion") {
        InfoValue::Text(value) if value == want => return,
        InfoValue::Text(value) => format!("/Info GTS_PDFXVersion = {value:?}, needs {want:?}"),
        InfoValue::Missing => format!("no /Info GTS_PDFXVersion = {want:?}"),
        InfoValue::Broken(reason) => {
            out.unchecked(RULE, reason, Cause::File);
            return;
        }
        InfoValue::Name(_) | InfoValue::Other => {
            "/Info GTS_PDFXVersion is not a string".to_string()
        }
    };
    out.finding(RULE, Level::Error, info_place("GTS_PDFXVersion"), problem);
}

/// `pdfx.info.required` (15930-1 §6.13, 15930-4 §6.7, 15930-3 §6.6, 15930-6 §6.7; T27):
/// `/Info` holds `CreationDate` and `ModDate` that parse as dates, and a `Title` text string of
/// non-zero length after decoding.
pub(crate) fn info_required(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.info.required";
    for key in ["CreationDate", "ModDate", "Title"] {
        let problem = match (key, info_value(facts, key.as_bytes())) {
            (_, InfoValue::Broken(reason)) => {
                out.unchecked(RULE, reason, Cause::File);
                continue;
            }
            (_, InfoValue::Missing) => format!("no /Info /{key}"),
            ("Title", InfoValue::Text(text)) if !text.is_empty() => continue,
            ("Title", InfoValue::Text(_)) => "/Info /Title is empty".to_string(),
            // The text is decoded already: a date is a text string (ISO 32000-2, 7.9.4).
            (_, InfoValue::Text(text)) => match Date::parse_pdf(text.as_bytes()) {
                Ok(_) => continue,
                Err(error) => format!("/Info /{key} is not a date: {error}"),
            },
            _ => format!("/Info /{key} is not a string"),
        };
        out.finding(RULE, Level::Error, info_place(key), problem);
    }
}

/// `pdfx.info.recommended` (same clauses, T27): `/Info` should hold `Creator` and `Producer`.
pub(crate) fn info_recommended(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.info.recommended";
    for key in ["Creator", "Producer"] {
        match info_value(facts, key.as_bytes()) {
            InfoValue::Text(_) => {}
            InfoValue::Broken(reason) => out.unchecked(RULE, reason, Cause::File),
            InfoValue::Missing => out.finding(
                RULE,
                Level::Warning,
                info_place(key),
                format!("no /Info /{key}"),
            ),
            _ => out.finding(
                RULE,
                Level::Warning,
                info_place(key),
                format!("/Info /{key} is not a string"),
            ),
        }
    }
}

/// 6.11, A.3: `pdfxid:GTS_PDFXVersion` is plain text equal to the name of the part.
pub(crate) fn id_version(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.id.version";
    if crate::old(facts.part) {
        id_version_old(facts, out);
        return;
    }
    let Some(read) = packet(facts, out, RULE) else {
        return;
    };
    let property = get(read, PDFXID, "GTS_PDFXVersion");
    let want = facts.part.name;
    let problem = match (property, text(property)) {
        (None, _) => format!("no pdfxid:GTS_PDFXVersion = {want:?}"),
        (Some(_), None) => "pdfxid:GTS_PDFXVersion is not a simple value".to_string(),
        (Some(_), Some(value)) if value != want => {
            format!("pdfxid:GTS_PDFXVersion = {value:?}, {want:?} is needed")
        }
        _ => return,
    };
    out.finding(
        RULE,
        Level::Error,
        place(read, property, "pdfxid:GTS_PDFXVersion"),
        problem,
    );
}

/// 6.11: there are no other `pdfxid` properties.
pub(crate) fn other_pdfxid(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.id.other_pdfxid";
    let Some(Some(read)) = packet(facts, out, RULE) else {
        return;
    };
    for property in read.packet.properties() {
        if property.uri == PDFXID && property.name != "GTS_PDFXVersion" {
            let key = format!("pdfxid:{}", property.name);
            out.finding(
                RULE,
                Level::Error,
                place(Some(read), Some(property), &key),
                format!("property {key} is outside 6.11"),
            );
        }
    }
}

/// 6.11: no `GTS_PDFXConformance` in `/Info`. 15930-1 §6.13 (X-1 and X-1a:2001, T1): X-1a needs the
/// string `PDF/X-1a:2001`; X-1 may have the key, then `PDF/X-1:2001`.
pub(crate) fn conformance_key(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.id.conformance_key";
    if crate::old(facts.part) {
        let want = if *facts.part == crate::X1a2001 {
            "PDF/X-1a:2001"
        } else {
            "PDF/X-1:2001"
        };
        let problem = match info_value(facts, b"GTS_PDFXConformance") {
            InfoValue::Text(value) if value == want => return,
            InfoValue::Missing if want == "PDF/X-1:2001" => return,
            InfoValue::Text(value) => {
                format!("/Info GTS_PDFXConformance = {value:?}, needs {want:?}")
            }
            InfoValue::Missing => format!("no /Info GTS_PDFXConformance = {want:?}"),
            InfoValue::Broken(reason) => {
                out.unchecked(RULE, reason, Cause::File);
                return;
            }
            InfoValue::Name(_) | InfoValue::Other => {
                "/Info GTS_PDFXConformance is not a string".to_string()
            }
        };
        out.finding(
            RULE,
            Level::Error,
            info_place("GTS_PDFXConformance"),
            problem,
        );
        return;
    }
    let Some(info) = facts.doc.info() else { return };
    if !got(facts.doc, info.get(b"GTS_PDFXConformance")).missing() {
        out.finding(
            RULE,
            Level::Error,
            info_place("GTS_PDFXConformance"),
            "/Info GTS_PDFXConformance is forbidden in X-4",
        );
    }
}

/// 6.10.1: the catalog `/Metadata` is a stream.
pub(crate) fn present(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.meta.present";
    let (object, problem) = match &facts.xmp {
        Xmp::Absent => (None, "no /Metadata in the catalog"),
        Xmp::NotStream(object) => (*object, "/Metadata of the catalog is not a stream"),
        Xmp::Unread { reason, cause } => {
            out.unchecked(RULE, reason.clone(), *cause);
            return;
        }
        Xmp::Malformed { .. } | Xmp::Read(_) => return,
    };
    out.finding(
        RULE,
        Level::Error,
        Place {
            object,
            key: Some("Metadata".to_string()),
            ..Place::default()
        },
        problem,
    );
}

fn walk_prefixes(read: &XmpRead, properties: &[Property], out: &mut Collector, rule: &'static str) {
    for property in properties {
        if let Some((_, prefix)) = TABLE2.iter().find(|(uri, _)| *uri == property.uri)
            && property.prefix != *prefix
        {
            out.finding(
                rule,
                Level::Error,
                place(Some(read), Some(property), &property.name),
                format!(
                    "prefix {:?} of {}, {prefix:?} is needed (Table 2)",
                    property.prefix, property.uri
                ),
            );
        }
        if let Value::Struct(fields) = &property.value {
            walk_prefixes(read, fields, out, rule);
        }
    }
}

/// 6.10.1: the prefixes of Table 2.
pub(crate) fn prefixes(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.meta.prefixes";
    if let Some(Some(read)) = packet(facts, out, RULE) {
        walk_prefixes(read, read.packet.properties(), out, RULE);
    }
}

/// 6.10.1: the `/Type /Metadata` streams have no `/Filter` — over all live objects
/// ([`crate::walk::live`]).
pub(crate) fn unfiltered(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.meta.unfiltered";
    let store = facts.doc.store();
    let mut unread = 0usize;
    let mut first = None;
    for (number, r#gen) in crate::walk::live(store) {
        if facts.cancel.is_cancelled() {
            return;
        }
        let id = ObjId::new(number, r#gen);
        let parsed = match facts.doc.get(id) {
            Ok(Some(parsed)) => parsed,
            Ok(None) => continue,
            Err(error) => {
                unread += 1;
                first.get_or_insert_with(|| format!("object {number} {}: {error}", r#gen));
                continue;
            }
        };
        if let Body::Stream(stream) = &parsed.body
            && stream.dict.get(b"Type").and_then(Object::as_name) == Some(b"Metadata".as_slice())
            && stream.dict.contains_key(b"Filter")
        {
            out.finding(
                RULE,
                Level::Error,
                Place {
                    object: Some(id),
                    key: Some("Filter".to_string()),
                    ..Place::default()
                },
                "stream /Type /Metadata with /Filter",
            );
        }
    }
    if let Some(first) = first {
        out.unchecked(
            RULE,
            format!("objects not read: {unread}; the first is {first}"),
            Cause::File,
        );
    }
}

fn alt_default(property: &Property) -> Option<&str> {
    match &property.value {
        Value::Alt(items) => items.iter().find_map(|(lang, value)| match value {
            Value::Text(text) if lang.as_deref() == Some("x-default") => Some(text.as_str()),
            _ => None,
        }),
        _ => None,
    }
}

fn first_item(property: &Property) -> Option<&str> {
    match &property.value {
        Value::Seq(items) | Value::Bag(items) => match items.first()? {
            Value::Text(text) => Some(text),
            _ => None,
        },
        _ => None,
    }
}

/// Compare an `/Info` value with XMP by kind; `Err` — why they are not equal.
fn equivalent(info: &Object, property: &Property, kind: Kind) -> Result<(), String> {
    let xmp = match kind {
        Kind::Alt => alt_default(property).ok_or("no x-default value in XMP")?,
        Kind::First => first_item(property).ok_or("no first array item in XMP")?,
        Kind::Text | Kind::Date | Kind::Name => {
            text(Some(property)).ok_or("in XMP it is not a simple value")?
        }
    };
    match (kind, info) {
        (Kind::Date, Object::Str(bytes)) => {
            let left = pdf_date(bytes).map_err(|e| format!("date of /Info: {e}"))?;
            let right = Date::parse_xmp(xmp).map_err(|e| format!("date of XMP: {e}"))?;
            if left.same(&right) {
                Ok(())
            } else {
                Err(format!("dates are not equal: XMP {xmp:?}"))
            }
        }
        (Kind::Date, _) => Err("in /Info it is not a date string".to_string()),
        (Kind::Name, Object::Name(name)) => {
            let value = ifpdf_info::name(name.as_bytes());
            if value == xmp {
                Ok(())
            } else {
                Err(format!("/Info /{value} ≠ XMP {xmp:?}"))
            }
        }
        (Kind::Name, _) => Err("in /Info it is not a name".to_string()),
        (_, Object::Str(bytes)) => {
            let value = ifpdf_info::text(bytes);
            if value == xmp {
                Ok(())
            } else {
                Err(format!("/Info {value:?} ≠ XMP {xmp:?}"))
            }
        }
        _ => Err("in /Info it is not a text string".to_string()),
    }
}

/// 6.10.2: the keys of Table 3 are also in XMP with equal values; the other keys are not in the
/// predefined schemas (T10).
pub(crate) fn info_xmp(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.meta.info_xmp";
    let Some(info) = facts.doc.info() else { return };
    let Some(read) = packet(facts, out, RULE) else {
        return;
    };
    for (key, value) in info.iter() {
        let name = String::from_utf8_lossy(key.as_bytes()).into_owned();
        let found = got(facts.doc, Some(value));
        let object = match &found {
            Got::Missing => continue,
            Got::Broken(reason) => {
                out.unchecked(RULE, format!("/Info /{name}: {reason}"), Cause::File);
                continue;
            }
            _ => match found.object() {
                Some(object) => object.clone(),
                None => {
                    out.finding(
                        RULE,
                        Level::Error,
                        info_place(&name),
                        "the value is a stream",
                    );
                    continue;
                }
            },
        };
        match TABLE3.iter().find(|(entry, ..)| *entry == name) {
            Some((_, uri, property, kind)) => {
                let xmp = get(read, uri, property);
                let problem = match xmp {
                    None => Err(format!("no property {property} ({uri}) in XMP")),
                    Some(xmp) => equivalent(&object, xmp, *kind),
                };
                if let Err(problem) = problem {
                    out.finding(
                        RULE,
                        Level::Error,
                        place(read, xmp, &format!("/Info /{name}")),
                        format!("/Info /{name}: {problem}"),
                    );
                }
            }
            None => {
                let predefined = [DC, PDF, XMP, XMP_MM, PDFXID, XMP_RIGHTS];
                for uri in predefined {
                    if let Some(xmp) = get(read, uri, &name) {
                        out.finding(
                            RULE,
                            Level::Error,
                            place(read, Some(xmp), &format!("/Info /{name}")),
                            format!(
                                "key /Info /{name} outside Table 3 is written in the predefined schema {uri}"
                            ),
                        );
                    }
                }
            }
        }
    }
}

/// 6.10.2: `GTS_PDFXVersion` in `/Info` is PDFDocEncoding, not Unicode.
pub(crate) fn version_encoding(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.meta.version_encoding";
    let Some(info) = facts.doc.info() else { return };
    let found = got(facts.doc, info.get(b"GTS_PDFXVersion"));
    if let Some(Object::Str(bytes)) = found.object()
        && (bytes.starts_with(&[0xFE, 0xFF]) || bytes.starts_with(&[0xEF, 0xBB, 0xBF]))
    {
        out.finding(
            RULE,
            Level::Error,
            info_place("GTS_PDFXVersion"),
            "/Info GTS_PDFXVersion is in Unicode, PDFDocEncoding is needed",
        );
    }
}

/// 6.10.2: `/Author` and `dc:creator` together — `dc:creator` is an `rdf:Seq` of one element.
pub(crate) fn creator_single(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.meta.creator_single";
    let Some(info) = facts.doc.info() else { return };
    if got(facts.doc, info.get(b"Author")).missing() {
        return;
    }
    let Some(Some(read)) = packet(facts, out, RULE) else {
        return;
    };
    let Some(creator) = read.packet.get(DC, "creator") else {
        return;
    };
    if !matches!(&creator.value, Value::Seq(items) if items.len() == 1) {
        out.finding(
            RULE,
            Level::Error,
            place(Some(read), Some(creator), "dc:creator"),
            "dc:creator with /Author is not an rdf:Seq of one item",
        );
    }
}

/// 6.10.3: the `xpacket` header has no `bytes` and `encoding`.
pub(crate) fn packet_header(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.meta.packet_header";
    let Some(Some(read)) = packet(facts, out, RULE) else {
        return;
    };
    let Some(header) = read.packet.header() else {
        return;
    };
    for (name, value) in [("bytes", &header.bytes), ("encoding", &header.encoding)] {
        if value.is_some() {
            out.finding(
                RULE,
                Level::Error,
                place(Some(read), None, "xpacket"),
                format!("pseudo-attribute {name} in the xpacket header"),
            );
        }
    }
}

fn require(
    facts: &Facts<'_>,
    out: &mut Collector,
    rule: &'static str,
    level: Level,
    wanted: &[(&str, &str, &str)],
) {
    let Some(read) = packet(facts, out, rule) else {
        return;
    };
    for (uri, name, key) in wanted {
        let property = get(read, uri, name);
        let date = *uri == XMP && DATES.contains(name);
        let problem = match property.map(|property| &property.value) {
            None => format!("no {key}"),
            Some(Value::Text(text)) if text.is_empty() => format!("{key} is empty"),
            // 6.10.4: the dates hold "appropriate data".
            Some(Value::Text(text)) if date && Date::parse_xmp(text).is_err() => {
                format!("{key} is not a date: {:?}", named(text.as_bytes()))
            }
            Some(Value::Text(_)) => continue,
            Some(_) if date => format!("{key} is not a date: not a simple value"),
            Some(Value::Alt(items))
                if !items
                    .iter()
                    .any(|(_, value)| matches!(value, Value::Text(text) if !text.is_empty())) =>
            {
                format!("{key} is empty")
            }
            Some(_) => continue,
        };
        out.finding(rule, level, place(read, property, key), problem);
    }
}

/// 6.10.4: `xmpMM:DocumentID`, `VersionID`, `RenditionClass` are present.
pub(crate) fn file_ids(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.meta.file_ids";
    let Some(read) = packet(facts, out, RULE) else {
        return;
    };
    for name in ["DocumentID", "VersionID", "RenditionClass"] {
        if get(read, XMP_MM, name).is_none() {
            out.finding(
                RULE,
                Level::Error,
                place(read, None, &format!("xmpMM:{name}")),
                format!("no xmpMM:{name}"),
            );
        }
    }
}

/// 6.10.4: `DocumentID` — URI `uuid:` (should).
pub(crate) fn document_uuid(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.meta.document_uuid";
    let Some(Some(read)) = packet(facts, out, RULE) else {
        return;
    };
    let property = read.packet.get(XMP_MM, "DocumentID");
    let value = match property.map(|property| &property.value) {
        None => return,
        Some(Value::Text(text) | Value::Uri(text)) => text.as_str(),
        Some(_) => "",
    };
    if !value.starts_with("uuid:") {
        out.finding(
            RULE,
            Level::Warning,
            place(Some(read), property, "xmpMM:DocumentID"),
            format!("xmpMM:DocumentID {value:?} is not a uuid: URI"),
        );
    }
}

/// 6.10.4: `xmp:CreateDate`, `ModifyDate`, `MetadataDate`, `dc:title` are present and not empty,
/// and the dates are dates.
pub(crate) fn required(facts: &Facts<'_>, out: &mut Collector) {
    require(
        facts,
        out,
        "pdfx.meta.required",
        Level::Error,
        &[
            (XMP, "CreateDate", "xmp:CreateDate"),
            (XMP, "ModifyDate", "xmp:ModifyDate"),
            (XMP, "MetadataDate", "xmp:MetadataDate"),
            (DC, "title", "dc:title"),
        ],
    );
}

/// 6.10.4: `xmp:CreatorTool`, `pdf:Producer` should be given.
pub(crate) fn recommended(facts: &Facts<'_>, out: &mut Collector) {
    require(
        facts,
        out,
        "pdfx.meta.recommended",
        Level::Warning,
        &[
            (XMP, "CreatorTool", "xmp:CreatorTool"),
            (PDF, "Producer", "pdf:Producer"),
        ],
    );
}

/// 6.10.4: the trailer `/ID` is an array of two strings (PDF Reference 1.6 Table 3.13).
pub(crate) fn trailer_id(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.trailer.id";
    let found = got(facts.doc, facts.doc.store().trailer().get(b"ID"));
    let problem = match (&found, found.object()) {
        (Got::Missing, _) => "no /ID in the trailer",
        (Got::Broken(reason), _) => {
            out.unchecked(RULE, reason.clone(), Cause::File);
            return;
        }
        (_, Some(Object::Array(items)))
            if items.len() == 2 && items.iter().all(|item| matches!(item, Object::Str(_))) =>
        {
            return;
        }
        _ => "/ID of the trailer is not an array of two strings",
    };
    out.finding(
        RULE,
        Level::Error,
        Place {
            key: Some("ID".to_string()),
            ..Place::default()
        },
        problem,
    );
}

/// 6.10.6: XMP is correct XML 1.0 and of the RDF kind (T10).
pub(crate) fn wellformed(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.meta.wellformed";
    match &facts.xmp {
        Xmp::Malformed { object, reason } => out.finding(
            RULE,
            Level::Error,
            Place {
                object: *object,
                key: Some("Metadata".to_string()),
                ..Place::default()
            },
            format!("XMP is not well-formed XML: {reason}"),
        ),
        Xmp::Read(read) => {
            for violation in &read.violations {
                let text = match violation.fault {
                    Fault::Repeated => {
                        "a property, a field or a qualifier is given a second time (ISO 16684-1, 6.1)"
                            .to_string()
                    }
                    fault => format!("RDF form: {fault:?}"),
                };
                out.finding(
                    RULE,
                    Level::Error,
                    Place {
                        object: read.object,
                        span: Some(violation.at.clone()),
                        key: Some("Metadata".to_string()),
                        ..Place::default()
                    },
                    text,
                );
            }
        }
        Xmp::Unread { reason, cause } => out.unchecked(RULE, reason.clone(), *cause),
        Xmp::Absent | Xmp::NotStream(_) => {}
    }
}

/// `/Info /Trapped` of the old parts (T26): `Ok(true)` — the name `/True`, `Ok(false)` — another
/// value; `Err` — not read, `unchecked` written.
fn info_trapped(
    facts: &Facts<'_>,
    out: &mut Collector,
    rule: &'static str,
) -> Result<(bool, Option<String>), ()> {
    Ok(match info_value(facts, b"Trapped") {
        InfoValue::Name(name) if name == b"True" => (true, None),
        InfoValue::Name(name) if name == b"False" => (false, None),
        InfoValue::Name(name) => (
            false,
            Some(format!(
                "/Info /Trapped /{}: needs /True or /False",
                String::from_utf8_lossy(&name)
            )),
        ),
        InfoValue::Missing => (false, Some("no /Info /Trapped".to_string())),
        InfoValue::Text(value) => (
            false,
            Some(format!(
                "/Info /Trapped is the string {value:?}, needs a name"
            )),
        ),
        InfoValue::Other => (false, Some("/Info /Trapped is not a name".to_string())),
        InfoValue::Broken(reason) => {
            out.unchecked(rule, reason, Cause::File);
            return Err(());
        }
    })
}

/// 6.9: `pdf:Trapped` is `True` or `False`. The old parts: `/Info /Trapped` is the name `/True` or
/// `/False` (15930-1 §6.9 and its analogues, T26).
pub(crate) fn trapped_value(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.trapped.value";
    if crate::old(facts.part) {
        if let Ok((_, Some(problem))) = info_trapped(facts, out, RULE) {
            out.finding(RULE, Level::Error, info_place("Trapped"), problem);
        }
        return;
    }
    let Some(read) = packet(facts, out, RULE) else {
        return;
    };
    let property = get(read, PDF, "Trapped");
    let problem = match (property, text(property)) {
        (None, _) => "no pdf:Trapped".to_string(),
        (Some(_), Some("True" | "False")) => return,
        (Some(_), Some(value)) => format!("pdf:Trapped = {value:?}, True or False is needed"),
        (Some(_), None) => "pdf:Trapped is not a simple value".to_string(),
    };
    out.finding(
        RULE,
        Level::Error,
        place(read, property, "pdf:Trapped"),
        problem,
    );
}

/// 6.9: there is a TrapNet — `pdf:Trapped` = `True`.
pub(crate) fn trapped_trapnet(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.trapped.trapnet";
    let trapnets = match &facts.trapnets {
        Ok(trapnets) => trapnets,
        Err(reason) => {
            out.unchecked(RULE, reason.clone(), Cause::File);
            return;
        }
    };
    if trapnets.is_empty() {
        return;
    }
    if crate::old(facts.part) {
        // The old parts (T26): a TrapNet needs `/Info /Trapped /True`.
        if let Ok((false, _)) = info_trapped(facts, out, RULE) {
            out.finding(
                RULE,
                Level::Error,
                info_place("Trapped"),
                "a TrapNet annotation is present, and /Info /Trapped is not /True",
            );
        }
        return;
    }
    let Some(read) = packet(facts, out, RULE) else {
        return;
    };
    let property = get(read, PDF, "Trapped");
    if text(property) != Some("True") {
        out.finding(
            RULE,
            Level::Error,
            place(read, property, "pdf:Trapped"),
            "there is a TrapNet annotation, and pdf:Trapped is not True",
        );
    }
}

/// 6.9: the `/FontFauxing` of a TrapNet is absent or empty; the `/PCM` of the appearance is the
/// printing condition space.
pub(crate) fn trapnet_keys(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.trapped.trapnet_keys";
    let trapnets = match &facts.trapnets {
        Ok(trapnets) => trapnets,
        Err(reason) => {
            out.unchecked(RULE, reason.clone(), Cause::File);
            return;
        }
    };
    for trapnet in trapnets {
        let at = |key: &str| Place {
            object: trapnet.id,
            key: Some(key.to_string()),
            ..Place::default()
        };
        let fauxing = got(facts.doc, trapnet.dict().get(b"FontFauxing"));
        match fauxing.object() {
            None if fauxing.missing() => {}
            Some(Object::Array(items)) if items.is_empty() => {}
            _ => out.finding(
                RULE,
                Level::Error,
                at("FontFauxing"),
                "/FontFauxing of the TrapNet is not empty",
            ),
        }
        let pcm = trapnet
            .appearance
            .as_ref()
            .and_then(|appearance| appearance.dict())
            .and_then(|dict| dict.get(b"PCM"))
            .and_then(Object::as_name)
            .map(<[u8]>::to_vec);
        let space = match facts.condition_space() {
            Ok(space) => space,
            Err(reason) => {
                out.unchecked(RULE, format!("no GTS_PDFX intent: {reason}"), Cause::File);
                continue;
            }
        };
        let want: &[u8] = match &space {
            b"GRAY" => b"DeviceGray",
            b"RGB " => b"DeviceRGB",
            b"CMYK" => b"DeviceCMYK",
            _ => b"",
        };
        if pcm.as_deref() != Some(want) {
            out.finding(
                RULE,
                Level::Error,
                at("PCM"),
                format!(
                    "/PCM of the TrapNet appearance {:?} is not equal to the space of the output condition {:?}",
                    pcm.as_deref().map(named),
                    String::from_utf8_lossy(want)
                ),
            );
        }
    }
}

/// 6.15: no `/Encrypt`. The X-1 level allows encryption under its own rules, which are not
/// supported yet (T13): there an `/Encrypt` gives `unchecked`, as in `check_bytes`.
pub(crate) fn encrypt(facts: &Facts<'_>, out: &mut Collector) {
    let present = !got(facts.doc, facts.doc.store().trailer().get(b"Encrypt")).missing();
    if present && *facts.part == crate::X1_2001 {
        out.unchecked(
            crate::ENCRYPT,
            "file encrypted (X-1 level encryption rules not supported yet)",
            Cause::Engine,
        );
        return;
    }
    if present {
        out.finding(
            crate::ENCRYPT,
            Level::Error,
            Place {
                key: Some("Encrypt".to_string()),
                ..Place::default()
            },
            "/Encrypt in the trailer",
        );
    }
}

/// 6.15: in `/Perms` only `UR`, `UR3`.
pub(crate) fn perms(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.perms";
    let found = got(facts.doc, facts.doc.catalog().get(b"Perms"));
    if let Got::Broken(reason) = &found {
        out.unchecked(RULE, reason.clone(), Cause::File);
        return;
    }
    let Some(dict) = found.dict() else { return };
    for (key, _) in dict.iter() {
        if !matches!(key.as_bytes(), b"UR" | b"UR3") {
            out.finding(
                RULE,
                Level::Error,
                Place {
                    object: found.id(),
                    key: Some(format!(
                        "Perms /{}",
                        String::from_utf8_lossy(key.as_bytes())
                    )),
                    ..Place::default()
                },
                "key /Perms other than UR, UR3",
            );
        }
    }
}
