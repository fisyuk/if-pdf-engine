//! LZW streams of `pdfx.filter.allowed`: an own copy of the `ifpdf-pdfa` step, since
//! `ifpdf-pdfa` depends on this crate. A stream whose `/Filter` chain holds `LZWDecode` is
//! decoded and laid as `StreamData::Plain` without `/Filter` and `/DecodeParms`; the writer
//! compresses it with Flate. Both codecs are lossless (ISO 32000-2, 7.4.4), so a reader gets the
//! same decoded bytes and the page renders the same.
//!
//! Only chains of the general codecs are decoded (`ASCIIHexDecode`, `ASCII85Decode`,
//! `LZWDecode`, `FlateDecode`, `RunLengthDecode`): an image codec, `Crypt`, an external
//! file (`/F`) or a stream that does not decode within the budget stays class `Cannot`, as
//! does LZW of an inline image.
use std::collections::BTreeSet;
use std::sync::Arc;

use ifpdf_conform::{Error, Limits};
use ifpdf_cos::filter::Work;
use ifpdf_cos::{Body, Bytes, ObjId, Object, Put, Store, Stream, StreamData};
use ifpdf_model::{Batch, Document, Parsed};

use crate::facts::named;

/// Codecs this step decodes (ISO 32000-1, 7.4, Table 6: the general, lossless ones).
const GENERAL: [&[u8]; 5] = [
    b"ASCIIHexDecode",
    b"ASCII85Decode",
    b"LZWDecode",
    b"FlateDecode",
    b"RunLengthDecode",
];

/// `value`, or the object it refers to, held by `held`.
fn resolved<'o>(value: &'o Object, held: &'o Option<Arc<Parsed>>) -> Option<&'o Object> {
    match (value, held) {
        (Object::Ref(_), Some(parsed)) => match &parsed.body {
            Body::Object(object) => Some(object),
            Body::Stream(_) => None,
        },
        (Object::Ref(_), None) => None,
        _ => Some(value),
    }
}

/// Why the stream `id` cannot be decoded by this step; `None` — it can. The names of the filters
/// are looked at where they lie: many streams may share one long `/Filter`.
fn refusal(store: &Store, stream: &Stream) -> Option<String> {
    if stream.dict.get(b"F").is_some() {
        return Some("the stream data is in an external file (/F)".into());
    }
    let unread = || Some("the /Filter chain cannot be read".into());
    let parsed = |value: &Object| match value {
        Object::Ref(id) => store.get(*id).ok().flatten(),
        _ => None,
    };
    let Some(filter) = stream.dict.get(b"Filter") else {
        return unread();
    };
    let held = parsed(filter);
    let items = match resolved(filter, &held) {
        Some(Object::Array(items)) => items.as_slice(),
        Some(name @ Object::Name(_)) => std::slice::from_ref(name),
        _ => return unread(),
    };
    let mut lzw = false;
    let mut foreign = None;
    for item in items {
        let held = parsed(item);
        let Some(name) = resolved(item, &held).and_then(Object::as_name) else {
            return unread();
        };
        lzw |= name == b"LZWDecode";
        if foreign.is_none() && !GENERAL.contains(&name) {
            foreign = Some(named(name));
        }
    }
    if !lzw {
        return Some("the stream has no LZWDecode filter".into());
    }
    foreign.map(|name| format!("the /Filter chain holds {name}: only general codecs are decoded"))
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
pub fn work(limits: &Limits) -> Work {
    Work::new(usize::try_from(limits.ceiling.decoded).unwrap_or(usize::MAX))
}

/// Whether the stream `id` with the finding can be fixed: `Err` — the reason it cannot.
pub fn fix_for(doc: &Document, id: ObjId, limits: &Limits, work: &mut Work) -> Result<(), String> {
    let parsed = doc
        .get(id)
        .map_err(|error| error.message.clone())?
        .ok_or_else(|| "the object is absent".to_owned())?;
    let Body::Stream(stream) = &parsed.body else {
        return Err("the object is not a stream".into());
    };
    if let Some(reason) = refusal(doc.store(), stream) {
        return Err(reason);
    }
    decoded(doc.store(), stream, limits, work).map(|_| ())
}

/// Decode the streams and lay them plain; returns the number of streams changed.
pub fn run(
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

#[cfg(test)]
mod tests {
    use super::*;

    /// ISO 32000-2, 7.4.4.2, Example: `-----A---B` encodes to `80 0B 60 50 22 0C 0C 85 01`.
    const ENCODED: [u8; 9] = [0x80, 0x0B, 0x60, 0x50, 0x22, 0x0C, 0x0C, 0x85, 0x01];

    /// A one-page document whose object 4 is a stream with `filter` over `data`.
    fn doc(filter: &str, data: &[u8]) -> Document {
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        let objects: [Vec<u8>; 3] = [
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>".to_vec(),
        ];
        for (index, object) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
            out.extend_from_slice(object);
            out.extend_from_slice(b"\nendobj\n");
        }
        offsets.push(out.len());
        out.extend_from_slice(
            format!("4 0 obj\n<< /Length {} {filter} >>\nstream\n", data.len()).as_bytes(),
        );
        out.extend_from_slice(data);
        out.extend_from_slice(b"\nendstream\nendobj\n");
        let xref = out.len();
        out.extend_from_slice(b"xref\n0 5\n0000000000 65535 f \n");
        for offset in offsets {
            out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!("trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        Document::open(Bytes::from(out), &ifpdf_model::Limits::default()).expect("test document")
    }

    const ID: ObjId = ObjId { num: 4, r#gen: 0 };

    /// The stream is laid plain with the decoded bytes of the standard's example and no
    /// `/Filter`; a second path to the same bytes is the store's own decoding of the input.
    #[test]
    fn lzw_stream_is_laid_plain() {
        let limits = Limits::default();
        let mut doc = doc("/Filter /LZWDecode", &ENCODED);
        fix_for(&doc, ID, &limits, &mut work(&limits)).expect("fixable");
        let streams: BTreeSet<ObjId> = [ID].into_iter().collect();
        let mut failure = None;
        doc.batch(|batch| match run(batch, &streams, &limits) {
            Ok(count) => {
                assert_eq!(count, 1);
                Ok(())
            }
            Err(error) => {
                failure = Some(error);
                Err(ifpdf_model::Error::new(
                    ifpdf_cos::ErrorKind::Argument,
                    "step",
                ))
            }
        })
        .expect("batch");
        assert!(failure.is_none());
        let parsed = doc.get(ID).expect("read").expect("present");
        let Body::Stream(stream) = &parsed.body else {
            panic!("not a stream")
        };
        assert!(stream.dict.get(b"Filter").is_none());
        let mut bytes = Vec::new();
        doc.store()
            .decode(stream, usize::MAX, &mut work(&limits), |block| {
                bytes.extend_from_slice(block)
            })
            .expect("decode");
        assert_eq!(bytes, b"-----A---B");
    }

    /// A chain with an image codec and a stream without LZW are not fixed by this step.
    #[test]
    fn other_chains_are_refused() {
        let limits = Limits::default();
        let image = doc("/Filter [/LZWDecode /DCTDecode]", &ENCODED);
        let reason = fix_for(&image, ID, &limits, &mut work(&limits)).expect_err("image codec");
        assert!(reason.contains("DCTDecode"), "{reason}");
        let flate = doc("/Filter /ASCIIHexDecode", b"41>");
        let reason = fix_for(&flate, ID, &limits, &mut work(&limits)).expect_err("no LZW");
        assert!(reason.contains("no LZWDecode"), "{reason}");
    }
}
