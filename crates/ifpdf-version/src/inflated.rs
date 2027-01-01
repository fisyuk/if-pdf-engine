//! What the chains of filters of a document inflate to. A stream with one filter gives at most a
//! fixed multiple of its stored bytes, so the file bounds all of them together; only a chain of two
//! multiplies: 300 bytes give 256 MiB.
use std::sync::atomic::{AtomicU64, Ordering};

use ifpdf_model::{Document, Object, Stream};

use crate::error::{Error, LOWER};
use crate::held::{Held, held};

/// The limit `image_work` of a document: the bytes decoded beyond [`FREE`] for a byte of the
/// stream.
pub(crate) const IMAGE_WORK: u64 = 32 << 30;
/// Decoded bytes for a byte of the stream that are not counted: the work is then linear in the
/// size of the file. Flate gives about 1,000 at most.
pub(crate) const FREE: u64 = 1024;

/// The count of a run, of every thread together.
#[derive(Default)]
pub(crate) struct Inflated(pub(crate) AtomicU64);

/// The count is over [`IMAGE_WORK`]. Which stream meets it depends on the threads, so none is named.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Over;

impl Over {
    /// The refusal; `what` cannot be read or converted.
    pub(crate) fn error(self, what: &str) -> Error {
        Error::new(
            LOWER,
            format!(
                "{what}: limit image_work: need more than {IMAGE_WORK} bytes of samples in the \
                 document"
            ),
        )
    }
}

impl Inflated {
    pub(crate) fn add(&self, bytes: u64) -> Result<(), Over> {
        let sum = self.0.fetch_add(bytes, Ordering::Relaxed);
        if sum.saturating_add(bytes) > IMAGE_WORK {
            return Err(Over);
        }
        Ok(())
    }

    /// Adds a reading of `stream` that gave `given` bytes, all its filters together, where it is
    /// [`chained`].
    pub(crate) fn read(&self, doc: &Document, stream: &Stream, given: u64) -> Result<(), Over> {
        if !chained(doc, stream) {
            return Ok(());
        }
        self.add(given.saturating_sub((stream.data.len() as u64).saturating_mul(FREE)))
    }
}

/// Whether the filters of a stream name two or more that expand their data.
pub(crate) fn chained(doc: &Document, stream: &Stream) -> bool {
    let Ok(Some(filters)) = held(doc, stream.dict.get(b"Filter")) else {
        return false;
    };
    let Some(Object::Array(items)) = filters.object() else {
        return false;
    };
    let expands = |item: &&Object| {
        let item = held(doc, Some(item)).ok().flatten();
        matches!(
            item.as_ref().and_then(Held::name),
            Some(b"FlateDecode" | b"LZWDecode" | b"RunLengthDecode" | b"Fl" | b"LZW" | b"RL")
        )
    };
    items.iter().filter(expands).nth(1).is_some()
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::BTreeMap;
    use std::io::Write;

    use ifpdf_cos::testing::{document, stream_object};
    use ifpdf_model::{Bytes, ObjId};

    use super::*;
    use crate::{Limits, census, fonts, images};

    pub(crate) const OTF: &[u8] = include_bytes!("../../ifpdf-font/tests/fixtures/otf-cff.otf");
    /// A gray image of 16 bits, 1024 by 512: 1 MiB.
    pub(crate) const DEEP: &str = "/Type /XObject /Subtype /Image /Width 1024 /Height 512 \
                                   /ColorSpace /DeviceGray /BitsPerComponent 16";

    /// A document of one page with the streams, each by its keys, its data and the number of its
    /// `/FlateDecode`, named in `/Filter` where the keys have none; from object 4 on.
    pub(crate) fn streams(streams: &[(&str, &[u8], usize)]) -> Document {
        let mut objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>".to_vec(),
        ];
        for (keys, data, filters) in streams {
            let mut data = data.to_vec();
            for _ in 0..*filters {
                let level = flate2::Compression::best();
                let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), level);
                encoder.write_all(&data).unwrap();
                data = encoder.finish().unwrap();
            }
            let mut keys = (*keys).to_owned();
            if !keys.contains("/Filter") {
                keys += &format!(" /Filter [{}]", "/FlateDecode ".repeat(*filters));
            }
            objects.push(stream_object(&data, &keys));
        }
        let limits = ifpdf_model::Limits::default();
        Document::open(Bytes::from(document(&objects)), &limits).unwrap()
    }

    pub(crate) fn padded(data: &[u8], size: usize) -> Vec<u8> {
        let mut data = data.to_vec();
        data.resize(size, 0);
        data
    }

    /// Catches: a profile, a program or the samples of an image read outside the count; a stream
    /// with one filter counted.
    #[test]
    fn chains_of_filters_are_counted() {
        let id = ObjId::new(4, 0);
        let limits = Limits::for_ppi(72);
        type Read = fn(&Document, &Limits, &Inflated, ObjId) -> Result<(), Error>;
        let kinds: [(&str, Vec<u8>, Read); 3] = [
            ("/N 1", vec![0; 4 << 20], |doc, limits, sum, id| {
                census::icc_version(doc, id, limits.content.decoded, sum).map(drop)
            }),
            (
                "/Subtype /OpenType",
                padded(OTF, 16 << 20),
                |doc, limits, sum, id| {
                    let plan = fonts::plan(doc, &[id], limits, 1, sum)?;
                    assert_eq!(plan.ids().count(), 1);
                    Ok(())
                },
            ),
            (DEEP, vec![0; 1 << 20], |doc, limits, sum, id| {
                let ids = BTreeMap::from([(id, "a 16-bit image".to_owned())]);
                images::plan(doc, &ids, true, limits, 1, sum).map(drop)
            }),
        ];
        for (keys, data, read) in kinds {
            // The rows of the image, 1 MiB, were counted before: they alone still pass.
            let near = Inflated((IMAGE_WORK - (1 << 20)).into());
            let doc = streams(&[(keys, &data, 2)]);
            let error = read(&doc, &limits, &near, id).expect_err(keys);
            assert_eq!(error.code, LOWER);
            assert!(error.text.contains("image_work"), "{error}");
            let doc = streams(&[(keys, &data, 1)]);
            read(&doc, &limits, &Inflated(IMAGE_WORK.into()), id).expect(keys);
        }
    }
}
