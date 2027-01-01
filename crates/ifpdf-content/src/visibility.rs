//! The visibility of optional content for a caller outside a page run: each `/OC` value is read
//! once, under a budget.

use std::collections::BTreeMap;

use ifpdf_model::{Chain, Document, Error, Layers, Object, Value};

use crate::memo::{VisibleKey, limit};

/// The answers of [`Layers::visible_metered`], remembered by the key the interpreter has for them.
///
/// A membership dictionary goes over the whole array of its groups, so a page of annotations that
/// each name one array is the square of its length. An answer is remembered by what it depends on:
/// a group by its number; a membership dictionary without `/VE`, whose `/OCGs` is a reference, by
/// that reference, `/P` and `/Type`; another indirect value by its number. Any other direct value
/// is read each time. What is read counts against the limit, by the elements of the arrays.
pub struct Visibility<'d> {
    doc: &'d Document,
    layers: Layers<'d>,
    seen: BTreeMap<VisibleKey, bool>,
    left: usize,
    limit: usize,
}

/// Why [`Visibility::visible`] has no answer.
#[derive(Clone, Debug)]
pub enum Unread {
    /// The arrays read have more elements than the limit.
    Limit,
    /// The error of [`Layers::visible`] on this value.
    File(Error),
}

impl<'d> Visibility<'d> {
    /// `layers`: those of `doc`; `limit`: the elements of the arrays read until
    /// [`Visibility::renew`].
    pub fn new(doc: &'d Document, layers: Layers<'d>, limit: usize) -> Self {
        Visibility {
            doc,
            layers,
            seen: BTreeMap::new(),
            left: limit,
            limit,
        }
    }

    /// The count begins anew; the answers stay.
    pub fn renew(&mut self) {
        self.left = self.limit;
    }

    /// Whether content under `oc`, the value of `/OC` or an entry of `/Properties` as in the file,
    /// is visible: the answer of [`Layers::visible`].
    pub fn visible(&mut self, oc: &Object) -> Result<bool, Unread> {
        let key = match oc {
            Object::Ref(_) => {
                let value = self.reached(oc);
                VisibleKey::of(oc, value.as_ref().and_then(Value::dict))
            }
            Object::Dict(dict) => VisibleKey::of(oc, Some(dict)),
            _ => None,
        };
        if let Some(known) = key.as_ref().and_then(|key| self.seen.get(key)) {
            return Ok(*known);
        }
        let left = &mut self.left;
        let mut refused = false;
        let read = self.layers.visible_metered(oc, &mut |items| {
            *left = left.checked_sub(items).ok_or_else(|| {
                refused = true;
                limit(
                    "limit on the elements of optional content arrays exceeded",
                    None,
                )
            })?;
            Ok(())
        });
        let visible = match read {
            Ok(read) => read.value.visible,
            Err(_) if refused => return Err(Unread::Limit),
            Err(error) => return Err(Unread::File(error)),
        };
        if let Some(key) = key {
            self.seen.insert(key, visible);
        }
        Ok(visible)
    }

    /// The value a reference leads to; `None`: a loop, no object or an error, which
    /// [`Layers::visible_metered`] answers for.
    fn reached(&self, oc: &Object) -> Option<Value> {
        let Object::Ref(id) = oc else {
            return None;
        };
        match self.doc.follow(*id) {
            Ok(Chain::End(end)) => self.doc.value(end).ok().flatten(),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use ifpdf_model::ObjId;

    use super::*;

    /// Each answer is read once and kept under what it depends on; what is read is charged. Three
    /// membership dictionaries over one array as long as the limit: the first takes the limit, an
    /// indirect one of the same `/P` is free, another `/P` is another answer.
    #[test]
    fn an_answer_is_read_once_and_charged() {
        let groups = 8;
        let member =
            |policy: &str| format!("<< /Type /OCMD /OCGs 5 0 R /P /{policy} >>").into_bytes();
        let bytes = ifpdf_cos::testing::document(&[
            b"<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [4 0 R] /D << >> >> >>"
                .to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>".to_vec(),
            b"<< /Type /OCG /Name (a) >>".to_vec(),
            format!("[{}]", "4 0 R ".repeat(groups)).into_bytes(),
            member("AllOff"),
            member("AllOn"),
        ]);
        let doc = Document::open(bytes.into(), &ifpdf_model::Limits::default()).expect("document");
        let direct = |number| {
            let value = doc.value(ObjId::new(number, 0)).expect("read");
            value
                .and_then(|value| value.object().cloned())
                .expect("dictionary")
        };
        let layers = doc.layers().expect("layers");
        let mut seen = Visibility::new(&doc, layers, groups);
        assert!(matches!(seen.visible(&direct(6)), Ok(false)));
        let by_reference = Object::Ref(ObjId::new(6, 0));
        assert!(matches!(seen.visible(&by_reference), Ok(false)));
        assert!(matches!(seen.visible(&direct(7)), Err(Unread::Limit)));
        seen.renew();
        assert!(matches!(seen.visible(&direct(7)), Ok(true)));
    }
}
