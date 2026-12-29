//! The keys of a halftone parts 2/3 forbid (ISO 19005-2, 6.2.5; row 21), taken out where the halftone
//! is complete without them (`ifpdf_pdfx::halftone_incomplete`): the screens stay as the author set
//! them, so this is a fix at any policy.
//!
//! - `/HalftoneName` (6.2.5-5) is cut;
//! - `/TransferFunction /Identity` (6.2.5-6) is cut where no use of the object needs it (ISO 32000-1,
//!   Tables 130–134). A component that serves a primary ink and a use that needs the key stays for the
//!   latter, and the uses that must not have it get one copy without the two keys.
//!
//! Everything else keeps class `Remove`, the whole `/HT` (`removals.rs`): an incomplete halftone, a
//! wrong `/HalftoneType`, a `/TransferFunction` that is a function (a tone the author set), a missing
//! one, an object that is also the `/HT` of a state while an ink needs the key.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_conform::{Error, Place};
use ifpdf_cos::{Dict, Name, ObjId, Object, Put};
use ifpdf_model::{Batch, Document};

use super::removals::{Sets, Spot, dict_of, halftones_in, keys_of, set, walk};
use crate::chain::{self, Ends};
use crate::checks::objects::{NOT_COMPONENT, transfer_required};

const NAME: &[u8] = b"HalftoneName";
const TRANSFER: &[u8] = b"TransferFunction";

/// One edit of the step.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Change {
    /// The key leaves the dictionary.
    Cut(Spot, Name),
    /// The colourants of these type 5 halftones get one copy of the object without the two keys.
    Copy(ObjId, Vec<(Spot, Name)>),
}

/// A use of a halftone: the type 5 halftone and the colourant, `None` — the `/HT` of a state; whether
/// it needs `/TransferFunction`.
pub(crate) struct Use {
    ink: Option<(Spot, Name)>,
    needed: bool,
}

/// The uses of every halftone of the document.
pub(crate) type Uses = BTreeMap<Spot, Vec<Use>>;

/// The halftone `value`, the entry `key` of `holder`: a dictionary or a stream.
fn halftone(
    doc: &Document,
    ends: &Ends,
    holder: &Spot,
    key: &Name,
    value: &Object,
) -> Option<(Spot, Dict)> {
    match value {
        Object::Ref(_) => {
            let id = ends.id(doc.store(), value)?;
            let held = doc.get(id).ok()??;
            Some(((id, Vec::new()), dict_of(&held)?.clone()))
        }
        Object::Dict(dict) => {
            let mut way = holder.1.clone();
            way.push(key.clone());
            Some(((holder.0, way), dict.clone()))
        }
        _ => None,
    }
}

fn kind(doc: &Document, dict: &Dict) -> Option<i64> {
    chain::object(doc, dict.get(b"HalftoneType")?)?.as_int()
}

fn uses(doc: &Document) -> Uses {
    let store = doc.store();
    let ends = Ends::default();
    let (mut out, mut seen) = (Uses::new(), BTreeSet::new());
    let ht = Name::new(*b"HT");
    for number in 1..store.next_id().num {
        let Some(r#gen) = store.live_gen(number) else {
            continue;
        };
        let id = ObjId { num: number, r#gen };
        let held = store.get(id).ok().flatten();
        let Some(dict) = held.as_deref().and_then(dict_of) else {
            continue;
        };
        halftones_in(dict, store.limits().depth, &mut |path, value| {
            let Some((spot, dict)) = halftone(doc, &ends, &(id, path), &ht, value) else {
                return;
            };
            if !seen.insert(spot.clone()) {
                return;
            }
            let needed = transfer_required(None, false);
            let top = Use { ink: None, needed };
            out.entry(spot.clone()).or_default().push(top);
            if kind(doc, &dict) != Some(5) {
                return;
            }
            let components: Vec<_> = dict
                .iter()
                .filter(|(ink, _)| !NOT_COMPONENT.contains(&ink.as_bytes()))
                .filter_map(|(ink, value)| Some((ink, halftone(doc, &ends, &spot, ink, value)?.0)))
                .collect();
            let nonprimary = components.iter().any(|(ink, _)| {
                ink.as_bytes() != b"Default" && transfer_required(Some(ink.as_bytes()), false)
            });
            for (ink, component) in components {
                let needed = transfer_required(Some(ink.as_bytes()), nonprimary);
                let ink = Some((spot.clone(), ink.clone()));
                out.entry(component).or_default().push(Use { ink, needed });
            }
        });
    }
    out
}

/// The edits for the finding of `rule` (local id) at `place`; `None` — the step cannot make them.
/// `known` holds the uses, scanned once.
pub(crate) fn fix_for(
    doc: &Document,
    rule: &str,
    place: &Place,
    known: &mut Option<Uses>,
) -> Option<Vec<Change>> {
    if place.span.is_some() || !matches!(rule, "6.2.5-5" | "6.2.5-6") {
        return None;
    }
    let way = place.key.as_deref().map_or(Some(Vec::new()), keys_of)?;
    let spot = (place.object?, way);
    let held = doc.get(spot.0).ok()??;
    let dict = walk(dict_of(&held)?, &spot.1)?;
    if ifpdf_pdfx::halftone_incomplete(doc, dict).is_some() {
        return None;
    }
    let uses = known.get_or_insert_with(|| uses(doc)).get(&spot)?;
    // A type 5 halftone in place of a component defines no screen (ISO 32000-1, Table 134).
    if uses.iter().any(|used| used.ink.is_some()) && kind(doc, dict) != Some(1) {
        return None;
    }
    if rule == "6.2.5-5" {
        return Some(vec![Change::Cut(spot, Name::new(NAME))]);
    }
    let transfer = chain::object(doc, dict.get(TRANSFER)?)?;
    if transfer.as_name() != Some(b"Identity") {
        return None;
    }
    if uses.iter().all(|used| !used.needed) {
        return Some(vec![Change::Cut(spot, Name::new(TRANSFER))]);
    }
    let without = uses.iter().filter(|used| !used.needed);
    let inks: Option<Vec<_>> = without.map(|used| used.ink.clone()).collect();
    // The `/HT` of a state (no ink) cannot be told apart from the use that needs the key.
    inks.filter(|inks| !inks.is_empty() && spot.1.is_empty())
        .map(|inks| vec![Change::Copy(spot.0, inks)])
}

/// Make the edits; returns the number of objects changed, copies included.
pub(crate) fn run(batch: &mut Batch<'_>, changes: &BTreeSet<Change>) -> Result<usize, Error> {
    let mut sets = Sets::new();
    let mut copies = 0;
    for change in changes {
        match change {
            Change::Cut((id, way), key) => {
                let sets = sets.entry(*id).or_default();
                sets.push((way.clone(), key.clone(), None));
            }
            Change::Copy(id, inks) => {
                let held = batch.store().get(*id)?;
                let Some(mut copy) = held.as_deref().and_then(dict_of).cloned() else {
                    continue;
                };
                copy.remove(NAME);
                copy.remove(TRANSFER);
                let copy = batch.add(Put::Object(Object::Dict(copy)))?;
                copies += 1;
                for ((five, way), ink) in inks {
                    let sets = sets.entry(*five).or_default();
                    sets.push((way.clone(), ink.clone(), Some(Object::Ref(copy))));
                }
            }
        }
    }
    let changed = sets.len() + copies;
    set(batch, sets)?;
    Ok(changed)
}
