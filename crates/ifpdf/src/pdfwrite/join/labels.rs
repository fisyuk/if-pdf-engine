//! Page labels (ISO 32000-2 §12.4.2, Table 161) of joined inputs and of a selection of
//! pages: each page keeps the label it shows in its own file.
use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_model::{Batch, Chain, Dict, Document, Error, Name, ObjId, Object, Put};
use sha2::{Digest, Sha256};

use super::digest::Sum;
use super::names::{self, deref};

/// A prefix over this many bytes is written once, as an object of its own (D13).
const LONG: usize = 127;

/// `/P` of a range: many ranges may share one long string, so it is held once and compared by its
/// digest.
#[derive(Clone, Debug)]
struct Prefix {
    text: Arc<[u8]>,
    sum: Sum,
}

impl PartialEq for Prefix {
    fn eq(&self, other: &Prefix) -> bool {
        self.sum == other.sum
    }
}

/// The label of a page.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Label {
    style: Option<Name>,
    prefix: Option<Prefix>,
    number: i64,
}

impl Label {
    /// `next` goes on the range of `self`; without a style the number is not shown.
    fn goes_on(&self, next: &Label) -> bool {
        self.style == next.style
            && self.prefix == next.prefix
            && (self.style.is_none() || self.number.checked_add(1) == Some(next.number))
    }

    /// `long`: the objects of the long prefixes written before.
    fn dict(&self, batch: &mut Batch<'_>, long: &mut BTreeMap<Sum, ObjId>) -> Result<Dict, Error> {
        let mut d = Dict::default();
        if let Some(style) = &self.style {
            d.insert(Name::new("S"), Object::Name(style.clone()));
        }
        if let Some(prefix) = &self.prefix {
            let text = || Object::Str(prefix.text.to_vec());
            let value = match (prefix.text.len() > LONG, long.get(&prefix.sum)) {
                (false, _) => text(),
                (true, Some(id)) => Object::Ref(*id),
                (true, None) => {
                    let id = batch.add(Put::Object(text()))?;
                    long.insert(prefix.sum, id);
                    Object::Ref(id)
                }
            };
            d.insert(Name::new("P"), value);
        }
        if self.style.is_some() && self.number != 1 {
            d.insert(Name::new("St"), Object::Int(self.number));
        }
        Ok(d)
    }
}

/// The labels of an input by its pages.
#[derive(Debug, Default)]
pub(crate) struct Labels {
    /// The first page of a range, from 0, and its label.
    ranges: BTreeMap<usize, Label>,
    /// The input has `/PageLabels` that read.
    pub present: bool,
    /// The tree repeats or does not read.
    pub broken: bool,
}

impl Labels {
    /// The ranges of the document. A tree with a part that does not read counts as none: a lost
    /// range would relabel pages.
    pub fn read(doc: &Document) -> Labels {
        let mut out = Labels::default();
        let root = match deref(doc, doc.catalog().get(b"PageLabels")) {
            Ok(None) => return out,
            Ok(root) => root,
            Err(_) => {
                out.broken = true;
                return out;
            }
        };
        let read = names::leaves(doc, root, b"Nums");
        out.broken = read.broken;
        if read.error.is_some() {
            return out;
        }
        let pages = doc.page_count();
        let mut known = Known::default();
        for (key, value) in read.pairs {
            let at = key.as_int().and_then(|n| usize::try_from(n).ok());
            let Some(at) = at.filter(|at| *at < pages) else {
                continue;
            };
            match known.label(doc, &value) {
                Ok(label) => {
                    out.ranges.entry(at).or_insert(label);
                }
                Err(_) => {
                    out.ranges.clear();
                    out.broken = true;
                    return out;
                }
            }
        }
        out.present = true;
        out
    }

    /// A tree of the output document that does not read goes: the save would have to read it (D13).
    pub fn drop_unread(&self, doc: &mut Document) -> Result<(), Error> {
        if self.present || !self.broken || !doc.catalog().contains_key(b"PageLabels") {
            return Ok(());
        }
        doc.batch(|batch| names::set_catalog(batch, "PageLabels", None))
    }

    /// The label of page `number`, from 1; before the first range the pages count from 1.
    fn of(&self, number: usize) -> Label {
        let page = number.saturating_sub(1);
        let (first, label) = match self.ranges.range(..=page).next_back() {
            Some((first, label)) => (*first, label.clone()),
            None => (
                0,
                Label {
                    style: Some(Name::new("D")),
                    prefix: None,
                    number: 1,
                },
            ),
        };
        let past = i64::try_from(page - first).unwrap_or(i64::MAX);
        Label {
            number: label.number.saturating_add(past),
            ..label
        }
    }
}

/// Labels and prefixes given by reference, by the object at the end of the chain: each is read
/// once, whatever the number of ranges and of the references that lead to it.
#[derive(Default)]
struct Known {
    labels: BTreeMap<ObjId, Label>,
    prefixes: BTreeMap<ObjId, Option<Prefix>>,
    /// Equal prefixes of different objects share one text.
    texts: BTreeMap<Sum, Arc<[u8]>>,
}

/// The object at the end of the chain of `value`, whose content is not copied; `None` for a direct
/// value and a loop.
fn end(doc: &Document, value: Option<&Object>) -> Result<Option<ObjId>, Error> {
    let Some(id) = value.and_then(Object::as_ref_id) else {
        return Ok(None);
    };
    Ok(match doc.follow(id)? {
        Chain::End(end) => Some(end),
        Chain::Loop(_) => None,
    })
}

impl Known {
    fn label(&mut self, doc: &Document, value: &Object) -> Result<Label, Error> {
        let id = end(doc, Some(value))?;
        if let Some(known) = id.and_then(|id| self.labels.get(&id)) {
            return Ok(known.clone());
        }
        let d = names::dict(doc, Some(value))?.unwrap_or_default();
        let label = Label {
            style: names::kind(doc, &d)?,
            prefix: self.prefix(doc, d.get(b"P"))?,
            number: names::int(doc, d.get(b"St"))?.map_or(1, |n| n.max(1)),
        };
        if let Some(id) = id {
            self.labels.insert(id, label.clone());
        }
        Ok(label)
    }

    fn prefix(&mut self, doc: &Document, value: Option<&Object>) -> Result<Option<Prefix>, Error> {
        let id = end(doc, value)?;
        if let Some(known) = id.and_then(|id| self.prefixes.get(&id)) {
            return Ok(known.clone());
        }
        let prefix = match deref(doc, value)? {
            Some(Object::Str(text)) => {
                let sum = Sha256::digest(&text).into();
                let text = self.texts.entry(sum).or_insert_with(|| text.into());
                Some(Prefix {
                    text: text.clone(),
                    sum,
                })
            }
            _ => None,
        };
        if let Some(id) = id {
            self.prefixes.insert(id, prefix.clone());
        }
        Ok(prefix)
    }
}

/// The labels of the output pages.
#[derive(Debug, Default)]
pub(crate) struct Output {
    ranges: Vec<(usize, Label)>,
    last: Option<Label>,
    pages: usize,
    present: bool,
}

impl Output {
    /// Pages `numbers` of an input follow.
    pub fn add(&mut self, labels: &Labels, numbers: &[usize]) {
        self.present |= labels.present;
        for &number in numbers {
            let label = labels.of(number);
            if !self.last.as_ref().is_some_and(|last| last.goes_on(&label)) {
                self.ranges.push((self.pages, label.clone()));
            }
            self.last = Some(label);
            self.pages += 1;
        }
    }

    /// Write the tree; no input with labels: none.
    pub fn write(self, batch: &mut Batch<'_>) -> Result<(), Error> {
        if !self.present {
            return Ok(());
        }
        let mut long = BTreeMap::new();
        let pairs = self
            .ranges
            .into_iter()
            .map(|(at, label)| {
                let at = i64::try_from(at).unwrap_or(i64::MAX);
                let label = label.dict(batch, &mut long)?;
                Ok((Object::Int(at), Object::Dict(label)))
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let root = names::write(batch, "Nums", pairs)?;
        names::set_catalog(batch, "PageLabels", Some(Object::Dict(root)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D13: 40 references to one label and 40 to one prefix, each by an object of its own: both are
    /// read once, and the equal text is held once.
    #[test]
    fn chains_to_one_label_are_read_once() {
        const MANY: u32 = 40;
        let mut objs = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [5 0 R] /Count 1 >>".to_owned(),
            format!("<< /S /D /P ({}) >>", "x".repeat(65_536)),
            format!("({})", "x".repeat(65_536)),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>".to_owned(),
        ];
        objs.extend((0..MANY).map(|_| "3 0 R".to_owned()));
        objs.extend((0..MANY).map(|_| "4 0 R".to_owned()));
        let doc = super::super::tests::pdf(&objs);
        let mut known = Known::default();
        let mut texts = std::collections::BTreeSet::new();
        for n in 6..6 + MANY {
            let mut own = Dict::default();
            own.insert(Name::new("P"), Object::Ref(ObjId::new(n + MANY, 0)));
            for value in [Object::Ref(ObjId::new(n, 0)), Object::Dict(own)] {
                let label = known.label(&doc, &value).expect("reads");
                texts.insert(label.prefix.expect("a prefix").text.as_ptr());
            }
        }
        let labels: Vec<_> = known.labels.keys().map(|id| id.num).collect();
        let prefixes: Vec<_> = known.prefixes.keys().map(|id| id.num).collect();
        assert_eq!((labels, prefixes), (vec![3], vec![4]));
        assert_eq!(texts.len(), 1);
    }

    /// D13: 40 ranges share one long prefix, half by their dictionary and half by the string: the
    /// output holds it once. A key past the pages is no range.
    #[test]
    fn long_prefixes_are_written_once() {
        const PAGES: usize = 40;
        let kids: String = (0..PAGES).map(|n| format!("{} 0 R ", n + 5)).collect();
        let nums: String = (0..=PAGES)
            .map(|n| match n % 2 {
                0 => format!("{n} 3 0 R "),
                _ => format!("{n} << /S /r /P 4 0 R >> "),
            })
            .collect();
        let long = "x".repeat(65_536);
        let mut objs = vec![
            format!("<< /Type /Catalog /Pages 2 0 R /PageLabels << /Nums [{nums}] >> >>"),
            format!("<< /Type /Pages /Kids [{kids}] /Count {PAGES} >>"),
            format!("<< /S /D /P ({long}) >>"),
            format!("({long})"),
        ];
        let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>";
        objs.extend((0..PAGES).map(|_| page.to_owned()));
        let mut doc = super::super::tests::pdf(&objs);
        let labels = Labels::read(&doc);
        assert_eq!(labels.ranges.len(), PAGES);
        let mut out = Output::default();
        out.add(&labels, &(1..=PAGES).collect::<Vec<_>>());
        let before = doc.store().next_id().num;
        doc.batch(|batch| out.write(batch)).expect("writes");
        let root = names::dict(&doc, doc.catalog().get(b"PageLabels")).expect("reads");
        let nums = deref(&doc, root.expect("a tree").get(b"Nums")).expect("reads");
        let Some(Object::Array(nums)) = nums else {
            panic!("{nums:?}");
        };
        let ids: std::collections::BTreeSet<_> = nums
            .iter()
            .filter_map(Object::as_dict)
            .map(|d| d.get(b"P").and_then(Object::as_ref_id).expect("an object"))
            .collect();
        assert_eq!((nums.len(), ids.len()), (2 * PAGES, 1));
        assert_eq!(doc.store().next_id().num, before + 1);
        assert_eq!(Labels::read(&doc).ranges, labels.ranges);
    }
}
