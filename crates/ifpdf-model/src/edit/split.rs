//! One page object per occurrence: a page object that stands in the page tree more than once,
//! with an inheritable attribute differing on its paths, becomes one page object per
//! occurrence, each with the values the run gives it ([`Document::set_run`]).
use std::collections::BTreeMap;

use ifpdf_cos::{Body, Dict, Error, Name, ObjId, Object, Put};

use super::pages::{Edited, dict_of, kids_of, malformed, unsupported};
use crate::document::Document;
use crate::read::number;
use crate::tree::{ATTRIBUTES, Pass, Tree, pass};

/// A visit of a node in the walk of the tree: the node, the visit of the node whose `/Kids` holds
/// it and its slot there (the root has none).
struct Visit {
    record: usize,
    up: Option<(usize, usize)>,
}

/// An occurrence of a page: the page entry, the visit of the node whose `/Kids` holds it and its
/// slot there.
struct Leaf {
    record: usize,
    up: usize,
    slot: usize,
}

/// What stands in a slot of a node's `/Kids` after the split: a new object.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Fresh {
    /// The copy of a node for this visit.
    Visit(usize),
    /// The copy of a page for this occurrence (a page index).
    Leaf(usize),
}

/// The depth-first walk of the tree in `/Kids` order, the walk of the open (`tree.rs`): the node
/// visits and the page occurrences, one per page index.
fn walk(tree: &Tree) -> Result<(Vec<Visit>, Vec<Leaf>), Error> {
    let mut visits = vec![Visit {
        record: 0,
        up: None,
    }];
    let mut leaves = Vec::with_capacity(tree.pages.len());
    let mut stack = vec![(0usize, 0usize)];
    while let Some((visit, next)) = stack.pop() {
        let Some(record) = visits.get(visit).map(|visit| visit.record) else {
            continue;
        };
        let Some(Some(kids)) = tree.kids.get(record) else {
            continue;
        };
        let Some(&kid) = kids.get(next) else {
            continue;
        };
        stack.push((visit, next + 1));
        match tree.kids.get(kid) {
            Some(Some(_)) => {
                visits.push(Visit {
                    record: kid,
                    up: Some((visit, next)),
                });
                stack.push((visits.len() - 1, 0));
            }
            _ => leaves.push(Leaf {
                record: kid,
                up: visit,
                slot: next,
            }),
        }
    }
    let matches = leaves.len() == tree.pages.len()
        && leaves
            .iter()
            .zip(&tree.pages)
            .all(|(leaf, page)| leaf.record == page.record);
    if !matches {
        return Err(malformed(None, "page slots are not as many as pages"));
    }
    Ok((visits, leaves))
}

/// Whether the key `key` of a page dictionary holds something other objects name the page by: an
/// `/Annots` with an item, `/StructParents`, `/B`.
fn named_by(doc: &Document, dict: &Dict, key: &str) -> Result<bool, Error> {
    let Some(value) = dict.get(key.as_bytes()) else {
        return Ok(false);
    };
    if key != "Annots" {
        return Ok(!matches!(value, Object::Null));
    }
    Ok(match value {
        Object::Array(items) => !items.is_empty(),
        Object::Ref(id) => match doc.store.get(*id)?.as_deref().map(|parsed| &parsed.body) {
            Some(Body::Object(Object::Array(items))) => !items.is_empty(),
            Some(Body::Object(Object::Null)) | None => false,
            Some(_) => true,
        },
        _ => false,
    })
}

impl Document {
    /// Split the repeated pages: each page object that stands in the page tree more than once, with
    /// `/MediaBox`, `/CropBox`, `/Rotate` or `/Resources` differing on its paths, becomes one page
    /// object per occurrence, each with the values the run last set gives it
    /// ([`Document::set_run`]; all pages after open), as Ghostscript writes such a page.
    ///
    ///
    /// The occurrence in the `/Kids` of the object's `/Parent` (the first such in page order)
    /// keeps the object; if none is, the first occurrence keeps it and `/Parent` names its node.
    /// Every other occurrence gets a copy of the page dictionary, every entry as written
    /// (`/Contents`, `/Resources` and the other references are shared, not copied), with `/Parent`
    /// its node, and the slot of its node's `/Kids` names the copy. A node on the path of such an
    /// occurrence that stands in the tree more than once is copied the same way for each of its
    /// later occurrences: a copy of its dictionary, `/Parent` its node, `/Kids` naming the copies,
    /// `/Count` as written. For each attribute that differs on the paths, an occurrence that reads
    /// its value from another occurrence's path gets that entry's value as its own entry (a
    /// reference as the reference); one that reads its own path gets nothing, unless the page's own
    /// entry is `null` or undefined: then every occurrence gets its value as its own entry, since
    /// Ghostscript does not inherit past such an entry. An occurrence whose read gives no value
    /// keeps the entry as written.
    ///
    /// Refusals, the document unchanged: `Unsupported` when such a page dictionary holds `/Annots`
    /// with an item, `/StructParents` or `/B` (other objects name the page by them: one page object
    /// per occurrence is not measured), lies directly in `/Kids`, or a node to copy or edit is a
    /// direct dictionary; the refusal of every edit under the gs reading
    /// ([`Document::edits_for_drawing`]).
    ///
    /// After the edit no such page object remains, and [`Document::page`] gives every page the
    /// media box, crop box, rotation and resources it gave before. A document without such a page
    /// object is not touched (`Edited::default()`); a page object repeated with equal values is not
    /// split.
    pub fn split_repeated_pages(&mut self) -> Result<Edited, Error> {
        self.editable()?;
        if self.tree.repeats.is_empty() {
            return Ok(Edited::default());
        }
        super::pages::null_kids_refusal(self)?;
        let plan = self.split_plan()?;
        self.batch(|batch| {
            let mut ids: BTreeMap<Fresh, ObjId> = BTreeMap::new();
            for fresh in plan.fresh() {
                ids.insert(fresh, batch.add(Put::Object(Object::Null))?);
            }
            let id_of = |target: &Target| match target {
                Target::Old(id) => Ok(*id),
                Target::New(fresh) => ids
                    .get(fresh)
                    .copied()
                    .ok_or_else(|| malformed(None, "no object for a split page")),
            };
            for put in &plan.puts {
                let mut dict = put.dict.clone();
                if let Some(parent) = &put.parent {
                    dict.insert(Name::new("Parent"), Object::Ref(id_of(parent)?));
                }
                if let Some(kids) = &put.kids {
                    let items = kids
                        .iter()
                        .map(|item| match item {
                            Item::Raw(object) => Ok(object.clone()),
                            Item::To(fresh) => id_of(&Target::New(*fresh)).map(Object::Ref),
                        })
                        .collect::<Result<Vec<_>, Error>>()?;
                    dict.insert(Name::new("Kids"), Object::Array(items));
                }
                batch.put(id_of(&put.target)?, Put::Object(Object::Dict(dict)))?;
            }
            Ok(())
        })?;
        Ok(Edited::default())
    }

    /// The plan of [`Document::split_repeated_pages`]: every read and refusal before the edit.
    fn split_plan(&self) -> Result<Plan, Error> {
        let tree = &self.tree;
        let (visits, leaves) = walk(tree)?;
        let split = |record: usize| tree.repeats.contains_key(&record);
        let node_id = |record: usize| -> Result<ObjId, Error> {
            let entry = tree
                .records
                .get(record)
                .ok_or_else(|| malformed(None, "no node entry"))?;
            entry.id().ok_or_else(|| {
                unsupported(
                    Some(entry.holder),
                    "page tree node is a direct dictionary: editing the tree is not supported",
                )
            })
        };
        // The page dictionaries, with the refusals.
        let mut pages: BTreeMap<usize, (ObjId, Dict)> = BTreeMap::new();
        for (index, leaf) in leaves.iter().enumerate() {
            if !split(leaf.record) || pages.contains_key(&leaf.record) {
                continue;
            }
            let entry = tree
                .records
                .get(leaf.record)
                .ok_or_else(|| malformed(None, "no page entry"))?;
            let Some(id) = entry.id() else {
                return Err(unsupported(
                    Some(entry.holder),
                    format!(
                        "dictionary of page {} is direct in /Kids: the edit is not supported",
                        index + 1
                    ),
                ));
            };
            let dict = dict_of(self, id)?;
            for key in ["Annots", "StructParents", "B"] {
                if named_by(self, &dict, key)? {
                    return Err(unsupported(
                        Some(id),
                        format!(
                            "page tree: object {} stands more than once and has /{key}: one page \
                             object per occurrence is not measured",
                            number(id)
                        ),
                    ));
                }
            }
            pages.insert(leaf.record, (id, dict));
        }
        // The first visit of each node; a later visit with an occurrence of a split page below it
        // is copied. The first occurrence of a page lies under first visits only: an earlier visit
        // of a node on its path would hold an earlier occurrence.
        let mut first: BTreeMap<usize, usize> = BTreeMap::new();
        for (index, visit) in visits.iter().enumerate() {
            first.entry(visit.record).or_insert(index);
        }
        let mut below = vec![false; visits.len()];
        for leaf in leaves.iter().filter(|leaf| split(leaf.record)) {
            let mut at = Some(leaf.up);
            while let Some(visit) = at {
                match below.get_mut(visit) {
                    Some(seen) if !*seen => *seen = true,
                    _ => break,
                }
                at = visits.get(visit).and_then(|visit| visit.up).map(|up| up.0);
            }
        }
        let copied: Vec<bool> = visits
            .iter()
            .enumerate()
            .map(|(index, visit)| {
                below.get(index).copied().unwrap_or(false)
                    && first.get(&visit.record) != Some(&index)
            })
            .collect();
        let plain = |mut at: usize| loop {
            if copied.get(at).copied().unwrap_or(true) {
                return false;
            }
            match visits.get(at).and_then(|visit| visit.up) {
                Some((up, _)) => at = up,
                None => return true,
            }
        };
        // The keeper of each page object: under first visits only, in its `/Parent`'s `/Kids`
        // first, else the first occurrence (its `/Parent` set to its node).
        let mut keepers: BTreeMap<usize, (usize, bool)> = BTreeMap::new();
        for (index, leaf) in leaves.iter().enumerate() {
            if !split(leaf.record) || !plain(leaf.up) {
                continue;
            }
            let node = visits
                .get(leaf.up)
                .map(|visit| visit.record)
                .ok_or_else(|| malformed(None, "no node visit"))?;
            let parent = pages
                .get(&leaf.record)
                .and_then(|(_, dict)| dict.get(b"Parent"))
                .and_then(Object::as_ref_id);
            let at_parent = parent.is_some() && parent == node_id(node).ok();
            match keepers.get(&leaf.record) {
                None => {
                    keepers.insert(leaf.record, (index, at_parent));
                }
                Some(&(_, false)) if at_parent => {
                    keepers.insert(leaf.record, (index, true));
                }
                Some(_) => {}
            }
        }
        // The new object in each slot: (visit, slot) → a copied node visit or a page copy.
        let mut slots: BTreeMap<(usize, usize), Fresh> = BTreeMap::new();
        for (index, visit) in visits.iter().enumerate() {
            if copied.get(index).copied().unwrap_or(false)
                && let Some(up) = visit.up
            {
                slots.insert(up, Fresh::Visit(index));
            }
        }
        let mut puts = Vec::new();
        for (index, leaf) in leaves.iter().enumerate() {
            let Some((id, dict)) = pages.get(&leaf.record) else {
                continue;
            };
            let keeper = keepers.get(&leaf.record).copied();
            let (target, parent) = match keeper {
                Some((at, at_parent)) if at == index => {
                    let parent = (!at_parent).then(|| self.visit_target(&visits, &copied, leaf.up));
                    (Target::Old(*id), parent.transpose()?)
                }
                _ => {
                    slots.insert((leaf.up, leaf.slot), Fresh::Leaf(index));
                    let parent = self.visit_target(&visits, &copied, leaf.up)?;
                    (Target::New(Fresh::Leaf(index)), Some(parent))
                }
            };
            let mut dict = dict.clone();
            let changed = self.run_values(index, &mut dict)?;
            if matches!(target, Target::Old(_)) && parent.is_none() && !changed {
                continue;
            }
            puts.push(Put1 {
                target,
                dict,
                parent,
                kids: None,
            });
        }
        // The nodes: a copied visit gets its copy; a first visit whose `/Kids` name a copy is
        // edited.
        for (index, visit) in visits.iter().enumerate() {
            let is_copy = copied.get(index).copied().unwrap_or(false);
            let names_copy = slots
                .range((index, 0)..=(index, usize::MAX))
                .next()
                .is_some();
            if !is_copy && !names_copy {
                continue;
            }
            let id = node_id(visit.record)?;
            let dict = dict_of(self, id)?;
            let raw = kids_of(self, id, &dict)?;
            let count = tree
                .kids
                .get(visit.record)
                .and_then(Option::as_ref)
                .map_or(0, Vec::len);
            if raw.len() != count {
                return Err(malformed(
                    Some(id),
                    "/Kids of the node do not match the page tree",
                ));
            }
            let kids = raw
                .into_iter()
                .enumerate()
                .map(|(slot, item)| match slots.get(&(index, slot)) {
                    Some(fresh) => Item::To(*fresh),
                    None => Item::Raw(item),
                })
                .collect();
            let (target, parent) = if is_copy {
                let up = visit
                    .up
                    .map(|(up, _)| up)
                    .ok_or_else(|| malformed(None, "the root stands more than once"))?;
                (
                    Target::New(Fresh::Visit(index)),
                    Some(self.visit_target(&visits, &copied, up)?),
                )
            } else {
                (Target::Old(id), None)
            };
            puts.push(Put1 {
                target,
                dict,
                parent,
                kids: Some(kids),
            });
        }
        Ok(Plan { puts })
    }

    /// The object that stands for the node visit `visit` after the split: its copy or the node.
    fn visit_target(
        &self,
        visits: &[Visit],
        copied: &[bool],
        visit: usize,
    ) -> Result<Target, Error> {
        if copied.get(visit).copied().unwrap_or(false) {
            return Ok(Target::New(Fresh::Visit(visit)));
        }
        let record = visits
            .get(visit)
            .map(|visit| visit.record)
            .ok_or_else(|| malformed(None, "no node visit"))?;
        let entry = self
            .tree
            .records
            .get(record)
            .ok_or_else(|| malformed(None, "no node entry"))?;
        entry.id().map(Target::Old).ok_or_else(|| {
            unsupported(
                Some(entry.holder),
                "page tree node is a direct dictionary: editing the tree is not supported",
            )
        })
    }

    /// The own entries of the occurrence `index` for the attributes that differ on its object's
    /// paths: the raw value of the entry it reads in the run, where it reads another occurrence's
    /// path or its own entry is passed. Whether `dict` changed.
    fn run_values(&self, index: usize, dict: &mut Dict) -> Result<bool, Error> {
        let tree = &self.tree;
        let Some(entry) = tree.pages.get(index) else {
            return Ok(false);
        };
        let Some(repeat) = tree.repeats.get(&entry.record) else {
            return Ok(false);
        };
        let mut changed = false;
        for (key, name) in ATTRIBUTES.iter().enumerate() {
            if !repeat.keys.get(key).copied().unwrap_or(false) {
                continue;
            }
            let own = tree
                .records
                .get(entry.record)
                .and_then(|record| record.attrs.get(key))
                .map(|raw| pass(raw, &tree.derefs, &self.store));
            let passed = matches!(own, Some(Pass::Null | Pass::Missing(_)));
            if entry.read.get(key) == entry.chains.get(key) && !passed {
                continue;
            }
            let Some(holder) = tree.read_taken(entry, key, &self.store) else {
                continue;
            };
            if holder == entry.record {
                continue;
            }
            if let Some(value) = super::record_value(self, holder, name.as_bytes())? {
                dict.insert(Name::new(*name), value);
                changed = true;
            }
        }
        Ok(changed)
    }
}

/// An object of the split: one that exists or a new one.
#[derive(Clone, Copy, Debug)]
enum Target {
    Old(ObjId),
    New(Fresh),
}

/// A `/Kids` item after the split: as written, or a new object.
enum Item {
    Raw(Object),
    To(Fresh),
}

/// One dictionary to put: the dictionary read, its new `/Parent` and `/Kids`.
struct Put1 {
    target: Target,
    dict: Dict,
    parent: Option<Target>,
    kids: Option<Vec<Item>>,
}

/// Every dictionary the split puts.
struct Plan {
    puts: Vec<Put1>,
}

impl Plan {
    /// The new objects, in plan order.
    fn fresh(&self) -> Vec<Fresh> {
        let mut fresh: Vec<Fresh> = self
            .puts
            .iter()
            .filter_map(|put| match put.target {
                Target::New(fresh) => Some(fresh),
                Target::Old(_) => None,
            })
            .collect();
        fresh.sort_unstable();
        fresh
    }
}
