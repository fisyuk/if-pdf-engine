//! Attachments (ISO 32000-2 §7.7.4, §7.11.4, §14.13.3) of joined inputs: the entries of `/Names
//! /EmbeddedFiles` and the catalog's `/AF` that leads to them.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_model::{Batch, Document, Error, ObjId, Object};

use super::digest::{Digests, Sum};
use super::names::{self, deref};
use super::{Added, links::Used};

/// The attachments of the output.
#[derive(Debug, Default)]
pub(crate) struct Output {
    /// Keys not to give: the output has them, or a link of the first input uses them in vain.
    keys: BTreeSet<Vec<u8>>,
    /// The digest of each file, taken in its own input.
    sums: BTreeMap<Vec<u8>, Sum>,
    values: BTreeMap<Vec<u8>, Object>,
    /// An unencrypted wrapper has exactly one entry (§7.6.7).
    wrapper: bool,
    next: BTreeMap<Vec<u8>, u32>,
    associated: Vec<Object>,
    /// The objects it refers to.
    named: BTreeSet<ObjId>,
    added: bool,
}

/// The attachments of an input.
#[derive(Debug, Default)]
pub(crate) struct Source {
    /// The input's own keys: the key in the output, `None`: the file is not carried.
    pub keys: BTreeMap<Vec<u8>, Option<Vec<u8>>>,
    /// New entries: the key in the output and the value in the input's terms.
    pub new: Vec<(Vec<u8>, Object)>,
    /// The keys in the output of the files in `/AF`.
    associated: Vec<Vec<u8>>,
    pub renamed: bool,
}

impl Output {
    pub fn new(target: &Document, unknown: &Used) -> Result<Output, Error> {
        let read = names::named(target, b"EmbeddedFiles");
        if let Some(e) = read.error {
            return Err(e);
        }
        let mut out = Output {
            values: names::strings(read.pairs),
            ..Output::default()
        };
        out.keys = out.values.keys().chain(&unknown.files).cloned().collect();
        let mut digests = Digests::new(target, None);
        for (key, value) in &out.values {
            out.sums
                .extend(digests.of(value).map(|sum| (key.clone(), sum)));
            // Many keys may lead to one file specification: it is not cloned (D13).
            let payload = names::look(target, Some(value), |spec| {
                let relation = spec.as_dict().and_then(|spec| spec.get(b"AFRelationship"));
                names::is(target, relation, b"EncryptedPayload")
            })?;
            out.wrapper |= payload.unwrap_or(Ok(false))?;
        }
        if let Some(Object::Array(items)) = deref(target, target.catalog().get(b"AF"))? {
            out.named = items.iter().filter_map(Object::as_ref_id).collect();
            out.associated = items;
        }
        Ok(out)
    }

    /// The keys that the files of the input get, with the lines of the input.
    pub fn take(&mut self, doc: &Document, added: &mut Added) -> Result<Source, Error> {
        let read = names::named(doc, b"EmbeddedFiles");
        if read.broken {
            added.line(
                "pdfwrite.tree",
                "parts of the tree /Names /EmbeddedFiles that repeat or do not read are left out"
                    .into(),
            );
        }
        let own = names::strings(read.pairs);
        let mut out = Source::default();
        let mut digests = Digests::new(doc, None);
        let (mut renamed, mut first, mut lost) = (0usize, None, 0usize);
        let mut by_object: BTreeMap<ObjId, Vec<u8>> = BTreeMap::new();
        for (key, value) in &own {
            if self.wrapper {
                out.keys.insert(key.clone(), None);
                lost += 1;
                continue;
            }
            let sum = digests.of(value);
            let taken = self.keys.contains(key);
            let same = taken && sum.is_some() && self.sums.get(key) == sum.as_ref();
            let mut new = key.clone();
            if taken && !same {
                let next = self.next.entry(key.clone()).or_insert(2);
                while self.keys.contains(&new) || own.contains_key(&new) {
                    new = suffixed(key, *next);
                    *next += 1;
                }
                renamed += 1;
                first.get_or_insert_with(|| (key.clone(), new.clone()));
            }
            if !same {
                self.keys.insert(new.clone());
                self.sums.extend(sum.map(|sum| (new.clone(), sum)));
                out.new.push((new.clone(), value.clone()));
            }
            if let Object::Ref(id) = value {
                by_object.insert(*id, new.clone());
            }
            out.keys.insert(key.clone(), Some(new));
        }
        if let Some(Object::Array(items)) = deref(doc, doc.catalog().get(b"AF"))? {
            let mut seen = BTreeSet::new();
            for item in items {
                let known = item
                    .as_ref_id()
                    .and_then(|id| Some((id, by_object.get(&id)?)));
                match known {
                    // A file that `/AF` names many times is carried once.
                    Some((id, key)) if seen.insert(id) => out.associated.push(key.clone()),
                    Some(_) => {}
                    None if self.wrapper => {}
                    None => lost += 1,
                }
            }
        }
        out.renamed = renamed > 0;
        let mut text = Vec::new();
        if let Some((from, to)) = first {
            text.push(format!(
                "attached files under new keys: {renamed}, the first {:?} to {:?}",
                ifpdf_model::text(&from),
                ifpdf_model::text(&to)
            ));
        }
        if lost > 0 {
            let why = match self.wrapper {
                true => " (the first input is a wrapper of an encrypted file)",
                false => " (in /AF, outside the tree)",
            };
            text.push(format!("attached files not carried{why}: {lost}"));
        }
        if !text.is_empty() {
            added.line("pdfwrite.join_files", text.join("; "));
        }
        Ok(out)
    }

    /// The files are in the output: `values` by the order of [`Source::new`].
    pub fn absorb(&mut self, source: Source, values: Vec<Object>) {
        for ((key, _), value) in source.new.into_iter().zip(values) {
            self.values.insert(key, value);
            self.added = true;
        }
        for key in source.associated {
            if let Some(Object::Ref(id)) = self.values.get(&key)
                && self.named.insert(*id)
            {
                self.associated.push(Object::Ref(*id));
                self.added = true;
            }
        }
    }

    pub fn write(self, batch: &mut Batch<'_>) -> Result<(), Error> {
        if !self.added {
            return Ok(());
        }
        let pairs = self
            .values
            .into_iter()
            .map(|(k, v)| (Object::Str(k), v))
            .collect();
        let root = names::write(batch, "Names", pairs)?;
        names::set_in(batch, "Names", "EmbeddedFiles", Some(Object::Dict(root)))?;
        if !self.associated.is_empty() {
            names::set_catalog(batch, "AF", Some(Object::Array(self.associated)))?;
        }
        Ok(())
    }
}

/// `_n` at the end of a key, in the encoding of the string.
fn suffixed(key: &[u8], n: u32) -> Vec<u8> {
    let suffix = format!("_{n}");
    match key.starts_with(&[0xFE, 0xFF]) {
        true => {
            let wide: Vec<u8> = suffix.bytes().flat_map(|b| [0, b]).collect();
            [key, &wide].concat()
        }
        false => [key, suffix.as_bytes()].concat(),
    }
}
