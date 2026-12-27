//! The default optional content configuration under `X4` (ISO 15930-7, 6.24): `/D` gets the name a
//! file must give it, and its `/Order` the groups it lacks. An existing name is never changed,
//! `/ON`, `/OFF` and `/BaseState` neither; variants of `/Configs` are the author's to name and to
//! order.
use std::collections::BTreeSet;

use ifpdf_conform::Error;
use ifpdf_cos::{Name, ObjId, Object};
use ifpdf_model::Document;

use super::steps::{Hop, edit, ways};
use super::{Done, steps};
use crate::facts::{Got, got};
use crate::oc::{self, Config, Props};

/// The name of a default configuration without one.
const DEFAULT: &[u8] = b"Default";

/// Whether `/D` gets the name, or why not (`None`: it has one).
fn name(doc: &Document, props: &Props, own: &Config) -> Option<Result<(), String>> {
    match got(doc, own.dict.get(b"Name")) {
        Got::Missing => {}
        Got::Broken(reason) => return Some(Err(format!("/Name: {reason}"))),
        found => {
            return match found.object() {
                Some(Object::Str(_)) => None,
                _ => Some(Err(
                    "the /Name of the default configuration is no string".into()
                )),
            };
        }
    }
    if let Some(reason) = props.broken.first() {
        return Some(Err(reason.clone()));
    }
    let variants = || props.configs.iter().filter(|config| !config.default);
    // `/D` itself in `/Configs` would take the name twice.
    let itself = own.place.key.is_none()
        && variants()
            .any(|config| config.place.key.is_none() && config.place.object == own.place.object);
    let same = variants().any(|config| {
        matches!(got(doc, config.dict.get(b"Name")).object(),
            Some(Object::Str(bytes)) if oc::name_key(bytes) == oc::name_key(DEFAULT))
    });
    Some(if itself {
        Err("the default configuration is also listed in /Configs".into())
    } else if same {
        Err("a variant of /Configs already has the name \"Default\"".into())
    } else {
        Ok(())
    })
}

/// The complete `/Order` of `/D` and how many groups it lacked, or why it stays (`None`: it is
/// complete, empty or absent).
fn order(doc: &Document, props: &Props, own: &Config) -> Option<Result<(Object, usize), String>> {
    let found = got(doc, own.dict.get(b"Order"));
    match &found {
        Got::Missing => return None,
        Got::Broken(reason) => return Some(Err(format!("/Order: {reason}"))),
        _ => {}
    }
    if matches!(found.object(), Some(Object::Array(items)) if items.is_empty()) {
        return None;
    }
    if let Some(reason) = props.ocgs_broken.first().or(props.broken.first()) {
        return Some(Err(reason.clone()));
    }
    let missing = match props.missing(doc, &found) {
        Ok(missing) if missing.is_empty() => return None,
        Ok(missing) => missing,
        Err(reason) => return Some(Err(reason)),
    };
    let Some(Object::Array(items)) = found.object() else {
        return Some(Err(
            "the /Order of the default configuration is no array".into()
        ));
    };
    let mut items = items.clone();
    items.extend(missing.iter().map(|(_, held)| Object::Ref(*held)));
    Some(Ok((Object::Array(items), missing.len())))
}

/// The step. An indirect `/Order` becomes a direct one of `/D`: a variant may share it.
pub(super) fn run(doc: &mut Document) -> Result<Done, Error> {
    let mut done = Done::default();
    let props = match oc::props(doc) {
        Ok(Some(props)) => props,
        Ok(None) => return Ok(done),
        Err(reason) => {
            done.left.add(None, reason);
            return Ok(done);
        }
    };
    let Some(own) = props.configs.iter().find(|config| config.default) else {
        return Ok(done);
    };
    let Some(id) = own.place.object else {
        return Ok(done);
    };
    let mut set: Vec<(&str, Object)> = Vec::new();
    let mut tail = Vec::new();
    match name(doc, &props, own) {
        Some(Ok(())) => {
            set.push(("Name", Object::Str(DEFAULT.to_vec())));
            tail.push("the default configuration is named \"Default\"".to_owned());
        }
        Some(Err(reason)) => done.left.add(Some(id), reason),
        None => {}
    }
    match order(doc, &props, own) {
        Some(Ok((order, count))) => {
            set.push(("Order", order));
            tail.push(format!(
                "{count} layer(s) added to /Order: a viewer now lists them"
            ));
        }
        Some(Err(reason)) => done.left.add(Some(id), reason),
        None => {}
    }
    for variant in props.configs.iter().filter(|config| !config.default) {
        let at = variant.place.object;
        let name = got(doc, variant.dict.get(b"Name"));
        if !matches!(name.object(), Some(Object::Str(_))) {
            done.left
                .add(at, "a variant of /Configs without a string /Name");
        }
        let order = got(doc, variant.dict.get(b"Order"));
        let empty = matches!(order.object(), Some(Object::Array(items)) if items.is_empty());
        let lacks = |missing: Vec<_>| !missing.is_empty();
        if !order.missing() && !empty && props.missing(doc, &order).is_ok_and(lacks) {
            done.left
                .add(at, "a variant of /Configs with an incomplete /Order");
        }
    }
    if set.is_empty() {
        return Ok(done);
    }
    let path = own.place.key.as_deref().unwrap_or_default();
    let Some((object, way)) = place(doc, id, path) else {
        done.left.add(
            Some(id),
            "a default configuration the key path does not reach",
        );
        return Ok(done);
    };
    let mut object = object;
    edit(&mut object, &way, |slot| {
        if let Object::Dict(dict) = slot {
            for (key, value) in set {
                dict.insert(Name::new(key), value);
            }
        }
    });
    super::batch(doc, |batch| steps::lay(batch, id, object))?;
    done.objects = 1;
    done.tail = format!("; {}", tail.join(", "));
    Ok(done)
}

/// The object `id` to edit and the way of `path` in it.
fn place(doc: &Document, id: ObjId, path: &str) -> Option<(Object, Vec<Hop>)> {
    let object = steps::body(doc, id)?;
    let way = ways(&object, &BTreeSet::from([path])).remove(path)?;
    Some((object, way))
}
