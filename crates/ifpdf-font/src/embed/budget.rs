//! The bytes that one embedding keeps of the fonts of a document.

use ifpdf_model::{Dict, Document, ObjId, Object};

use super::{Error, LIMIT};

/// What a font has for itself is linear in the file, and this limit ends a job without a file: so it
/// grows with the sources, 512 bytes for each byte and at most 2 GiB. Packed into an object stream, a
/// font of 45 bytes with 224 widths is kept as some 29,500.
const FOR_A_BYTE: usize = 512;
const GROWTH: usize = 1 << 31;

/// The budget of one [`super::prepare`]. A charge comes before the memory is taken.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Budget {
    left: usize,
    total: usize,
}

impl Budget {
    pub fn new(total: usize) -> Self {
        Budget { left: total, total }
    }

    /// `limits.content.held`, and more by the length of the sources of `doc`: its file and those that
    /// pages were taken from.
    pub fn of(doc: &Document, limits: &super::Limits) -> Self {
        Self::grown(limits.content.held, doc.store().source_bytes())
    }

    pub fn grown(held: usize, sources: usize) -> Self {
        let growth = sources.saturating_mul(FOR_A_BYTE).min(GROWTH);
        Self::new(held.saturating_add(growth))
    }

    /// Spend `bytes` for `font`.
    pub fn charge(&mut self, bytes: usize, font: Option<ObjId>) -> Result<(), Error> {
        self.left = self.left.checked_sub(bytes).ok_or_else(|| {
            let text = format!(
                "limit of bytes that the embedding keeps of the fonts of a document: {}",
                self.total
            );
            Error::new(LIMIT, text, font.into_iter().collect())
        })?;
        Ok(())
    }

    /// A copy of `dict` for `font`, paid before it is made: every dictionary that a plan keeps. The
    /// value of `gap`, which the write sets, is not copied: null keeps its place.
    pub fn copy(
        &mut self,
        dict: &Dict,
        gap: Option<&[u8]>,
        font: Option<ObjId>,
    ) -> Result<Dict, Error> {
        let left_out = match gap.and_then(|key| dict.get(key)) {
            Some(Object::Dict(value)) => ifpdf_content::dict_bytes(value),
            Some(Object::Array(items)) => {
                let dicts = items.iter().filter_map(Object::as_dict);
                dicts.map(ifpdf_content::dict_bytes).sum()
            }
            _ => 0,
        };
        let bytes = ifpdf_content::dict_bytes(dict).saturating_sub(left_out);
        self.charge(bytes, font)?;
        #[cfg(test)]
        crate::steps::add(crate::steps::Step::Copied, bytes);
        if left_out == 0 {
            return Ok(dict.clone());
        }
        let pairs = dict.iter().map(|(key, value)| {
            let left_out = Some(key.as_bytes()) == gap;
            let value = if left_out {
                Object::Null
            } else {
                value.clone()
            };
            (key.clone(), value)
        });
        Dict::from_pairs(pairs.collect()).map_err(|e| super::model_error(&e))
    }

    /// Give back `bytes` charged before: what they paid for is dropped.
    pub fn release(&mut self, bytes: usize) {
        self.left = self.left.saturating_add(bytes).min(self.total);
    }

    #[cfg(test)]
    pub fn total(&self) -> usize {
        self.total
    }

    /// What is charged now.
    pub fn used(&self) -> usize {
        self.total - self.left
    }
}
