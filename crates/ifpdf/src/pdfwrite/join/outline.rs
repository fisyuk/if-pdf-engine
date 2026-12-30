//! Bookmarks (ISO 32000-2 §12.3.3, Tables 150 and 151) of joined inputs: the items of later
//! inputs follow at the top level, in input order.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_model::transfer_steps::{Rewriter, Session};
use ifpdf_model::{Batch, Body, Dict, Document, Error, Name, ObjId, Object, Put};

use super::names;

/// An item of an outline.
#[derive(Debug)]
pub(crate) struct Item {
    pub id: ObjId,
    dict: Dict,
    parent: Option<usize>,
    kids: Vec<usize>,
    /// Its children are shown: `/Count` above 0.
    open: bool,
    /// Items below it that are shown while it is open.
    below: usize,
}

/// The outline of a document, a parent before its children.
#[derive(Debug, Default)]
pub(crate) struct Tree {
    pub items: Vec<Item>,
    tops: Vec<usize>,
    /// Shown items.
    visible: usize,
    /// An item is met twice or does not read: it and what follows it is left out.
    pub broken: bool,
    pub error: Option<Error>,
}

impl Tree {
    /// The number of items at the top level.
    pub fn tops(&self) -> usize {
        self.tops.len()
    }

    /// The items from `/Outlines`, by `/First` and `/Next`; an explicit stack, each item once.
    pub fn read(doc: &Document) -> Result<Tree, Error> {
        let mut out = Tree::default();
        let Some(root) = names::dict(doc, doc.catalog().get(b"Outlines"))? else {
            return Ok(out);
        };
        let mut seen: BTreeSet<ObjId> = BTreeSet::new();
        let mut stack: Vec<(Option<usize>, Object)> = Vec::new();
        stack.extend(root.get(b"First").map(|first| (None, first.clone())));
        while let Some((parent, at)) = stack.pop() {
            let id = match names::end(doc, &at) {
                Ok(Some(id)) => id,
                // A loop or `null`.
                Ok(None) if matches!(at, Object::Ref(_) | Object::Null) => continue,
                Ok(None) => {
                    out.broken = true;
                    continue;
                }
                Err(e) => {
                    out.broken = true;
                    out.error.get_or_insert(e);
                    continue;
                }
            };
            // Before the read: many items may lead to one large item (D13).
            if !seen.insert(id) {
                out.broken = true;
                continue;
            }
            let dict = match names::dict(doc, Some(&Object::Ref(id))) {
                Ok(Some(dict)) => dict,
                Ok(None) => continue,
                Err(e) => {
                    out.broken = true;
                    out.error.get_or_insert(e);
                    continue;
                }
            };
            let place = out.items.len();
            match parent.and_then(|p| out.items.get_mut(p)) {
                Some(parent) => parent.kids.push(place),
                None => out.tops.push(place),
            }
            stack.extend(dict.get(b"Next").map(|next| (parent, next.clone())));
            stack.extend(dict.get(b"First").map(|first| (Some(place), first.clone())));
            let count = names::int(doc, dict.get(b"Count")).ok().flatten();
            out.items.push(Item {
                id,
                open: count.is_some_and(|n| n > 0),
                dict,
                parent,
                kids: Vec::new(),
                below: 0,
            });
        }
        // Children come after their parent, so from the end each count is ready before its use.
        for place in (0..out.items.len()).rev() {
            let shown = |items: &[Item], kids: &[usize]| -> usize {
                kids.iter()
                    .filter_map(|kid| items.get(*kid))
                    .map(|kid| 1 + if kid.open { kid.below } else { 0 })
                    .sum()
            };
            let below = shown(&out.items, &out.items[place].kids);
            out.items[place].below = below;
        }
        out.visible = out
            .tops
            .iter()
            .filter_map(|top| out.items.get(*top))
            .map(|top| 1 + if top.open { top.below } else { 0 })
            .sum();
        Ok(out)
    }
}

/// The outline of the output.
#[derive(Debug)]
pub(crate) struct Output {
    root: ObjId,
    /// The first and the last item of the top level.
    ends: Option<(ObjId, ObjId)>,
    visible: usize,
    added: bool,
}

impl Output {
    /// The outline of the first input as it stands; without one, or with a root that is no object,
    /// a new root object.
    pub fn new(target: &mut Document) -> Result<Output, Error> {
        let tree = Tree::read(target)?;
        if let Some(e) = tree.error {
            // The write strips and has to read it.
            return Err(e);
        }
        let ends = match (tree.tops.first(), tree.tops.last()) {
            (Some(first), Some(last)) => Some((tree.items[*first].id, tree.items[*last].id)),
            _ => None,
        };
        let root = target.batch(|batch| root_of(batch, &tree))?;
        Ok(Output {
            root,
            ends,
            visible: tree.visible,
            added: false,
        })
    }

    /// The items of `tree` in the transaction of the pages; [`Output::link`] follows its end.
    pub fn place<'t>(
        &mut self,
        batch: &Batch<'_>,
        session: &mut Session<'t, '_>,
        tree: Tree,
    ) -> Result<Option<(ObjId, ObjId)>, Error> {
        let mut slots = Vec::with_capacity(tree.items.len());
        let mut ids = Vec::with_capacity(tree.items.len());
        for _ in &tree.items {
            let slot = session.reserve()?;
            slots.push(slot);
            ids.push(session.id_of(slot)?);
        }
        let (Some(first), Some(last)) = (tree.tops.first(), tree.tops.last()) else {
            return Ok(None);
        };
        let added = (ids[*first], ids[*last]);
        // The neighbours of each item on its level.
        let mut around: BTreeMap<usize, (Option<ObjId>, Option<ObjId>)> = BTreeMap::new();
        let levels = std::iter::once(&tree.tops).chain(tree.items.iter().map(|item| &item.kids));
        for level in levels {
            for (at, item) in level.iter().enumerate() {
                let id = |at: Option<usize>| at.and_then(|at| level.get(at)).map(|i| ids[*i]);
                around.insert(*item, (id(at.checked_sub(1)), id(Some(at + 1))));
            }
        }
        if let Some(entry) = around.get_mut(first) {
            entry.0 = self.ends.map(|(_, last)| last);
        }
        self.visible += tree.visible;
        for (at, item) in tree.items.into_iter().enumerate() {
            for (key, value) in item.dict.iter() {
                if !OWN.contains(&key.as_bytes()) {
                    session.walk_live(batch, value, 1)?;
                }
            }
            let (prev, next) = around.remove(&at).unwrap_or_default();
            let kids = (item.kids.first(), item.kids.last());
            let links = [
                ("Parent", Some(item.parent.map_or(self.root, |p| ids[p]))),
                ("Prev", prev),
                ("Next", next),
                ("First", kids.0.map(|kid| ids[*kid])),
                ("Last", kids.1.map(|kid| ids[*kid])),
            ];
            let count = i64::try_from(item.below).unwrap_or(i64::MAX);
            let count = (count > 0).then_some(if item.open { count } else { -count });
            let dict = item.dict;
            session.fill(
                slots[at],
                Box::new(move |rw: &mut Rewriter<'_>| {
                    let mut pairs = Vec::with_capacity(dict.len() + 2);
                    for (key, value) in dict.iter() {
                        if OWN.contains(&key.as_bytes()) {
                            continue;
                        }
                        match rw.entry(&dict, key, value)? {
                            None | Some(Object::Null) => {}
                            Some(value) => pairs.push((key.clone(), value)),
                        }
                    }
                    for (key, id) in links {
                        pairs.extend(id.map(|id| (Name::new(key), Object::Ref(id))));
                    }
                    pairs.extend(count.map(|n| (Name::new("Count"), Object::Int(n))));
                    Ok(Put::Object(Object::Dict(Dict::from_pairs(pairs)?)))
                }),
            );
        }
        Ok(Some(added))
    }

    /// The seam: `/Next` of the last item before the added ones.
    pub fn link(
        &mut self,
        batch: &mut Batch<'_>,
        (first, last): (ObjId, ObjId),
    ) -> Result<(), Error> {
        self.added = true;
        match &mut self.ends {
            Some(ends) => {
                set(batch, ends.1, "Next", Some(first))?;
                ends.1 = last;
            }
            None => self.ends = Some((first, last)),
        }
        Ok(())
    }

    /// The root over all inputs; `/Count` counts the shown items and is absent for none.
    pub fn write(self, batch: &mut Batch<'_>) -> Result<(), Error> {
        let (true, Some((first, last))) = (self.added, self.ends) else {
            return Ok(());
        };
        set(batch, self.root, "First", Some(first))?;
        set(batch, self.root, "Last", Some(last))?;
        let count = i64::try_from(self.visible).unwrap_or(i64::MAX);
        put(
            batch,
            self.root,
            "Count",
            (count > 0).then_some(Object::Int(count)),
        )
    }
}

/// The root object of an outline that is read; without one, or with a root that is no object, a new
/// one.
fn root_of(batch: &mut Batch<'_>, tree: &Tree) -> Result<ObjId, Error> {
    let (id, dict) = names::catalog_dict(batch.store(), "Outlines")?;
    if let Some(id) = id {
        return Ok(id);
    }
    let id = batch.add(Put::Object(Object::Dict(dict)))?;
    for top in &tree.tops {
        set(batch, tree.items[*top].id, "Parent", Some(id))?;
    }
    names::set_catalog(batch, "Outlines", Some(Object::Ref(id)))?;
    Ok(id)
}

/// An item to add: its dictionary without links, its parent among the new ones, which stands
/// before it, and whether its children are shown.
#[derive(Debug)]
pub(crate) struct New {
    pub dict: Dict,
    pub parent: Option<usize>,
    pub open: bool,
}

/// Add groups of items at the top level, each before the number of present top-level items it comes
/// with, counted from the end; the groups in the order of their places.
pub(crate) fn insert(doc: &mut Document, groups: Vec<(usize, Vec<New>)>) -> Result<(), Error> {
    let tree = Tree::read(doc)?;
    if let Some(e) = tree.error {
        return Err(e);
    }
    doc.batch(|batch| {
        let root = root_of(batch, &tree)?;
        let mut visible = tree.visible;
        // The top level: each item, and whether it is new.
        let mut level: Vec<(ObjId, bool)> = Vec::new();
        let mut old = tree.tops.iter().map(|top| (tree.items[*top].id, false));
        for (behind, items) in groups {
            let at = tree.tops.len().saturating_sub(behind);
            let present = level.iter().filter(|(_, new)| !new).count();
            level.extend(old.by_ref().take(at.saturating_sub(present)));
            let mut ids = Vec::with_capacity(items.len());
            for _ in &items {
                ids.push(batch.add(Put::Object(Object::Null))?);
            }
            // Shown items below each one while it is open; children come after their parent.
            let mut below = vec![0usize; items.len()];
            let mut kids: Vec<Vec<ObjId>> = vec![Vec::new(); items.len()];
            for (place, item) in items.iter().enumerate().rev() {
                let shown = 1 + if item.open { below[place] } else { 0 };
                match item.parent {
                    Some(parent) => {
                        below[parent] += shown;
                        kids[parent].push(ids[place]);
                    }
                    None => visible += shown,
                }
            }
            for list in &mut kids {
                list.reverse();
            }
            for (place, item) in items.into_iter().enumerate() {
                let mut dict = item.dict;
                let parent = item.parent.map_or(root, |parent| ids[parent]);
                dict.insert(Name::new("Parent"), Object::Ref(parent));
                if let (Some(first), Some(last)) = (kids[place].first(), kids[place].last()) {
                    dict.insert(Name::new("First"), Object::Ref(*first));
                    dict.insert(Name::new("Last"), Object::Ref(*last));
                    let count = i64::try_from(below[place]).unwrap_or(i64::MAX);
                    let count = if item.open { count } else { -count };
                    dict.insert(Name::new("Count"), Object::Int(count));
                }
                batch.put(ids[place], Put::Object(Object::Dict(dict)))?;
                if item.parent.is_none() {
                    level.push((ids[place], true));
                }
            }
            for list in &kids {
                for pair in list.windows(2) {
                    set(batch, pair[0], "Next", Some(pair[1]))?;
                    set(batch, pair[1], "Prev", Some(pair[0]))?;
                }
            }
        }
        level.extend(old);
        // The seams; links between two present items stay as they are.
        for pair in level.windows(2).filter(|pair| pair[0].1 || pair[1].1) {
            set(batch, pair[0].0, "Next", Some(pair[1].0))?;
            set(batch, pair[1].0, "Prev", Some(pair[0].0))?;
        }
        set(batch, root, "First", level.first().map(|(id, _)| *id))?;
        set(batch, root, "Last", level.last().map(|(id, _)| *id))?;
        let count = i64::try_from(visible).unwrap_or(i64::MAX);
        put(
            batch,
            root,
            "Count",
            (count > 0).then_some(Object::Int(count)),
        )
    })
}

/// The keys of an item that are built anew; `/SE` leads into a structure that is not carried.
const OWN: [&[u8]; 7] = [
    b"Parent", b"Prev", b"Next", b"First", b"Last", b"Count", b"SE",
];

fn set(batch: &mut Batch<'_>, id: ObjId, key: &str, to: Option<ObjId>) -> Result<(), Error> {
    put(batch, id, key, to.map(Object::Ref))
}

fn put(batch: &mut Batch<'_>, id: ObjId, key: &str, to: Option<Object>) -> Result<(), Error> {
    if !matches!(
        batch.get(id)?.as_deref().map(|p| &p.body),
        Some(Body::Object(Object::Dict(_)))
    ) {
        return Ok(());
    }
    batch.edit(id, |put| {
        if let Put::Object(Object::Dict(d)) = put {
            match to {
                Some(to) => {
                    d.insert(Name::new(key), to);
                }
                None => {
                    d.remove(key.as_bytes());
                }
            }
        }
        Ok(())
    })
}
