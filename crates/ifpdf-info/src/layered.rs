//! The inks painted under each set of layers, by page (`Data::layer_inks`). The census sink
//! feeds it page by page, as it feeds the screening.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_content::ColorSpace;
use ifpdf_model::ObjId;

use crate::data::{LayerInk, LayerInks, Pages};
use crate::pages::push;
use crate::place::{Names, Painted, names, process_names};
use crate::text;
use crate::values::{name_units, units};

/// The most items `Data::layer_inks` holds per call (D7): a set costs 1 + its length, a (set, ink)
/// pair 1, a page range 1. What needs a further item is not recorded, with one `info.limit` note.
pub const LAYER_ITEMS: usize = 1 << 20;

/// What each of the two lists that tell the inks of spaces, by layers and by halftones, goes
/// through at most per call: the names of a space by their `units` for each context, and the
/// groups of a new context. A page goes through all of them again.
pub const INK_STEPS: usize = 1 << 26;

/// What going through the names of `space` costs.
pub(crate) fn walk_units(space: &ColorSpace) -> usize {
    match space {
        ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => {
            walk_units(base)
        }
        ColorSpace::DeviceN { names, .. } => name_units(names),
        ColorSpace::Separation { name, .. } => units(name.as_bytes()),
        _ => 1,
    }
}

/// A set of layer indexes, and by ink id the pages.
type SetInks = (Arc<[usize]>, BTreeMap<usize, Pages>);

/// The set of a context on the page.
struct PageSet {
    layers: Arc<[usize]>,
    /// Its number in `sets`, once an ink is recorded under it.
    number: Option<usize>,
}

/// The layer inks of a call.
pub struct Layered {
    /// The layer index of each group of `layers` (the first index for a repeat).
    index: BTreeMap<ObjId, usize>,
    /// The sets of layer indexes with an ink: content → number.
    numbers: BTreeMap<Arc<[usize]>, usize>,
    /// By number of a set, by ink id, the pages.
    sets: BTreeMap<usize, SetInks>,
    next: usize,
    /// The ink names by id, each held once per call.
    names: Vec<Vec<u8>>,
    ids: BTreeMap<Vec<u8>, usize>,
    items: usize,
    /// [`LAYER_ITEMS`].
    bound: usize,
    limited: bool,
    /// What is left of [`INK_STEPS`], its size, and the page where it ended: nothing is recorded
    /// after that.
    steps: usize,
    max_steps: usize,
    ended: Option<u32>,
    /// The names of the spaces of the page passed their bound ([`crate::place::Held`]).
    cut: bool,
    /// The first page of a call that did, and how many.
    cuts: Option<(u32, u32)>,
    page: u32,
    /// The page's set of each context of the run, by the address of its `Arc`, which is held.
    mapped: BTreeMap<usize, (Arc<[ObjId]>, usize)>,
    /// The sets of the page, and their indexes by content.
    page_sets: Vec<PageSet>,
    contents: BTreeMap<Arc<[usize]>, usize>,
    /// The named spaces whose inks are handled (recorded, or past [`LAYER_ITEMS`]) under a context
    /// on the page, by the addresses of the context and of the space, which the census keeps, and by
    /// which of its names: a space marks others in another place.
    seen: BTreeSet<(usize, usize, Names)>,
    /// The process inks handled under a context on the page, by the address of the context and the
    /// bits of a painting.
    devices: BTreeSet<(usize, u8)>,
    /// The inks of spaces without a hold (that of an inline image) handled under a context on the
    /// page, by the address of the context and the ink's name.
    named: BTreeSet<(usize, Vec<u8>)>,
    /// The (set, ink) pairs the page recorded: what a dropped page gives back.
    touched: BTreeSet<(usize, usize)>,
}

impl Layered {
    /// The layer inks of a call whose `layers` are the groups `groups`, in order; `steps` —
    /// [`INK_STEPS`].
    pub fn new(groups: &[ObjId], steps: usize) -> Layered {
        let mut index = BTreeMap::new();
        for (at, group) in groups.iter().enumerate() {
            index.entry(*group).or_insert(at);
        }
        Layered {
            index,
            numbers: BTreeMap::new(),
            sets: BTreeMap::new(),
            next: 0,
            names: Vec::new(),
            ids: BTreeMap::new(),
            items: 0,
            bound: LAYER_ITEMS,
            limited: false,
            steps,
            max_steps: steps,
            ended: None,
            cut: false,
            cuts: None,
            page: 0,
            mapped: BTreeMap::new(),
            page_sets: Vec::new(),
            contents: BTreeMap::new(),
            seen: BTreeSet::new(),
            devices: BTreeSet::new(),
            named: BTreeSet::new(),
            touched: BTreeSet::new(),
        }
    }

    pub fn start_page(&mut self, page: u32) {
        self.page = page;
        self.cut = false;
        self.mapped.clear();
        self.page_sets.clear();
        self.contents.clear();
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
            let Some((layers, inks)) = self.sets.get_mut(&set) else {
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
                    let pair = self.names.get(ink).map_or(0, |name| units(name));
                    self.items = self.items.saturating_sub(pair);
                }
            }
            if inks.is_empty() {
                self.items = self.items.saturating_sub(1 + layers.len());
                self.numbers.remove(layers);
                self.sets.remove(&set);
            }
        }
        self.start_page(page);
    }

    /// The end of a page whose facts stay.
    pub fn end_page(&mut self) {
        if self.cut {
            let (first, count) = self.cuts.unwrap_or((self.page, 0));
            self.cuts = Some((first, count.saturating_add(1)));
        }
        self.start_page(self.page);
    }

    /// The page lacks the inks of some spaces from here on.
    pub fn cut(&mut self) {
        self.cut = true;
    }

    /// A counted paint under the groups `groups` (D5): its inks, by the screening's rule.
    pub(crate) fn paint(&mut self, painted: &Painted<'_>, groups: &Arc<[ObjId]>) {
        if self.ended.is_some() {
            return;
        }
        let context = Arc::as_ptr(groups).cast::<ObjId>() as usize;
        if !self.mapped.contains_key(&context) {
            if !self.step(groups.len()) {
                return;
            }
            // Groups outside `layers` are not optional content (ISO 32000-2 §8.11.3.2): dropped.
            let mut set: Vec<usize> = groups
                .iter()
                .filter_map(|group| self.index.get(group).copied())
                .collect();
            set.sort_unstable();
            set.dedup();
            let set = self.page_set(&set);
            self.mapped.insert(context, (groups.clone(), set));
        }
        let Some(set) = self.mapped.get(&context).map(|(_, set)| *set) else {
            return;
        };
        // The outcome of a record is final within a page: the items only grow until the page ends,
        // and what would lower a failed record's cost (its set, its pair, its range) costs as much
        // as itself. So the inks of a painting are done under a context once they are handled,
        // recorded or not, and no later painting operator repeats the lookup of its names. A space
        // without a hold is done by its names.
        let process = (painted.own()).fold(painted.mode, |bits, space| bits | space.marks.process);
        if process != 0 && self.devices.insert((context, process)) {
            for name in process_names(process) {
                self.record(set, name);
            }
        }
        for painted in painted.own() {
            let which = painted.marks.names;
            if which == Names::None {
                continue;
            }
            let key = (painted.hold).map(|hold| (context, Arc::as_ptr(hold) as usize, which));
            if key.is_some_and(|key| !self.seen.insert(key)) {
                continue;
            }
            if !self.step(walk_units(painted.space)) {
                return;
            }
            let mut inks = BTreeSet::new();
            #[cfg(test)]
            walked(painted.space);
            names(painted.space, which, &mut inks);
            if key.is_none() {
                inks.retain(|(_, ink)| self.named.insert((context, ink.clone())));
            }
            for (_, ink) in inks {
                self.record(set, &ink);
            }
        }
    }

    /// Pays for a walk of `steps`; past the bound the list ends.
    fn step(&mut self, steps: usize) -> bool {
        match self.steps.checked_sub(steps) {
            Some(left) => {
                self.steps = left;
                true
            }
            None => {
                self.ended.get_or_insert(self.page);
                false
            }
        }
    }

    /// The index of a set of layer indexes (ascending, without repeats) among those of the page.
    fn page_set(&mut self, set: &[usize]) -> usize {
        // Copied, and looked up in the two maps.
        #[cfg(test)]
        crate::texts::count::add(crate::texts::count::Kind::Layers, 3 * set.len());
        if let Some(known) = self.contents.get(set) {
            return *known;
        }
        let layers: Arc<[usize]> = set.into();
        let number = self.numbers.get(set).copied();
        self.contents
            .insert(Arc::clone(&layers), self.page_sets.len());
        self.page_sets.push(PageSet { layers, number });
        self.page_sets.len() - 1
    }

    /// The ink `name` painted on the page under its set `set` ([`Self::page_set`]): recorded whole,
    /// its new set, pair and range together, or not at all past [`LAYER_ITEMS`]; `false`: not
    /// recorded.
    fn record(&mut self, set: usize, name: &[u8]) -> bool {
        let page = self.page;
        let Some(found) = self.page_sets.get(set) else {
            return false;
        };
        let (layers, number) = (Arc::clone(&found.layers), found.number);
        let ink = self.ids.get(name).copied();
        let inks = number.and_then(|number| self.sets.get(&number));
        let pages = inks.zip(ink).and_then(|((_, inks), ink)| inks.get(&ink));
        let range = match pages.and_then(|pages| pages.last()) {
            Some([_, last]) if *last == page || last.checked_add(1) == Some(page) => 0,
            _ => 1,
        };
        let cost = match (inks, pages) {
            (None, _) => (1 + layers.len()) + units(name) + range,
            (Some(_), None) => units(name) + range,
            (Some(_), Some(_)) => range,
        };
        if cost > 0 && self.items.saturating_add(cost) > self.bound {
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
        let number = match number {
            Some(number) => number,
            None => {
                self.next += 1;
                self.numbers.insert(Arc::clone(&layers), self.next);
                if let Some(found) = self.page_sets.get_mut(set) {
                    found.number = Some(self.next);
                }
                self.next
            }
        };
        let (_, inks) = (self.sets.entry(number)).or_insert_with(|| (layers, BTreeMap::new()));
        push(inks.entry(ink).or_default(), page);
        self.touched.insert((number, ink));
        true
    }

    /// The `info.limit` note of the call, once, if something was not recorded.
    pub fn note(&self) -> Option<String> {
        let items = self.limited.then(|| {
            format!(
                "layer inks: more than {LAYER_ITEMS} items (sets, inks, page ranges) in the call; what needs further ones is not recorded"
            )
        });
        let cuts = self.cuts.map(|(first, count)| {
            format!(
                "layer inks: the colour spaces of a page have too many names on {count} pages, the first of them page {first}; inks of further spaces of more than one short name there are not recorded"
            )
        });
        let ended = self.ended.map(|page| {
            format!(
                "layer inks: more than {} names of colour spaces and layers gone through in the call; from page {page} the list is not complete",
                self.max_steps
            )
        });
        let texts: Vec<String> = items.into_iter().chain(cuts).chain(ended).collect();
        (!texts.is_empty()).then(|| texts.join("; "))
    }

    /// `Data::layer_inks`: entries by `layers`, inks by name bytes.
    pub fn finish(self) -> Vec<LayerInks> {
        let (names, mut sets) = (self.names, self.sets);
        // In the order of the contents.
        self.numbers
            .into_values()
            .filter_map(|number| sets.remove(&number))
            .map(|(layers, inks)| {
                let mut inks: Vec<(&[u8], Pages)> = inks
                    .into_iter()
                    .filter_map(|(ink, pages)| Some((names.get(ink)?.as_slice(), pages)))
                    .collect();
                inks.sort_by(|a, b| a.0.cmp(b.0));
                LayerInks {
                    layers: layers.to_vec(),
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

/// The names of `space` are gone through.
#[cfg(test)]
pub(crate) fn walked(space: &ColorSpace) {
    match space {
        ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => walked(base),
        ColorSpace::DeviceN { names, .. } => {
            crate::texts::count::add(crate::texts::count::Kind::Walked, names.len());
        }
        _ => crate::texts::count::add(crate::texts::count::Kind::Walked, 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Layered {
        /// [`Layered::record`] under the set `set`.
        fn under(&mut self, set: &[usize], name: &[u8]) -> bool {
            let set = self.page_set(set);
            self.record(set, name)
        }
    }

    /// The cap of [`LAYER_ITEMS`], a set charged 1 + its length, a growing range free, a
    /// painting recorded whole, a failed page's items given back, one note.
    #[test]
    fn layer_items_capped() {
        let mut layered = Layered::new(&[], INK_STEPS);
        layered.start_page(1);
        assert!(layered.under(&[0], b"c"));
        layered.drop_page();
        layered.start_page(2);
        let set: Vec<usize> = (0..LAYER_ITEMS - 4).collect();
        // (2^20 − 4 + 1) + 1 + 1 = 2^20 − 1 items.
        assert!(layered.under(&set, b"a"));
        assert!(!layered.under(&set, b"b"));
        assert!(!layered.under(&[], b"c"));
        layered.end_page();
        layered.start_page(3);
        assert!(layered.under(&set, b"a"));
        layered.end_page();
        layered.start_page(5);
        assert!(layered.under(&set, b"a"));
        layered.end_page();
        layered.start_page(7);
        assert!(!layered.under(&set, b"a"));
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

    use crate::pages::tests::{paged, report, stream};
    use crate::texts::count::{Kind, take};

    /// A page that paints `spaces` marked contents: `marks` gives the groups each is under.
    fn layered(marks: &[Vec<usize>], groups: usize, names: usize) -> ifpdf_model::Document {
        let inks: String = (0..names).map(|at| format!("/Ink{at} ")).collect();
        let list: String = (0..groups)
            .map(|at| format!("{} 0 R ", 1_000 + at))
            .collect();
        let props: String = (0..groups)
            .map(|at| format!("/L{at} {} 0 R ", 1_000 + at))
            .collect();
        let mut content = "/S cs ".to_string();
        for mark in marks {
            for at in mark {
                content.push_str(&format!("/OC /L{at} BDC "));
            }
            content.push_str("0 0 1 1 re f ");
            content.push_str(&"EMC ".repeat(mark.len()));
        }
        let catalog =
            format!("<</Type /Catalog /Pages 2 0 R /OCProperties <</OCGs [{list}] /D <<>>>>>>");
        let mut objects = vec![
            (1, catalog.into_bytes()),
            (4, stream("", &content)),
            (
                5,
                format!("[/DeviceN [{inks}] /DeviceGray 6 0 R]").into_bytes(),
            ),
            (6, b"<</FunctionType 2 /Domain [0 1] /N 1>>".to_vec()),
        ];
        for at in 0..groups {
            let group = format!("<</Type /OCG /Name (L{at})>>");
            objects.push((1_000 + at as u32, group.into_bytes()));
        }
        let keys = format!(
            "/Contents 4 0 R /Resources <</ColorSpace <</S 5 0 R>> /Properties <<{props}>>>>"
        );
        paged(&[keys], &objects)
    }

    fn request() -> crate::Request<'static> {
        crate::Request {
            layer_inks: true,
            ..crate::Request::default()
        }
    }

    /// The set of a context is looked up and copied once, not for each ink.
    #[test]
    fn a_set_is_copied_once_for_its_inks() {
        let doc = layered(&[(0..1_000).collect()], 1_000, 200);
        take(Kind::Layers);
        let report = report(&doc, &request());
        let layers = take(Kind::Layers);
        let list = report.data.layer_inks.expect("the layer inks");
        assert_eq!((list.len(), list[0].layers.len()), (1, 1_000));
        assert_eq!(list[0].inks.len(), 200);
        assert!(layers <= 5_000, "{layers}");
    }

    /// T5, guard: the sets stand by content, whatever the order they are met in.
    #[test]
    fn sets_stand_by_content() {
        let doc = layered(&[vec![2], vec![0, 2], vec![0]], 3, 1);
        let list = report(&doc, &request()).data.layer_inks.expect("the list");
        let layers: Vec<_> = list.iter().map(|entry| entry.layers.clone()).collect();
        assert_eq!(layers, [vec![0], vec![0, 2], vec![2]]);
    }

    /// T5, guard: a dropped page gives back all that its pair with a long name took.
    #[test]
    fn a_dropped_page_gives_a_long_name_back() {
        let mut layered = Layered::new(&[], INK_STEPS);
        layered.start_page(1);
        assert!(layered.under(&[0], b"c"));
        layered.end_page();
        let before = layered.items;
        layered.start_page(2);
        assert!(layered.under(&[1, 2], &[b'n'; 200]));
        layered.drop_page();
        assert_eq!(layered.items, before);
    }

    /// T5: a pair costs its name by length, so a long one under many sets meets the bound.
    #[test]
    fn a_long_name_under_many_sets_is_bounded() {
        let mut layered = Layered::new(&[], INK_STEPS);
        layered.bound = 1_000;
        layered.start_page(1);
        let recorded = (0..20).filter(|at| layered.under(&[*at], &[b'n'; 6_400]));
        // A set of one layer is 2 items, the name 101, the page 1.
        assert_eq!(recorded.count(), 9);
        assert!(layered.limited);
    }

    /// A context pays for its groups: past the steps it has no set.
    #[test]
    fn the_groups_of_a_context_are_paid() {
        let doc = layered(&[vec![0], (0..50).collect()], 50, 1);
        let bounds = crate::texts::Bounds {
            steps: 40,
            ..Default::default()
        };
        let cancel = ifpdf_host::Cancel::new();
        let report = crate::gather_within(&doc, &request(), &cancel, &bounds).expect("info");
        let list = report.data.layer_inks.expect("the layer inks");
        let layers: Vec<_> = list.iter().map(|entry| entry.layers.clone()).collect();
        assert_eq!(layers, [vec![0]]);
        let noted = |text: &str| text.contains("layer inks:") && text.contains("from page 1 ");
        let notes = report.notes.iter().filter(|note| noted(&note.text));
        assert_eq!(notes.count(), 1, "{:?}", report.notes);
    }

    /// T5: ten pages of 100 contexts, or of 100 halftones, over a space of 200 names: past the
    /// steps of the call the list ends, on page 2.
    #[test]
    fn the_names_gone_through_are_bounded() {
        let inks: String = (0..200).map(|at| format!("/Ink{at} ")).collect();
        let list: String = (0..100).map(|at| format!("{} 0 R ", 1_000 + at)).collect();
        let (mut props, mut states, mut content) =
            (String::new(), String::new(), "/S cs ".to_string());
        let mut objects = vec![
            (
                1,
                format!("<</Type /Catalog /Pages 2 0 R /OCProperties <</OCGs [{list}] /D <<>>>>>>")
                    .into_bytes(),
            ),
            (
                5,
                format!("[/DeviceN [{inks}] /DeviceGray 6 0 R]").into_bytes(),
            ),
            (6, b"<</FunctionType 2 /Domain [0 1] /N 1>>".to_vec()),
        ];
        for at in 0..100 {
            objects.push((1_000 + at, b"<</Type /OCG /Name (L)>>".to_vec()));
            props.push_str(&format!("/L{at} {} 0 R ", 1_000 + at));
            states.push_str(&format!(
                "/G{at} <</HT <</HalftoneType 1 /Frequency {} /Angle 0 /SpotFunction /Round>>>> ",
                at + 10
            ));
            content.push_str(&format!("/G{at} gs /OC /L{at} BDC 0 0 1 1 re f EMC "));
        }
        objects.push((4, stream("", &content)));
        let keys = format!(
            "/Contents 4 0 R /Resources <</ColorSpace <</S 5 0 R>> /Properties <<{props}>> \
             /ExtGState <<{states}>>>>"
        );
        let doc = paged(&vec![keys; 10], &objects);
        let bounds = crate::texts::Bounds {
            steps: 30_000,
            ..Default::default()
        };
        let cancel = ifpdf_host::Cancel::new();
        let screening = crate::Request {
            screening: crate::Screening::Pages,
            ..crate::Request::default()
        };
        for (request, start) in [(request(), "layer inks:"), (screening, "screening:")] {
            take(Kind::Walked);
            let report = crate::gather_within(&doc, &request, &cancel, &bounds).expect("info");
            assert!(take(Kind::Walked) <= 30_000, "{start}");
            let notes: Vec<_> = (report.notes.iter())
                .filter(|note| note.text.contains(start))
                .collect();
            assert_eq!(notes.len(), 1, "{:?}", report.notes);
            assert!(notes[0].text.contains("from page 2 "), "{}", notes[0].text);
            if let Some(list) = &report.data.layer_inks {
                assert_eq!(list.len(), 100);
                let whole = |entry: &LayerInks| {
                    entry.inks.len() == 200 && entry.inks.iter().all(|ink| ink.pages[0][0] == 1)
                };
                assert!(list.iter().all(whole));
            }
            for screen in report.data.screening.iter().flatten() {
                assert_eq!(screen.pages.len(), 10);
                assert_eq!(screen.pages[0].inks.len(), 200);
            }
        }
    }
}
