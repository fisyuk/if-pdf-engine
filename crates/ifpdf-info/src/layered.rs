//! The inks painted under each set of layers, by page (`Data::layer_inks`). The census sink
//! feeds it page by page, as it feeds the screening.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_content::{ColorSpace, Paint};
use ifpdf_model::ObjId;

use crate::data::{LayerInk, LayerInks, Pages};
use crate::pages::push;
use crate::screen::{Leaf, Opm, Painted, PaintedSpace, leaf, names, painted, process};
use crate::text;

/// The most items `Data::layer_inks` holds per call (D7): a set costs 1 + its length, a (set, ink)
/// pair 1, a page range 1. What needs a further item is not recorded, with one `info.limit` note.
pub const LAYER_ITEMS: usize = 1 << 20;

/// The layer inks of a call.
pub struct Layered {
    /// The layer index of each group of `layers` (the first index for a repeat).
    index: BTreeMap<ObjId, usize>,
    /// By set of layer indexes, by ink id, the pages.
    sets: BTreeMap<Vec<usize>, BTreeMap<usize, Pages>>,
    /// The ink names by id, each held once per call.
    names: Vec<Vec<u8>>,
    ids: BTreeMap<Vec<u8>, usize>,
    items: usize,
    limited: bool,
    page: u32,
    /// The page's set of each context of the run, by the address of its `Arc`, which is held.
    mapped: BTreeMap<usize, (Arc<[ObjId]>, Vec<usize>)>,
    /// The named spaces whose inks are handled (recorded, or past [`LAYER_ITEMS`]) under a context
    /// on the page, by the addresses of the context and of the space, which is held.
    seen: BTreeMap<(usize, usize), Arc<ColorSpace>>,
    /// The process inks of device and CIE-based leaves handled under a context on the page, by
    /// the address of the context and the bits of [`process`].
    devices: BTreeSet<(usize, u8)>,
    /// The inks of spaces without a hold (a shading's) handled under a context on the page, by the
    /// address of the context and the ink's name.
    named: BTreeSet<(usize, Vec<u8>)>,
    /// The (set, ink) pairs the page recorded: what a dropped page gives back.
    touched: BTreeSet<(Vec<usize>, usize)>,
}

impl Layered {
    /// The layer inks of a call whose `layers` are the groups `groups`, in order.
    pub fn new(groups: &[ObjId]) -> Layered {
        let mut index = BTreeMap::new();
        for (at, group) in groups.iter().enumerate() {
            index.entry(*group).or_insert(at);
        }
        Layered {
            index,
            sets: BTreeMap::new(),
            names: Vec::new(),
            ids: BTreeMap::new(),
            items: 0,
            limited: false,
            page: 0,
            mapped: BTreeMap::new(),
            seen: BTreeMap::new(),
            devices: BTreeSet::new(),
            named: BTreeSet::new(),
            touched: BTreeSet::new(),
        }
    }

    pub fn start_page(&mut self, page: u32) {
        self.page = page;
        self.mapped.clear();
        self.seen.clear();
        self.devices.clear();
        self.named.clear();
        self.touched.clear();
    }

    /// A page whose facts are dropped (a failed page, or one run again): what it recorded goes,
    /// and its items are given back.
    pub fn drop_page(&mut self) {
        let page = self.page;
        for (set, ink) in std::mem::take(&mut self.touched) {
            let Some(inks) = self.sets.get_mut(&set) else {
                continue;
            };
            if let Some(pages) = inks.get_mut(&ink) {
                match pages.last_mut() {
                    Some([first, last]) if *last == page && *first == page => {
                        pages.pop();
                        self.items = self.items.saturating_sub(1);
                    }
                    Some([_, last]) if *last == page => *last = page.saturating_sub(1),
                    _ => {}
                }
                if pages.is_empty() {
                    inks.remove(&ink);
                    self.items = self.items.saturating_sub(1);
                }
            }
            if inks.is_empty() {
                self.sets.remove(&set);
                self.items = self.items.saturating_sub(1 + set.len());
            }
        }
        self.start_page(page);
    }

    /// The end of a page whose facts stay.
    pub fn end_page(&mut self) {
        self.start_page(self.page);
    }

    /// A counted paint under the groups `groups` (D5): its inks, by the screening's rule, with the
    /// process components `opm` leaves unmarked.
    pub(crate) fn paint(&mut self, paint: &Paint<'_>, groups: &Arc<[ObjId]>, opm: Opm) {
        let Some(Painted { spaces, .. }) = painted(paint, opm) else {
            return;
        };
        let context = Arc::as_ptr(groups).cast::<ObjId>() as usize;
        if !self.mapped.contains_key(&context) {
            // Groups outside `layers` are not optional content (ISO 32000-2 §8.11.3.2): dropped.
            let mut set: Vec<usize> = groups
                .iter()
                .filter_map(|group| self.index.get(group).copied())
                .collect();
            set.sort_unstable();
            set.dedup();
            self.mapped.insert(context, (groups.clone(), set));
        }
        for PaintedSpace {
            space,
            hold,
            unmarked,
            ..
        } in spaces
        {
            let leaf = leaf(space);
            let seen = match (leaf, hold) {
                (Leaf::Nothing, _) => continue,
                (Leaf::Named, Some(hold)) => {
                    let key = (context, Arc::as_ptr(hold) as usize);
                    if self.seen.contains_key(&key) {
                        continue;
                    }
                    Some(Ok((key, hold)))
                }
                (Leaf::Named, None) => None,
                _ => {
                    let key = (context, process(space, unmarked));
                    if self.devices.contains(&key) {
                        continue;
                    }
                    Some(Err(key))
                }
            };
            let mut inks = BTreeSet::new();
            names(space, leaf, unmarked, &mut inks);
            // The outcome of a record is final within a page: the items only grow until the page
            // ends, and what would lower a failed record's cost (its set, its pair, its range)
            // costs as much as itself. So a space is done under a context once its inks are
            // handled, recorded or not, and no later painting operator repeats the copy and the
            // lookup of the context's set. A space without a hold is done by the names of its
            // inks.
            if seen.is_none() {
                inks.retain(|ink| self.named.insert((context, ink.clone())));
                if inks.is_empty() {
                    continue;
                }
            }
            let set = self
                .mapped
                .get(&context)
                .map(|(_, set)| set.clone())
                .unwrap_or_default();
            for ink in inks {
                self.record(&set, &ink);
            }
            match seen {
                Some(Ok((key, hold))) => {
                    self.seen.insert(key, hold.clone());
                }
                Some(Err(key)) => {
                    self.devices.insert(key);
                }
                None => {}
            }
        }
    }

    /// The ink `name` painted on the page under the set of layer indexes `set` (ascending, without
    /// repeats): recorded whole, its new set, pair and range together, or not at all past
    /// [`LAYER_ITEMS`]; `false`: not recorded.
    pub fn record(&mut self, set: &[usize], name: &[u8]) -> bool {
        let page = self.page;
        let ink = self.ids.get(name).copied();
        let inks = self.sets.get(set);
        let pages = inks.zip(ink).and_then(|(inks, ink)| inks.get(&ink));
        let range = match pages.and_then(|pages| pages.last()) {
            Some([_, last]) if *last == page || last.checked_add(1) == Some(page) => 0,
            _ => 1,
        };
        let cost = match (inks, pages) {
            (None, _) => (1 + set.len()) + 1 + range,
            (Some(_), None) => 1 + range,
            (Some(_), Some(_)) => range,
        };
        if cost > 0 && self.items.saturating_add(cost) > LAYER_ITEMS {
            self.limited = true;
            return false;
        }
        self.items += cost;
        let ink = match ink {
            Some(ink) => ink,
            None => {
                self.names.push(name.to_vec());
                self.ids.insert(name.to_vec(), self.names.len() - 1);
                self.names.len() - 1
            }
        };
        let pages = self
            .sets
            .entry(set.to_vec())
            .or_default()
            .entry(ink)
            .or_default();
        push(pages, page);
        self.touched.insert((set.to_vec(), ink));
        true
    }

    /// The `info.limit` note of the call, once, if something was not recorded.
    pub fn note(&self) -> Option<String> {
        self.limited.then(|| {
            format!(
                "layer inks: more than {LAYER_ITEMS} items (sets, inks, page ranges) in the call; what needs further ones is not recorded"
            )
        })
    }

    /// `Data::layer_inks`: entries by `layers`, inks by name bytes.
    pub fn finish(self) -> Vec<LayerInks> {
        let names = self.names;
        self.sets
            .into_iter()
            .map(|(layers, inks)| {
                let mut inks: Vec<(&[u8], Pages)> = inks
                    .into_iter()
                    .filter_map(|(ink, pages)| Some((names.get(ink)?.as_slice(), pages)))
                    .collect();
                inks.sort_by(|a, b| a.0.cmp(b.0));
                LayerInks {
                    layers,
                    inks: inks
                        .into_iter()
                        .map(|(name, pages)| LayerInk {
                            name: text::name(name),
                            pages,
                        })
                        .collect(),
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The cap of [`LAYER_ITEMS`], a set charged 1 + its length, a growing range free, a
    /// painting recorded whole, a failed page's items given back, one note.
    #[test]
    fn layer_items_capped() {
        let mut layered = Layered::new(&[]);
        layered.start_page(1);
        assert!(layered.record(&[0], b"c"));
        layered.drop_page();
        layered.start_page(2);
        let set: Vec<usize> = (0..LAYER_ITEMS - 4).collect();
        // (2^20 − 4 + 1) + 1 + 1 = 2^20 − 1 items.
        assert!(layered.record(&set, b"a"));
        assert!(!layered.record(&set, b"b"));
        assert!(!layered.record(&[], b"c"));
        layered.end_page();
        layered.start_page(3);
        assert!(layered.record(&set, b"a"));
        layered.end_page();
        layered.start_page(5);
        assert!(layered.record(&set, b"a"));
        layered.end_page();
        layered.start_page(7);
        assert!(!layered.record(&set, b"a"));
        layered.end_page();
        assert!(layered.note().is_some());
        let found = layered.finish();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].layers, set);
        assert_eq!(
            found[0].inks,
            vec![LayerInk {
                name: "a".to_string(),
                pages: vec![[2, 3], [5, 5]],
            }]
        );
    }
}
