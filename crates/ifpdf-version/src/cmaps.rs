//! Predefined CMaps newer than the target: a reader has to know the names of its version alone (ISO
//! 32000-2, 9.7.5.2), so the text of a newer one goes into the file, as an embedded CMap (9.7.5.4),
//! and the font names the stream.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_content::cmap;
use ifpdf_model::{
    Body, Bytes, Dict, Document, Name, ObjId, Object, PageEdit, Put, StreamData, Version,
};

use crate::error::Error;
use crate::held::{Held, held};
use crate::{V14, V15};

/// The predefined CMaps of PDF 1.4 and later with their versions (ISO 32000-1, Table 119). Every
/// other name is of PDF 1.3 or before, or of no version.
const NEWER: [(&str, Version); 14] = [
    ("GBKp-EUC-H", V14),
    ("GBKp-EUC-V", V14),
    ("GBK2K-H", V14),
    ("GBK2K-V", V14),
    ("HKscs-B5-H", V14),
    ("HKscs-B5-V", V14),
    ("UniGB-UTF16-H", V15),
    ("UniGB-UTF16-V", V15),
    ("UniCNS-UTF16-H", V15),
    ("UniCNS-UTF16-V", V15),
    ("UniJIS-UTF16-H", V15),
    ("UniJIS-UTF16-V", V15),
    ("UniKS-UTF16-H", V15),
    ("UniKS-UTF16-V", V15),
];

/// The name and the version of a CMap that a reader of `target` does not know.
fn newer(name: &[u8], target: Version) -> Option<(&'static str, Version)> {
    let mut table = NEWER.iter();
    let found = table.find(|(known, _)| known.as_bytes() == name)?;
    (found.1 > target).then_some(*found)
}

/// A CMap to write, by its text.
struct File {
    text: &'static [u8],
    registry: &'static [u8],
    ordering: &'static [u8],
    supplement: i64,
    wmode: i64,
    /// Its `usecmap`.
    base: Option<&'static str>,
}

/// The CMaps to write and who names them.
#[derive(Default)]
pub(crate) struct Plan {
    files: BTreeMap<&'static str, File>,
    /// The objects that name a CMap to write, with the version of the first one.
    holders: BTreeMap<ObjId, Version>,
    /// The references that lead to the name of a CMap to write.
    names: BTreeMap<ObjId, &'static str>,
    /// The references that lead to `/Type0`.
    composite: BTreeSet<ObjId>,
}

impl Plan {
    /// Finds the CMaps newer than `target` in the live object `id`. The document does not change.
    pub(crate) fn find(
        &mut self,
        doc: &Document,
        id: ObjId,
        body: &Body,
        target: Version,
    ) -> Result<(), Error> {
        match body {
            Body::Object(object) => self.object(doc, id, object, target),
            Body::Stream(stream) => {
                self.name(doc, id, stream.dict.get(b"UseCMap"), target)?;
                self.dict(doc, id, &stream.dict, target)
            }
        }
    }

    fn object(
        &mut self,
        doc: &Document,
        id: ObjId,
        object: &Object,
        target: Version,
    ) -> Result<(), Error> {
        match object {
            Object::Dict(dict) => self.dict(doc, id, dict, target),
            Object::Array(items) => {
                for item in items {
                    self.object(doc, id, item, target)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn dict(
        &mut self,
        doc: &Document,
        id: ObjId,
        dict: &Dict,
        target: Version,
    ) -> Result<(), Error> {
        if dict.contains_key(b"Encoding") {
            let subtype = dict.get(b"Subtype");
            if is_type0(held(doc, subtype)?.as_ref().and_then(Held::object)) {
                if let Some(Object::Ref(at)) = subtype {
                    self.composite.insert(*at);
                }
                self.name(doc, id, dict.get(b"Encoding"), target)?;
            }
        }
        for (_, value) in dict.iter() {
            self.object(doc, id, value, target)?;
        }
        Ok(())
    }

    /// A CMap by name in the object `id`.
    fn name(
        &mut self,
        doc: &Document,
        id: ObjId,
        value: Option<&Object>,
        target: Version,
    ) -> Result<(), Error> {
        let name = held(doc, value)?;
        let Some(Object::Name(name)) = name.as_ref().and_then(Held::object) else {
            return Ok(());
        };
        let Some((name, version)) = newer(name.as_bytes(), target) else {
            return Ok(());
        };
        if let Some(Object::Ref(at)) = value {
            self.names.insert(*at, name);
        }
        self.holders.entry(id).or_insert(version);
        // The chain of its bases: each name comes once.
        let mut next = Some(name);
        while let Some(name) = next.take() {
            if self.files.contains_key(name) {
                break;
            }
            let file = file(name).ok_or_else(|| {
                let mut error = Error::unconvertible(&format!("/{name}"), "its text is missing");
                error.object = Some(id);
                error
            })?;
            let base = file.base.and_then(|base| newer(base.as_bytes(), target));
            next = base.map(|(name, _)| name);
            self.files.insert(name, file);
        }
        Ok(())
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.holders.is_empty()
    }

    /// The objects that name the CMaps, each with the version of its first one.
    pub(crate) fn holders(&self) -> impl Iterator<Item = (ObjId, Version)> {
        self.holders.iter().map(|(id, version)| (*id, *version))
    }

    /// Writes a stream for each CMap and names it where its name stands.
    pub(crate) fn commit(self, edit: &mut PageEdit<'_>) -> Result<(), ifpdf_model::Error> {
        let mut streams: BTreeMap<&str, ObjId> = BTreeMap::new();
        // A base comes before the CMaps on it: the chain gets shorter with every turn.
        while let Some((name, file)) = (self.files.iter()).find(|(name, file)| {
            let waits = (file.base)
                .is_some_and(|base| self.files.contains_key(base) && !streams.contains_key(base));
            !streams.contains_key(*name) && !waits
        }) {
            let base = file.base.map(|base| match streams.get(base) {
                Some(id) => Object::Ref(*id),
                None => Object::Name(Name::new(base)),
            });
            let id = edit.batch().add(stream(name, file, base))?;
            streams.insert(name, id);
        }
        for id in self.holders.keys() {
            if edit.batch().get(*id)?.is_none() {
                continue;
            }
            edit.batch().edit(*id, |put| {
                match put {
                    Put::Object(object) => self.point(object, &streams),
                    Put::Stream { dict, .. } => {
                        self.replace(dict, "UseCMap", &streams);
                        self.point_in(dict, &streams);
                    }
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    /// The streams instead of the names in the fonts of a value.
    fn point(&self, object: &mut Object, streams: &BTreeMap<&str, ObjId>) {
        match object {
            Object::Dict(dict) => self.point_in(dict, streams),
            Object::Array(items) => items.iter_mut().for_each(|item| self.point(item, streams)),
            _ => {}
        }
    }

    fn point_in(&self, dict: &mut Dict, streams: &BTreeMap<&str, ObjId>) {
        let nested: Vec<Name> = dict
            .iter()
            .filter(|(_, value)| matches!(value, Object::Dict(_) | Object::Array(_)))
            .map(|(key, _)| key.clone())
            .collect();
        for key in nested {
            if let Some(mut value) = dict.get(key.as_bytes()).cloned() {
                self.point(&mut value, streams);
                dict.insert(key, value);
            }
        }
        let composite = match dict.get(b"Subtype") {
            Some(Object::Ref(id)) => self.composite.contains(id),
            subtype => is_type0(subtype),
        };
        if composite {
            self.replace(dict, "Encoding", streams);
        }
    }

    fn replace(&self, dict: &mut Dict, key: &str, streams: &BTreeMap<&str, ObjId>) {
        let id = match dict.get(key.as_bytes()) {
            Some(Object::Name(name)) => std::str::from_utf8(name.as_bytes())
                .ok()
                .and_then(|name| streams.get(name)),
            Some(Object::Ref(id)) => self.names.get(id).and_then(|name| streams.get(name)),
            _ => None,
        };
        if let Some(id) = id {
            dict.insert(Name::new(key), Object::Ref(*id));
        }
    }
}

fn is_type0(subtype: Option<&Object>) -> bool {
    subtype.and_then(Object::as_name) == Some(b"Type0")
}

/// The CMap `name` as the engine holds it; `None`: no such text, or one without the entries that
/// the dictionary repeats.
fn file(name: &str) -> Option<File> {
    let (_, at, length, _) = cmap::index().find(|(known, ..)| *known == name)?;
    let text = cmap::blob().ok()?.get(at..at.checked_add(length)?)?;
    let start = text.windows(9).position(|word| word == b"begincmap")?;
    let mut out = File {
        text,
        registry: b"",
        ordering: b"",
        supplement: 0,
        wmode: 0,
        base: None,
    };
    let number = |word: &[u8]| std::str::from_utf8(word).ok()?.parse().ok();
    let string = |word: &'static [u8]| word.strip_prefix(b"(")?.strip_suffix(b")");
    let mut before: &'static [u8] = b"";
    for word in text
        .get(start..)?
        .split(u8::is_ascii_whitespace)
        .filter(|word| !word.is_empty())
    {
        match (before, word) {
            (b"/Registry", _) => out.registry = string(word)?,
            (b"/Ordering", _) => out.ordering = string(word)?,
            (b"/Supplement", _) => out.supplement = number(word)?,
            (b"/WMode", _) => out.wmode = number(word)?,
            (_, b"usecmap") => out.base = std::str::from_utf8(before.strip_prefix(b"/")?).ok(),
            // The mappings follow the entries.
            (_, b"begincidrange" | b"begincidchar") => break,
            _ => {}
        }
        before = word;
    }
    (!out.registry.is_empty() && !out.ordering.is_empty()).then_some(out)
}

/// The embedded CMap (ISO 32000-2, Table 118): the text as it is, with its licence.
fn stream(name: &str, file: &File, base: Option<Object>) -> Put {
    let string = |bytes: &[u8]| Object::Str(bytes.to_vec());
    let mut info = Dict::default();
    info.insert(Name::new("Registry"), string(file.registry));
    info.insert(Name::new("Ordering"), string(file.ordering));
    info.insert(Name::new("Supplement"), Object::Int(file.supplement));
    let mut dict = Dict::default();
    dict.insert(Name::new("Type"), Object::Name(Name::new("CMap")));
    dict.insert(Name::new("CMapName"), Object::Name(Name::new(name)));
    dict.insert(Name::new("CIDSystemInfo"), Object::Dict(info));
    dict.insert(Name::new("WMode"), Object::Int(file.wmode));
    if let Some(base) = base {
        dict.insert(Name::new("UseCMap"), base);
    }
    Put::Stream {
        dict,
        data: StreamData::Plain(Bytes::from(file.text.to_vec())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A misspelt name would never be found in a file, and nothing would say so.
    #[test]
    fn every_name_of_the_table_has_a_text() {
        for (name, _) in NEWER {
            let file = file(name).unwrap_or_else(|| panic!("{name}"));
            // By the names of the CMaps (ISO 32000-2, 9.7.5.2): `-V` is the vertical one of `-H`.
            let vertical = name.strip_suffix("-V").map(|stem| format!("{stem}-H"));
            assert_eq!(file.wmode, i64::from(vertical.is_some()), "{name}");
            assert_eq!(file.base, vertical.as_deref(), "{name}");
        }
    }
}
