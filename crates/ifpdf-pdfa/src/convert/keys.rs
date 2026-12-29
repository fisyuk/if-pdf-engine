//! `Fix` steps that edit keys of one object:
//!
//! - rendering intent name outside the four in a dictionary (row 22; parts 2/3 6.2.6-1, part 1
//!   6.2.9-1): `/RI` of an ExtGState, `/Intent` of an image → `/RelativeColorimetric` (ISO 32000-1,
//!   8.6.5.8: a reader uses it for an intent it does not recognize, so the page renders the same).
//!   `ri` in a content stream stays class `Cannot`;
//! - `/BM` of an ExtGState as an array with a mode the part does not allow (parts 2/3 6.2.10-1,
//!   part 1 6.4-4): the mode a reader takes of it (ISO 32000-1, 11.6.3), where the part allows that
//!   mode. A single name of an unknown mode stays class `Cannot`;
//! - parts 2/3 `CharSet`, `CIDSet` that do not list the program (row 31; 6.2.11.4.2-1, -2): the key
//!   is removed from the font descriptor (ISO 19005-2, 6.2.11.4.2 asks for them only "if" present).
//!   Part 1 builds them from the program: not here, class `Cannot`;
//! - part 1 `/C`, `/IC` of an annotation with an appearance stream (row 38; 6.5.3-3): the keys are
//!   removed, the appearance is drawn from `/AP`;
//! - parts 2/3 `/AP` of a pop-up annotation (own rule 5.1-3; ISO 32000-1, 12.5.6.14): the key is
//!   removed;
//! - parts 2/3 a page that inherits `/Resources` from `/Pages` (row 14; 6.2.2-2): the page gets the
//!   same reference, which is the value it inherited (ISO 32000-1, 7.7.3.4). A direct dictionary of
//!   an ancestor is copied once into a new indirect object, and every page that inherits it gets
//!   the reference to that object: the output grows by one dictionary per ancestor, not per page
//!   (principle 3). A form, pattern or Type 3 glyph without its own stays class `Cannot`;
//!
//! - part 1 `/N` of the `DestOutputProfile` of an output intent that does not match the profile
//!   (6.2.3.2-2; T130): `/N` is written from the data colour space of the profile header (ISO
//!   32000-1, 8.6.5.5, Table 66). The intent profile colours nothing on the page, so the page
//!   renders the same; `/N` of an `ICCBased` space stays class `Cannot`.
//!
//! An edit names an object and the way of direct dictionaries in it, the one the finding gives; an
//! ExtGState is reached so in its page or category object. A way that was cut, leads nowhere or goes
//! through an array stays class `Cannot`.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_conform::{Error, Place};
use std::sync::Arc;

use ifpdf_cos::{Body, Dict, ErrorKind, Name, ObjId, Object, Parsed, Put};
use ifpdf_model::{Batch, Document};

use super::direct::Directs;
use super::removals::{Path, at, dict_of as held_dict, keys_of, walk};
use crate::chain::{self, Ends};
use crate::checks::objects::{blend_ok, blend_taken, tails};

/// One edit of the step.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Fix {
    /// `/RI` (ExtGState) or `/Intent` (image) → `/RelativeColorimetric`.
    Intent(&'static str),
    /// `/BM` (ExtGState) → this mode.
    Blend(&'static [u8]),
    /// `/CharSet` removed from a font descriptor.
    CharSet,
    /// `/CIDSet` removed from a font descriptor.
    CidSet,
    /// `/C` and `/IC` removed from an annotation with `/AP`.
    Colours,
    /// `/AP` removed from a pop-up annotation.
    Appearance,
    /// The inherited `/Resources` put in the page.
    Resources,
    /// `/N` of an output intent profile set to the channels of its header.
    Channels(i64),
}

/// An object, the way of a dictionary in it and the edit of that dictionary.
pub(crate) type Edit = (ObjId, (Path, Fix));

/// Levels of `/Parent` walked for an inherited `/Resources` (a cycle ends here).
const PARENTS: usize = 64;

/// The four rendering intents (ISO 32000-1, 8.6.5.8, Table 70).
const INTENTS: [&[u8]; 4] = [
    b"RelativeColorimetric",
    b"AbsoluteColorimetric",
    b"Perceptual",
    b"Saturation",
];

/// Rule numbers of part `number` this step may fix.
pub(crate) fn rules(number: u8) -> &'static [&'static str] {
    if number == 1 {
        &["6.2.9-1", "6.5.3-3"]
    } else {
        &[
            "6.2.6-1",
            "6.2.11.4.2-1",
            "6.2.11.4.2-2",
            "6.2.2-2",
            "5.1-3",
        ]
    }
}

fn body(doc: &Document, id: ObjId) -> Option<Body> {
    Some(chain::get(doc, id).ok()??.1.body.clone())
}

fn dict_of(doc: &Document, object: &Object) -> Option<Dict> {
    match object {
        Object::Dict(dict) => Some(dict.clone()),
        Object::Ref(id) => match body(doc, *id)? {
            Body::Object(Object::Dict(dict)) => Some(dict),
            _ => None,
        },
        _ => None,
    }
}

/// The font of the finding object `id` that holds the descriptor (the first descendant
/// of a Type0 font, else the font itself) and its indirect font descriptor, the object at the end
/// of the references.
pub(crate) fn descriptor(doc: &Document, id: ObjId) -> Option<(Dict, ObjId)> {
    let font = dict_of(doc, &Object::Ref(id))?;
    let holder = match font.get(b"DescendantFonts") {
        Some(descendants) => {
            let items = match descendants {
                Object::Array(items) => items.clone(),
                Object::Ref(array) => match body(doc, *array)? {
                    Body::Object(Object::Array(items)) => items,
                    _ => return None,
                },
                _ => return None,
            };
            dict_of(doc, items.first()?)?
        }
        None => font,
    };
    let descriptor = chain::id(doc, holder.get(b"FontDescriptor")?)?;
    Some((holder, descriptor))
}

/// Where an inherited `/Resources` comes from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Source {
    /// The ancestor holds a reference to this object.
    Shared(ObjId),
    /// This ancestor holds a direct dictionary.
    Direct(ObjId),
}

/// `/Resources` a page dictionary without its own inherits from its `/Parent` chain. The
/// nodes are read by borrowing (a `/Pages` node is never cloned), and `memo` keeps the
/// answer per node, so the pages of one node walk the chain once.
fn inherited(
    get: &dyn Fn(ObjId) -> Option<Arc<Parsed>>,
    page: &Dict,
    memo: &mut BTreeMap<ObjId, Option<Source>>,
) -> Option<Source> {
    let mut walked = Vec::new();
    let mut parent = page.get(b"Parent").and_then(Object::as_ref_id);
    let mut answer = None;
    let mut settled = false;
    for _ in 0..PARENTS {
        let Some(id) = parent else {
            settled = true;
            break;
        };
        if let Some(known) = memo.get(&id) {
            answer = *known;
            settled = true;
            break;
        }
        walked.push(id);
        settled = true;
        let Some(parsed) = get(id) else {
            break;
        };
        let Body::Object(Object::Dict(node)) = &parsed.body else {
            break;
        };
        match node.get(b"Resources") {
            Some(Object::Ref(target)) => answer = Some(Source::Shared(*target)),
            Some(Object::Dict(_)) => answer = Some(Source::Direct(id)),
            Some(_) => {}
            None => {
                parent = node.get(b"Parent").and_then(Object::as_ref_id);
                settled = false;
                continue;
            }
        }
        break;
    }
    // A chain cut by `PARENTS` is not an answer for the nodes above the cut.
    if settled {
        for id in walked {
            memo.insert(id, answer);
        }
    }
    answer
}

fn bad_intent(doc: &Document, value: Option<&Object>) -> bool {
    value
        .and_then(|value| chain::object(doc, value))
        .is_some_and(|value| !value.as_name().is_some_and(|name| INTENTS.contains(&name)))
}

/// The way to a dictionary in an object, `None` for a finding in a stream.
fn path(place: &Place) -> Option<Path> {
    if place.span.is_some() {
        return None;
    }
    place.key.as_deref().map_or(Some(Vec::new()), keys_of)
}

/// The edit of a `/BM` array for the finding of `rule` at `place`: the object, the way of the state
/// and the mode a reader takes. `None` — another rule, no array, or a mode part `number` bans.
pub(crate) fn blend_for(doc: &Document, number: u8, rule: &str, place: &Place) -> Option<Edit> {
    if rule != tails(number).bm {
        return None;
    }
    let (id, path) = (place.object?, path(place)?);
    let held = doc.get(id).ok()??;
    let value = walk(held_dict(&held)?, &path)?.get(b"BM")?;
    let Some(Object::Array(items)) = chain::object(doc, value) else {
        return None;
    };
    let mode = blend_taken(&items, |item| chain::object(doc, item));
    blend_ok(number, mode).then_some((id, (path, Fix::Blend(mode))))
}

/// The edit for the finding of `rule` of part `number` at `place`, if this step can make it.
pub(crate) fn fix_for(
    doc: &Document,
    directs: &Directs,
    number: u8,
    rule: &str,
    place: &Place,
) -> Option<Edit> {
    let id = place.object?;
    let (id, fix) = match (number == 1, rule) {
        (true, "6.2.9-1") | (false, "6.2.6-1") => {
            let path = path(place)?;
            let held = doc.get(id).ok()??;
            let key = match &held.body {
                Body::Stream(_) if path.is_empty() => "Intent",
                _ => "RI",
            };
            let value = walk(held_dict(&held)?, &path)?.get(key.as_bytes());
            return bad_intent(doc, value).then_some((id, (path, Fix::Intent(key))));
        }
        (false, "6.2.11.4.2-1" | "6.2.11.4.2-2") => {
            let (key, fix) = if rule.ends_with("-1") {
                (b"CharSet".as_slice(), Fix::CharSet)
            } else {
                (b"CIDSet".as_slice(), Fix::CidSet)
            };
            let (_, descriptor) = descriptor(doc, id)?;
            let found = dict_of(doc, &Object::Ref(descriptor))?;
            found.get(key).is_some().then_some((descriptor, fix))?
        }
        (false, "6.2.2-2") => {
            let page = dict_of(doc, &Object::Ref(id))?;
            let kind = page.get(b"Type").and_then(|kind| chain::object(doc, kind));
            let own = kind.is_some_and(|kind| kind.as_name() == Some(b"Page".as_slice()))
                && page.get(b"Resources").is_none();
            let get = |id: ObjId| Some(chain::get(doc, id).ok()??.1);
            (own && inherited(&get, &page, &mut BTreeMap::new()).is_some())
                .then_some((id, Fix::Resources))?
        }
        (false, "5.1-3") => {
            let drawn = directs.with(doc, id, |annotation| {
                let kind = annotation.get(b"Subtype");
                let kind = kind.and_then(|kind| chain::object(doc, kind));
                let popup = kind.is_some_and(|kind| kind.as_name() == Some(b"Popup".as_slice()));
                popup && annotation.get(b"AP").is_some()
            })?;
            drawn.then_some((id, Fix::Appearance))?
        }
        (true, "6.5.3-3") => {
            let drawn = directs.with(doc, id, |annotation| {
                let colours = annotation.get(b"C").is_some() || annotation.get(b"IC").is_some();
                colours && annotation.get(b"AP").is_some()
            })?;
            drawn.then_some((id, Fix::Colours))?
        }
        _ => return None,
    };
    Some((id, (Vec::new(), fix)))
}

/// Put the inherited `/Resources` in the pages of [`Fix::Resources`]. The copy of a direct dictionary
/// is taken as it stands, so this runs after every step that edits a value in it.
pub(crate) fn resources(
    batch: &mut Batch<'_>,
    fixes: &BTreeMap<ObjId, BTreeSet<(Path, Fix)>>,
) -> Result<(), Error> {
    let ends = Ends::default();
    let mut memo = BTreeMap::new();
    // The indirect copy of a direct `/Resources`, by the ancestor that holds it.
    let mut copies: BTreeMap<ObjId, ObjId> = BTreeMap::new();
    let pages = fixes
        .iter()
        .filter(|(_, list)| list.iter().any(|(_, fix)| *fix == Fix::Resources));
    for (&id, _) in pages {
        let source = {
            let get = |id: ObjId| Some(ends.get(batch.store(), id).ok()??.1);
            match get(id).as_deref().map(|parsed| &parsed.body) {
                Some(Body::Object(Object::Dict(page))) => inherited(&get, page, &mut memo),
                _ => None,
            }
        };
        let target = match source {
            Some(Source::Shared(target)) => target,
            Some(Source::Direct(holder)) => match copies.get(&holder) {
                Some(copy) => *copy,
                None => {
                    let held = ends.get(batch.store(), holder).ok().flatten();
                    let held = held.map(|(_, parsed)| parsed);
                    let direct = match held.as_deref().map(|parsed| &parsed.body) {
                        Some(Body::Object(Object::Dict(node))) => node.get(b"Resources").cloned(),
                        _ => None,
                    };
                    let Some(value) = direct else { continue };
                    let copy = batch.add(Put::Object(value))?;
                    copies.insert(holder, copy);
                    copy
                }
            },
            None => continue,
        };
        batch.edit(id, |put| {
            if let Put::Object(Object::Dict(page)) = put {
                page.insert(Name::new("Resources"), Object::Ref(target));
            }
            Ok(())
        })?;
    }
    Ok(())
}

/// Make the edits but [`Fix::Resources`], which [`resources`] makes later.
pub(crate) fn run(
    batch: &mut Batch<'_>,
    fixes: &BTreeMap<ObjId, BTreeSet<(Path, Fix)>>,
) -> Result<(), Error> {
    for (&id, list) in fixes {
        if list.iter().all(|(_, fix)| *fix == Fix::Resources) {
            continue;
        }
        batch.edit(id, |put| {
            let dict = match put {
                Put::Stream { dict, .. } | Put::Object(Object::Dict(dict)) => dict,
                Put::Object(_) => {
                    return Err(ifpdf_cos::Error::new(
                        ErrorKind::Malformed,
                        "the object is not a dictionary".to_owned(),
                    ));
                }
            };
            for (path, fix) in list {
                at(dict, path, &mut |dict| match fix {
                    Fix::Intent(key) => {
                        let intent = Object::Name(Name::new("RelativeColorimetric"));
                        dict.insert(Name::new(*key), intent);
                    }
                    Fix::Blend(mode) => {
                        dict.insert(Name::new(*b"BM"), Object::Name(Name::new(*mode)));
                    }
                    Fix::CharSet => {
                        dict.remove(b"CharSet");
                    }
                    Fix::CidSet => {
                        dict.remove(b"CIDSet");
                    }
                    Fix::Colours => {
                        dict.remove(b"C");
                        dict.remove(b"IC");
                    }
                    Fix::Appearance => {
                        dict.remove(b"AP");
                    }
                    Fix::Channels(n) => {
                        dict.insert(Name::new("N"), Object::Int(*n));
                    }
                    Fix::Resources => {}
                });
            }
            Ok(())
        })?;
    }
    Ok(())
}
