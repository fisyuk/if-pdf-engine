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
use ifpdf_cos::{Body, Bytes, ObjId, Object, Put, Store, Stream, StreamData};
use ifpdf_model::{Batch, Document};

use crate::chain;
use crate::checks::Got;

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

/// Why the stream cannot be decoded by this step; `None` — it can. The names of the filters are looked
/// at where they lie: many streams can share one long chain.
fn refusal(doc: &Document, stream: &Stream) -> Option<String> {
    if stream.dict.get(b"F").is_some() {
        return Some("the stream data is in an external file (/F)".into());
    }
    let unread = || Some("the /Filter chain cannot be read".to_owned());
    let filter = stream.dict.get(b"Filter");
    let filter = filter.and_then(|filter| chain::read(doc, filter));
    let items = match filter.as_ref().and_then(Got::object) {
        Some(Object::Array(items)) => items.as_slice(),
        Some(name @ Object::Name(_)) => std::slice::from_ref(name),
        _ => return unread(),
    };
    let (mut lzw, mut other) = (false, None);
    for item in items {
        let item = chain::read(doc, item);
        let Some(name) = item.as_ref().and_then(Got::name) else {
            return unread();
        };
        lzw |= name == b"LZWDecode";
        if other.is_none() && !GENERAL.contains(&name) {
            other = Some(String::from_utf8_lossy(name).into_owned());
        }
    }
    if !lzw {
        return Some("the stream has no LZWDecode filter".into());
    }
    other.map(|name| format!("the /Filter chain holds {name}: only general codecs are decoded"))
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
