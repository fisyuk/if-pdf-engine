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
//! The finding names the annotation by its object. A direct dictionary in `/Annots` is made an object
//! first (`direct.rs`); an object no page lists is class `Cannot`. The annotation leaves every
//! `/Annots` that lists it; its object is not freed. A removal `unlink` refuses (a widget with `/Kids`, a
//! staying widget that would lose its field) makes the annotation findings class `Cannot`.
//!
//! An annotation that stays loses its links to a removed one: `/IRT` with `/RT` (ISO 32000-2,
//! 12.5.6.2 wants both annotations on one page), and a pop-up its `/Parent`.
//!
//! Any other object that stays and refers to a removed annotation (a structure element, say) keeps it
//! reachable: `write` copies it and R1 still judges what a walk of the objects finds in it. For a
//! part 1 `FileAttachment` whose direct file specification holds `/EF` (6.1.11-1) such a file is
//! refused as `pdfa.cannot_conform` after the steps; no claim is written.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_conform::Error;
use ifpdf_content::edit::annots::{Unlinked, unlink};
use ifpdf_cos::{Body, Dict, Name, ObjId, Object};
use ifpdf_model::Document;

use super::direct::{self, Directs, Entry};
use super::{CANNOT_CONFORM, removals};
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

/// Whether the `/Subtype` of `dict`, at the end of its references, is `name`.
fn subtype_is(doc: &Document, dict: &Dict, name: &[u8]) -> bool {
    dict.get(b"Subtype")
        .and_then(|kind| chain::object(doc, kind))
        .is_some_and(|kind| kind.as_name() == Some(name))
}

/// Whether object `id` is a `FileAttachment` annotation.
pub(crate) fn is_attachment(doc: &Document, id: ObjId) -> bool {
    Directs::default()
        .with(doc, id, |dict| subtype_is(doc, dict, b"FileAttachment"))
        .unwrap_or(false)
}

/// The annotations of `wanted` some page lists, each markup annotation with the listed
/// `Popup` annotation its `/Popup` names.
fn leaving(
    doc: &Document,
    directs: &Directs,
    listed: &Listed,
    wanted: &BTreeSet<ObjId>,
) -> BTreeSet<ObjId> {
    let mut out = BTreeSet::new();
    let is_popup = |dict: &Dict| subtype_is(doc, dict, b"Popup");
    let known = |id: &&ObjId| directs.holds(**id) || listed.contains_key(id);
    for id in wanted.iter().filter(known) {
        out.insert(*id);
        let popup = directs.with(doc, *id, |annotation| {
            let popup = annotation.get(b"Popup").filter(|_| !is_popup(annotation))?;
            chain::id(doc, popup)
        });
        if let Some(popup) = popup.flatten()
            && listed.contains_key(&popup)
            && directs.with(doc, popup, is_popup) == Some(true)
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

/// The keys by which `annotation`, which stays, refers to one of `leaving`, with `/RT`, which has no
/// meaning without `/IRT`.
fn links(doc: &Document, annotation: &Dict, leaving: &BTreeSet<ObjId>) -> Vec<&'static [u8]> {
    let refers = |key: &[u8]| {
        let end = annotation.get(key).and_then(|value| chain::id(doc, value));
        end.is_some_and(|id| leaving.contains(&id))
    };
    let mut keys: Vec<&[u8]> = Vec::new();
    if refers(b"IRT") {
        keys.extend([b"IRT".as_slice(), b"RT"]);
    }
    if refers(b"Parent") && subtype_is(doc, annotation, b"Popup") {
        keys.push(b"Parent");
    }
    keys
}

/// The direct annotations that stay and refer to one of `leaving`: they are lifted for the edit.
pub(crate) fn referrers(
    doc: &Document,
    directs: &mut Directs,
    leaving: &BTreeSet<ObjId>,
) -> BTreeSet<ObjId> {
    let mut found = Vec::new();
    direct::each(doc, &mut |entry, annotation| {
        let popup = annotation.get(b"Popup");
        let popup = popup.and_then(|popup| chain::id(doc, popup));
        if popup.is_some_and(|id| leaving.contains(&id))
            || !links(doc, annotation, leaving).is_empty()
        {
            found.push(entry);
        }
    });
    let ids = found
        .into_iter()
        .filter_map(|entry| directs.add(doc, entry));
    ids.filter(|id| !leaving.contains(id)).collect()
}

/// Whether nothing of object `id`, an annotation or an `/Annots` array, is left once `leaving` are
/// removed. `ends` is one for all the objects asked about.
pub(crate) fn gone(
    doc: &Document,
    ends: &Ends,
    directs: &Directs,
    id: ObjId,
    leaving: &BTreeSet<ObjId>,
) -> bool {
    leaving.contains(&id)
        || doc.get(id).ok().flatten().is_some_and(|parsed| {
            let Body::Object(Object::Array(items)) = &parsed.body else {
                return false;
            };
            items.iter().enumerate().all(|(index, item)| {
                let direct = || {
                    directs.id(Entry {
                        holder: id,
                        page: false,
                        index,
                    })
                };
                let id = ends.id(doc.store(), item).or_else(direct);
                id.is_some_and(|id| leaving.contains(&id))
            })
        })
}

/// The objects a walk of the references from `queue` reaches, without the `/AP` of the annotations
/// `cut`; `None` — an object on the way cannot be read.
fn reached(
    doc: &Document,
    directs: &Directs,
    mut queue: Vec<ObjId>,
    cut: &BTreeSet<ObjId>,
) -> Option<BTreeSet<ObjId>> {
    let apart: BTreeSet<Entry> = cut.iter().filter_map(|id| directs.entry(*id)).collect();
    let holders: BTreeSet<ObjId> = apart.iter().map(|entry| entry.holder).collect();
    // The entries of the `/Annots` in `holder`, the ones of `apart` without their `/AP`.
    let entries = |holder: ObjId, page: bool, items: &[Object], queue: &mut Vec<ObjId>| {
        for (index, item) in items.iter().enumerate() {
            let entry = Entry {
                holder,
                page,
                index,
            };
            match item {
                Object::Dict(annotation) if apart.contains(&entry) => {
                    let kept = annotation.iter().filter(|(key, _)| key.as_bytes() != b"AP");
                    kept.for_each(|(_, value)| refs(value, queue));
                }
                item => refs(item, queue),
            }
        }
    };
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
            Body::Object(Object::Array(items)) if holders.contains(&id) => {
                entries(id, false, items, &mut queue);
                continue;
            }
            Body::Object(object) => {
                refs(object, &mut queue);
                continue;
            }
        };
        for (key, value) in dict.iter() {
            match value {
                Object::Array(items) if key.as_bytes() == b"Annots" && holders.contains(&id) => {
                    entries(id, true, items, &mut queue);
                }
                _ if key.as_bytes() != b"AP" || !cut.contains(&id) => refs(value, &mut queue),
                _ => {}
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
    directs: &Directs,
    popups: &BTreeSet<ObjId>,
    named: &BTreeSet<ObjId>,
) -> BTreeSet<ObjId> {
    let mut queue = Vec::new();
    for id in popups {
        directs.with(doc, *id, |annotation| {
            if let Some(appearance) = annotation.get(b"AP") {
                refs(appearance, &mut queue);
            }
        });
    }
    let Some(mut leaving) = reached(doc, directs, queue, popups) else {
        return BTreeSet::new();
    };
    leaving.retain(|id| named.contains(id));
    if !leaving.is_empty() {
        let mut queue = Vec::new();
        for (_, value) in doc.store().trailer().iter() {
            refs(value, &mut queue);
        }
        match reached(doc, directs, queue, popups) {
            Some(stays) => leaving.retain(|id| !stays.contains(id)),
            None => leaving.clear(),
        }
    }
    leaving
}

/// What leaves with `wanted`, or why `unlink` refuses the removal; read on the plan, no edit. A direct
/// annotation is on no list of `unlink`: no field tree and no `/Popup` can name it.
pub(crate) fn removal(
    doc: &Document,
    directs: &Directs,
    listed: &Listed,
    wanted: &BTreeSet<ObjId>,
) -> Result<BTreeSet<ObjId>, String> {
    let leaving = leaving(doc, directs, listed, wanted);
    match unlink(doc, &pairs(listed, &leaving)) {
        Ok(_) => Ok(leaving),
        Err(error) => Err(format!("annotation removal refused: {}", error.message)),
    }
}

/// What [`run`] did.
#[derive(Default)]
pub(crate) struct Removed {
    /// The annotations, popups taken along included.
    pub gone: Vec<ObjId>,
    pub links: Unlinked,
    /// The links the staying annotations lost.
    pub keys: Vec<(ObjId, Vec<String>)>,
}

/// Remove the annotations of `wanted` the pages still list (an earlier step may have taken
/// some): their entries leave `/Annots`, `unlink` edits the form and the `/Popup` keys, the staying
/// annotations lose their other links to them.
pub(crate) fn run(doc: &mut Document, wanted: &BTreeSet<ObjId>) -> Result<Removed, Error> {
    let listed = listed(doc);
    let directs = Directs::default();
    let leaving = leaving(doc, &directs, &listed, wanted);
    if leaving.is_empty() {
        return Ok(Removed::default());
    }
    let mut cuts: BTreeMap<ObjId, BTreeSet<removals::Cut>> = BTreeMap::new();
    for id in listed.keys().filter(|id| !leaving.contains(id)) {
        let keys = directs.with(doc, *id, |annotation| {
            self::links(doc, annotation, &leaving)
        });
        for key in keys.unwrap_or_default() {
            let list = cuts.entry(*id).or_default();
            list.insert((Vec::new(), Name::new(key)));
        }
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
    let keys = super::batch(doc, |batch| removals::run(batch, &cuts))?;
    Ok(Removed {
        gone: leaving.into_iter().collect(),
        links: report,
        keys,
    })
}
