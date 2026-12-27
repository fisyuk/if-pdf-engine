//! The category dictionaries of the new `/Resources` of one transaction: equal ones are one
//! object. ISO 32000-2, 7.8.3 (Table 34) makes a category a dictionary, 7.3.10 lets any object
//! be indirect, so pages may refer to one.
use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hasher};

use ifpdf_cos::{Body, Dict, Error, Name, ObjId, Object, Put, Store};

use super::reach;
use crate::edit::Batch;
use crate::read::Ends;
use crate::resources::Category;

/// Where an equal dictionary stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stand {
    /// Direct in the `/Resources` of this page.
    Page(ObjId),
    /// The object that pages refer to.
    Object(ObjId),
}

#[derive(Debug)]
struct Shared {
    stand: Stand,
    /// The pages whose last written dictionary is this one.
    pages: usize,
}

type Key = (Category, u64);

/// The pool of a transaction: a category and the hash of a dictionary give the place where a page
/// left it. The place is only a hint: a hit counts if the dictionary found there now equals the new
/// one, so a raw edit, a page that has moved on or two dictionaries of one hash cost the sharing,
/// never the content. At most one entry per page and category.
#[derive(Debug, Default)]
pub(super) struct Pool {
    shared: BTreeMap<Key, Shared>,
    /// The entry of a page and category.
    pages: BTreeMap<(ObjId, Category), u64>,
}

impl Pool {
    /// The value for the dictionary `dict` of the category `category` in the `/Resources` that
    /// `page` is about to get: a reference to the object it shares with other pages, or `None`: the
    /// dictionary stays direct. The second page with it makes the object, then puts the reference
    /// into the first page; both edits leave the document valid.
    pub(super) fn place(
        &mut self,
        batch: &mut Batch<'_>,
        page: ObjId,
        category: Category,
        dict: &Dict,
    ) -> Result<Option<Object>, Error> {
        let mut bytes = Vec::new();
        // What the writer refuses is not pooled.
        if ifpdf_cos::write::dict(&mut bytes, dict).is_err() {
            return Ok(None);
        }
        let mut hasher = DefaultHasher::new();
        hasher.write(&bytes);
        drop(bytes);
        let hash = hasher.finish();
        let key = (category, hash);
        let stand = self.shared.get(&key).map(|shared| shared.stand);
        let found = match stand {
            Some(Stand::Page(other)) if other == page => return Ok(None),
            Some(Stand::Page(other)) if holds(batch, other, category, dict)? => {
                let id = batch.add(Put::Object(Object::Dict(dict.clone())))?;
                refer(batch, other, category, id)?;
                Some(id)
            }
            Some(Stand::Object(id)) if is(batch.store(), id, dict)? => Some(id),
            _ => None,
        };
        self.leave(page, category);
        self.pages.insert((page, category), hash);
        match found {
            Some(id) => {
                let stand = Stand::Object(id);
                let shared = self.shared.entry(key).or_insert(Shared { stand, pages: 0 });
                shared.stand = stand;
                shared.pages += 1;
                Ok(Some(Object::Ref(id)))
            }
            None => {
                // A stale entry: its page or pages have moved on.
                self.shared.insert(
                    key,
                    Shared {
                        stand: Stand::Page(page),
                        pages: 1,
                    },
                );
                Ok(None)
            }
        }
    }

    /// The page `page` gets another dictionary of `category`: its entry goes with the last page.
    fn leave(&mut self, page: ObjId, category: Category) {
        let Some(hash) = self.pages.remove(&(page, category)) else {
            return;
        };
        let key = (category, hash);
        if let Some(shared) = self.shared.get_mut(&key) {
            shared.pages = shared.pages.saturating_sub(1);
            if shared.pages == 0 || shared.stand == Stand::Page(page) {
                self.shared.remove(&key);
            }
        }
    }
}

/// Whether the object `id` is now the dictionary `dict`.
fn is(store: &Store, id: ObjId, dict: &Dict) -> Result<bool, Error> {
    let found = store.get(id)?;
    Ok(matches!(
        found.as_deref().map(|parsed| &parsed.body),
        Some(Body::Object(Object::Dict(found))) if found == dict
    ))
}

/// Whether the page `page` now holds `dict` direct as `category` of its direct `/Resources`.
fn holds(batch: &Batch<'_>, page: ObjId, category: Category, dict: &Dict) -> Result<bool, Error> {
    let found = page_of(batch.store(), batch.ends(), page)?;
    Ok(found
        .as_ref()
        .and_then(|page| page.get(b"Resources")?.as_dict())
        .and_then(|own| own.get(category.key().as_bytes())?.as_dict())
        .is_some_and(|found| found == dict))
}

fn page_of(store: &Store, ends: &Ends, page: ObjId) -> Result<Option<Dict>, Error> {
    let (_, parsed) = reach(store, ends, page, "page")?;
    Ok(match parsed.as_deref().map(|parsed| &parsed.body) {
        Some(Body::Object(Object::Dict(dict))) => Some(dict.clone()),
        _ => None,
    })
}

/// The direct dictionary of `category` in the page `page` becomes a reference to `id`.
fn refer(batch: &mut Batch<'_>, page: ObjId, category: Category, id: ObjId) -> Result<(), Error> {
    let Some(mut dict) = page_of(batch.store(), batch.ends(), page)? else {
        return Ok(());
    };
    let key = Name::new("Resources");
    if let Some(Object::Dict(mut own)) = dict.get(key.as_bytes()).cloned() {
        own.insert(Name::new(category.key()), Object::Ref(id));
        dict.insert(key, Object::Dict(own));
        batch.put(page, Put::Object(Object::Dict(dict)))?;
    }
    Ok(())
}
