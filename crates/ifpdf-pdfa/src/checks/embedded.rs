//! Embedded files (row 48): part 1 — 6.1.11; part 2 — 6.8-2, -5; part 3 — 6.8-1…-4.
//!
//!
//! A file specification is a reachable dictionary with `/EF` (ISO 19005-3, 6.8; Annex E, E.2, Note
//! 2), recognized by place, and outside the places — by type; an embedded file is each stream of
//! the `/EF` dictionary, once per object. The dictionaries, the `/AF` arrays and the places are
//! gathered by the traversal of the reachable (`objects::reachable`).
//!
//! Nested PDF (part 2, 6.8-5): the stream is opened in memory and its claim is read: it does not
//! open or claims neither part 1 nor part 2 — a violation; with a claim of part 1 or 2 it is
//! checked by level B of that part (`checks/nested.rs`): `Conforms` — the rule holds, `Fails` — a
//! violation that names the rules of the nested file, `Undetermined` or deeper than `nested::DEPTH`
//! — "unchecked" (`Engine`). Nothing is written to disk.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_conform::Cause;
use ifpdf_cos::{Bytes, Dict, ErrorKind, ObjId, Object, Stream};
use ifpdf_model::Document;
use ifpdf_xmp::Value;

use super::nested::{OPENED as NESTED, Outcome, outcome};
use super::{Ctx, Got, at, at_key};
use crate::claim::{PDFAID, metadata_stream};

/// The row 48 rules of part `number`.
fn rules(number: u8) -> &'static [&'static str] {
    match number {
        1 => &["6.1.11-1"],
        2 => &["6.8-2", "6.8-5"],
        _ => &["6.8-1", "6.8-2", "6.8-3", "6.8-4"],
    }
}

pub(super) fn run(cx: &mut Ctx<'_>) {
    let number = cx.number;
    if number == 1 {
        let catalog = cx.doc.catalog().clone();
        let names = cx.value(&catalog, b"Names", &["6.1.11-2"]);
        if let Some(names) = names.as_ref().and_then(Got::dict)
            && !matches!(names.get(b"EmbeddedFiles"), None | Some(Object::Null))
        {
            cx.fail(
                "6.1.11-2",
                at_key(None, "EmbeddedFiles"),
                "/EmbeddedFiles in the /Names dictionary of the catalog",
            );
        }
    }
    let specs = std::mem::take(&mut cx.found.specs);
    let mut streams = BTreeSet::new();
    // The recognition results by object number: a shared `/EF` of many specifications is looked at
    // once; an `/EF` dictionary by reference — also once (its streams are already in `streams`).
    let mut kinds = Kinds::default();
    let mut ef_seen = BTreeSet::new();
    for spec in &specs {
        if cx.stopped() {
            break;
        }
        match recognized(cx, spec, &mut kinds) {
            Some(true) => {}
            Some(false) => continue,
            // The step budget ran out: the row 48 rules are already 'unchecked'.
            None => break,
        }
        let place = at(spec.id.or(Some(spec.owner)));
        if number == 1 {
            cx.fail("6.1.11-1", place, "file specification with /EF");
            continue;
        }
        let present = |key: &[u8]| !matches!(spec.dict.get(key), None | Some(Object::Null));
        if !present(b"F") || !present(b"UF") {
            cx.fail(
                "6.8-2",
                place.clone(),
                "embedded file specification has no /F or /UF",
            );
        }
        if number == 3 {
            let relationship = cx.value(&spec.dict, b"AFRelationship", &["6.8-3"]);
            if relationship.as_ref().and_then(Got::name).is_none() {
                cx.fail(
                    "6.8-3",
                    place.clone(),
                    "embedded file specification has no /AFRelationship (name)",
                );
            }
            let associated =
                spec.direct_af || spec.id.is_some_and(|id| cx.found.associated.contains(&id));
            if !associated {
                cx.fail(
                    "6.8-4",
                    place.clone(),
                    "embedded file specification is not an element of the /AF array",
                );
            }
        }
        let Some((_, ef)) = spec
            .dict
            .get(b"EF")
            .and_then(|ef| cx.fresh(ef, &mut ef_seen, rules(number)))
            .filter(|(_, ef)| ef.is_set())
        else {
            continue;
        };
        if !cx.charge(&ef, rules(number), "/EF dictionaries") {
            break;
        }
        let Some(ef) = ef.dict().cloned() else {
            continue;
        };
        for (_, value) in ef.iter() {
            let Some((Some(id), got)) = cx.fresh(value, &mut streams, rules(number)) else {
                continue;
            };
            let Some(stream) = got.stream() else {
                continue;
            };
            if number == 3 {
                mime(cx, id, stream, &spec.dict);
            } else {
                nested(cx, id, stream);
            }
        }
    }
    cx.found.specs = specs;
    if let Some((reason, cause)) = cx.found.cut.clone() {
        for rule in rules(number) {
            cx.unchecked(rule, reason.clone(), cause);
        }
    }
}

/// The recognition results: an `/EF` dictionary by reference — whether it has a stream; an `/EF`
/// value — whether it is a stream.
#[derive(Default)]
struct Kinds {
    ef: BTreeMap<ObjId, bool>,
    values: BTreeMap<ObjId, bool>,
}

/// Whether a dictionary with `/EF` is a specification (T33): the place outranks the type. At a
/// place — a value of the `/EmbeddedFiles` tree (ISO 32000-1, Table 31), the `/FS` of a
/// `FileAttachment` annotation (Table 184), in part 3 — an element of an `/AF` array (ISO 19005-3,
/// Annex E) — with any `/Type`. Outside the places — by type (Table 44): `/Type /Filespec` — yes,
/// another `/Type` — no; without `/Type` — if `/EF` is a dictionary and at least one of its values
/// is a stream. The loads are charged to the step budget; the result by `/EF` value goes into
/// `kinds`. The budget ran out — `None` (the row 48 rules 'unchecked').
fn recognized(cx: &mut Ctx<'_>, spec: &super::Spec, kinds: &mut Kinds) -> Option<bool> {
    let number = cx.number;
    let placed = spec.placed
        || spec.id.is_some_and(|id| cx.found.placed.contains(&id))
        || (number == 3
            && (spec.direct_af || spec.id.is_some_and(|id| cx.found.associated.contains(&id))));
    if placed {
        return Some(true);
    }
    if let Some(kind) = cx.value(&spec.dict, b"Type", rules(number)) {
        return Some(kind.name() == Some(b"Filespec".as_slice()));
    }
    // By the reference as written: a verdict about its end, kept to read each once.
    let shared = spec.dict.get(b"EF").and_then(Object::as_ref_id);
    if let Some(id) = shared
        && let Some(known) = kinds.ef.get(&id)
    {
        return Some(*known);
    }
    let Some(ef) = cx.value(&spec.dict, b"EF", rules(number)) else {
        return Some(false);
    };
    if !cx.charge(&ef, rules(number), "/EF dictionaries") {
        return None;
    }
    let Some(ef) = ef.dict().cloned() else {
        return Some(false);
    };
    let found = has_stream(cx, &ef, &mut kinds.values)?;
    if let Some(id) = shared {
        kinds.ef.insert(id, found);
    }
    Some(found)
}

/// Whether there is a stream among the values of the `/EF` dictionary; the loads are charged to the
/// budget, the result by number goes into `kinds`. The budget ran out — `None`.
fn has_stream(cx: &mut Ctx<'_>, ef: &Dict, kinds: &mut BTreeMap<ObjId, bool>) -> Option<bool> {
    let number = cx.number;
    for (_, value) in ef.iter() {
        let Object::Ref(id) = value else {
            continue;
        };
        let stream = match kinds.get(id) {
            Some(known) => *known,
            None => {
                let stream = match cx.load(*id, rules(number)) {
                    Some(got) => {
                        if !cx.charge(&got, rules(number), "/EF values") {
                            return None;
                        }
                        got.stream().is_some()
                    }
                    None => false,
                };
                kinds.insert(*id, stream);
                stream
            }
        };
        if stream {
            return Some(true);
        }
    }
    Some(false)
}

/// A MIME token character (RFC 2045, 5.1): US-ASCII, not a space, not a control character, not
/// tspecials.
fn token(part: &[u8]) -> bool {
    !part.is_empty()
        && part
            .iter()
            .all(|&byte| byte.is_ascii_graphic() && !b"()<>@,;:\\\"/[]?=".contains(&byte))
}

/// The form `type/subtype` (RFC 2045, 5.1).
fn mime_type(name: &[u8]) -> bool {
    let mut parts = name.splitn(2, |&byte| byte == b'/');
    match (parts.next(), parts.next()) {
        (Some(kind), Some(sub)) => token(kind) && token(sub),
        _ => false,
    }
}

/// 6.8-1 (part 3): the MIME is the `/Subtype` of the embedded file stream, if absent — the
/// `/Subtype` of the specification (T33: a typo in E.1).
fn mime(cx: &mut Ctx<'_>, id: ObjId, stream: &Stream, spec: &Dict) {
    let own = cx.value(&stream.dict, b"Subtype", &["6.8-1"]);
    let own = own.as_ref().and_then(Got::name).map(<[u8]>::to_vec);
    let subtype = match own {
        Some(name) => Some(name),
        None => {
            let fallback = cx.value(spec, b"Subtype", &["6.8-1"]);
            fallback.as_ref().and_then(Got::name).map(<[u8]>::to_vec)
        }
    };
    match subtype {
        None => cx.fail(
            "6.8-1",
            at(Some(id)),
            "embedded file has no /Subtype (MIME)",
        ),
        Some(name) if !mime_type(&name) => cx.fail(
            "6.8-1",
            at_key(Some(id), "Subtype"),
            format!(
                "/Subtype '{}' is not a MIME type/subtype",
                String::from_utf8_lossy(&name)
            ),
        ),
        Some(_) => {}
    }
}

/// 6.8-5 (part 2): the embedded file is PDF/A-1 or PDF/A-2 (T19).
fn nested(cx: &mut Ctx<'_>, id: ObjId, stream: &Stream) {
    const RULE: &str = "6.8-5";
    let later = "the nested PDF/A is not checked";
    if cx.nest.opened.load(std::sync::atomic::Ordering::Relaxed) >= NESTED {
        cx.unchecked(
            RULE,
            format!("more than {NESTED} nested PDFs in one check; {later}"),
            Cause::Engine,
        );
        return;
    }
    // The caps of the nested file come from the limits the outer file is opened with, from those of
    // the call and from what the nested checks have left (T137).
    let mut limits = *cx.doc.store().limits();
    limits.file_bytes = limits
        .file_bytes
        .min(usize::try_from(cx.nest.limits.ceiling.bytes).unwrap_or(usize::MAX));
    let bytes = match cx.unpack(id, stream, limits.file_bytes) {
        Ok(bytes) => bytes,
        Err(stop) => {
            cx.unchecked(RULE, stop.reason, stop.cause);
            return;
        }
    };
    if !cx.nest.open() {
        cx.unchecked(
            RULE,
            format!("more than {NESTED} nested PDFs in one check; {later}"),
            Cause::Engine,
        );
        return;
    }
    if cx.stopped() {
        return;
    }
    let (steps, decoded) = super::nested::left(cx);
    limits.structural = limits.structural.min(decoded);
    limits.open_items = limits
        .open_items
        .min(usize::try_from(steps).unwrap_or(usize::MAX));
    let doc = match Document::open(Bytes::from(bytes), &limits) {
        Ok(doc) => doc,
        Err(error) if matches!(error.kind, ErrorKind::Limit | ErrorKind::Unsupported) => {
            cx.unchecked(
                RULE,
                format!("embedded file {}: {}; {later}", id.num, error.kind.code()),
                Cause::Engine,
            );
            return;
        }
        Err(error) => {
            cx.fail(
                RULE,
                at(Some(id)),
                format!(
                    "embedded file does not open as a PDF ({}): not PDF/A-1 and not PDF/A-2",
                    error.kind.code()
                ),
            );
            return;
        }
    };
    let Some((_, metadata)) = metadata_stream(&doc) else {
        cx.fail(
            RULE,
            at(Some(id)),
            "embedded PDF has no /Metadata stream with a PDF/A-1 or PDF/A-2 claim",
        );
        return;
    };
    let mut packet = Vec::new();
    let budget = ifpdf_xmp::XMP_BUDGET.min(cx.work.left());
    let decoded = doc.decode(&metadata, budget, &mut cx.work, |block| {
        packet.extend_from_slice(block);
    });
    match decoded {
        Ok(decoded) if decoded.image.is_none() => {}
        Ok(_) => {
            cx.unchecked(
                RULE,
                "packet of the embedded PDF: image filter",
                Cause::File,
            );
            return;
        }
        Err(error) if error.kind == ErrorKind::Limit => {
            cx.unchecked(
                RULE,
                format!("packet of the embedded PDF: over the decompression budget; {later}"),
                Cause::Engine,
            );
            return;
        }
        Err(error) => {
            cx.unchecked(
                RULE,
                format!(
                    "packet of the embedded PDF cannot be decompressed ({})",
                    error.kind.code()
                ),
                Cause::File,
            );
            return;
        }
    }
    let packet = match ifpdf_xmp::parse(&packet) {
        Ok(packet) => packet,
        Err(error) if error.kind == ErrorKind::Limit => {
            cx.unchecked(
                RULE,
                format!("packet of the embedded PDF: {}", error.message),
                Cause::Engine,
            );
            return;
        }
        Err(error) => {
            cx.unchecked(
                RULE,
                format!(
                    "packet of the embedded PDF cannot be parsed: {}",
                    error.message
                ),
                Cause::File,
            );
            return;
        }
    };
    let part = match packet.get(PDFAID, "part").map(|property| &property.value) {
        Some(Value::Text(text)) => super::xmp::integer(text),
        _ => None,
    };
    let Some(part @ (1 | 2)) = part else {
        cx.fail(
            RULE,
            at(Some(id)),
            "the nested PDF has no claim pdfaid:part 1 or 2",
        );
        return;
    };
    if cx.nest.too_deep() {
        cx.unchecked(
            RULE,
            format!(
                "nested PDF {} lies deeper than {} levels; {later}",
                id.num,
                super::nested::DEPTH
            ),
            Cause::Engine,
        );
        return;
    }
    let number = u8::try_from(part).unwrap_or(2);
    match super::nested::check(cx, &doc, number).as_ref().map(outcome) {
        Ok(Outcome::Conforms) => {}
        Ok(Outcome::Fails(rules)) => cx.fail(
            RULE,
            at(Some(id)),
            format!("nested PDF claims PDF/A-{part} and violates it: {rules}"),
        ),
        Ok(Outcome::Undetermined(reason)) => cx.unchecked(
            RULE,
            format!(
                "nested PDF {} with a PDF/A-{part} claim is not decided ({reason})",
                id.num
            ),
            Cause::Engine,
        ),
        Err(error) => cx.unchecked(
            RULE,
            format!("nested PDF {}: {}; {later}", id.num, error.code),
            Cause::Engine,
        ),
    }
}
