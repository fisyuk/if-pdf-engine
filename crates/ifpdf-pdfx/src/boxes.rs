//! Boxes, annotations against boxes and `ViewerPreferences`: 15930-7 §6.12, 6.17, 6.21. Pages
//! are the leaves of the walk's page tree ([`Facts::objects`]); their dictionaries, ancestors
//! and annotations are read through `Document::get`. `TrimBox`, `ArtBox` and `BleedBox` count
//! only when explicit on the leaf; `MediaBox` and `CropBox` are inherited (T11; PDF Reference
//! 1.6, table 3.27).
//!
//! A box, its items, an annotation's `/Rect` and the `/BleedBox` whose presence `ViewerPreferences`
//! asks are read past a reference chain, as the document model reads them (ISO 32000-2 §7.3.10):
//! the value is the object at the chain's end, a `null` or undefined end is absent. A box whose
//! chain loops is no value: its page's box rules are `unchecked`, naming the loop.
//!
//! A page object that stands in the page tree more than once with its `/MediaBox` or `/CropBox`
//! written differently on its paths (`Document::repeated_differing`) has no box by the standard
//! (ISO 32000-2 Table 31 gives a page one parent); the model's reading of it is Ghostscript's, a
//! drawing repair. Its box rules are `unchecked`, naming the first of the two keys that differs.
//! Equal rectangles written differently count as differing; `/Rotate` and `/Resources` differing
//! do not touch the boxes.
use std::collections::BTreeMap;

use ifpdf_conform::{Cause, Collector, Level, Place};
use ifpdf_model::{Dict, ObjId, Object};

use crate::facts::{Facts, Got, got, got_past, named};

const TRIM_XOR_ART: &str = "pdfx.boxes.trim_xor_art";
const NESTING: &str = "pdfx.boxes.nesting";
const PREFER_TRIM: &str = "pdfx.boxes.prefer_trim";
const ANNOT_OUTSIDE: &str = "pdfx.annot.outside";
const VIEWER_PREFS: &str = "pdfx.viewer_prefs";

/// Rounding tolerance of boxes and annotation rectangles (T11, T14): coordinates are written
/// with three decimals, two independent roundings give up to 0.001 pt.
const TOLERANCE: f64 = 0.001;

/// `ViewerPreferences` keys of 15930-7 §6.21.
const VIEW_KEYS: [&str; 4] = ["ViewArea", "ViewClip", "PrintArea", "PrintClip"];

/// Normalized rectangle `[llx lly urx ury]` (T11).
#[derive(Clone, Copy, Debug)]
struct Rect([f64; 4]);

impl Rect {
    /// How far `self` extends beyond `outer`; ≤ 0 — inside (closed sets: touching is inside).
    fn beyond(&self, outer: &Rect) -> f64 {
        let ([a0, a1, a2, a3], [b0, b1, b2, b3]) = (self.0, outer.0);
        (b0 - a0).max(b1 - a1).max(a2 - b2).max(a3 - b3)
    }

    /// Depth of the overlap of the interiors; ≤ 0 — no overlap (touching is outside, T14).
    fn overlap(&self, other: &Rect) -> f64 {
        let ([a0, a1, a2, a3], [b0, b1, b2, b3]) = (self.0, other.0);
        (a2.min(b2) - a0.max(b0)).min(a3.min(b3) - a1.max(b1))
    }
}

impl std::fmt::Display for Rect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [a, b, c, d] = self.0;
        write!(f, "[{a} {b} {c} {d}]")
    }
}

/// Boxes of a page.
struct Boxes {
    media: Rect,
    crop: Option<Rect>,
    trim: Option<Rect>,
    art: Option<Rect>,
    bleed: Option<Rect>,
}

/// A leaf of the page tree: its dictionary and boxes, or why they are not read.
pub(crate) struct Page {
    id: ObjId,
    dict: Result<Dict, String>,
    boxes: Result<Boxes, String>,
}

/// Dictionary of an object; missing or not a dictionary — the reason.
fn dict_of(facts: &Facts<'_>, id: ObjId) -> Result<Dict, String> {
    match got(facts.doc, Some(&Object::Ref(id))) {
        Got::Broken(reason) => Err(reason),
        found => found
            .dict()
            .cloned()
            .ok_or_else(|| format!("page tree node {} {} is not a dictionary", id.num, id.r#gen)),
    }
}

/// A number, past a reference chain; a chain that loops or fails to read is no number.
fn number(facts: &Facts<'_>, object: &Object) -> Option<f64> {
    match got_past(facts.doc, Some(object)).ok()?.object()? {
        Object::Int(value) => Some(*value as f64),
        Object::Real(real) => Some(real.value()),
        _ => None,
    }
}

/// Rectangle by key, the entry and each item read past a reference chain (ISO 32000-2 §7.3.10):
/// absent (`null`, missing object, a chain ending at either) — `None`; not 4 numbers, a chain
/// that loops or an unreadable entry — the reason.
fn rect(facts: &Facts<'_>, dict: &Dict, key: &str) -> Result<Option<Rect>, String> {
    let found = got_past(facts.doc, dict.get(key.as_bytes())).map_err(|at| {
        format!(
            "/{key} refers to a reference chain that loops at object {} {}",
            at.num, at.r#gen
        )
    })?;
    let items = match (&found, found.object()) {
        (Got::Missing, _) => return Ok(None),
        (Got::Broken(reason), _) => return Err(format!("/{key}: {reason}")),
        (_, Some(Object::Array(items))) => items,
        _ => return Err(format!("/{key} is not an array of 4 numbers")),
    };
    let numbers: Vec<f64> = items
        .iter()
        .filter_map(|item| number(facts, item))
        .collect();
    match (items.len(), numbers.as_slice()) {
        (4, &[a, b, c, d]) => Ok(Some(Rect([a.min(c), b.min(d), a.max(c), b.max(d)]))),
        _ => Err(format!("/{key} is not an array of 4 numbers")),
    }
}

/// Boxes of a leaf; `nodes` caches the dictionaries of the nodes above.
fn boxes(
    facts: &Facts<'_>,
    leaf: &crate::walk::Leaf,
    dict: &Dict,
    nodes: &mut BTreeMap<ObjId, Result<Dict, String>>,
) -> Result<Boxes, String> {
    let mut inherited = |key: &str| -> Result<Option<Rect>, String> {
        if let Some(own) = rect(facts, dict, key)? {
            return Ok(Some(own));
        }
        for node in &leaf.up {
            match nodes.entry(*node).or_insert_with(|| dict_of(facts, *node)) {
                Ok(node) => {
                    if let Some(found) = rect(facts, node, key)? {
                        return Ok(Some(found));
                    }
                }
                Err(reason) => return Err(reason.clone()),
            }
        }
        Ok(None)
    };
    let media = inherited("MediaBox")?.ok_or_else(|| "no /MediaBox".to_string())?;
    let crop = inherited("CropBox")?;
    Ok(Boxes {
        media,
        crop,
        trim: rect(facts, dict, "TrimBox")?,
        art: rect(facts, dict, "ArtBox")?,
        bleed: rect(facts, dict, "BleedBox")?,
    })
}

/// Leaves of the page tree with their boxes, in tree order. A page object that stands in the tree
/// more than once with `/MediaBox` or `/CropBox` written differently on its paths has no boxes.
///
pub(crate) fn read(facts: &Facts<'_>) -> Vec<Page> {
    let mut nodes = BTreeMap::new();
    let repeated = facts.doc.repeated_differing();
    facts
        .objects()
        .pages
        .iter()
        .take_while(|_| !facts.cancel.is_cancelled())
        .map(|leaf| {
            let dict = dict_of(facts, leaf.id);
            let differs = repeated.get(&leaf.id).and_then(|keys| {
                ["MediaBox", "CropBox"]
                    .into_iter()
                    .find(|key| keys.contains(key))
            });
            let boxes = match (&dict, differs) {
                (_, Some(key)) => Err(format!(
                    "stands in the page tree more than once and /{key} is written differently on its paths"
                )),
                (Ok(dict), None) => boxes(facts, leaf, dict, &mut nodes),
                (Err(reason), None) => Err(reason.clone()),
            }
            .map_err(|reason| format!("page {} {}: {reason}", leaf.id.num, leaf.id.r#gen));
            Page {
                id: leaf.id,
                dict,
                boxes,
            }
        })
        .collect()
}

fn page_place(page: &Page) -> Place {
    Place {
        object: Some(page.id),
        ..Place::default()
    }
}

/// Each page with readable boxes; the others give `unchecked` `File` of `rule`.
fn each(
    facts: &Facts<'_>,
    out: &mut Collector,
    rule: &'static str,
    mut f: impl FnMut(&Page, &Boxes, &mut Collector),
) {
    for page in facts.polled(facts.pages()) {
        match &page.boxes {
            Ok(boxes) => f(page, boxes, out),
            Err(reason) => out.unchecked(rule, reason.clone(), Cause::File),
        }
    }
}

/// `pdfx.boxes.trim_xor_art`: a `TrimBox` or an `ArtBox`, not both (§6.12).
pub(crate) fn trim_xor_art(facts: &Facts<'_>, out: &mut Collector) {
    each(facts, out, TRIM_XOR_ART, |page, boxes, out| {
        let text = match (boxes.trim, boxes.art) {
            (Some(trim), Some(art)) => format!("both /TrimBox {trim} and /ArtBox {art}"),
            (None, None) => "neither /TrimBox nor /ArtBox".to_string(),
            _ => return,
        };
        out.finding(TRIM_XOR_ART, Level::Error, page_place(page), text);
    });
}

/// `pdfx.boxes.prefer_trim`: only an `ArtBox` without a `TrimBox` (§6.12, should).
pub(crate) fn prefer_trim(facts: &Facts<'_>, out: &mut Collector) {
    each(facts, out, PREFER_TRIM, |page, boxes, out| {
        if let (Some(art), None) = (boxes.art, boxes.trim) {
            out.finding(
                PREFER_TRIM,
                Level::Warning,
                page_place(page),
                format!("/ArtBox {art} without /TrimBox"),
            );
        }
    });
}

/// `pdfx.boxes.nesting`: Trim and Art within Bleed; Art, Trim, Bleed within Crop; all within
/// Media (§6.12). Beyond by up to [`TOLERANCE`] — `warning`, more — `error` (T11). One finding
/// per page naming every pair out of nesting.
///
/// 15930-1 §6.14 and 15930-3 §6.7 (bases PDF 1.3) name only Trim and Art within Bleed and
/// within Crop: the first four pairs.
pub(crate) fn nesting(facts: &Facts<'_>, out: &mut Collector) {
    let take = if crate::base13(facts.part) { 4 } else { 9 };
    each(facts, out, NESTING, |page, boxes, out| {
        let media = Some(boxes.media);
        let pairs = [
            ("TrimBox", boxes.trim, "BleedBox", boxes.bleed),
            ("ArtBox", boxes.art, "BleedBox", boxes.bleed),
            ("ArtBox", boxes.art, "CropBox", boxes.crop),
            ("TrimBox", boxes.trim, "CropBox", boxes.crop),
            ("BleedBox", boxes.bleed, "CropBox", boxes.crop),
            ("ArtBox", boxes.art, "MediaBox", media),
            ("TrimBox", boxes.trim, "MediaBox", media),
            ("CropBox", boxes.crop, "MediaBox", media),
            ("BleedBox", boxes.bleed, "MediaBox", media),
        ];
        let mut worst = 0.0f64;
        let mut parts = Vec::new();
        for (inner_key, inner, outer_key, outer) in pairs.into_iter().take(take) {
            let (Some(inner), Some(outer)) = (inner, outer) else {
                continue;
            };
            let delta = inner.beyond(&outer);
            if delta > 0.0 {
                worst = worst.max(delta);
                parts.push(format!(
                    "/{inner_key} {inner} beyond /{outer_key} {outer} by {delta} pt"
                ));
            }
        }
        if !parts.is_empty() {
            let level = if worst > TOLERANCE {
                Level::Error
            } else {
                Level::Warning
            };
            out.finding(NESTING, level, page_place(page), parts.join("; "));
        }
    });
}

/// `pdfx.annot.outside`: every `/Annots` entry of a page except TrapNet, whatever its flags,
/// lies outside `BleedBox`, else outside `TrimBox` or `ArtBox`; PrinterMark — outside Trim
/// or Art (§6.17, T14). Overlap of the interiors up to [`TOLERANCE`] — `warning`, more —
/// `error`. A page with none of the three boxes gives no finding (`trim_xor_art` fails).
pub(crate) fn annot_outside(facts: &Facts<'_>, out: &mut Collector) {
    let rule = ANNOT_OUTSIDE;
    each(facts, out, rule, |page, boxes, out| {
        let Ok(dict) = &page.dict else { return };
        let found = got(facts.doc, dict.get(b"Annots"));
        let (holder, prefix) = match found.id() {
            Some(id) => (id, String::new()),
            None => (page.id, "Annots/".to_string()),
        };
        let items = match (&found, found.object()) {
            (Got::Missing, _) => return,
            (Got::Broken(reason), _) => {
                out.unchecked(
                    rule,
                    format!("page {} {}: {reason}", page.id.num, page.id.r#gen),
                    Cause::File,
                );
                return;
            }
            (_, Some(Object::Array(items))) => items,
            _ => return,
        };
        for (index, item) in items.iter().enumerate() {
            let annot = got(facts.doc, Some(item));
            let place = match annot.id() {
                Some(id) => Place {
                    object: Some(id),
                    ..Place::default()
                },
                None => Place {
                    object: Some(holder),
                    key: Some(format!("{prefix}{index}")),
                    ..Place::default()
                },
            };
            let where_ = match annot.id() {
                Some(id) => format!("annotation {} {}", id.num, id.r#gen),
                None => format!(
                    "annotation {} of page {} {}",
                    index, page.id.num, page.id.r#gen
                ),
            };
            let annot_dict = match (&annot, annot.dict()) {
                (Got::Broken(reason), _) => {
                    out.unchecked(rule, format!("{where_}: {reason}"), Cause::File);
                    continue;
                }
                (_, Some(annot_dict)) => annot_dict,
                _ => continue,
            };
            let subtype = annot_dict.get(b"Subtype").and_then(Object::as_name);
            if subtype == Some(b"TrapNet".as_slice()) {
                continue;
            }
            // 15930-1 §6.19, 15930-3 §6.12: PrinterMark is not singled out (T14).
            let printer_mark =
                subtype == Some(b"PrinterMark".as_slice()) && !crate::base13(facts.part);
            let target = if printer_mark {
                boxes
                    .trim
                    .map(|r| ("TrimBox", r))
                    .or(boxes.art.map(|r| ("ArtBox", r)))
            } else {
                boxes
                    .bleed
                    .map(|r| ("BleedBox", r))
                    .or(boxes.trim.map(|r| ("TrimBox", r)))
                    .or(boxes.art.map(|r| ("ArtBox", r)))
            };
            let Some((box_key, target)) = target else {
                continue;
            };
            let rect = match rect(facts, annot_dict, "Rect") {
                Ok(Some(rect)) => rect,
                Ok(None) => {
                    out.unchecked(rule, format!("{where_}: no /Rect"), Cause::File);
                    continue;
                }
                Err(reason) => {
                    out.unchecked(rule, format!("{where_}: {reason}"), Cause::File);
                    continue;
                }
            };
            let depth = rect.overlap(&target);
            if depth > 0.0 {
                let level = if depth > TOLERANCE {
                    Level::Error
                } else {
                    Level::Warning
                };
                let kind =
                    subtype.map_or_else(|| "annotation".to_string(), |s| format!("/{}", named(s)));
                out.finding(
                    rule,
                    level,
                    place,
                    format!("{kind} /Rect {rect} overlaps /{box_key} {target} by {depth} pt"),
                );
            }
        }
    });
}

/// `pdfx.viewer_prefs`: `ViewArea`, `ViewClip`, `PrintArea`, `PrintClip` of the catalog's
/// `ViewerPreferences`, when present, are `/MediaBox`, or `/BleedBox` if every page has an
/// explicit `BleedBox` (§6.21). Anything else, a string included, is a finding.
///
/// 15930-4 and 15930-6 §6.17 (T38): the keys are limited only when a `BleedBox` is present,
/// on any page; then `/BleedBox` is allowed as such.
pub(crate) fn viewer_prefs(facts: &Facts<'_>, out: &mut Collector) {
    let rule = VIEWER_PREFS;
    let root = facts.doc.store().root();
    let found = got(facts.doc, facts.doc.catalog().get(b"ViewerPreferences"));
    let (holder, prefix) = match found.id() {
        Some(id) => (Some(id), String::new()),
        None => (root, "ViewerPreferences/".to_string()),
    };
    let prefs = match (&found, found.dict()) {
        (Got::Missing, _) => return,
        (Got::Broken(reason), _) => {
            out.unchecked(rule, reason.clone(), Cause::File);
            return;
        }
        (_, Some(prefs)) => prefs,
        _ => return,
    };
    let old = crate::old(facts.part);
    if old {
        let mut any = false;
        for page in facts.polled(facts.pages()) {
            match &page.dict {
                Ok(dict)
                    if !matches!(got_past(facts.doc, dict.get(b"BleedBox")), Ok(Got::Missing)) =>
                {
                    any = true;
                    break;
                }
                Ok(_) => {}
                Err(reason) => {
                    out.unchecked(rule, reason.clone(), Cause::File);
                    return;
                }
            }
        }
        if !any {
            return;
        }
    }
    for key in VIEW_KEYS {
        let value = got(facts.doc, prefs.get(key.as_bytes()));
        let text = match (&value, value.object()) {
            (Got::Missing, _) => continue,
            (Got::Broken(reason), _) => {
                out.unchecked(rule, format!("/{key}: {reason}"), Cause::File);
                continue;
            }
            (_, Some(Object::Name(name))) if name.as_bytes() == b"MediaBox" => continue,
            (_, Some(Object::Name(name))) if old && name.as_bytes() == b"BleedBox" => continue,
            (_, Some(Object::Name(name))) if name.as_bytes() == b"BleedBox" => {
                let mut lacking = None;
                for page in facts.polled(facts.pages()) {
                    match &page.dict {
                        Ok(dict)
                            if matches!(
                                got_past(facts.doc, dict.get(b"BleedBox")),
                                Ok(Got::Missing)
                            ) =>
                        {
                            lacking = Some(page.id);
                            break;
                        }
                        Ok(_) => {}
                        Err(reason) => {
                            out.unchecked(rule, reason.clone(), Cause::File);
                            return;
                        }
                    }
                }
                match lacking {
                    Some(id) => format!(
                        "/{key} /BleedBox, but page {} {} has no /BleedBox",
                        id.num, id.r#gen
                    ),
                    None => continue,
                }
            }
            (_, Some(Object::Name(name))) => format!(
                "/{key} /{}: only /MediaBox or /BleedBox",
                named(name.as_bytes())
            ),
            _ => format!("/{key} is not a name: only /MediaBox or /BleedBox"),
        };
        out.finding(
            rule,
            Level::Error,
            Place {
                object: holder,
                key: Some(format!("{prefix}{key}")),
                ..Place::default()
            },
            text,
        );
    }
}
