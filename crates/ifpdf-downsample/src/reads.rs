//! What a run reads of the images: what their chains of filters inflate to, each `/Mask`
//! tried once (D6), and the values of keys without a copy (D5).
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_content::{Image, Src};
use ifpdf_model::filter::Work;
use ifpdf_model::{Body, Chain, Dict, Document, ObjId, Object, Parsed, Stream};

use crate::{Error, Place, Target, codes};

/// The limit `image_work` of a document: the bytes decoded beyond [`FREE`] for a byte of the
/// stream, for the streams with two or more filters that expand their data. One filter gives at most
/// a fixed multiple of its stored bytes, so the file bounds the others together.
pub(crate) const IMAGE_WORK: u64 = 32 << 30;
/// Decoded bytes for a byte of the stream that are not counted: Flate gives about 1,000 at most.
const FREE: u64 = 1024;

/// The readings of a run, the one over a list of images and its decisions together.
#[derive(Default)]
pub(crate) struct Reads {
    inflated: Cell<u64>,
    /// Whether the `/Mask` stream has a shape the standard forbids, by the end of its references.
    forbidden: RefCell<BTreeMap<ObjId, bool>>,
}

/// The readings of one stream.
#[derive(Clone, Copy)]
pub(crate) struct Reading<'r> {
    reads: &'r Reads,
    /// Decoded bytes that are not counted; `None`: none is, the stream has no chain.
    free: Option<u64>,
    target: Target,
}

impl Reads {
    /// The readings of the image or `/SMask` of an event; its refusal names `target`.
    pub(crate) fn image(&self, image: &Image, target: Target) -> Reading<'_> {
        let stored = match (&image.dict, image.inline_data()) {
            (Src::Value(value), _) => value.stream().map_or(0, |stream| stream.data.len()),
            (_, data) => data.map_or(0, <[u8]>::len),
        };
        self.reading(image.filters.iter().map(|f| f.as_bytes()), stored, target)
    }

    /// The readings of a `/Mask` stream.
    pub(crate) fn mask(&self, doc: &Document, src: &Src, target: Target) -> Reading<'_> {
        let stream: Option<&Stream> = src.value().and_then(|value| value.stream());
        let filters = stream
            .and_then(|stream| stream.dict.get(b"Filter"))
            .and_then(|filters| end(doc, filters));
        let items: Vec<Lent<'_>> = match filters.as_ref().and_then(Lent::object) {
            Some(Object::Array(items)) => items.iter().filter_map(|item| end(doc, item)).collect(),
            _ => Vec::new(),
        };
        let names = items.iter().filter_map(Lent::name);
        self.reading(names, stream.map_or(0, |stream| stream.data.len()), target)
    }

    fn reading<'n>(
        &self,
        filters: impl Iterator<Item = &'n [u8]>,
        stored: usize,
        target: Target,
    ) -> Reading<'_> {
        let expands = |name: &&[u8]| {
            matches!(
                *name,
                b"FlateDecode" | b"LZWDecode" | b"RunLengthDecode" | b"Fl" | b"LZW" | b"RL"
            )
        };
        let chained = filters.filter(expands).nth(1).is_some();
        Reading {
            reads: self,
            free: chained.then(|| (stored as u64).saturating_mul(FREE)),
            target,
        }
    }

    /// Whether the mask `id` has a forbidden shape; `read` tells it at the first question.
    pub(crate) fn forbidden(
        &self,
        doc: &Document,
        id: ObjId,
        read: impl FnOnce() -> Result<bool, Error>,
    ) -> Result<bool, Error> {
        let id = match doc.follow(id) {
            Ok(Chain::End(end)) => end,
            _ => id,
        };
        if let Some(known) = self.forbidden.borrow().get(&id) {
            return Ok(*known);
        }
        let new = read()?;
        self.forbidden.borrow_mut().insert(id, new);
        Ok(new)
    }
}

impl Reading<'_> {
    /// Adds a reading that has ended, with an error too; `work` began at `usize::MAX`.
    pub(crate) fn ended(&self, work: &Work) -> Result<(), Error> {
        let Some(free) = self.free else {
            return Ok(());
        };
        let given = ((usize::MAX - work.left()) as u64).saturating_sub(free);
        let sum = self.reads.inflated.get().saturating_add(given);
        self.reads.inflated.set(sum);
        if sum > IMAGE_WORK {
            return Err(Error::at(
                codes::LIMIT,
                format!(
                    "limit image_work: need more than {IMAGE_WORK} bytes of samples in the document"
                ),
                Place::Image(self.target),
            ));
        }
        Ok(())
    }
}

/// A value where it stands, or held by its object: many images can name one long array.
pub(crate) enum Lent<'v> {
    Here(&'v Object),
    Object(Arc<Parsed>),
}

impl Lent<'_> {
    /// The object `id` itself.
    pub(crate) fn of(doc: &Document, id: ObjId) -> Option<Lent<'static>> {
        doc.get(id).ok().flatten().map(Lent::Object)
    }

    pub(crate) fn stream(&self) -> Option<&Stream> {
        match self {
            Lent::Object(parsed) => match &parsed.body {
                Body::Stream(stream) => Some(stream),
                Body::Object(_) => None,
            },
            Lent::Here(_) => None,
        }
    }

    /// The value; `None` for a stream.
    pub(crate) fn object(&self) -> Option<&Object> {
        match self {
            Lent::Here(object) => Some(object),
            Lent::Object(parsed) => match &parsed.body {
                Body::Object(object) => Some(object),
                Body::Stream(_) => None,
            },
        }
    }

    /// A dictionary, that of a stream too.
    pub(crate) fn dict(&self) -> Option<&Dict> {
        match self {
            Lent::Here(object) => object.as_dict(),
            Lent::Object(parsed) => match &parsed.body {
                Body::Object(object) => object.as_dict(),
                Body::Stream(stream) => Some(&stream.dict),
            },
        }
    }

    pub(crate) fn name(&self) -> Option<&[u8]> {
        self.object().and_then(Object::as_name)
    }

    pub(crate) fn int(&self) -> Option<i64> {
        self.object().and_then(Object::as_int)
    }

    pub(crate) fn array(&self) -> Option<&[Object]> {
        match self.object() {
            Some(Object::Array(items)) => Some(items),
            _ => None,
        }
    }
}

/// An object past one reference.
pub(crate) fn deref<'v>(doc: &Document, value: &'v Object) -> Option<Lent<'v>> {
    match value {
        Object::Ref(id) => Lent::of(doc, *id),
        value => Some(Lent::Here(value)),
    }
}

/// The value at the end of the references; `None` for `null`, a stream, an undefined object and a
/// chain that loops.
pub(crate) fn end<'v>(doc: &Document, value: &'v Object) -> Option<Lent<'v>> {
    let lent = match value {
        Object::Ref(id) => match doc.follow(*id).ok()? {
            Chain::End(end) => Lent::Object(doc.get(end).ok()??),
            Chain::Loop(_) => return None,
        },
        value => Lent::Here(value),
    };
    (!matches!(lent.object(), None | Some(Object::Null))).then_some(lent)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::BTreeSet;
    use std::io::Write;

    use ifpdf_content::edit::Selection;
    use ifpdf_model::{Bytes, Limits as DocLimits};

    use super::*;
    use crate::decide::{Chosen, decide};
    use crate::{
        ClassEncode, ClassRule, Downsample, ImagePlan, Kind, Limits, MonoDownsample, MonoEncode,
        MonoRule, Recompress, Reencode, Report, scan,
    };

    /// A document of one page with the keys `page` and the streams, from object 4 on, each by its
    /// keys, its data and the number of its `/FlateDecode`, put before the filters of the keys.
    pub(crate) fn document(streams: &[(&str, &[u8], usize)], page: &str) -> Document {
        document_of(streams, &[page])
    }

    /// The same with many pages; those after the first have the numbers after the streams.
    pub(crate) fn document_of(streams: &[(&str, &[u8], usize)], pages: &[&str]) -> Document {
        let mut pages = pages.iter().map(|page| {
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 600] {page} >>").into_bytes()
        });
        let first = pages.next().expect("a page");
        let rest: String = (0..pages.len())
            .map(|i| format!(" {} 0 R", 4 + streams.len() + i))
            .collect();
        let count = 1 + pages.len();
        let mut objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            format!("<< /Type /Pages /Count {count} /Kids [3 0 R{rest}] >>").into_bytes(),
            first,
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
            if *filters > 0 {
                let names = "/FlateDecode ".repeat(*filters);
                keys = match keys.contains("/Filter [") {
                    true => keys.replace("/Filter [", &format!("/Filter [{names}")),
                    false => keys + &format!(" /Filter [{names}]"),
                };
            }
            let mut object = format!("<< {keys} /Length {} >>\nstream\n", data.len()).into_bytes();
            object.extend_from_slice(&data);
            object.extend_from_slice(b"\nendstream");
            objects.push(object);
        }
        objects.extend(pages);
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut table = String::from("0000000000 65535 f \n");
        for (number, body) in (1..).zip(&objects) {
            table += &format!("{:010} 00000 n \n", out.len());
            out.extend_from_slice(format!("{number} 0 obj\n").as_bytes());
            out.extend_from_slice(body);
            out.extend_from_slice(b"\nendobj\n");
        }
        let (at, size) = (out.len(), objects.len() + 1);
        let end = format!(
            "xref\n0 {size}\n{table}trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{at}\n%%EOF\n"
        );
        out.extend_from_slice(end.as_bytes());
        Document::open(Bytes::from(out), &DocLimits::default()).unwrap()
    }

    const IMAGE: &str = "/Type /XObject /Subtype /Image";

    /// The streams as images drawn on one page: all but the last `rest`.
    fn drawn(streams: &[(&str, &[u8], usize)], rest: usize) -> Document {
        let numbers = 5..5 + streams.len() - rest;
        let content: String = numbers.clone().map(|n| format!("/I{n} Do ")).collect();
        let content = format!("9 0 0 9 0 0 cm {content}");
        let names: String = numbers.map(|n| format!("/I{n} {n} 0 R ")).collect();
        let mut all = vec![("", content.as_bytes(), 0)];
        all.extend_from_slice(streams);
        let page = format!("/Contents 4 0 R /Resources << /XObject << {names} >> >>");
        document(&all, &page)
    }

    /// The decisions of a run whose count begins at `from`: the count after them.
    fn decided(doc: &Document, from: u64, list: Option<Selection>) -> Result<u64, Error> {
        let rule = ClassRule {
            downsample: Some(Downsample {
                target: 36.0,
                threshold: 1.5,
                kind: Kind::Subsample,
            }),
            encode: ClassEncode::Flate,
            depth: None,
            recompress: Recompress::Off,
        };
        let plan = ImagePlan {
            color: rule.clone(),
            gray: rule,
            mono: MonoRule {
                downsample: Some(MonoDownsample {
                    target: 36.0,
                    threshold: 1.5,
                }),
                encode: MonoEncode::Flate,
            },
            reencode_dct: Reencode::Off,
            reencode_jpx: false,
            skip: BTreeSet::new(),
            keep_unconverted: true,
        };
        let limits = Limits::default();
        let reads = Reads::default();
        reads.inflated.set(from);
        let scan = scan::scan(doc, &limits, list.is_some())?;
        let chosen = match &list {
            Some(list) => Some(Chosen::new(doc, &plan, &limits, &scan, list, &reads)?),
            None => None,
        };
        let mut report = Report::default();
        decide(
            doc,
            &plan,
            &limits,
            &scan,
            chosen.as_ref(),
            &reads,
            &mut report,
        )?;
        Ok(reads.inflated.get())
    }

    /// Only chains of two filters are counted, and their count ends the run at its limit, for an
    /// image that the plan leaves alone too. Catches: a chain not counted; one filter and the pixels
    /// of a codec counted.
    #[test]
    fn chains_of_filters_are_counted() {
        let gray =
            format!("{IMAGE} /Width 1024 /Height 1024 /BitsPerComponent 8 /ColorSpace /DeviceGray");
        let bytes = vec![0; 1 << 20];
        let refused = |keys: &str, data: &[u8]| {
            let doc = drawn(&[(keys, data, 2)], 0);
            let given = decided(&doc, 0, None).expect("a run from the start");
            assert!(given > 0);
            decided(&doc, IMAGE_WORK - given, None).expect("at the limit");
            let error = decided(&doc, IMAGE_WORK - given + 1, None).expect_err("over the limit");
            assert_eq!(error.code, codes::LIMIT);
            assert!(error.text.contains("image_work"), "{error}");
            assert_eq!(
                error.places,
                [Place::Image(Target::Object(ObjId::new(5, 0)))]
            );
            given
        };
        assert!(refused(&gray, &bytes) > 1 << 19);
        // This one does not open, and the plan would leave it alone.
        let left = format!(
            "{IMAGE} /Width 4 /Height 4 /BitsPerComponent 1 /ColorSpace /DeviceGray /Filter \
             [/JPXDecode]"
        );
        refused(&left, &bytes);
        // White rows of Group 4 take one bit each: 128 bytes give 1 MiB.
        let coded = format!(
            "{IMAGE} /Width 8192 /Height 1024 /BitsPerComponent 1 /ColorSpace /DeviceGray /Filter \
             [/CCITTFaxDecode] /DecodeParms [null << /K -1 /Columns 8192 /Rows 1024 >>]"
        );
        let doc = drawn(&[(&gray, &bytes, 1), (&coded, &[0xff; 128], 1)], 0);
        assert_eq!(
            decided(&doc, IMAGE_WORK, None).expect("no chain"),
            IMAGE_WORK
        );
    }

    /// A `/Mask` that many images share is tried once, by the run over a list too. Catches: a
    /// reading for each image.
    #[test]
    fn a_shared_mask_is_tried_once() {
        // The data of this codec are inflated to open the image.
        let mask = format!(
            "{IMAGE} /ImageMask true /Width 8 /Height 8 /BitsPerComponent 1 /Filter [/JBIG2Decode]"
        );
        let bits = vec![0; 1 << 20];
        let count = |images: usize, listed: bool| {
            let keys = format!(
                "{IMAGE} /Width 8 /Height 8 /BitsPerComponent 8 /ColorSpace /DeviceGray /Mask {} 0 R",
                5 + images
            );
            let mut streams = vec![(keys.as_str(), &[7; 64][..], 0); images];
            streams.push((&mask, &bits, 2));
            let mut list = Selection::default();
            for number in 5..=5 + images as u32 {
                list.add_object(ObjId::new(number, 0));
            }
            let doc = drawn(&streams, 1);
            decided(&doc, 0, listed.then_some(list)).expect("a run")
        };
        let one = count(1, false);
        assert!(one > 0);
        for listed in [false, true] {
            assert_eq!(count(9, listed), one, "listed: {listed}");
        }
    }
}
