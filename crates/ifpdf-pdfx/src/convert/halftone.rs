//! The keys of a halftone 15930-7, 6.13 forbids: `/HalftoneName`, and `/TransferFunction` outside
//! the components of a type 5 halftone for nonprimary inks and its `/Default` (ISO 32000-2,
//! 10.6.5). The check gives the halftones and the places
//! ([`Objects::screens`](crate::walk::Objects)); this step edits only halftones complete without
//! the name, and only a `/TransferFunction` that is the name `/Identity`: a function is a tone the
//! author set. What it leaves, R1 finds.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_conform::{Error, Limits, Part};
use ifpdf_cos::{Dict, Name, ObjId, Object, Put};
use ifpdf_model::Document;

use super::steps::{Hop, edit, reach, ways};
use super::{Done, steps};
use crate::facts::{Facts, got};
use crate::walk::Screen;

const NAME: &[u8] = b"HalftoneName";
const TRANSFER: &[u8] = b"TransferFunction";

/// `dict` is a type 1 halftone that defines its screen by its own entries (ISO 32000-2, Table 128).
fn screen(doc: &Document, dict: &Dict) -> bool {
    let number = |key: &[u8]| {
        matches!(
            got(doc, dict.get(key)).object(),
            Some(Object::Int(_) | Object::Real(_))
        )
    };
    let spot = got(doc, dict.get(b"SpotFunction"));
    kind(doc, dict) == Some(1)
        && number(b"Frequency")
        && number(b"Angle")
        && (spot.stream().is_some()
            || matches!(
                spot.object(),
                Some(Object::Name(_) | Object::Array(_) | Object::Dict(_))
            ))
}

fn kind(doc: &Document, dict: &Dict) -> Option<i64> {
    match got(doc, dict.get(b"HalftoneType")).object() {
        Some(Object::Int(kind)) => Some(*kind),
        _ => None,
    }
}

/// Why the halftone does not define its screens without a name; `None` when it does.
pub fn halftone_incomplete(doc: &Document, dict: &Dict) -> Option<&'static str> {
    match kind(doc, dict) {
        Some(1) if screen(doc, dict) => None,
        Some(1) => Some("a type 1 halftone without /Frequency, /Angle or /SpotFunction"),
        Some(5) => {
            let mut default = false;
            for (key, value) in dict.iter() {
                if [b"Type".as_slice(), b"HalftoneType", NAME].contains(&key.as_bytes()) {
                    continue;
                }
                let found = got(doc, Some(value));
                if found.missing() {
                    continue;
                }
                if !found
                    .object()
                    .and_then(Object::as_dict)
                    .is_some_and(|dict| screen(doc, dict))
                {
                    return Some(
                        "a type 5 halftone with a component that is no complete type 1 halftone",
                    );
                }
                default |= key.as_bytes() == b"Default";
            }
            (!default).then_some("a type 5 halftone without /Default")
        }
        _ => Some("/HalftoneType is not 1 or 5"),
    }
}

/// An edit of one halftone dictionary.
enum Change {
    Remove(&'static [u8]),
    /// The colourant refers to the copy of this number.
    Point(Name, usize),
}

/// The edits by object, each with the way to the dictionary.
type Changes = BTreeMap<ObjId, Vec<(Vec<Hop>, Change)>>;

/// The objects of the reported halftones and of the type 5 halftones to edit with them, and the
/// way of each key path in its object.
type Places = BTreeMap<ObjId, (Object, BTreeMap<String, Vec<Hop>>)>;

fn places(doc: &Document, screens: &BTreeMap<(ObjId, String), Screen>) -> Places {
    let mut paths: BTreeMap<ObjId, BTreeSet<&str>> = BTreeMap::new();
    for screen in screens.values() {
        paths.entry(screen.object).or_default().insert(&screen.key);
        for (five, key, _) in screen.transfer.iter().flat_map(|transfer| &transfer.inks) {
            paths.entry(*five).or_default().insert(key);
        }
    }
    let mut out = Places::new();
    for (id, paths) in paths {
        if let Some(object) = steps::body(doc, id) {
            let ways = ways(&object, &paths);
            out.insert(id, (object, ways));
        }
    }
    out
}

/// Halftones the walk did not list.
const OVER: &str = "halftones past the cap of bytes of their key paths";

/// The step over the halftones the judged parts report, by object and key path. Copies follow
/// that order.
pub(super) fn run(
    doc: &mut Document,
    parts: &[&'static Part],
    limits: &Limits,
) -> Result<Done, Error> {
    let mut screens: BTreeMap<(ObjId, String), Screen> = BTreeMap::new();
    let mut done = Done::default();
    for part in parts {
        let facts = Facts::read(doc, part, limits);
        if facts.objects().screens_over {
            done.left.add(None, OVER);
        }
        for screen in &facts.objects().screens {
            screens.insert((screen.object, screen.key.clone()), screen.clone());
        }
    }
    let mut places = places(doc, &screens);
    let way = |id: ObjId, key: &str| Some(places.get(&id)?.1.get(key)?.clone());
    let mut changes = Changes::new();
    let mut copies: Vec<Dict> = Vec::new();
    let (mut names, mut transfers) = (0, 0);
    for screen in screens.values() {
        let id = screen.object;
        let found = way(id, &screen.key).and_then(|way| {
            let dict = reach(&places.get(&id)?.0, &way)?.as_dict()?.clone();
            Some((way, dict))
        });
        let Some((at, dict)) = found else {
            done.left
                .add(Some(id), "a halftone the key path does not reach");
            continue;
        };
        if let Some(reason) = halftone_incomplete(doc, &dict) {
            done.left.add(Some(id), reason);
            continue;
        }
        if screen.name {
            names += 1;
            let change = (at.clone(), Change::Remove(NAME));
            changes.entry(id).or_default().push(change);
        }
        let Some(transfer) = &screen.transfer else {
            continue;
        };
        let value = got(doc, dict.get(TRANSFER));
        if value.object().and_then(Object::as_name) != Some(b"Identity") {
            done.left.add(
                Some(id),
                "a /TransferFunction that is not /Identity: a tone the author set",
            );
        } else if !transfer.needed {
            transfers += 1;
            let change = (at, Change::Remove(TRANSFER));
            changes.entry(id).or_default().push(change);
        } else if transfer.top {
            done.left.add(
                Some(id),
                "a /TransferFunction of a component that is also the /HT of a graphics state",
            );
        } else {
            // One component for a primary ink, which must not have the key, and a place that must:
            // the primary inks get a copy without it.
            let fives: Option<Vec<_>> = transfer
                .inks
                .iter()
                .map(|(five, key, ink)| Some((*five, way(*five, key)?, ink)))
                .collect();
            let Some(fives) = fives else {
                done.left
                    .add(Some(id), "a type 5 halftone the key path does not reach");
                continue;
            };
            let mut copy = dict;
            copy.remove(NAME);
            copy.remove(TRANSFER);
            for (five, way, ink) in fives {
                let change = (way, Change::Point(ink.clone(), copies.len()));
                changes.entry(five).or_default().push(change);
            }
            copies.push(copy);
            transfers += 1;
        }
    }
    if changes.is_empty() {
        return Ok(done);
    }
    let mut edits = Vec::new();
    for (id, changes) in changes {
        if let Some((object, _)) = places.remove(&id) {
            edits.push((id, object, changes));
        }
    }
    done.objects = edits.len() + copies.len();
    super::batch(doc, |batch| {
        let copies = copies
            .into_iter()
            .map(|copy| batch.add(Put::Object(Object::Dict(copy))))
            .collect::<Result<Vec<ObjId>, _>>()?;
        for (id, mut object, changes) in edits {
            for (way, change) in changes {
                edit(&mut object, &way, |slot| {
                    let Object::Dict(dict) = slot else { return };
                    match change {
                        Change::Remove(key) => {
                            dict.remove(key);
                        }
                        Change::Point(ink, copy) => {
                            if let Some(copy) = copies.get(copy) {
                                dict.insert(ink, Object::Ref(*copy));
                            }
                        }
                    }
                });
            }
            steps::lay(batch, id, object)?;
        }
        Ok(())
    })?;
    let mut parts = Vec::new();
    if names > 0 {
        parts.push(format!("/HalftoneName removed from {names}"));
    }
    if transfers > 0 {
        parts.push(format!(
            "/TransferFunction /Identity of primary inks from {transfers}"
        ));
    }
    done.tail = format!(
        "; {}: no screen is asked for by name, the device screens by the halftone's frequency, angle and spot function or by its own",
        parts.join(", ")
    );
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tally::{open, pages};

    #[test]
    fn a_long_name_reaches_its_halftone() {
        let name = "N".repeat(200);
        let one = "<< /HalftoneType 1 /Frequency 60 /Angle 0 /SpotFunction /Round >>";
        let screen = format!("<< /HalftoneType 5 /HalftoneName (x) /Default {one} >>");
        let mut bodies = pages("", 4, 1, "");
        bodies[2] = format!("<< /{name} << /Type /ExtGState /HT {screen} >> >>");
        let mut doc = open(&bodies);
        let done = run(&mut doc, &[&crate::X4], &Limits::default()).expect("the step");
        assert_eq!(done.objects, 1);
        let object = steps::body(&doc, ObjId::new(3, 0)).expect("the holder");
        let way = [
            Hop::Key(Name::new(name.as_str())),
            Hop::Key(Name::new(b"HT")),
        ];
        let left = reach(&object, &way)
            .and_then(Object::as_dict)
            .expect("the halftone");
        assert!(left.get(NAME).is_none() && left.get(b"Default").is_some());

        // The key paths have no room: the step says what it did not look at.
        let mut doc = open(&bodies);
        crate::walk::SCREENS_OFF.set(true);
        let done = run(&mut doc, &[&crate::X4], &Limits::default()).expect("the step");
        crate::walk::SCREENS_OFF.set(false);
        assert_eq!(done.objects, 0);
        assert!(done.left.reasons.iter().any(|(reason, ..)| reason == OVER));
    }
}
