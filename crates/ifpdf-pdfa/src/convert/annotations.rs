//! Annotation removal of class `Remove` (rows 36–39, 48; T107), under `Remove` only. The module
//! holds no removal logic of its own: it names the annotations and takes their entries out of
//! `/Annots`; the form field tree, `/CO`, `/AcroForm` and the `/Popup` key of a staying parent are
//! edited by `ifpdf_content::edit::annots::unlink` in the same transaction.
//!
//!
//! - wrong type (part 1 6.5.2-1; parts 2/3 6.3.1-1), wrong or missing flags (6.5.3-2; 6.3.2-1, -2;
//!   flags are not edited), no appearance (6.9-2; 6.3.3-1);
//! - part 1: `/CA` other than 1 without the `flatten` field (6.5.3-1, row 38); a `FileAttachment`
//!   annotation holding a direct file specification with `/EF` (6.1.11-1, row 48);
//! - a removed markup annotation takes along the `Popup` annotation its `/Popup` names.
//!
//! The finding names the annotation by its object. An annotation written as a direct dictionary in
//! `/Annots`, or an object no page lists, is class `Cannot`. The annotation leaves every `/Annots`
//! that lists it; its object is not freed. A removal `unlink` refuses (a widget with `/Kids`, a
//! staying widget that would lose its field) makes the annotation findings class `Cannot`.
//!
//! An object that stays and still refers to a removed annotation (`/IRT`; `/Parent` of a `Popup`
//! the annotation's `/Popup` does not name) keeps it reachable: `write` copies it and R1 still
//! judges what a walk of the objects finds in it. For a part 1 `FileAttachment` whose direct file
//! specification holds `/EF` (6.1.11-1) such a file is refused as `pdfa.cannot_conform` after the
//! steps; no claim is written.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_conform::Error;
use ifpdf_content::edit::annots::{Unlinked, unlink};
use ifpdf_cos::{Body, Dict, ObjId, Object};
use ifpdf_model::Document;

use super::CANNOT_CONFORM;
use crate::chain::{self, Ends};
use crate::checks::objects::refs;

/// Indirect annotations by the pages (from 1) whose `/Annots` list them.
pub(crate) type Listed = BTreeMap<ObjId, BTreeSet<usize>>;

/// The own rule of an annotation in the `/Annots` of two pages, parts 2/3.
pub(crate) const SHARED: &str = "5.1-2";

/// The own rule of a pop-up with an appearance, parts 2/3; the repair removes its `/AP`.
pub(crate) const POPUP: &str = "5.1-3";

/// Rules of part `number` whose finding removes the annotation it names.
pub(crate) fn rules(number: u8) -> &'static [&'static str] {
    if number == 1 {
        &["6.5.2-1", "6.5.3-2", "6.9-2"]
    } else {
        &["6.3.1-1", "6.3.2-1", "6.3.2-2", "6.3.3-1"]
    }
}

/// Part 1: `/CA` of an annotation (row 38), a removal without the `flatten` field.
pub(crate) const OPACITY: &str = "6.5.3-1";
/// Part 1: a file specification with `/EF` (row 48).
pub(crate) const FILE: &str = "6.1.11-1";

/// Entries of the `/Annots` of page `number`, an array at the end of its references; anything else
/// holds nothing.
fn items(doc: &Document, number: usize) -> Vec<Object> {
    let Some(Ok(page)) = doc.page(number) else {
        return Vec::new();
    };
    let list = page.dict().get(b"Annots");
    match list.and_then(|list| chain::object(doc, list)) {
        Some(Object::Array(items)) => items,
        _ => Vec::new(),
    }
}

/// The indirect annotations of every page.
pub(crate) fn listed(doc: &Document) -> Listed {
    let mut out = Listed::new();
    let ends = Ends::default();
    for number in 1..=doc.page_count() {
        for item in &items(doc, number) {
            let Some(id) = ends.id(doc.store(), item) else {
                continue;
            };
            out.entry(id).or_default().insert(number);
        }
    }
    out
}

/// The dictionary of object `id`.
fn dict(doc: &Document, id: ObjId) -> Option<Dict> {
    match &doc.get(id).ok()??.body {
        Body::Object(Object::Dict(dict)) => Some(dict.clone()),
        _ => None,
    }
}

/// Whether the `/Subtype` of `dict`, at the end of its references, is `name`.
fn subtype_is(doc: &Document, dict: &Dict, name: &[u8]) -> bool {
    dict.get(b"Subtype")
        .and_then(|kind| chain::object(doc, kind))
        .is_some_and(|kind| kind.as_name() == Some(name))
}

/// Whether object `id` is a `FileAttachment` annotation.
pub(crate) fn is_attachment(doc: &Document, id: ObjId) -> bool {
    dict(doc, id).is_some_and(|dict| subtype_is(doc, &dict, b"FileAttachment"))
}

/// The annotations of `wanted` some page lists, each markup annotation with the listed
/// `Popup` annotation its `/Popup` names.
fn leaving(doc: &Document, listed: &Listed, wanted: &BTreeSet<ObjId>) -> BTreeSet<ObjId> {
    let mut out = BTreeSet::new();
    for id in wanted.iter().filter(|id| listed.contains_key(id)) {
        out.insert(*id);
        if let Some(annotation) = dict(doc, *id)
            && !subtype_is(doc, &annotation, b"Popup")
            && let Some(popup) = annotation
                .get(b"Popup")
                .and_then(|popup| chain::id(doc, popup))
            && listed.contains_key(&popup)
            && dict(doc, popup).is_some_and(|dict| subtype_is(doc, &dict, b"Popup"))
        {
            out.insert(popup);
        }
    }
    out
}

/// Pairs (page, annotation) of `leaving`: every page that lists each.
fn pairs(listed: &Listed, leaving: &BTreeSet<ObjId>) -> Vec<(usize, ObjId)> {
    leaving
        .iter()
        .flat_map(|id| {
            listed
                .get(id)
                .into_iter()
                .flatten()
                .map(move |page| (*page, *id))
        })
        .collect()
}

/// Whether nothing of object `id`, an annotation or an `/Annots` array, is left once `leaving` are
/// removed: a direct annotation of an array stays. `ends` is one for all the objects asked about.
pub(crate) fn gone(doc: &Document, ends: &Ends, id: ObjId, leaving: &BTreeSet<ObjId>) -> bool {
    leaving.contains(&id)
        || doc.get(id).ok().flatten().is_some_and(|parsed| {
            let Body::Object(Object::Array(items)) = &parsed.body else {
                return false;
            };
            items.iter().all(|item| {
                let id = ends.id(doc.store(), item);
                id.is_some_and(|id| leaving.contains(&id))
            })
        })
}

/// The objects a walk of the references from `queue` reaches, without the `/AP` of the annotations
/// `cut`; `None` — an object on the way cannot be read.
fn reached(
    doc: &Document,
    mut queue: Vec<ObjId>,
    cut: &BTreeSet<ObjId>,
) -> Option<BTreeSet<ObjId>> {
    let mut seen = BTreeSet::new();
    while let Some(id) = queue.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(parsed) = doc.get(id).ok()? else {
            continue;
        };
        let dict = match &parsed.body {
            Body::Object(Object::Dict(dict)) => dict,
            Body::Stream(stream) => &stream.dict,
            Body::Object(object) => {
                refs(object, &mut queue);
                continue;
            }
        };
        for (key, value) in dict.iter() {
            if key.as_bytes() != b"AP" || !cut.contains(&id) {
                refs(value, &mut queue);
            }
        }
    }
    Some(seen)
}

/// The objects that leave the file with the `/AP` of the annotations `popups` (own rule 5.1-3), if one
/// of them is in `named`: only these `/AP` lead to them. An object used elsewhere stays. The whole
/// file is walked only for an object of `named` that an `/AP` reaches; what cannot be read keeps all.
pub(crate) fn appearances(
    doc: &Document,
    popups: &BTreeSet<ObjId>,
    named: &BTreeSet<ObjId>,
) -> BTreeSet<ObjId> {
    let mut queue = Vec::new();
    for id in popups {
        if let Some(appearance) = dict(doc, *id).as_ref().and_then(|dict| dict.get(b"AP")) {
            refs(appearance, &mut queue);
        }
    }
    let Some(mut leaving) = reached(doc, queue, popups) else {
        return BTreeSet::new();
    };
    leaving.retain(|id| named.contains(id));
    if !leaving.is_empty() {
        let mut queue = Vec::new();
        for (_, value) in doc.store().trailer().iter() {
            refs(value, &mut queue);
        }
        match reached(doc, queue, popups) {
            Some(stays) => leaving.retain(|id| !stays.contains(id)),
            None => leaving.clear(),
        }
    }
    leaving
}

/// Why `unlink` refuses the removal of `wanted`, if it does; read on the plan, no edit.
pub(crate) fn refusal(doc: &Document, listed: &Listed, wanted: &BTreeSet<ObjId>) -> Option<String> {
    let leaving = leaving(doc, listed, wanted);
    unlink(doc, &pairs(listed, &leaving))
        .err()
        .map(|error| format!("annotation removal refused: {}", error.message))
}

/// Remove the annotations of `wanted` the pages still list (an earlier step may have taken
/// some): their entries leave `/Annots`, `unlink` edits the form and the `/Popup` keys.
/// Returns the annotations removed, popups taken along included, and what `unlink` did.
pub(crate) fn run(
    doc: &mut Document,
    wanted: &BTreeSet<ObjId>,
) -> Result<(Vec<ObjId>, Unlinked), Error> {
    let listed = listed(doc);
    let leaving = leaving(doc, &listed, wanted);
    if leaving.is_empty() {
        return Ok((Vec::new(), Unlinked::default()));
    }
    let pairs = pairs(&listed, &leaving);
    let links = unlink(doc, &pairs).map_err(|error| {
        Error::new(
            CANNOT_CONFORM,
            format!("annotation removal refused: {}", error.message),
        )
    })?;
    let report = links.report().clone();
    let pages: BTreeSet<usize> = pairs.iter().map(|(page, _)| *page).collect();
    let ends = Ends::default();
    let kept: Vec<(usize, Vec<Object>)> = pages
        .into_iter()
        .map(|page| {
            let mut left = items(doc, page);
            left.retain(|item| {
                let id = ends.id(doc.store(), item);
                id.is_none_or(|id| !leaving.contains(&id))
            });
            (page, left)
        })
        .collect();
    doc.edit_pages(|edit| {
        for (page, left) in kept {
            edit.set_annots(page, left)?;
        }
        links.commit(edit)
    })?;
    Ok((leaving.into_iter().collect(), report))
}
