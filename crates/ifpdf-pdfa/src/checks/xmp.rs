//! The metadata: the metadata streams and the packet (row 44: ISO 19005-2, 6.6.2.1; part 1 —
//! 6.7.2, 6.7.5, 6.7.9), `/Info` ↔ XMP (row 46: part 1 — 6.7.3; parts 2/3 — a note on 6.6.3)
//! and `pdfaid` (row 47: 6.6.4; part 1 — 6.7.11).
//!
//! The catalog packet is parsed once per check ([`Catalog`]); the other metadata streams (parts 2/3
//! only, T31) come from the traversal of the reachable. The decompression is the common budget of
//! the check ([`Ctx::unpack`]), a stream is at most `XMP_BUDGET`. The correctness is the RDF shape
//! (`ifpdf_xmp::shape`, T32), not the RDF/XML grammar: a rule without a violation gives the note
//! `pdfa.rdf_shape`.
use std::sync::Arc;

use ifpdf_conform::{Cause, Date};
use ifpdf_cos::{Dict, ErrorKind, ObjId, Object, Stream};
use ifpdf_xmp::{Fault, Packet, Shape, Value};

use super::schemas::{self, Index};
use super::{Ctx, Got, Stop, at, at_key};
use super::{encoding, properties};
use crate::chain;
use crate::claim::PDFAID;
use crate::parts::Conformance;

/// The URIs of the property namespaces of Table 7 of ISO 19005-2 (part 1 — Table 2 of Cor.2).
const DC: &str = "http://purl.org/dc/elements/1.1/";
const XMP: &str = "http://ns.adobe.com/xap/1.0/";
const PDF: &str = "http://ns.adobe.com/pdf/1.3/";

/// The note of parts 2/3: an `/Info` key is not equal to the XMP property (6.6.3, 'should').
const INFO_MISMATCH: &str = "pdfa.info_mismatch";
/// The note: the correctness of the packet is checked by the RDF shape, not by the grammar (T32).
const RDF_SHAPE: &str = "pdfa.rdf_shape";

/// The packet of a metadata stream.
pub(crate) enum State {
    /// The packet did not come out: decompression, budget, parse limit, UTF-32, DTD.
    Stopped(Stop),
    /// Not XML or not in its own encoding (`Malformed`).
    Malformed(String),
    Parsed(Shape),
}

/// The catalog packet: the number and the dictionary of the `/Metadata` stream (absent or not a
/// stream — `None`), its packet, the decompressed bytes (for rollback 1 of P2b-1) and the index of
/// the extension descriptions (T40) — once per check.
pub(crate) struct Catalog {
    pub stream: Option<(ObjId, Dict)>,
    pub state: Option<State>,
    pub bytes: Option<Vec<u8>>,
    pub index: Index,
}

/// The row 44 rules for a packet: `bytes`, `encoding`, the correctness.
fn packet_rules(one: bool) -> [&'static str; 3] {
    if one {
        ["6.7.5-1", "6.7.5-2", "6.7.9-1"]
    } else {
        ["6.6.2.1-2", "6.6.2.1-3", "6.6.2.1-4"]
    }
}

/// The rule 'packet in UTF-8' (parts 2/3; T38). Part 1 has no such rule — `Ctx` does not find it.
const ENCODING: &str = "6.6.2.1-5";

/// The rules of rows 46 (part 1 only) and 47.
fn document_rules(one: bool) -> Vec<&'static str> {
    if one {
        vec![
            "6.7.3-1", "6.7.3-2", "6.7.3-3", "6.7.3-4", "6.7.3-5", "6.7.3-6", "6.7.3-7", "6.7.3-8",
            "6.7.11-1", "6.7.11-2", "6.7.11-3", "6.7.11-4", "6.7.11-5", "6.7.11-6",
        ]
    } else {
        vec![
            "6.6.4-1", "6.6.4-2", "6.6.4-3", "6.6.4-4", "6.6.4-5", "6.6.4-6", "6.6.4-7",
        ]
    }
}

/// The packet of stream `stream` (object `id`) and the decompressed bytes (none — the decompression
/// failed).
fn read(cx: &mut Ctx<'_>, id: ObjId, stream: &Stream) -> (State, Option<Vec<u8>>) {
    let bytes = match cx.unpack(id, stream, ifpdf_xmp::XMP_BUDGET) {
        Ok(bytes) => bytes,
        Err(stop) => {
            // The decompression failed: a filter error — `File`, the budget — `Engine` (T38).
            cx.unchecked(ENCODING, stop.reason.clone(), stop.cause);
            return (State::Stopped(stop), None);
        }
    };
    // 6.6.2.1-5 — by bytes with any outcome of the parse (T38); part 1 has no such rule.
    if let Some(why) = encoding::not_utf8(&bytes) {
        cx.fail(
            ENCODING,
            at(Some(id)),
            format!("XMP packet is not UTF-8: {why}"),
        );
    }
    let repeats = |shape: Shape| shape.with_repeats_until(&|| cx.stopped());
    let state = match ifpdf_xmp::shape(&bytes).map(repeats) {
        Ok(shape) => State::Parsed(shape),
        Err(error) if error.kind == ErrorKind::Malformed => State::Malformed(error.message),
        Err(error) => State::Stopped(Stop {
            reason: format!("XMP packet {} {}: {}", id.num, id.r#gen, error.message),
            cause: Cause::Engine,
        }),
    };
    (state, Some(bytes))
}

/// The catalog packet — once per check.
fn catalog(cx: &mut Ctx<'_>) -> Arc<Catalog> {
    if let Some(catalog) = &cx.catalog {
        return Arc::clone(catalog);
    }
    let found = match cx.doc.catalog().get(b"Metadata") {
        Some(Object::Ref(id)) => match chain::get(cx.doc, *id) {
            Ok(Some((id, parsed))) => match &parsed.body {
                ifpdf_cos::Body::Stream(stream) => {
                    let (state, bytes) = read(cx, id, stream);
                    Catalog {
                        stream: Some((id, stream.dict.clone())),
                        index: Index::of(Some(&state), &cx.cancel),
                        state: Some(state),
                        bytes,
                    }
                }
                ifpdf_cos::Body::Object(_) => Catalog {
                    stream: None,
                    state: None,
                    bytes: None,
                    index: Index::default(),
                },
            },
            Ok(None) => Catalog {
                stream: None,
                state: None,
                bytes: None,
                index: Index::default(),
            },
            Err((id, error)) => {
                let state = State::Stopped(Stop {
                    reason: format!("object {} {}: {}", id.num, id.r#gen, error.kind.code()),
                    cause: Cause::File,
                });
                Catalog {
                    stream: None,
                    index: Index::of(Some(&state), &cx.cancel),
                    state: Some(state),
                    bytes: None,
                }
            }
        },
        _ => Catalog {
            stream: None,
            state: None,
            bytes: None,
            index: Index::default(),
        },
    };
    let found = Arc::new(found);
    cx.catalog = Some(Arc::clone(&found));
    found
}

/// The row 44 packet rules for one stream.
fn check_packet(cx: &mut Ctx<'_>, id: ObjId, state: &State) {
    let [bytes_rule, encoding_rule, shape_rule] = packet_rules(cx.number == 1);
    match state {
        State::Stopped(stop) => {
            for rule in [bytes_rule, encoding_rule, shape_rule] {
                cx.unchecked(rule, stop.reason.clone(), stop.cause);
            }
        }
        State::Malformed(reason) => {
            cx.shape.checked = true;
            cx.shape.violated = true;
            cx.fail(
                shape_rule,
                at(Some(id)),
                format!("XMP packet cannot be parsed: {reason}"),
            );
        }
        State::Parsed(shape) => {
            if let Some(header) = shape.packet.header() {
                if header.bytes.is_some() {
                    cx.fail(
                        bytes_rule,
                        at(Some(id)),
                        "attribute bytes in the XMP packet header",
                    );
                }
                if header.encoding.is_some() {
                    cx.fail(
                        encoding_rule,
                        at(Some(id)),
                        "attribute encoding in the XMP packet header",
                    );
                }
            }
            cx.shape.checked = true;
            if let Some(first) = shape.violations.first() {
                cx.shape.violated = true;
                let what = match first.fault {
                    Fault::RdfCount => "not exactly one rdf:RDF",
                    Fault::TypedNode => "element of rdf:RDF is not rdf:Description",
                    Fault::Text => "text directly in rdf:RDF or in the top rdf:Description",
                    Fault::Repeated => "property or field given more than once",
                    Fault::About => "different non-empty rdf:about of the top rdf:Description",
                };
                let place = ifpdf_conform::Place {
                    object: Some(id),
                    span: Some(first.at.clone()),
                    ..Default::default()
                };
                cx.fail(
                    shape_rule,
                    place,
                    format!(
                        "RDF kind of the XMP packet: {what} (violations of the kind: {})",
                        shape.violations.len()
                    ),
                );
            }
        }
    }
}

/// Row 44: the catalog metadata stream (by the dictionary), the catalog packet, parts 2/3 — the
/// packets of the other metadata streams from the traversal of the reachable.
pub(super) fn objects(cx: &mut Ctx<'_>) {
    let one = cx.number == 1;
    let catalog = catalog(cx);
    let stream_rule = if one { "6.7.2-1" } else { "6.6.2.1-1" };
    match &catalog.stream {
        // A broken `/Metadata` object is not 'no stream': the rule was not decided (`File`).
        None if let Some(State::Stopped(stop)) = &catalog.state => {
            cx.unchecked(stream_rule, stop.reason.clone(), stop.cause);
        }
        None => cx.fail(
            stream_rule,
            at_key(None, "Metadata"),
            "no /Metadata stream in the catalog",
        ),
        Some((id, dict)) => {
            let kind = cx.value(dict, b"Type", &[stream_rule]);
            let kind = kind.as_ref().and_then(Got::name).map(<[u8]>::to_vec);
            let subtype = cx.value(dict, b"Subtype", &[stream_rule]);
            let subtype = subtype.as_ref().and_then(Got::name).map(<[u8]>::to_vec);
            if kind.as_deref() != Some(b"Metadata") || subtype.as_deref() != Some(b"XML") {
                let show = |name: Option<Vec<u8>>| {
                    name.map_or("none".into(), |name| {
                        String::from_utf8_lossy(&name).into_owned()
                    })
                };
                cx.fail(
                    stream_rule,
                    at(Some(*id)),
                    format!(
                        "/Metadata stream of the catalog: /Type {}, /Subtype {} (Metadata, XML needed)",
                        show(kind),
                        show(subtype)
                    ),
                );
            }
            if one && !matches!(dict.get(b"Filter"), None | Some(Object::Null)) {
                cx.fail(
                    "6.7.2-2",
                    at_key(Some(*id), "Filter"),
                    "/Filter in the /Metadata stream of the catalog",
                );
            }
        }
    }
    let catalog_id = catalog.stream.as_ref().map(|(id, _)| *id);
    match (&catalog.state, catalog_id) {
        (Some(state), Some(id)) => {
            check_packet(cx, id, state);
            let index = schemas::Layered::new(&catalog.index, Index::default());
            schemas::check(cx, id, state, catalog.bytes.as_deref(), &index);
            properties::check(cx, id, state, catalog.bytes.as_deref(), &index);
        }
        (Some(State::Stopped(stop)), None) => {
            for rule in packet_rules(one).into_iter().chain([ENCODING]) {
                cx.unchecked(rule, stop.reason.clone(), stop.cause);
            }
            schemas::unchecked(cx, &stop.reason, stop.cause);
            properties::unchecked(cx, &stop.reason, stop.cause);
        }
        _ => {}
    }
    if one {
        // Part 1: clauses 6.7.2–6.7.11 are about document-level metadata (Cor.2, 6.7.1; T31).
        return;
    }
    let rules: Vec<&str> = packet_rules(one).into_iter().chain([ENCODING]).collect();
    let streams: Vec<ObjId> = cx
        .found
        .metadata
        .iter()
        .copied()
        .filter(|id| Some(*id) != catalog_id)
        .collect();
    for id in streams {
        if cx.stopped() {
            return;
        }
        let Some(got) = cx.load(id, &rules) else {
            continue;
        };
        let Some(stream) = got.stream() else {
            continue;
        };
        let (state, bytes) = read(cx, id, stream);
        check_packet(cx, id, &state);
        // The stream index over the catalog one (T40).
        let index = schemas::Layered::new(&catalog.index, Index::of(Some(&state), &cx.cancel));
        schemas::check(cx, id, &state, bytes.as_deref(), &index);
        properties::check(cx, id, &state, bytes.as_deref(), &index);
    }
    if let Some((reason, cause)) = cx.found.cut.clone() {
        for rule in rules {
            cx.unchecked(rule, reason.clone(), cause);
        }
        schemas::unchecked(cx, &reason, cause);
        properties::unchecked(cx, &reason, cause);
    }
}

/// Rows 46 and 47 by the catalog packet.
pub(super) fn document(cx: &mut Ctx<'_>) {
    let one = cx.number == 1;
    let catalog = catalog(cx);
    let id = catalog.stream.as_ref().map(|(id, _)| *id);
    let packet = match &catalog.state {
        None | Some(State::Malformed(_)) => None,
        Some(State::Stopped(stop)) => {
            for rule in document_rules(one) {
                cx.unchecked(rule, stop.reason.clone(), stop.cause);
            }
            return;
        }
        Some(State::Parsed(shape)) if shape.packet.truncated() => {
            for rule in document_rules(one) {
                cx.unchecked(
                    rule,
                    format!(
                        "XMP packet model cut off deeper than {}",
                        ifpdf_xmp::XMP_DEPTH
                    ),
                    Cause::Engine,
                );
            }
            return;
        }
        Some(State::Parsed(shape)) => Some(&shape.packet),
    };
    pdfaid(cx, id, packet);
    info(cx, packet);
}

/// An integer per ISO 16684-1, 8.2.1.3: decimal digits with an optional sign.
pub(crate) fn integer(text: &str) -> Option<i64> {
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.strip_prefix('+').unwrap_or(text).parse().ok()
}

/// Row 47 (T35).
fn pdfaid(cx: &mut Ctx<'_>, id: Option<ObjId>, packet: Option<&Packet>) {
    let one = cx.number == 1;
    let (any_rule, part_rule, level_rule) = if one {
        ("6.7.11-1", "6.7.11-2", "6.7.11-3")
    } else {
        ("6.6.4-1", "6.6.4-2", "6.6.4-3")
    };
    let place = at_key(id, "Metadata");
    let Some(packet) = packet else {
        cx.fail(
            any_rule,
            place,
            "no XMP packet in the catalog: no pdfaid claim",
        );
        return;
    };
    let properties: Vec<_> = packet
        .properties()
        .iter()
        .filter(|property| property.uri == PDFAID)
        .collect();
    if properties.is_empty() {
        cx.fail(
            any_rule,
            place,
            "no pdfaid properties in the XMP packet of the catalog",
        );
        return;
    }
    let named = |name: &str| -> Vec<&Value> {
        properties
            .iter()
            .filter(|property| property.name == name)
            .map(|property| &property.value)
            .collect()
    };
    let number = i64::from(cx.number);
    let part = named("part");
    let part_fault = match part.as_slice() {
        [] => Some("no pdfaid:part".to_owned()),
        [Value::Text(text)] if integer(text) == Some(number) => None,
        [Value::Text(text)] => Some(format!("pdfaid:part '{text}' is not {number}")),
        [_] => Some("pdfaid:part is not a simple value".to_owned()),
        _ => Some(format!("pdfaid:part repeated ({} times)", part.len())),
    };
    if let Some(text) = part_fault {
        cx.fail(part_rule, place.clone(), text);
    }
    // Level A accepts only `A`; level U accepts `U` or `A` (an A file meets U).
    let levels: &[&str] = match cx.level {
        Conformance::A => &["A"],
        Conformance::U => &["U", "A"],
        Conformance::B if one => &["A", "B"],
        Conformance::B => &["A", "B", "U"],
    };
    let level = named("conformance");
    let level_fault = match level.as_slice() {
        [] => Some("no pdfaid:conformance".to_owned()),
        [Value::Text(text)] if levels.contains(&text.as_str()) => None,
        [Value::Text(text)] => Some(format!(
            "pdfaid:conformance '{text}' is not {}",
            levels.join(", ")
        )),
        [_] => Some("pdfaid:conformance is not a simple value".to_owned()),
        _ => Some(format!(
            "pdfaid:conformance repeated ({} times)",
            level.len()
        )),
    };
    if let Some(text) = level_fault {
        cx.fail(level_rule, place.clone(), text);
    }
    let prefixes: &[(&str, &str)] = if one {
        &[
            ("part", "6.7.11-4"),
            ("conformance", "6.7.11-5"),
            ("amd", "6.7.11-6"),
        ]
    } else {
        &[
            ("part", "6.6.4-4"),
            ("conformance", "6.6.4-5"),
            ("amd", "6.6.4-6"),
            ("corr", "6.6.4-7"),
        ]
    };
    for (name, rule) in prefixes {
        let wrong: Vec<String> = properties
            .iter()
            .filter(|property| property.name == *name && property.prefix != "pdfaid")
            .map(|property| property.prefix.clone())
            .collect();
        if let Some(prefix) = wrong.first() {
            cx.fail(
                rule,
                place.clone(),
                format!("pdfaid property {name} with prefix '{prefix}', not pdfaid"),
            );
        }
    }
}

/// The `/Info` text string for ISO 19005 (ISO 32000-1, 7.9.2.2): `FE FF` — UTF-16BE, otherwise
/// bytewise PDFDocEncoding; the mark `EF BB BF` (UTF-8 — only ISO 32000-2) — PDFDocEncoding too.
fn info_text(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFE, 0xFF]) {
        return ifpdf_info::text(bytes);
    }
    bytes
        .iter()
        .map(|byte| ifpdf_info::text(std::slice::from_ref(byte)))
        .collect()
}

/// The `/Info` keys, the XMP properties and the part 1 rule (ISO 19005-2, Table 7; part 1 — Table 2
/// of Cor.2).
const INFO: [(&str, &str, &str, &str); 8] = [
    ("CreationDate", XMP, "CreateDate", "6.7.3-1"),
    ("Title", DC, "title", "6.7.3-2"),
    ("Author", DC, "creator", "6.7.3-3"),
    ("Subject", DC, "description", "6.7.3-4"),
    ("Keywords", PDF, "Keywords", "6.7.3-5"),
    ("Creator", XMP, "CreatorTool", "6.7.3-6"),
    ("Producer", PDF, "Producer", "6.7.3-7"),
    ("ModDate", XMP, "ModifyDate", "6.7.3-8"),
];

/// The value of a property as text by the `/Info` key: `dc:title`, `dc:description` — x-default;
/// `dc:creator` — part 1: an `rdf:Seq` of exactly one element, parts 2/3: the first element of
/// `rdf:Seq`.
fn property_text<'p>(value: &'p Value, key: &str, one: bool) -> Result<&'p str, String> {
    match (key, value) {
        ("Title" | "Subject", Value::Alt(items)) => items
            .iter()
            .find(|(lang, _)| lang.as_deref() == Some("x-default"))
            .and_then(|(_, value)| match value {
                Value::Text(text) => Some(text.as_str()),
                _ => None,
            })
            .ok_or_else(|| "no x-default text".to_owned()),
        ("Title" | "Subject", _) => Err("not rdf:Alt".into()),
        ("Author", Value::Seq(items)) => match (items.as_slice(), one) {
            ([Value::Text(text)], _) => Ok(text),
            ([Value::Text(text), ..], false) => Ok(text),
            ([], _) => Err("rdf:Seq is empty".into()),
            (_, true) if items.len() > 1 => Err(format!("rdf:Seq of {} elements", items.len())),
            _ => Err("rdf:Seq element is not text".into()),
        },
        ("Author", _) => Err("not rdf:Seq".into()),
        (_, Value::Text(text)) => Ok(text),
        _ => Err("not a simple value".into()),
    }
}

/// The comparison of an `/Info` key with the packet; a divergence — the text.
fn compare(key: &str, value: &Got<'_>, packet: Option<&Packet>, one: bool) -> Result<(), String> {
    let Some(bytes) = value.string() else {
        return Err("/Info value is not a string".into());
    };
    let text = info_text(bytes);
    let Some(packet) = packet else {
        return Err("no XMP packet in the catalog".into());
    };
    let Some(&(_, uri, name, _)) = INFO.iter().find(|(info_key, ..)| *info_key == key) else {
        return Ok(());
    };
    let Some(property) = packet.get(uri, name) else {
        return Err(format!("no XMP property {name}"));
    };
    let xmp = property_text(&property.value, key, one).map_err(|why| format!("{name}: {why}"))?;
    if matches!(key, "CreationDate" | "ModDate") {
        let mut pdf = Date::parse_pdf(text.as_bytes())
            .map_err(|_| format!("/Info date '{text}' cannot be parsed"))?;
        let date =
            Date::parse_xmp(xmp).map_err(|_| format!("XMP date '{xmp}' cannot be parsed"))?;
        if !one && pdf.zone.is_none() {
            // ISO 32000-1, 7.9.4: without a zone — GMT.
            pdf.zone = Some(0);
        }
        return if pdf.same(&date) {
            Ok(())
        } else {
            Err(format!("«{text}» ≠ {name} «{xmp}»"))
        };
    }
    if text == xmp {
        Ok(())
    } else {
        Err(format!("«{text}» ≠ {name} «{xmp}»"))
    }
}

/// Row 46 (T34): part 1 — the violations of 6.7.3; parts 2/3 — a note on the key.
fn info(cx: &mut Ctx<'_>, packet: Option<&Packet>) {
    let one = cx.number == 1;
    let Some(info) = cx.doc.info().cloned() else {
        return;
    };
    let info_id = cx
        .doc
        .store()
        .file()
        .and_then(|file| file.trailer().get(b"Info"))
        .and_then(|info| cx.end_of(info));
    for (key, _, _, rule) in INFO {
        let rules: &[&str] = if one { &[rule] } else { &[] };
        let Some(value) = cx.value(&info, key.as_bytes(), rules) else {
            continue;
        };
        let Err(why) = compare(key, &value, packet, one) else {
            continue;
        };
        if one {
            cx.fail(rule, at_key(info_id, key), format!("/Info /{key}: {why}"));
        } else {
            cx.out.note(INFO_MISMATCH, format!("/Info /{key}: {why}"));
        }
    }
}

/// The note `pdfa.rdf_shape`: the correctness of the packet is checked and there are no violations
/// — one per check.
pub(super) fn shape_note(cx: &mut Ctx<'_>) {
    if cx.shape.checked && !cx.shape.violated {
        cx.out.note(
            RDF_SHAPE,
            "correctness of the XMP packet is by its RDF kind, not by the RDF/XML grammar"
                .to_owned(),
        );
    }
}
