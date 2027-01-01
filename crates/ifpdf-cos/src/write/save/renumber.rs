//! Objects written under new numbers: the linearized save gives them to all objects by the layout
//! of the file, the save with `SaveOptions::dense` in the order of the old ones.
//!
use std::sync::Arc;

use crate::error::Error;
use crate::object::{Body, Dict, Name, ObjId, Object, Parsed};
use crate::store::{Change, Store, StreamData};

use super::{Expected, Output, with_length};

/// The value with the numbers that `to` gives; a reference to no object is `null` (7.3.10).
pub(super) fn mapped(
    value: &Object,
    to: &impl Fn(ObjId) -> Option<ObjId>,
) -> Result<Object, Error> {
    Ok(match value {
        Object::Ref(id) => to(*id).map_or(Object::Null, Object::Ref),
        Object::Array(items) => Object::Array(
            items
                .iter()
                .map(|item| mapped(item, to))
                .collect::<Result<_, _>>()?,
        ),
        Object::Dict(dict) => Object::Dict(mapped_dict(dict, to)?),
        other => other.clone(),
    })
}

pub(super) fn mapped_dict(
    dict: &Dict,
    to: &impl Fn(ObjId) -> Option<ObjId>,
) -> Result<Dict, Error> {
    let mut pairs = Vec::with_capacity(dict.len());
    for (key, value) in dict.iter() {
        pairs.push((key.clone(), mapped(value, to)?));
    }
    Dict::from_pairs(pairs)
}

/// The data of a stream that an edit of `store` gave the object `number`.
pub(super) fn edited(store: &Store, number: u32) -> Option<&StreamData> {
    match store.changes.get(&number) {
        Some(Change::Value(value)) => value.data.as_ref(),
        _ => None,
    }
}

/// Writes `parsed`, the object `number` of `store`, as `id`; `packed`: the new data under Flate.
/// What the output is to read back.
pub(super) fn write(
    out: &mut Output,
    store: &Store,
    (number, id): (u32, ObjId),
    parsed: &Parsed,
    packed: Option<&[u8]>,
    to: &impl Fn(ObjId) -> Option<ObjId>,
) -> Result<(usize, Expected), Error> {
    match &parsed.body {
        Body::Object(object) => {
            let value = mapped(object, to)?;
            let at = out.value(id, &value)?;
            Ok((at, Expected::Object(plain(value, parsed.items))))
        }
        Body::Stream(stream) => {
            let mut dict = mapped_dict(&stream.dict, to)?;
            let data: &[u8] = match (edited(store, number), packed) {
                (Some(StreamData::Plain(_)), Some(packed)) => {
                    dict.insert(Name::new("Filter"), Object::Name(Name::new("FlateDecode")));
                    packed
                }
                (Some(StreamData::Plain(bytes)), None) => bytes,
                (Some(StreamData::Encoded(slice)), _) => slice,
                (None, _) => &stream.data,
            };
            let dict = with_length(&dict, data.len())?;
            let (at, _) = out.stream(id, &dict, data)?;
            let length = data.len();
            let dict = Box::new(dict);
            Ok((at, Expected::Stream { dict, length }))
        }
    }
}

pub(super) fn plain(object: Object, items: usize) -> Arc<Parsed> {
    Arc::new(Parsed {
        body: Body::Object(object),
        warnings: Vec::new(),
        items,
    })
}
