//! Object steps of [`convert`](super::convert): boxes (D4), transfer functions (D7), the
//! annotations of class `Remove` (D7, D8) and the output intent field (D9).
use std::collections::BTreeSet;
use std::sync::Arc;

use ifpdf_conform::Error;
use ifpdf_cos::{Body, Dict, Name, ObjId, Object, Put, Real};
use ifpdf_model::{Batch, BoxKind, Document, Page};

use super::{CANNOT_CONFORM, Mode, PdfxIntent};
use crate::facts::{Got, got_past};
use crate::output_intents;

/// A box as an array of four numbers.
fn rect(rect: ifpdf_model::Rect) -> Result<Object, Error> {
    let number = |value: f64| -> Result<Object, Error> {
        if value.fract() == 0.0 && value.abs() < 1e15 {
            Ok(Object::Int(value as i64))
        } else {
            Real::new(value)
                .map(Object::Real)
                .map_err(|error| Error::new(CANNOT_CONFORM, error.message.clone()))
        }
    };
    Ok(Object::Array(vec![
        number(rect.left)?,
        number(rect.bottom)?,
        number(rect.right)?,
        number(rect.top)?,
    ]))
}

/// Box edits of one page (D4).
struct PageBoxes {
    id: ObjId,
    add: Vec<(&'static str, Object)>,
    drop_art: bool,
    /// The page's own TrimBox, ArtBox or BleedBox entries of another type than an array, or an
    /// array with an item that refers to a reference chain that loops, or a reference chain that
    /// ends at a single-reference member ([`other_type`]).
    drop: Vec<&'static str>,
}

/// The page's own TrimBox, ArtBox and BleedBox entries of another type than an array (ISO 32000-2
/// Table 31), which the document model reads as absent: the entries [`boxes`] drops. So are,
/// beside them, an array with an item that refers to a reference chain that loops and a reference
/// chain that ends at a single-reference member, which the model reads as absent too, as
/// Ghostscript does. An entry absent by the standard (`null`, an undefined object, a reference
/// chain ending at either) is none of them.
fn other_type(doc: &Document, page: &Page<'_>) -> Vec<&'static str> {
    [
        (BoxKind::Trim, "TrimBox"),
        (BoxKind::Art, "ArtBox"),
        (BoxKind::Bleed, "BleedBox"),
    ]
    .into_iter()
    .filter(|&(kind, key)| {
        matches!(page.declared(kind), Ok(read) if read.value.is_none())
            && !matches!(
                got_past(doc, page.dict().get(key.as_bytes())),
                Ok(Got::Missing)
            )
    })
    .map(|(_, key)| key)
    .collect()
}

/// The plan then leaves R0's page-box rules to R1.
///
///
///
pub(crate) fn drops_a_box(doc: &Document) -> bool {
    (1..=doc.page_count()).any(|number| {
        matches!(doc.page(number), Some(Ok(page))
            if page.id().is_some() && !other_type(doc, &page).is_empty())
    })
}

/// D4: a page without TrimBox and ArtBox gets TrimBox = the effective CropBox (CropBox ∩
/// MediaBox, ISO 32000-2, 14.11.2); under `X3`, `X4` also BleedBox = the same rectangle when
/// it has none. A page with both TrimBox and ArtBox loses ArtBox. Returns the number of pages
/// changed.
///
/// A page's own TrimBox, ArtBox or BleedBox of another type than an array (ISO 32000-2 Table 31
/// gives them as rectangles, ISO 15930-7 6.1.1 asks the features as the PDF Reference prescribes
/// them), which the document model reads as absent, is removed before the boxes above are
/// written, so a box written at that key replaces it; so is an array with an item that refers to
/// a looping chain or a chain that ends at a single-reference member, also where no box replaces
/// it. An entry absent by the standard (`null`, an undefined object, a reference chain ending at
/// either) stays as it is.
pub(crate) fn boxes(doc: &mut Document, mode: Mode) -> Result<usize, Error> {
    let mut edits = Vec::new();
    for number in 1..=doc.page_count() {
        let Some(Ok(page)) = doc.page(number) else {
            continue;
        };
        let Some(id) = page.id() else { continue };
        let declared = |kind| {
            page.declared(kind)
                .map(|read| read.value.is_some())
                .unwrap_or(true)
        };
        let (trim, art, bleed) = (
            declared(BoxKind::Trim),
            declared(BoxKind::Art),
            declared(BoxKind::Bleed),
        );
        let drop = other_type(doc, &page);
        let mut edit = PageBoxes {
            id,
            add: Vec::new(),
            drop_art: trim && art,
            drop,
        };
        if !trim && !art {
            let crop = rect(page.crop_box())?;
            edit.add.push(("TrimBox", crop.clone()));
            if mode != Mode::X1 && !bleed {
                edit.add.push(("BleedBox", crop));
            }
        }
        if edit.drop_art || !edit.add.is_empty() || !edit.drop.is_empty() {
            edits.push(edit);
        }
    }
    if edits.is_empty() {
        return Ok(0);
    }
    super::batch(doc, |batch| {
        for edit in &edits {
            batch.edit(edit.id, |put| match put {
                Put::Object(Object::Dict(dict)) => {
                    if edit.drop_art {
                        dict.remove(b"ArtBox");
                    }
                    for key in &edit.drop {
                        dict.remove(key.as_bytes());
                    }
                    for (key, value) in &edit.add {
                        dict.insert(Name::new(*key), value.clone());
                    }
                    Ok(())
                }
                _ => Err(ifpdf_cos::Error::new(
                    ifpdf_cos::ErrorKind::Malformed,
                    "the page is not a dictionary",
                )),
            })?;
        }
        Ok(edits.len())
    })
}

/// D7: `/TR`, `/HTP` and `/TR2` other than `/Default` removed from a graphics state
/// parameter dictionary; under `X1`, `X3` (`old`) `/TR2 /Default` too (ISO 15930-1, 6.15).
/// Not applied (gs: "skipped"). Whether the dictionary changed.
fn strip(dict: &mut Dict, old: bool) -> bool {
    let mut changed = dict.remove(b"TR").is_some() | dict.remove(b"HTP").is_some();
    let default = dict.get(b"TR2").and_then(Object::as_name) == Some(b"Default".as_slice());
    if dict.get(b"TR2").is_some() && (old || !default) {
        dict.remove(b"TR2");
        changed = true;
    }
    changed
}

/// The `/ExtGState` subdictionaries of `object` (at any depth of direct values): the direct
/// graphics states are stripped in place, the indirect ones and an indirect `/ExtGState`
/// dictionary are collected.
fn walk(
    object: &mut Object,
    old: bool,
    states: &mut BTreeSet<ObjId>,
    tables: &mut BTreeSet<ObjId>,
    depth: usize,
) -> bool {
    if depth > 64 {
        return false;
    }
    let mut changed = false;
    match object {
        Object::Dict(dict) => {
            let entries: Vec<(Name, Object)> = dict
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            for (key, mut value) in entries {
                let edited = if key.as_bytes() == b"ExtGState" {
                    match &mut value {
                        Object::Dict(table) => table_strip(table, old, states),
                        Object::Ref(id) => {
                            tables.insert(*id);
                            false
                        }
                        _ => false,
                    }
                } else {
                    walk(&mut value, old, states, tables, depth + 1)
                };
                if edited {
                    dict.insert(key, value);
                    changed = true;
                }
            }
        }
        Object::Array(items) => {
            for item in items {
                changed |= walk(item, old, states, tables, depth + 1);
            }
        }
        _ => {}
    }
    changed
}

/// The graphics states of one `/ExtGState` dictionary.
fn table_strip(table: &mut Dict, old: bool, states: &mut BTreeSet<ObjId>) -> bool {
    let mut changed = false;
    let entries: Vec<(Name, Object)> = table
        .iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    for (key, value) in entries {
        match value {
            Object::Dict(mut state) => {
                if strip(&mut state, old) {
                    table.insert(key, Object::Dict(state));
                    changed = true;
                }
            }
            Object::Ref(id) => {
                states.insert(id);
            }
            _ => {}
        }
    }
    changed
}

/// The body of `id` as an object to edit: a dictionary or a stream dictionary.
fn body(doc: &Document, id: ObjId) -> Option<Object> {
    match &doc.get(id).ok()??.body {
        Body::Object(object) => Some(object.clone()),
        Body::Stream(stream) => Some(Object::Dict(stream.dict.clone())),
    }
}

/// Lay the edited dictionary `object` back into `id` (a stream keeps its data).
fn lay(batch: &mut Batch<'_>, id: ObjId, object: Object) -> Result<(), Error> {
    batch.edit(id, move |put| {
        match (put, object) {
            (Put::Object(slot), object) => *slot = object,
            (Put::Stream { dict, .. }, Object::Dict(new)) => *dict = new,
            _ => {}
        }
        Ok(())
    })?;
    Ok(())
}

/// D7 `pdfx.gs.transfer` over every live object; returns the number of objects changed.
pub(crate) fn transfer(doc: &mut Document, mode: Mode) -> Result<usize, Error> {
    let old = mode != Mode::X4;
    let mut edits: Vec<(ObjId, Object)> = Vec::new();
    let mut states = BTreeSet::new();
    let mut tables = BTreeSet::new();
    for (num, r#gen) in crate::walk::live(doc.store()) {
        let id = ObjId { num, r#gen };
        let Some(mut object) = body(doc, id) else {
            continue;
        };
        if walk(&mut object, old, &mut states, &mut tables, 0) {
            edits.push((id, object));
        }
    }
    for id in &tables {
        if let Some(Object::Dict(mut table)) = body(doc, *id)
            && table_strip(&mut table, old, &mut states)
        {
            edits.retain(|(edited, _)| edited != id);
            edits.push((*id, Object::Dict(table)));
        }
    }
    for id in &states {
        if let Some(Object::Dict(mut state)) = body(doc, *id)
            && strip(&mut state, old)
        {
            edits.retain(|(edited, _)| edited != id);
            edits.push((*id, Object::Dict(state)));
        }
    }
    if edits.is_empty() {
        return Ok(0);
    }
    let count = edits.len();
    super::batch(doc, |batch| {
        for (id, object) in edits {
            lay(batch, id, object)?;
        }
        Ok(count)
    })
}

/// D7, D8: the indirect annotations `annots` removed from the `/Annots` of every page.
pub(crate) fn remove_annots(doc: &mut Document, annots: &BTreeSet<ObjId>) -> Result<usize, Error> {
    let mut edits: Vec<(ObjId, Object)> = Vec::new();
    for number in 1..=doc.page_count() {
        let Some(Ok(page)) = doc.page(number) else {
            continue;
        };
        let Some(page_id) = page.id() else { continue };
        let (holder, array) = match page.dict().get(b"Annots") {
            Some(Object::Array(items)) => (page_id, items.clone()),
            Some(Object::Ref(id)) => match body(doc, *id) {
                Some(Object::Array(items)) => (*id, items),
                _ => continue,
            },
            _ => continue,
        };
        let kept: Vec<Object> = array
            .iter()
            .filter(|item| !matches!(item, Object::Ref(id) if annots.contains(id)))
            .cloned()
            .collect();
        if kept.len() == array.len() {
            continue;
        }
        let object = if holder == page_id {
            let mut dict = page.dict().clone();
            dict.insert(Name::new("Annots"), Object::Array(kept));
            Object::Dict(dict)
        } else {
            Object::Array(kept)
        };
        edits.push((holder, object));
    }
    super::batch(doc, |batch| {
        for (id, object) in &edits {
            lay(batch, *id, object.clone())?;
        }
        Ok(())
    })?;
    Ok(annots.len())
}

//
//
pub(crate) fn intent(doc: &mut Document, intent: &PdfxIntent) -> Result<bool, Error> {
    let failed =
        |error: Error| Error::new(CANNOT_CONFORM, format!("output_intent: {}", error.message));
    let spec = output_intents::OutputIntentSpec {
        subtype: b"GTS_PDFX".to_vec(),
        condition_identifier: intent.condition_identifier.clone(),
        condition: intent.condition.clone(),
        registry_name: intent.registry_name.clone(),
        info: intent.info.clone(),
        profile: Some(Arc::from(&intent.profile[..])),
    };
    let done = output_intents::edit(
        doc,
        &output_intents::IntentEdit::Replace(spec),
        &output_intents::IntentLimits::default(),
    )
    .map_err(failed)?;
    if let Some(version) = done.facts.version_low {
        super::batch(doc, |batch| {
            batch.require_version(version);
            Ok(())
        })?;
    }
    Ok(done.action != output_intents::IntentAction::Kept)
}
