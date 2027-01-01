//! The value of a key without a copy: many objects can name one long array or dictionary,
//! so it is read where it stands or held by its `Arc`.
use std::sync::Arc;

use ifpdf_model::{Body, Chain, Dict, Document, ObjId, Object, Parsed, Value};

use crate::error::Error;

pub(crate) enum Held<'v> {
    Here(&'v Object),
    Value(Value),
    End(Arc<Parsed>),
}

impl Held<'_> {
    /// The value; `None` for a stream.
    pub(crate) fn object(&self) -> Option<&Object> {
        match self {
            Held::Here(object) => Some(object),
            Held::Value(value) => value.object(),
            Held::End(parsed) => match &parsed.body {
                Body::Object(object) => Some(object),
                Body::Stream(_) => None,
            },
        }
    }

    pub(crate) fn dict(&self) -> Option<&Dict> {
        self.object().and_then(Object::as_dict)
    }

    pub(crate) fn name(&self) -> Option<&[u8]> {
        self.object().and_then(Object::as_name)
    }
}

/// The value with a reference followed: `None` for a missing value, a dangling reference and a stream.
pub(crate) fn held<'v>(
    doc: &Document,
    value: Option<&'v Object>,
) -> Result<Option<Held<'v>>, Error> {
    let held = match value {
        Some(Object::Ref(id)) => doc.value(*id)?.map(Held::Value),
        value => value.map(Held::Here),
    };
    Ok(held.filter(|held| held.object().is_some()))
}

/// As [`ifpdf_content::edit::resolve`]: the value at the end of the references; `None` for `null`, a
/// stream, an undefined object and a chain that loops.
pub(crate) fn end<'v>(
    doc: &Document,
    value: &'v Object,
) -> Result<Option<Held<'v>>, ifpdf_model::Error> {
    let held = match value {
        Object::Ref(id) => match doc.follow(*id)? {
            Chain::End(end) => doc.get(end)?.map(Held::End),
            Chain::Loop(_) => None,
        },
        value => Some(Held::Here(value)),
    };
    Ok(held.filter(|held| !matches!(held.object(), None | Some(Object::Null))))
}

/// The object at the end of the references of `id`; `id` where they loop or cannot be read.
pub(crate) fn end_id(doc: &Document, id: ObjId) -> ObjId {
    match doc.follow(id) {
        Ok(Chain::End(end)) => end,
        _ => id,
    }
}
