//! Content streams that pages share: the operators of a page are read whole for its inline images,
//! so a part that an earlier page has too is read again, and that is counted.
use std::collections::BTreeMap;

use ifpdf_model::filter::Work;
use ifpdf_model::{Document, ObjId, Stream};

use crate::reads::IMAGE_WORK;

/// The bytes of content read again for further pages of a document: the bound of `image_work`
/// (`docs/guide/limits.md`). Each page that is counted is read three times at most: before the
/// writing, once more where another page cannot be read, and after the writing.
pub(crate) const AGAIN: u64 = IMAGE_WORK;

/// The count of what is read again.
pub(crate) struct Again {
    left: u64,
    /// The streams read; their bytes from the second reading on.
    sizes: BTreeMap<ObjId, Option<u64>>,
}

impl Again {
    pub(crate) fn new(left: u64) -> Again {
        Again {
            left,
            sizes: BTreeMap::new(),
        }
    }

    /// Counts a reading of the content of page `number` (from 1): the first of a stream is free, the
    /// file bounds it. `false`: the count is spent, and the page is not to be read.
    pub(crate) fn take(&mut self, doc: &Document, number: usize) -> bool {
        let Some(Ok(page)) = doc.page(number) else {
            return true;
        };
        let Ok(parts) = page.contents() else {
            return true;
        };
        parts.value.iter().all(|part| {
            let id = part.id().unwrap_or_else(|| part.holder());
            part.stream()
                .is_none_or(|stream| self.stream(doc, id, stream))
        })
    }

    fn stream(&mut self, doc: &Document, id: ObjId, stream: &Stream) -> bool {
        let size = match self.sizes.get(&id) {
            None => {
                self.sizes.insert(id, None);
                return true;
            }
            Some(Some(size)) => *size,
            Some(None) => {
                let size = size(doc, stream);
                self.sizes.insert(id, Some(size));
                size
            }
        };
        let left = self.left.checked_sub(size);
        self.left = left.unwrap_or(0);
        left.is_some()
    }
}

/// The bytes that reading `stream` takes: its data, or the work of its filters where that is more.
fn size(doc: &Document, stream: &Stream) -> u64 {
    // The operators are read within this budget, whatever the limits of the run are.
    let budget = ifpdf_content::Limits::default().decoded;
    let mut work = Work::new(budget);
    let mut size = 0;
    // What cannot be read counts as far as it was.
    let _ = doc.decode(stream, budget, &mut work, |chunk| size += chunk.len());
    size.max(budget - work.left()).max(1) as u64
}
