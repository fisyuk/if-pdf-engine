//! Resources (§7.8.3, Table 33): the `/Resources` dictionary of a page or holder without a copy.
use std::collections::BTreeMap;

use ifpdf_cos::{Dict, Error, Name, ObjId, Object};

use crate::Read;
use crate::document::Document;
use crate::read::{ABSENT, Got, Reader, kind_of, malformed};
use crate::value::{Step, Value, empty};

/// A resource category (Table 33).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Category {
    ExtGState,
    ColorSpace,
    Pattern,
    Shading,
    XObject,
    Font,
    Properties,
}

impl Category {
    pub(crate) fn key(self) -> &'static str {
        match self {
            Category::ExtGState => "ExtGState",
            Category::ColorSpace => "ColorSpace",
            Category::Pattern => "Pattern",
            Category::Shading => "Shading",
            Category::XObject => "XObject",
            Category::Font => "Font",
            Category::Properties => "Properties",
        }
    }
}

/// A resource dictionary: the `Arc<Parsed>` of the object where it lies and the path to it. Empty
/// resources — a page without `/Resources` (`pdf.resources`).
#[derive(Clone, Debug)]
pub struct Resources<'a> {
    doc: &'a Document,
    dict: Option<Value>,
}

impl<'a> Resources<'a> {
    pub(crate) fn new(doc: &'a Document, dict: Value) -> Self {
        Self {
            doc,
            dict: Some(dict),
        }
    }

    pub(crate) fn empty(doc: &'a Document) -> Self {
        Self { doc, dict: None }
    }

    /// The holder's own `/Resources`: a form stream or `/AP`, a Type 3 font dictionary. No
    /// `/Resources`, `null` and a reference to a missing object — `None` (§7.3.7, §7.3.10); a
    /// non-dictionary — a refusal. Inheritance of page resources by a form (§7.8.3) is an
    /// interpreter policy.
    pub fn of(doc: &'a Document, holder: &Value) -> Result<Read<Option<Resources<'a>>>, Error> {
        let file = &doc.store;
        let mut reader = doc.reader();
        let place = Some(holder.holder());
        if holder.dict().is_none() {
            return Err(malformed(
                file,
                place,
                format!(
                    "resource holder is neither a dictionary nor a stream: {}",
                    kind_of(holder.object())
                ),
            ));
        }
        let resources = match reader.present(holder, b"Resources", place, "/Resources")? {
            None => None,
            Some(found)
                if found.stream().is_none() && matches!(found.object(), Some(Object::Dict(_))) =>
            {
                Some(Resources::new(doc, found))
            }
            Some(found) => {
                return Err(malformed(
                    file,
                    place,
                    format!(
                        "/Resources is not a dictionary: {}",
                        kind_of(found.object())
                    ),
                ));
            }
        };
        Ok(reader.finish(resources))
    }

    /// The object where the resource dictionary lies; `None` for empty resources.
    pub fn holder(&self) -> Option<ObjId> {
        self.dict.as_ref().map(Value::holder)
    }

    /// `Some` — the resource dictionary is itself an indirect object (a reference in the file),
    /// then the number equals [`Resources::holder`]. `None` — a direct dictionary in the holder and
    /// empty resources. By it the run tells a dictionary read as a whole from a direct value in a
    /// foreign object.
    pub fn id(&self) -> Option<ObjId> {
        self.dict.as_ref().and_then(Value::id)
    }

    /// The way to the dictionary inside [`Resources::holder`] ([`Value::path`]): one object can hold
    /// several, its own and those of the fonts written in it. Empty for an object and for empty
    /// resources.
    pub fn path(&self) -> &[Step] {
        self.dict.as_ref().map_or(&[], Value::path)
    }

    pub fn dict(&self) -> &Dict {
        self.dict
            .as_ref()
            .and_then(Value::dict)
            .unwrap_or_else(|| empty())
    }

    /// A category sub-dictionary: direct or by reference; a non-dictionary — a refusal. The caller
    /// holds it and looks up names without re-reading the sub-dictionary.
    pub fn category(
        &self,
        category: Category,
    ) -> Result<Read<Option<ResourceCategory<'a>>>, Error> {
        let mut reader = self.doc.reader();
        let found = self
            .sub(&mut reader, category)?
            .map(|sub| ResourceCategory {
                resources: self.clone(),
                category,
                sub,
            });
        Ok(reader.finish(found))
    }

    /// A category sub-dictionary: direct or by reference; `null` and a reference to a missing
    /// object — `None`; a non-dictionary — a refusal.
    fn sub(&self, reader: &mut Reader<'_>, category: Category) -> Result<Option<Value>, Error> {
        let Some(dict) = &self.dict else {
            return Ok(None);
        };
        let file = &self.doc.store;
        let key = category.key();
        let place = Some(dict.holder());
        let what = format!("/{key} of the resources");
        match reader.present(dict, key.as_bytes(), place, &what)? {
            None => Ok(None),
            Some(found)
                if found.stream().is_none() && matches!(found.object(), Some(Object::Dict(_))) =>
            {
                Ok(Some(found))
            }
            Some(found) => Err(malformed(
                file,
                place,
                format!(
                    "/{key} of the resources is not a dictionary: {}",
                    kind_of(found.object())
                ),
            )),
        }
    }

    /// The resource of the pair number `pair` of the sub-dictionary `sub`: a reference is
    /// dereferenced, a direct value is a path inside the holder. `null` and a reference to a
    /// missing object — `None`: the name is not defined (§7.3.7, §7.3.10).
    fn resolve(
        &self,
        reader: &mut Reader<'_>,
        category: Category,
        sub: &Value,
        pair: usize,
    ) -> Result<Option<Value>, Error> {
        let Some((name, object)) = sub.dict().and_then(|dict| dict.pair(pair)) else {
            return Ok(None);
        };
        let key = category.key();
        let place = Some(sub.holder());
        let found = match object.as_ref_id() {
            // Past a reference chain; one that loops refuses (D4).
            Some(target) => match reader.reference(target, place, &format!("resource /{key}"))? {
                Got::Found(found) => found,
                Got::Missing(end) => {
                    reader.missing(place, &format!("resource /{key}"), end, ABSENT);
                    return Ok(None);
                }
                Got::Absent => return Ok(None),
            },
            None => sub.child(Step::pair(name, pair)),
        };
        if matches!(found.object(), Some(Object::Null)) {
            return Ok(None);
        }
        Ok(Some(found))
    }

    /// A category resource by name; no category or name — `None`.
    pub fn lookup(&self, category: Category, name: &[u8]) -> Result<Read<Option<Value>>, Error> {
        let mut reader = self.doc.reader();
        let mut found = None;
        if let Some(sub) = self.sub(&mut reader, category)? {
            found = self.find(&mut reader, category, &sub, name)?;
        }
        Ok(reader.finish(found))
    }

    /// All category resources in file order: one pass over the pairs of the sub-dictionary. A
    /// repeated name does not occur in it: `ifpdf-cos` keeps the first value.
    pub fn entries(&self, category: Category) -> Result<Read<Vec<(Name, Value)>>, Error> {
        let mut reader = self.doc.reader();
        let mut entries = Vec::new();
        if let Some(sub) = self.sub(&mut reader, category)? {
            entries = self.all(&mut reader, category, &sub)?;
        }
        Ok(reader.finish(entries))
    }

    fn find(
        &self,
        reader: &mut Reader<'_>,
        category: Category,
        sub: &Value,
        name: &[u8],
    ) -> Result<Option<Value>, Error> {
        match sub.dict().and_then(|dict| dict.position(name)) {
            Some(pair) => self.resolve(reader, category, sub, pair),
            None => Ok(None),
        }
    }

    fn all(
        &self,
        reader: &mut Reader<'_>,
        category: Category,
        sub: &Value,
    ) -> Result<Vec<(Name, Value)>, Error> {
        let mut entries: Vec<(Name, Value)> = Vec::new();
        // A resource by number — once per call: a repeat is its own name and a clone of the value.
        //
        let mut known: BTreeMap<ObjId, usize> = BTreeMap::new();
        if let Some(dict) = sub.dict() {
            for (pair, (name, object)) in dict.iter().enumerate() {
                let raw = object.as_ref_id();
                if let Some((_, seen)) = raw
                    .and_then(|id| known.get(&id))
                    .and_then(|&at| entries.get(at))
                {
                    let seen = seen.clone();
                    entries.push((name.clone(), seen));
                    continue;
                }
                let Some(value) = self.resolve(reader, category, sub, pair)? else {
                    continue;
                };
                if let Some(id) = raw {
                    known.insert(id, entries.len());
                }
                entries.push((name.clone(), value));
            }
        }
        Ok(entries)
    }
}

/// The sub-dictionary of one resource category: read once, a name lookup does not re-read it.
/// The rules and texts are as in [`Resources::lookup`] and [`Resources::entries`].
///
#[derive(Clone, Debug)]
pub struct ResourceCategory<'a> {
    resources: Resources<'a>,
    category: Category,
    sub: Value,
}

impl<'a> ResourceCategory<'a> {
    /// The items of the object that is the sub-dictionary ([`Value::items`]); 0 for a direct one,
    /// which is part of its holder.
    #[doc(hidden)]
    pub fn items(&self) -> usize {
        self.sub.id().map_or(0, |_| self.sub.items())
    }

    /// A resource by name; no name — `None`.
    pub fn lookup(&self, name: &[u8]) -> Result<Read<Option<Value>>, Error> {
        let mut reader = self.resources.doc.reader();
        let found = self
            .resources
            .find(&mut reader, self.category, &self.sub, name)?;
        Ok(reader.finish(found))
    }

    /// All category resources in file order.
    pub fn entries(&self) -> Result<Read<Vec<(Name, Value)>>, Error> {
        let mut reader = self.resources.doc.reader();
        let entries = self.resources.all(&mut reader, self.category, &self.sub)?;
        Ok(reader.finish(entries))
    }
}
