//! Content streams that many pages share: each is read once for one answer, and what has to be read
//! again is counted.
use std::collections::BTreeMap;

use ifpdf_content::edit::OpRecord;
use ifpdf_model::filter::Work;
use ifpdf_model::{Body, Document, ObjId, Object, Resources, Step};

use crate::held::end_id;
use crate::inflated::IMAGE_WORK;

/// The bytes of content read again for further pages of a document: the bound of `image_work`
/// (`docs/guide/limits.md`), which ordinary files are far from.
pub(crate) const AGAIN: u64 = IMAGE_WORK;

/// The content of a page by the numbers of its objects.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Content {
    /// A stream, or an array that is an object of its own.
    Object(ObjId),
    /// The parts of an array written in the page.
    Parts(Vec<ObjId>),
}

/// The place of a resource dictionary: the object and the path in it. One object can hold several.
pub(crate) type At = Option<(ObjId, Vec<Step>)>;

pub(crate) fn at(resources: &Resources<'_>) -> At {
    let path = || resources.path().to_vec();
    resources.holder().map(|holder| (holder, path()))
}

/// The content of page `number` (from 1); `None`: it has none, or no number tells it.
pub(crate) fn content(doc: &Document, number: usize) -> Option<Content> {
    let page = doc.page_value(number)?.ok()?;
    match page.dict()?.get(b"Contents")? {
        Object::Ref(id) => Some(Content::Object(end_id(doc, *id))),
        Object::Array(items) => {
            let part = |item: &Object| Some(end_id(doc, item.as_ref_id()?));
            let parts: Vec<ObjId> = items.iter().map(part).collect::<Option<_>>()?;
            Some(match parts.as_slice() {
                [one] => Content::Object(*one),
                _ => Content::Parts(parts),
            })
        }
        _ => None,
    }
}

/// Gives `take` the streams that the content of page `number` names, also where [`content`] has no
/// answer, until it says `false`: the answer then.
pub(crate) fn streams(doc: &Document, number: usize, take: &mut dyn FnMut(ObjId) -> bool) -> bool {
    let Some(Ok(page)) = doc.page_value(number) else {
        return true;
    };
    let held;
    let items = match page.dict().and_then(|dict| dict.get(b"Contents")) {
        Some(Object::Array(items)) => items,
        Some(Object::Ref(id)) => {
            let id = end_id(doc, *id);
            held = doc.get(id).ok().flatten();
            match held.as_deref().map(|held| &held.body) {
                Some(Body::Object(Object::Array(items))) => items,
                _ => return take(id),
            }
        }
        _ => return true,
    };
    let mut ids = items.iter().filter_map(Object::as_ref_id);
    ids.all(|id| take(end_id(doc, id)))
}

/// Whether an inline image names a colour space of the resources: its end, and with it what the
/// operators after it are, can then differ from page to page. An array is taken for such.
pub(crate) fn names_space(record: &OpRecord) -> bool {
    let dict = record
        .inline
        .as_ref()
        .and_then(|inline| inline.dict.as_ref());
    dict.is_some_and(|dict| {
        let spaces = [&b"CS"[..], b"ColorSpace"].into_iter();
        spaces.filter_map(|key| dict.get(key)).any(|space| {
            let device: [&[u8]; 6] = [
                b"G",
                b"RGB",
                b"CMYK",
                b"DeviceGray",
                b"DeviceRGB",
                b"DeviceCMYK",
            ];
            !space.as_name().is_some_and(|name| device.contains(&name))
        })
    })
}

/// The count of what is read again.
pub(crate) struct Again {
    left: u64,
    /// The bytes one stream may decode to.
    budget: usize,
    /// The streams read; their bytes from the second reading on.
    sizes: BTreeMap<ObjId, Option<u64>>,
}

impl Again {
    pub(crate) fn new(left: u64, budget: usize) -> Again {
        Again {
            left,
            budget,
            sizes: BTreeMap::new(),
        }
    }

    /// Counts a reading of the content of page `number`: the first of a stream is free, the file
    /// bounds it. `false`: the count is spent.
    pub(crate) fn take(&mut self, doc: &Document, number: usize) -> bool {
        streams(doc, number, &mut |id| self.stream(doc, id))
    }

    fn stream(&mut self, doc: &Document, id: ObjId) -> bool {
        let size = match self.sizes.get(&id) {
            None => {
                self.sizes.insert(id, None);
                return true;
            }
            Some(Some(size)) => *size,
            Some(None) => {
                let size = self.size(doc, id);
                self.sizes.insert(id, Some(size));
                size
            }
        };
        let left = self.left.checked_sub(size);
        self.left = left.unwrap_or(0);
        left.is_some()
    }

    fn size(&self, doc: &Document, id: ObjId) -> u64 {
        let Ok(Some(value)) = doc.value(id) else {
            return 1;
        };
        let Some(stream) = value.stream() else {
            return 1;
        };
        let mut work = Work::new(self.budget);
        let mut size = 0;
        // What cannot be read counts as far as it was.
        let _ = doc.decode(stream, self.budget, &mut work, |chunk| size += chunk.len());
        size.max(self.budget - work.left()).max(1) as u64
    }
}
