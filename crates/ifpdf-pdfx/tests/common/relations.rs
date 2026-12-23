//! The PDF/X guard relations after `Guard::save`: one function for the tests (`tests/guard.rs`) and
//! the stand (`examples/guard_stand.rs`, via `#[path]`). Each relation is computed by a second path
//! — from the input, the write without the guard and the output, not from the `keep.rs` code.
//!
#![allow(dead_code)]

use std::collections::BTreeSet;

use ifpdf_conform::{Claim, Date, Edit, Level, Limits, Note, Options, Report, RuleSet, Strength};
use ifpdf_cos::Entry;
use ifpdf_model::filter::Work;
use ifpdf_model::{Body, Bytes, Document, ObjId, Object};
use ifpdf_pdfx::{SET, X4, X4p, X5g, X5n, X5pg};
use ifpdf_xmp::{Encoding, Packet, Property, Value};

const XMP: &str = "http://ns.adobe.com/xap/1.0/";
const PDFXID: &str = "http://www.npes.org/pdfx/ns/id/";
const MIRROR: &str = "http://ns.adobe.com/pdfx/1.3/";

/// A guard run: the input, the write without the guard (the same parameters, before `Guard::save`),
/// the output, the maintenance date, the edit kind (`None` — no edits), the removed claims and
/// warnings.
pub struct Run<'a> {
    pub input: &'a [u8],
    pub reference: &'a [u8],
    pub output: &'a [u8],
    pub date: &'a Date,
    pub edit: Option<Edit>,
    pub dropped: &'a [Claim],
    pub warnings: &'a [Note],
}

/// What is maintained with claims `claims` and edit `edit` (T31, by part; the union).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Columns {
    pub mod_date: bool,
    pub modify_date: bool,
    pub metadata_date: bool,
}

pub fn columns(claims: &[Claim], edit: Option<Edit>) -> Columns {
    let mut out = Columns::default();
    let Some(edit) = edit else { return out };
    for claim in claims {
        let x4 = [&X4, &X4p, &X5g, &X5pg, &X5n].contains(&claim.part);
        let content = !x4 || edit == Edit::Content;
        out.mod_date |= content;
        out.modify_date |= content;
        out.metadata_date = true;
    }
    out
}

pub fn open(bytes: &[u8]) -> Result<Document, String> {
    Document::open(Bytes::from(bytes.to_vec()), &ifpdf_model::Limits::default())
        .map_err(|error| format!("не открывается: {error}"))
}

/// The decompressed bytes and parse of the catalog `/Metadata` packet; none — `None`.
pub fn packet(doc: &Document) -> Result<Option<(Vec<u8>, Packet)>, String> {
    let Some(id) = doc.catalog().get(b"Metadata").and_then(Object::as_ref_id) else {
        return Ok(None);
    };
    let parsed = doc.get(id).map_err(|error| error.to_string())?;
    let Some(Body::Stream(stream)) = parsed.as_deref().map(|parsed| &parsed.body) else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    let mut work = Work::new(ifpdf_xmp::XMP_BUDGET);
    doc.decode(stream, ifpdf_xmp::XMP_BUDGET, &mut work, |block| {
        bytes.extend_from_slice(block)
    })
    .map_err(|error| error.to_string())?;
    let packet = ifpdf_xmp::parse(&bytes).map_err(|error| error.message)?;
    Ok(Some((bytes, packet)))
}

/// The value of an `/Info` key with dereferencing.
fn info_value(doc: &Document, key: &[u8]) -> Option<Object> {
    match doc.info()?.get(key)? {
        Object::Ref(id) => match doc.get(*id).ok()??.body.clone() {
            Body::Object(object) => Some(object),
            Body::Stream(_) => None,
        },
        other => Some(other.clone()),
    }
}

fn nonempty_str(object: Option<&Object>) -> bool {
    matches!(object, Some(Object::Str(text)) if !text.is_empty())
}

fn encode(text: &str, encoding: Encoding) -> Vec<u8> {
    match encoding {
        Encoding::Utf8 => text.as_bytes().to_vec(),
        Encoding::Utf16Be => text.encode_utf16().flat_map(u16::to_be_bytes).collect(),
        Encoding::Utf16Le => text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
    }
}

/// The maintained XMP date: a property of the column with a non-empty plain text.
fn maintained(property: &Property, columns: Columns) -> bool {
    let wanted = property.uri == XMP
        && match property.name.as_str() {
            "ModifyDate" => columns.modify_date,
            "MetadataDate" => columns.metadata_date,
            _ => false,
        };
    wanted && matches!(&property.value, Value::Text(text) if !text.is_empty())
}

/// The properties that `drop_claim` of claim `claim` removes (T35, by value).
fn doomed<'p>(packet: &'p Packet, claim: &Claim) -> Vec<&'p Property> {
    let claimed = |property: &Property| {
        property.name == "GTS_PDFXVersion"
            && matches!(&property.value, Value::Text(text) if *text == claim.value)
    };
    let mirror = packet
        .properties()
        .iter()
        .any(|property| property.uri == MIRROR && claimed(property));
    packet
        .properties()
        .iter()
        .filter(|property| {
            ((property.uri == PDFXID || property.uri == MIRROR) && claimed(property))
                || (mirror && property.uri == MIRROR && property.name == "GTS_PDFXConformance")
        })
        .collect()
}

/// Broken by T34: new rules with `error` and new `unchecked` of strength `Shall`.
pub fn broken(before: &Report, after: &Report) -> BTreeSet<&'static str> {
    let rules = SET.rules();
    let errors = |report: &Report| -> BTreeSet<&'static str> {
        report
            .findings
            .iter()
            .filter(|finding| finding.level == Level::Error)
            .map(|finding| finding.rule)
            .collect()
    };
    let failed = errors(before);
    let unchecked: BTreeSet<&str> = before.unchecked.iter().map(|u| u.rule).collect();
    let mut out: BTreeSet<&'static str> = errors(after).difference(&failed).copied().collect();
    for rule in after.unchecked.iter().map(|u| u.rule) {
        let shall = rules
            .iter()
            .any(|known| known.id == rule && known.strength == Strength::Shall);
        if shall && !unchecked.contains(rule) && !failed.contains(rule) {
            out.insert(rule);
        }
    }
    out
}

fn report(doc: &Document, claim: &Claim) -> Result<Report, String> {
    let options = Options {
        part: Some(claim.part),
        limits: Limits::default(),
    };
    ifpdf_conform::check(doc, &SET, &options).map_err(|error| error.to_string())
}

fn same_claim(a: &Claim, b: &Claim) -> bool {
    a.part == b.part && a.carrier == b.carrier
}

/// The object numbers that (5) does not compare: `/Info`, the `/Metadata` streams (of the catalog
/// and `/Type /Metadata`), `/Type /XRef`, `/Type /ObjStm`.
fn skipped(doc: &Document, num: u32, id: ObjId) -> bool {
    let trailer = doc.store().trailer();
    let info = trailer.get(b"Info").and_then(Object::as_ref_id);
    let metadata = doc.catalog().get(b"Metadata").and_then(Object::as_ref_id);
    if info.is_some_and(|info| info.num == num) || metadata.is_some_and(|m| m.num == num) {
        return true;
    }
    match doc
        .get(id)
        .ok()
        .flatten()
        .as_deref()
        .map(|parsed| &parsed.body)
    {
        Some(Body::Stream(stream)) => matches!(
            stream.dict.get(b"Type"),
            Some(Object::Name(name)) if [&b"XRef"[..], b"ObjStm", b"Metadata"].contains(&name.as_bytes())
        ),
        _ => false,
    }
}

/// Violated relations (1)/(1′)–(5); empty means all hold.
pub fn relations(run: &Run<'_>) -> Vec<String> {
    match check(run) {
        Ok(violated) => violated,
        Err(error) => vec![format!("relations run: {error}")],
    }
}

fn check(run: &Run<'_>) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let input = open(run.input)?;
    let output = open(run.output)?;
    let reference = open(run.reference)?;
    let limits = Limits::default();
    let claims_in = SET
        .identify(&input, &limits)
        .map_err(|error| error.to_string())?
        .claims;
    let claims_out = SET
        .identify(&output, &limits)
        .map_err(|error| error.to_string())?
        .claims;
    // (1), (1′): the removed claim is broken in the record without the guard (T34), its rules are
    // in the text of `conform.dropped`; the remaining claims have nothing broken. By the output:
    // the record without the guard is not maintained, while the guard checks after maintenance
    // (case 4).
    for claim in run.dropped {
        if !claims_in.iter().any(|known| same_claim(known, claim)) {
            out.push(format!(
                "(1′) removed claim {} that is not in the input",
                claim.part.name
            ));
        }
    }
    for claim in &claims_in {
        let gone = run.dropped.iter().any(|dropped| same_claim(dropped, claim));
        let left = claims_out.iter().any(|known| same_claim(known, claim));
        if gone {
            if left {
                out.push(format!(
                    "(1′) claim {} is removed but remains",
                    claim.part.name
                ));
            }
            let notes: Vec<&Note> = run
                .warnings
                .iter()
                .filter(|note| {
                    note.code == "conform.dropped" && note.text.contains(claim.part.name)
                })
                .collect();
            if notes.is_empty() {
                out.push(format!("(1′) no conform.dropped for {}", claim.part.name));
            }
            let rules = broken(&report(&input, claim)?, &report(&reference, claim)?);
            if rules.is_empty() {
                out.push(format!(
                    "(1′) claim {} is removed, but it is not broken in the record without the guard",
                    claim.part.name
                ));
            }
            for rule in rules {
                if !notes.iter().any(|note| note.text.contains(rule)) {
                    out.push(format!(
                        "(1′) {rule} of the claim {} is not in conform.dropped",
                        claim.part.name
                    ));
                }
            }
            continue;
        }
        if !left {
            out.push(format!("(1) claim {} is lost", claim.part.name));
        }
        let broken = broken(&report(&input, claim)?, &report(&output, claim)?);
        if !broken.is_empty() {
            out.push(format!("(1) {}: broken {broken:?}", claim.part.name));
        }
    }
    // (2) `/Info` dates.
    let columns = columns(&claims_in, run.edit);
    let stamp = run.date.pdf().map_err(|error| error.to_string())?;
    let before = info_value(&input, b"ModDate");
    let raw = |doc: &Document| doc.info().and_then(|info| info.get(b"ModDate").cloned());
    if columns.mod_date && nonempty_str(before.as_ref()) {
        if raw(&output) != Some(Object::Str(stamp)) {
            out.push(format!("(2) /Info ModDate = {:?}, ждали d", raw(&output)));
        }
    } else if raw(&output) != raw(&input) {
        out.push(format!("(2) /Info ModDate изменён: {:?}", raw(&output)));
    }
    let created = |doc: &Document| {
        doc.info()
            .and_then(|info| info.get(b"CreationDate").cloned())
    };
    if created(&output) != created(&input) {
        out.push("(2) /Info CreationDate изменён".to_string());
    }
    // (2) XMP dates and (4) bytes of the packet.
    if let Some((bytes, before_packet)) = packet(&input)? {
        let Some((after_bytes, after)) = packet(&output)? else {
            out.push("(4) the output has no packet".to_string());
            return Ok(out);
        };
        let xmp = run.date.xmp().map_err(|error| error.to_string())?;
        let mut edits: Vec<(std::ops::Range<usize>, Vec<u8>)> = Vec::new();
        for property in before_packet.properties() {
            if maintained(property, columns) {
                edits.push((
                    property.span.clone(),
                    encode(&xmp, before_packet.encoding()),
                ));
            }
        }
        for claim in run.dropped {
            for property in doomed(&before_packet, claim) {
                edits.push((property.whole.clone(), Vec::new()));
            }
        }
        edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
        let mut expected = bytes.clone();
        for (range, with) in edits {
            expected.splice(range, with);
        }
        if expected != after_bytes {
            out.push("(4) the bytes of the XMP packet differ from the expected ones".to_string());
        }
        for name in ["CreateDate", "ModifyDate", "MetadataDate"] {
            let of = |packet: &Packet| -> Vec<Property> {
                packet
                    .properties()
                    .iter()
                    .filter(|property| property.uri == XMP && property.name == name)
                    .cloned()
                    .collect()
            };
            let (was, now) = (of(&before_packet), of(&after));
            if was.len() != now.len() {
                out.push(format!("(2) xmp:{name}: the number of occurrences changed"));
                continue;
            }
            for (was, now) in was.iter().zip(&now) {
                if maintained(was, columns) {
                    let same = match &now.value {
                        Value::Text(text) => Date::parse_xmp(text)
                            .map(|date| date.same(run.date))
                            .unwrap_or(false),
                        _ => false,
                    };
                    if !same {
                        out.push(format!("(2) xmp:{name} = {:?}, expected d", now.value));
                    }
                } else if was.value != now.value {
                    out.push(format!("(2) xmp:{name} изменено: {:?}", now.value));
                }
            }
        }
    }
    // (3) `/ID`.
    let id = |doc: &Document| -> Option<(Vec<u8>, Vec<u8>)> {
        match doc.store().trailer().get(b"ID")? {
            Object::Array(items) => match items.as_slice() {
                [Object::Str(first), Object::Str(second)] => Some((first.clone(), second.clone())),
                _ => None,
            },
            _ => None,
        }
    };
    match (id(&input), id(&output)) {
        (Some((first, second)), Some((first_out, second_out))) => {
            if !first.is_empty() && first != first_out {
                out.push("(3) первая часть /ID изменилась".to_string());
            }
            if run.edit.is_some() && second == second_out {
                out.push("(3) вторая часть /ID не изменилась при правке".to_string());
            }
        }
        (Some(_), None) => out.push("(3) у выхода нет /ID".to_string()),
        _ => {}
    }
    // (5) other objects: the bytes of the record without the guard.
    let (Some(file_ref), Some(file_out)) = (reference.store().file(), output.store().file()) else {
        return Err("the record has no source".to_string());
    };
    let ids = |file: &ifpdf_cos::File| -> BTreeSet<(u32, u16)> {
        file.index()
            .entries
            .iter()
            .filter_map(|(num, entry)| match entry {
                Entry::Direct { r#gen, .. } => Some((*num, *r#gen)),
                Entry::Packed { .. } => Some((*num, 0)),
                _ => None,
            })
            .collect()
    };
    let (ref_ids, out_ids) = (ids(file_ref), ids(file_out));
    for &(num, generation) in ref_ids.union(&out_ids) {
        let id = ObjId::new(num, generation);
        if skipped(&reference, num, id) || skipped(&output, num, id) {
            continue;
        }
        let a = file_ref.raw(id).map_err(|error| error.to_string())?;
        let b = file_out.raw(id).map_err(|error| error.to_string())?;
        if a != b {
            out.push(format!(
                "(5) object {num} {generation} differs from the record without the guard"
            ));
        }
    }
    Ok(out)
}
