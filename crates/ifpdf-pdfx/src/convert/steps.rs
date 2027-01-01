//! Object steps of [`convert`](super::convert): boxes (D4), transfer functions (D7), the
//! annotations of class `Remove` (D7, D8) and the output intent field (D9).
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_conform::Error;
pub(super) use ifpdf_content::edit::states::body;
use ifpdf_content::edit::states::{live, states};
use ifpdf_cos::{Dict, Name, ObjId, Object, Put, Real};
use ifpdf_model::{Batch, BoxKind, Document, Page};

use super::{CANNOT_CONFORM, Mode, PdfxIntent};
use crate::facts::{Got, got, got_past};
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

/// Lay the edited dictionary `object` back into `id` (a stream keeps its data).
pub(super) fn lay(batch: &mut Batch<'_>, id: ObjId, object: Object) -> Result<(), Error> {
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

/// A step of the way from an object to a direct value in it.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Hop {
    Key(Name),
    Index(usize),
}

/// The ways of the key paths `paths` of the check in `object`, in one descent: a path spells names
/// as text, so one that leads nowhere, or to two values, has none.
pub(super) fn ways(object: &Object, paths: &BTreeSet<&str>) -> BTreeMap<String, Vec<Hop>> {
    let list: Vec<(&str, &str)> = paths.iter().map(|path| (*path, *path)).collect();
    let mut found = Vec::new();
    descend(object, &list, &mut Vec::new(), &mut found);
    let mut out = BTreeMap::new();
    let mut twice = BTreeSet::new();
    for (path, way) in found {
        if out.insert(path.to_owned(), way).is_some() {
            twice.insert(path);
        }
    }
    out.retain(|path, _| !twice.contains(path.as_str()));
    out
}

/// [`ways`] below `at`: `list` holds a path and what is left of it, sorted by what is left.
fn descend<'p>(
    at: &Object,
    list: &[(&'p str, &'p str)],
    way: &mut Vec<Hop>,
    out: &mut Vec<(&'p str, Vec<Hop>)>,
) {
    let ends = list.partition_point(|(_, rest)| rest.is_empty());
    let (here, list) = list.split_at(ends);
    out.extend(here.iter().map(|(path, _)| (*path, way.clone())));
    if list.is_empty() {
        return;
    }
    // The paths whose next part is `head`, without it; `head/` is a run of the sorted list.
    let below = |head: &str| -> Vec<(&'p str, &'p str)> {
        let run = |from: &str| list.partition_point(|(_, rest)| *rest < from);
        let whole = list.get(run(head)..).unwrap_or_default().iter();
        let whole = whole.take_while(|(_, rest)| *rest == head);
        let whole = whole.map(|(path, _)| (*path, ""));
        let head = format!("{head}/");
        let longer = list.get(run(&head)..).unwrap_or_default().iter();
        let longer = longer.map_while(|(path, rest)| Some((*path, rest.strip_prefix(&*head)?)));
        whole.chain(longer).collect()
    };
    match at {
        Object::Dict(dict) => {
            for (key, value) in dict.iter() {
                let below = below(&String::from_utf8_lossy(key.as_bytes()));
                if !below.is_empty() {
                    way.push(Hop::Key(key.clone()));
                    descend(value, &below, way, out);
                    way.pop();
                }
            }
        }
        Object::Array(items) => {
            let heads: BTreeSet<&str> = list
                .iter()
                .map(|(_, rest)| rest.split('/').next().unwrap_or_default())
                .collect();
            for head in heads {
                if let Ok(index) = head.parse()
                    && let Some(value) = items.get(index)
                {
                    way.push(Hop::Index(index));
                    descend(value, &below(head), way, out);
                    way.pop();
                }
            }
        }
        _ => {}
    }
}

/// The value at the end of `way`.
pub(super) fn reach<'o>(object: &'o Object, way: &[Hop]) -> Option<&'o Object> {
    way.iter().try_fold(object, |at, step| match (step, at) {
        (Hop::Key(key), Object::Dict(dict)) => dict.get(key.as_bytes()),
        (Hop::Index(index), Object::Array(items)) => items.get(*index),
        _ => None,
    })
}

/// Edit the value at the end of `way` in `object`; whether it was reached.
pub(super) fn edit(object: &mut Object, way: &[Hop], f: impl FnOnce(&mut Object)) -> bool {
    let Some((step, rest)) = way.split_first() else {
        f(object);
        return true;
    };
    match (step, object) {
        (Hop::Key(key), Object::Dict(dict)) => {
            if !dict.contains_key(key.as_bytes()) {
                return false;
            }
            // Out of its place and back: the entry keeps its position, nothing is copied.
            let mut value = dict
                .insert(key.clone(), Object::Null)
                .unwrap_or(Object::Null);
            let done = edit(&mut value, rest, f);
            dict.insert(key.clone(), value);
            done
        }
        (Hop::Index(index), Object::Array(items)) => items
            .get_mut(*index)
            .is_some_and(|value| edit(value, rest, f)),
        _ => false,
    }
}

/// D7 `pdfx.gs.transfer` over every live object; returns the number of objects changed.
pub(crate) fn transfer(doc: &mut Document, mode: Mode) -> Result<usize, Error> {
    let old = mode != Mode::X4;
    let edits = states(doc, |state| strip(state, old));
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

/// The object that holds the `/Annots` array of `page`, the page or the array at the end of the
/// reference chain, as the check reads it; `None`: no array, or one that `taken` holds.
fn annots<'p>(
    doc: &Document,
    page: &'p Page<'_>,
    taken: &mut BTreeSet<ObjId>,
) -> Option<(ObjId, Got<'p>)> {
    let found = got(doc, page.dict().get(b"Annots"));
    let holder = found.id().or(page.id())?;
    let Some(Object::Array(items)) = found.object() else {
        return None;
    };
    if !taken.insert(holder) {
        return None;
    }
    crate::tally::add("annots", items.len());
    Some((holder, found))
}

/// The items of what [`annots`] found.
fn items<'g>(found: &'g Got<'_>) -> &'g [Object] {
    match found.object() {
        Some(Object::Array(items)) => items,
        _ => &[],
    }
}

/// The objects no value of the trailer reaches, through dictionaries, arrays and stream
/// dictionaries. The service streams of the source are none: nothing reaches them, and the store
/// frees none. An object that cannot be read is reached as any other.
pub(crate) fn unreachable(doc: &Document) -> BTreeSet<ObjId> {
    let store = doc.store();
    let mut reached = BTreeSet::new();
    let mut queue = Vec::new();
    for (_, value) in store.trailer().iter() {
        references(value, &mut queue);
    }
    while let Some(id) = queue.pop() {
        if !reached.insert(id) {
            continue;
        }
        let parsed = store.get(id).ok().flatten();
        match parsed.as_ref().map(|parsed| &parsed.body) {
            Some(ifpdf_cos::Body::Object(object)) => references(object, &mut queue),
            Some(ifpdf_cos::Body::Stream(stream)) => {
                for (_, value) in stream.dict.iter() {
                    references(value, &mut queue);
                }
            }
            None => {}
        }
    }
    let numbers: BTreeSet<u32> = reached.iter().map(|id| id.num).collect();
    live(store)
        .into_iter()
        .filter(|(number, _)| !numbers.contains(number) && !store.is_service(*number))
        .map(|(number, generation)| ObjId::new(number, generation))
        .collect()
}

/// The references of `value`.
fn references(value: &Object, out: &mut Vec<ObjId>) {
    let mut stack = vec![value];
    while let Some(value) = stack.pop() {
        match value {
            Object::Ref(id) => out.push(*id),
            Object::Array(items) => stack.extend(items),
            Object::Dict(dict) => stack.extend(dict.iter().map(|(_, value)| value)),
            _ => {}
        }
    }
}

/// The indirect annotations in the `/Annots` of every page.
pub(crate) fn listed(doc: &Document) -> BTreeSet<ObjId> {
    let mut taken = BTreeSet::new();
    let mut out = BTreeSet::new();
    for page in (1..=doc.page_count()).filter_map(|number| doc.page(number)?.ok()) {
        if let Some((_, found)) = annots(doc, &page, &mut taken) {
            out.extend(items(&found).iter().filter_map(|item| match item {
                Object::Ref(id) => Some(*id),
                _ => None,
            }));
        }
    }
    out
}

/// D7, D8: the indirect annotations `gone` removed from the `/Annots` of every page; the number
/// of those found there, for a flattening before may have drawn some.
pub(crate) fn remove_annots(doc: &mut Document, gone: &BTreeSet<ObjId>) -> Result<usize, Error> {
    let mut edits: Vec<(ObjId, Object)> = Vec::new();
    let mut removed = BTreeSet::new();
    let mut taken = BTreeSet::new();
    for number in 1..=doc.page_count() {
        let Some(Ok(page)) = doc.page(number) else {
            continue;
        };
        let Some((holder, found)) = annots(doc, &page, &mut taken) else {
            continue;
        };
        let array = items(&found);
        let mut kept = Vec::with_capacity(array.len());
        for item in array {
            match item {
                Object::Ref(id) if gone.contains(id) => _ = removed.insert(*id),
                _ => kept.push(item.clone()),
            }
        }
        if kept.len() == array.len() {
            continue;
        }
        let object = if page.id() == Some(holder) {
            let mut dict = page.dict().clone();
            dict.insert(Name::new("Annots"), Object::Array(kept));
            Object::Dict(dict)
        } else {
            Object::Array(kept)
        };
        crate::tally::add("edits", 1);
        edits.push((holder, object));
    }
    super::batch(doc, |batch| {
        for (id, object) in edits {
            lay(batch, id, object)?;
        }
        Ok(())
    })?;
    Ok(removed.len())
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tally::{counting, open, pages};

    /// `/Annots` past a reference chain, as the check reads it: the array at its end is edited.
    #[test]
    fn annotations_past_a_chain_are_removed() {
        let mut bodies = pages("", 6, 1, "/Annots 3 0 R");
        bodies[2] = "4 0 R".to_string();
        bodies[3] = "[5 0 R]".to_string();
        bodies[4] = "<< /Type /Annot /Subtype /Link /Rect [0 0 1 1] >>".to_string();
        let mut doc = open(&bodies);
        let link = BTreeSet::from([ObjId::new(5, 0)]);
        assert_eq!(listed(&doc), link);
        assert_eq!(remove_annots(&mut doc, &link).expect("edits"), 1);
        let left = |num| body(&doc, ObjId::new(num, 0));
        assert_eq!(left(4), Some(Object::Array(Vec::new())));
        assert_eq!(left(3), Some(Object::Ref(ObjId::new(4, 0))));
    }

    #[test]
    fn shared_annotations_are_removed_once() {
        let mut bodies = pages("", 4, 100, "/Annots 3 0 R");
        let link = "<< /Type /Annot /Subtype /Link /Rect [0 0 1 1] >>".to_string();
        let refs: String = (104..604).map(|num| format!("{num} 0 R ")).collect();
        bodies[2] = format!("[{refs}]");
        bodies.extend(std::iter::repeat_n(link, 500));
        let gone: BTreeSet<ObjId> = (104..603).map(|num| ObjId::new(num, 0)).collect();
        for what in ["annots", "edits"] {
            let mut doc = open(&bodies);
            let (count, steps) = counting(what, || remove_annots(&mut doc, &gone).expect("edits"));
            assert_eq!(count, 499);
            let left = Object::Array(vec![Object::Ref(ObjId::new(603, 0))]);
            assert_eq!(body(&doc, ObjId::new(3, 0)), Some(left));
            assert!(
                steps <= if what == "edits" { 1 } else { 500 },
                "{what}: {steps}"
            );
        }
    }
}
