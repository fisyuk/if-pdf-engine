//! LZW streams (row 6; parts 2/3 6.1.7.2-1, part 1 6.1.10-1): a stream whose `/Filter` chain holds
//! `LZWDecode` is decoded and laid as `StreamData::Plain` without `/Filter` and `/DecodeParms`; the
//! writer compresses it with Flate. Both codecs are lossless (ISO 32000-1, 7.4.4, 7.4.4.1), so a
//! reader gets the same decoded bytes and the page renders the same.
//!
//! Only chains of the general codecs are decoded (`ASCIIHexDecode`, `ASCII85Decode`, `LZWDecode`,
//! `FlateDecode`, `RunLengthDecode`): an image codec, `Crypt`, an external file (`/F`) or a stream
//! that does not decode within the budget stays class `Cannot`. LZW of an inline image stays class
//! `Cannot`.
use std::collections::BTreeSet;

use ifpdf_conform::{Error, Limits};
use ifpdf_cos::filter::Work;
use ifpdf_cos::{Body, Bytes, Dict, ObjId, Object, Put, Store, Stream, StreamData};
use ifpdf_model::{Batch, Document};

use crate::chain;

/// Codecs this step decodes (ISO 32000-1, 7.4, Table 6: the general, lossless ones).
const GENERAL: [&[u8]; 5] = [
    b"ASCIIHexDecode",
    b"ASCII85Decode",
    b"LZWDecode",
    b"FlateDecode",
    b"RunLengthDecode",
];

/// Rule of part `number` this step fixes.
pub(crate) fn rule(number: u8) -> &'static str {
    if number == 1 { "6.1.10-1" } else { "6.1.7.2-1" }
}

/// Names of the filters of `dict`, references resolved through `get`; a value
/// that is not a name or an array of names — `None`.
fn chain(get: &dyn Fn(ObjId) -> Option<Object>, dict: &Dict) -> Option<Vec<Vec<u8>>> {
    let resolve = |value: &Object| match value {
        Object::Ref(id) => get(*id),
        other => Some(other.clone()),
    };
    let filter = resolve(dict.get(b"Filter")?)?;
    let items = match filter {
        Object::Array(items) => items,
        name @ Object::Name(_) => vec![name],
        _ => return None,
    };
    items
        .iter()
        .map(|item| resolve(item)?.as_name().map(<[u8]>::to_vec))
        .collect()
}

/// Why the stream `id` cannot be decoded by this step; `None` — it can.
fn refusal(doc: &Document, stream: &Stream) -> Option<String> {
    let get = |id: ObjId| chain::object(doc, &Object::Ref(id));
    if stream.dict.get(b"F").is_some() {
        return Some("the stream data is in an external file (/F)".into());
    }
    let Some(names) = chain(&get, &stream.dict) else {
        return Some("the /Filter chain cannot be read".into());
    };
    if !names.iter().any(|name| name == b"LZWDecode") {
        return Some("the stream has no LZWDecode filter".into());
    }
    names
        .iter()
        .find(|name| !GENERAL.contains(&name.as_slice()))
        .map(|name| {
            format!(
                "the /Filter chain holds {}: only general codecs are decoded",
                String::from_utf8_lossy(name)
            )
        })
}

/// The decoded data of `stream` within the budgets of `limits`.
fn decoded(
    store: &Store,
    stream: &Stream,
    limits: &Limits,
    work: &mut Work,
) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    let done = store
        .decode(stream, limits.content.decoded, work, |block| {
            bytes.extend_from_slice(block);
        })
        .map_err(|error| error.message.clone())?;
    if done.image.is_some() {
        return Err("the stream has an image filter".into());
    }
    Ok(bytes)
}

/// The shared decoding counter of one step.
pub(crate) fn work(limits: &Limits) -> Work {
    Work::new(usize::try_from(limits.ceiling.decoded).unwrap_or(usize::MAX))
}

/// Whether the stream `id` with the finding can be fixed: `Err` — the reason it cannot.
pub(crate) fn fix_for(
    doc: &Document,
    id: ObjId,
    limits: &Limits,
    work: &mut Work,
) -> Result<(), String> {
    let parsed = doc
        .get(id)
        .map_err(|error| error.message.clone())?
        .ok_or_else(|| "the object is absent".to_owned())?;
    let Body::Stream(stream) = &parsed.body else {
        return Err("the object is not a stream".into());
    };
    if let Some(reason) = refusal(doc, stream) {
        return Err(reason);
    }
    decoded(doc.store(), stream, limits, work).map(|_| ())
}

/// Decode the streams and lay them plain; returns the number of streams changed.
pub(crate) fn run(
    batch: &mut Batch<'_>,
    streams: &BTreeSet<ObjId>,
    limits: &Limits,
) -> Result<usize, Error> {
    let mut work = work(limits);
    for &id in streams {
        let Some(parsed) = batch.get(id)? else {
            continue;
        };
        let Body::Stream(stream) = &parsed.body else {
            continue;
        };
        let data = decoded(batch.store(), stream, limits, &mut work)
            .map_err(|reason| Error::new(super::CANNOT_CONFORM, reason))?;
        let mut dict = stream.dict.clone();
        dict.remove(b"Filter");
        dict.remove(b"DecodeParms");
        dict.remove(b"Length");
        let data = StreamData::Plain(Bytes::from(data));
        batch.put(id, Put::Stream { dict, data })?;
    }
    Ok(streams.len())
}
