//! `Fix` steps that edit keys of one object:
//!
//! - rendering intent name outside the four in a dictionary (row 22; parts 2/3 6.2.6-1, part 1
//!   6.2.9-1): `/RI` of an ExtGState, `/Intent` of an image → `/RelativeColorimetric` (ISO 32000-1,
//!   8.6.5.8: a reader uses it for an intent it does not recognize, so the page renders the same).
//!   `ri` in a content stream stays class `Cannot`;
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
//! Only indirect objects are edited; anything else stays class `Cannot`.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_conform::Error;
use std::sync::Arc;

use ifpdf_cos::{Body, Dict, ErrorKind, Name, ObjId, Object, Parsed, Put};
use ifpdf_model::{Batch, Document};

use crate::chain::{self, Ends};

/// One edit of the step.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Fix {
    /// `/RI` (ExtGState) or `/Intent` (image) → `/RelativeColorimetric`.
    Intent,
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

/// The object to edit and its fix for rule `rule` of part `number` found on object `id`,
/// if this step can make it.
pub(crate) fn fix_for(doc: &Document, number: u8, rule: &str, id: ObjId) -> Option<(ObjId, Fix)> {
    match (number == 1, rule) {
        (true, "6.2.9-1") | (false, "6.2.6-1") => {
            let bad = match body(doc, id)? {
                Body::Object(Object::Dict(dict)) => bad_intent(doc, dict.get(b"RI")),
                Body::Stream(stream) => bad_intent(doc, stream.dict.get(b"Intent")),
                Body::Object(_) => false,
            };
            bad.then_some((id, Fix::Intent))
        }
        (false, "6.2.11.4.2-1" | "6.2.11.4.2-2") => {
            let (key, fix) = if rule.ends_with("-1") {
                (b"CharSet".as_slice(), Fix::CharSet)
            } else {
                (b"CIDSet".as_slice(), Fix::CidSet)
            };
            let (_, descriptor) = descriptor(doc, id)?;
            let found = dict_of(doc, &Object::Ref(descriptor))?;
            found.get(key).is_some().then_some((descriptor, fix))
        }
        (false, "6.2.2-2") => {
            let page = dict_of(doc, &Object::Ref(id))?;
            let kind = page.get(b"Type").and_then(|kind| chain::object(doc, kind));
            let own = kind.is_some_and(|kind| kind.as_name() == Some(b"Page".as_slice()))
                && page.get(b"Resources").is_none();
            let get = |id: ObjId| Some(chain::get(doc, id).ok()??.1);
            (own && inherited(&get, &page, &mut BTreeMap::new()).is_some())
                .then_some((id, Fix::Resources))
        }
        (false, "5.1-3") => {
            let annotation = dict_of(doc, &Object::Ref(id))?;
            let kind = annotation.get(b"Subtype");
            let kind = kind.and_then(|kind| chain::object(doc, kind));
            let popup = kind.is_some_and(|kind| kind.as_name() == Some(b"Popup".as_slice()));
            (popup && annotation.get(b"AP").is_some()).then_some((id, Fix::Appearance))
        }
        (true, "6.5.3-3") => {
            let annotation = dict_of(doc, &Object::Ref(id))?;
            let colours = annotation.get(b"C").is_some() || annotation.get(b"IC").is_some();
            (colours && annotation.get(b"AP").is_some()).then_some((id, Fix::Colours))
        }
        _ => None,
    }
}

/// Make the edits; returns the number of objects changed.
pub(crate) fn run(
    batch: &mut Batch<'_>,
    fixes: &BTreeMap<ObjId, BTreeSet<Fix>>,
) -> Result<usize, Error> {
    let ends = Ends::default();
    let mut memo = BTreeMap::new();
    // The indirect copy of a direct `/Resources`, by the ancestor that holds it.
    let mut copies: BTreeMap<ObjId, ObjId> = BTreeMap::new();
    for (&id, list) in fixes {
        let resources = if list.contains(&Fix::Resources) {
            let source = {
                let get = |id: ObjId| Some(ends.get(batch.store(), id).ok()??.1);
                match get(id).as_deref().map(|parsed| &parsed.body) {
                    Some(Body::Object(Object::Dict(page))) => inherited(&get, page, &mut memo),
                    _ => None,
                }
            };
            match source {
                Some(Source::Shared(target)) => Some(Object::Ref(target)),
                Some(Source::Direct(holder)) => match copies.get(&holder) {
                    Some(copy) => Some(Object::Ref(*copy)),
                    None => {
                        let held = ends.get(batch.store(), holder).ok().flatten();
                        let held = held.map(|(_, parsed)| parsed);
                        let direct = match held.as_deref().map(|parsed| &parsed.body) {
                            Some(Body::Object(Object::Dict(node))) => {
                                node.get(b"Resources").cloned()
                            }
                            _ => None,
                        };
                        match direct {
                            Some(value) => {
                                let copy = batch.add(Put::Object(value))?;
                                copies.insert(holder, copy);
                                Some(Object::Ref(copy))
                            }
                            None => None,
                        }
                    }
                },
                None => None,
            }
        } else {
            None
        };
        batch.edit(id, |put| {
            let (dict, stream) = match put {
                Put::Stream { dict, .. } => (dict, true),
                Put::Object(Object::Dict(dict)) => (dict, false),
                Put::Object(_) => {
                    return Err(ifpdf_cos::Error::new(
                        ErrorKind::Malformed,
                        "the object is not a dictionary".to_owned(),
                    ));
                }
            };
            for fix in list {
                match fix {
                    Fix::Intent => {
                        let key = if stream { "Intent" } else { "RI" };
                        dict.insert(
                            Name::new(key),
                            Object::Name(Name::new("RelativeColorimetric")),
                        );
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
                    Fix::Resources => {
                        if let Some(resources) = &resources {
                            dict.insert(Name::new("Resources"), resources.clone());
                        }
                    }
                }
            }
            Ok(())
        })?;
    }
    Ok(fixes.len())
}
