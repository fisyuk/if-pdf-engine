//! `Fix` step of embedded file specifications (row 48): part 2 — `/UF` from `/F`, where it has no
//! value; part 3 — `/Subtype /application#2Foctet-stream` on an embedded file stream without one,
//! `/AFRelationship /Unspecified` (ISO 19005-3, Annex E.2), the specification added to `/AF` of the
//! catalog when nothing associates it (Annex E.3). Only indirect specifications are edited; a
//! direct one stays class `Cannot`.
use std::collections::BTreeMap;

use ifpdf_conform::Error;
use ifpdf_cos::{Body, ErrorKind, Name, ObjId, Object, Put};
use ifpdf_model::{Batch, Document};

use crate::chain::{self, Ends};
use crate::checks::objects::given;

/// One edit of the step.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Fix {
    /// 6.8-2: `/UF` from `/F`.
    Unicode,
    /// 6.8-1: MIME type of an embedded file stream.
    Mime,
    /// 6.8-3: `/AFRelationship /Unspecified`.
    Relationship,
    /// 6.8-4: the specification into `/AF` of the catalog.
    Associate,
}

/// The fix of rule `rule` (clause and number) on object `id`, if this step can make it.
pub(crate) fn fix_for(doc: &Document, rule: &str, id: ObjId) -> Option<Fix> {
    let fix = match rule {
        "6.8-1" => Fix::Mime,
        "6.8-2" => Fix::Unicode,
        "6.8-3" => Fix::Relationship,
        "6.8-4" => Fix::Associate,
        _ => return None,
    };
    let parsed = doc.get(id).ok()??;
    match (&parsed.body, fix) {
        (Body::Stream(stream), Fix::Mime) => stream.dict.get(b"Subtype").is_none().then_some(fix),
        (Body::Object(Object::Dict(dict)), Fix::Unicode) => {
            let file = dict.get(b"F").and_then(|file| chain::read(doc, file));
            let file = file.is_some_and(|file| file.string().is_some());
            (file && given(doc, dict, b"UF").is_none() && dict.get(b"EF").is_some()).then_some(fix)
        }
        (Body::Object(Object::Dict(dict)), Fix::Relationship | Fix::Associate) => {
            dict.get(b"EF").is_some().then_some(fix)
        }
        _ => None,
    }
}

fn malformed(text: &str) -> ifpdf_cos::Error {
    ifpdf_cos::Error::new(ErrorKind::Malformed, text.to_owned())
}

/// Make the edits; returns the number of objects changed.
pub(crate) fn run(
    batch: &mut Batch<'_>,
    fixes: &BTreeMap<ObjId, Vec<Fix>>,
) -> Result<usize, Error> {
    let mut associate = Vec::new();
    let ends = Ends::default();
    for (&id, list) in fixes {
        let mut own = list.clone();
        if own.contains(&Fix::Associate) {
            associate.push(id);
            own.retain(|fix| *fix != Fix::Associate);
        }
        if own.is_empty() {
            continue;
        }
        // `/F` at the end of its references: `/UF` gets the string itself.
        let file = match batch.get(id)?.as_deref().map(|parsed| &parsed.body) {
            Some(Body::Object(Object::Dict(dict))) => dict
                .get(b"F")
                .and_then(|file| ends.read(batch.store(), file))
                .and_then(|file| file.string().map(<[u8]>::to_vec)),
            _ => None,
        };
        batch.edit(id, |put| {
            let dict = match put {
                Put::Stream { dict, .. } => dict,
                Put::Object(Object::Dict(dict)) => dict,
                Put::Object(_) => return Err(malformed("the object is not a dictionary")),
            };
            for fix in &own {
                match fix {
                    Fix::Mime => {
                        dict.insert(
                            Name::new("Subtype"),
                            Object::Name(Name::new("application/octet-stream")),
                        );
                    }
                    Fix::Unicode => {
                        if let Some(file) = &file {
                            dict.insert(Name::new("UF"), Object::Str(file.clone()));
                        }
                    }
                    Fix::Relationship => {
                        dict.insert(
                            Name::new("AFRelationship"),
                            Object::Name(Name::new("Unspecified")),
                        );
                    }
                    Fix::Associate => {}
                }
            }
            Ok(())
        })?;
    }
    if !associate.is_empty() {
        let root = batch
            .store()
            .root()
            .ok_or_else(|| Error::new(super::CANNOT_CONFORM, "no catalog"))?;
        let catalog = match batch.get(root)?.as_deref().map(|parsed| &parsed.body) {
            Some(Body::Object(Object::Dict(catalog))) => catalog.clone(),
            _ => {
                return Err(Error::new(
                    super::CANNOT_CONFORM,
                    "the catalog is not a dictionary",
                ));
            }
        };
        let refs = associate.iter().map(|id| Object::Ref(*id));
        match catalog.get(b"AF") {
            Some(list @ Object::Ref(_)) => {
                let array = ends.id(batch.store(), list).ok_or_else(|| {
                    malformed("/AF of the catalog is a chain of references that loops")
                })?;
                batch.edit(array, |put| match put {
                    Put::Object(Object::Array(items)) => {
                        items.extend(refs);
                        Ok(())
                    }
                    _ => Err(malformed("/AF of the catalog is not an array")),
                })?;
            }
            other => {
                let mut items = match other {
                    Some(Object::Array(items)) => items.clone(),
                    _ => Vec::new(),
                };
                items.extend(refs);
                batch.edit(root, |put| match put {
                    Put::Object(Object::Dict(catalog)) => {
                        catalog.insert(Name::new("AF"), Object::Array(items));
                        Ok(())
                    }
                    _ => Err(malformed("the catalog is not a dictionary")),
                })?;
            }
        }
    }
    let mut objects: Vec<ObjId> = fixes.keys().copied().collect();
    objects.dedup();
    Ok(objects.len())
}
