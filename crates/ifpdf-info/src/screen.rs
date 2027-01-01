//! Screening per painted object: the halftone each colour of a counted painting event is painted
//! with — the one in effect (`paint.state.device.halftone`, ISO 32000-2 §10.6.5), for a shading
//! pattern that of the pattern ([`Screen::pattern`]) —, the inks painted under it per page, and
//! with boxes the placement of those objects in the page's default user space.
//!
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_content::{Clip, Font, FontKind, Paint, PaintKind, PatternRef, Segment};
use ifpdf_model::{ObjId, Object, Value};

use crate::data::{
    ComponentData, ComponentHalftone, HalftoneData, InkScreen, Placed, ScreenData, ScreenPage,
    SpotFunction, Transfer,
};
#[cfg(doc)]
use crate::layered::INK_STEPS;
use crate::layered::walk_units;
use crate::pages::{LIMIT, note_name};
use crate::place::{Names, Painted, PaintedSpace, names, process_names};
use crate::read::{Reader, VALUE};
use crate::text;
use crate::texts::{Kind, Texts};
use crate::tree::{self, Budget, Tree};

/// Distinct halftones per call at most; the paints under a further one are not recorded.
pub const HALFTONES: usize = 256;
/// Boxes kept per halftone per page at most (`Placed::boxes`).
pub const BOXES: usize = 1024;

/// The identity of a halftone value (D6): the default, an object, or a direct value by address.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum Ident {
    Default,
    Object(ObjId),
    Direct(usize),
}

/// One distinct halftone.
struct Entry {
    halftone: HalftoneData,
    objects: Vec<String>,
    tree: Option<Tree>,
    value: Option<Value>,
    pages: Vec<ScreenPage>,
}

/// The facts of one halftone on the current page.
#[derive(Default)]
struct Acc {
    inks: BTreeSet<Vec<u8>>,
    /// An ink did not fit in the texts, and the note counts the halftone on this page.
    short: bool,
    count: u32,
    bounds: Option<[f64; 4]>,
    boxes: Vec<[f64; 4]>,
}

/// A tiling-pattern operator waiting for its cells: its box and the halftones of the cells'
/// counted events.
struct Pending {
    bbox: Option<[f64; 4]>,
    hits: BTreeSet<usize>,
}

/// The halftone a shading pattern sets for itself.
#[derive(Clone, Copy)]
enum Own {
    /// None: the one at the start of its parent content stream stays.
    None,
    /// The entry; without one past [`HALFTONES`].
    Entry(Option<usize>),
}

/// The screening of a call; the census sink feeds it page by page.
pub struct Screen {
    boxes: bool,
    pub budget: Budget,
    entries: Vec<Entry>,
    /// Identity → entry (`None`: past [`HALFTONES`]); the direct values are held.
    idents: BTreeMap<Ident, (Option<usize>, Option<Value>)>,
    digests: BTreeMap<[u8; 32], usize>,
    /// The shading patterns met: the entry of the pattern's own `/HT` ([`Screen::halftone`]), or
    /// [`Own::None`]; the direct patterns are held.
    patterns: BTreeMap<Ident, (Own, Option<Value>)>,
    limited: bool,
    page: u32,
    crop: [f64; 4],
    accs: BTreeMap<usize, Acc>,
    clips: BTreeMap<usize, (Arc<Clip>, Option<[f64; 4]>)>,
    fonts: BTreeMap<usize, (Arc<Font>, [f64; 4])>,
    /// The spaces whose names are in an entry of `accs`, by its halftone, the address of the space,
    /// which the census keeps, and which names: a space marks others in another place.
    seen: BTreeSet<(usize, usize, Names)>,
    cells: usize,
    pending: Option<Pending>,
    /// What is left of [`INK_STEPS`], its size, and the page where it ended: no more inks of spaces
    /// are told after that.
    steps: usize,
    max_steps: usize,
    ended: Option<u32>,
}

impl Acc {
    /// An ink of the page, paid when it enters the set as often as the page tells it: under type 5
    /// its component has the name too.
    fn ink(&mut self, name: &[u8], copies: usize, texts: &mut Texts) {
        if !self.inks.contains(name) && texts.ink(copies, name.len(), &mut self.short) {
            self.inks.insert(name.to_vec());
        }
    }
}

impl Screen {
    /// `steps` — [`INK_STEPS`].
    pub fn new(boxes: bool, steps: usize) -> Screen {
        Screen {
            boxes,
            budget: Budget::default(),
            entries: Vec::new(),
            idents: BTreeMap::new(),
            digests: BTreeMap::new(),
            patterns: BTreeMap::new(),
            limited: false,
            page: 0,
            crop: [0.0; 4],
            accs: BTreeMap::new(),
            clips: BTreeMap::new(),
            fonts: BTreeMap::new(),
            seen: BTreeSet::new(),
            cells: 0,
            pending: None,
            steps,
            max_steps: steps,
            ended: None,
        }
    }

    pub fn start_page(&mut self, page: u32, crop: [f64; 4]) {
        self.page = page;
        self.crop = crop;
        self.accs.clear();
        self.clips.clear();
        self.fonts.clear();
        self.seen.clear();
        self.cells = 0;
        self.pending = None;
    }

    /// A page that failed: its facts are dropped.
    pub fn drop_page(&mut self) {
        self.accs.clear();
        self.pending = None;
    }

    /// The end of a read page: its facts go to the entries; the type 5 components are resolved.
    pub fn end_page(&mut self, reader: &mut Reader<'_>) {
        self.flush();
        let accs = std::mem::take(&mut self.accs);
        for (index, acc) in accs {
            let Some(entry) = self.entries.get_mut(index) else {
                continue;
            };
            let type5 = entry.halftone.halftone_type == Some(5);
            let inks = acc
                .inks
                .iter()
                .map(|name| InkScreen {
                    name: text::name(name),
                    component: if type5 {
                        component(reader, entry.value.as_ref(), name)
                    } else {
                        None
                    },
                })
                .collect();
            entry.pages.push(ScreenPage {
                page: self.page,
                inks,
                placed: self.boxes.then_some(Placed {
                    count: acc.count,
                    bounds: acc.bounds,
                    boxes: acc.boxes,
                }),
            });
        }
    }

    pub fn enter_cell(&mut self) {
        self.cells += 1;
    }

    pub fn leave_cell(&mut self) {
        self.cells = self.cells.saturating_sub(1);
    }

    /// A tiling-pattern operator's count and box go to the halftones of its cells' events.
    fn flush(&mut self) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        for index in pending.hits {
            let acc = self.accs.entry(index).or_default();
            acc.count = acc.count.saturating_add(1);
            if let Some(bbox) = pending.bbox {
                add_box(acc, bbox);
            }
        }
    }

    /// A counted painting event (visible, not in a soft mask, not hidden glyph content).
    pub(crate) fn paint(
        &mut self,
        reader: &mut Reader<'_>,
        paint: &Paint<'_>,
        painted: &Painted<'_>,
        texts: &mut Texts,
    ) {
        let state = paint.state;
        let tiling = painted.tiling;
        if self.cells == 0 {
            self.flush();
        }
        let current = state.device.halftone.as_ref();
        // The halftones the paint meets: it counts once under each.
        let mut hits = BTreeSet::new();
        for space in painted.own() {
            let index = match space.pattern {
                Some(pattern) => self.pattern(reader, pattern, texts),
                None => self.halftone(reader, current, texts),
            };
            if let Some(index) = index {
                self.inks(index, space, texts);
                hits.insert(index);
            }
        }
        // An image whose space is not known. The cells of a tiling pattern count for themselves;
        // the pattern is painted as one object where its mode marks inks.
        if (tiling && painted.mode != 0) || (!tiling && painted.own().next().is_none()) {
            hits.extend(self.halftone(reader, current, texts));
        }
        if painted.mode != 0 {
            for index in &hits {
                self.process(*index, painted.mode, texts);
            }
        }
        if self.cells > 0 {
            // A cell's events give inks; the operator's count and box go to their halftones.
            if let Some(pending) = self.pending.as_mut() {
                pending.hits.append(&mut hits);
            }
            return;
        }
        let bbox = if self.boxes {
            self.bbox(reader, paint)
        } else {
            None
        };
        if tiling {
            // The operator's own colours that are not a tiling pattern are in `hits` already.
            self.pending = Some(Pending { bbox, hits });
            return;
        }
        for index in hits {
            let acc = self.accs.entry(index).or_default();
            acc.count = acc.count.saturating_add(1);
            if let Some(bbox) = bbox {
                add_box(acc, bbox);
            }
        }
    }

    /// How often a page tells an ink of halftone `index`.
    fn copies(&self, index: usize) -> usize {
        let entry = self.entries.get(index);
        1 + usize::from(entry.is_some_and(|entry| entry.halftone.halftone_type == Some(5)))
    }

    /// The process inks `bits` under halftone `index`.
    fn process(&mut self, index: usize, bits: u8, texts: &mut Texts) {
        let copies = self.copies(index);
        let acc = self.accs.entry(index).or_default();
        for name in process_names(bits) {
            acc.ink(name, copies, texts);
        }
    }

    /// The inks of a space under halftone `index` (D5).
    fn inks(&mut self, index: usize, painted: &PaintedSpace<'_>, texts: &mut Texts) {
        let which = painted.marks.names;
        self.process(index, painted.marks.process, texts);
        if which == Names::None || self.ended.is_some() {
            return;
        }
        if let Some(hold) = painted.hold {
            let key = (index, Arc::as_ptr(hold) as usize, which);
            if !self.seen.insert(key) {
                return;
            }
        }
        let Some(left) = self.steps.checked_sub(walk_units(painted.space)) else {
            self.ended = Some(self.page);
            return;
        };
        self.steps = left;
        let mut found = BTreeSet::new();
        #[cfg(test)]
        crate::layered::walked(painted.space);
        names(painted.space, which, &mut found);
        let copies = self.copies(index);
        let acc = self.accs.entry(index).or_default();
        for (_, name) in found {
            acc.ink(&name, copies, texts);
        }
    }

    /// The entry of the halftone a shading pattern is painted with: `/HT` of its `/ExtGState`,
    /// which is in effect while it is painted, else the one at the start of its parent content
    /// stream, never the one at the paint (ISO 32000-2 §8.7.4.1, Table 75; gs does the same,
    /// `measure pattern_ht`). The pattern is read once per call.
    fn pattern(
        &mut self,
        reader: &mut Reader<'_>,
        pattern: &PatternRef<'_>,
        texts: &mut Texts,
    ) -> Option<usize> {
        let ident = match (pattern.id, pattern.pattern.object()) {
            (Some(id), _) => Ident::Object(id),
            (None, object) => {
                Ident::Direct(object.map_or(0, |object| std::ptr::from_ref(object) as usize))
            }
        };
        let own = match self.patterns.get(&ident) {
            Some((own, _)) => *own,
            None => {
                let own = match own_halftone(reader, &pattern.pattern, pattern.id) {
                    Some(value) => Own::Entry(self.halftone(reader, Some(&value), texts)),
                    None => Own::None,
                };
                let held = pattern.id.is_none().then(|| pattern.pattern.clone());
                self.patterns.insert(ident, (own, held));
                own
            }
        };
        match own {
            Own::Entry(index) => index,
            Own::None => self.halftone(reader, pattern.start.device.halftone.as_ref(), texts),
        }
    }

    /// The entry of the halftone in effect; `None` past [`HALFTONES`].
    fn halftone(
        &mut self,
        reader: &mut Reader<'_>,
        value: Option<&Value>,
        texts: &mut Texts,
    ) -> Option<usize> {
        let ident = match value {
            None => Ident::Default,
            // The name first: an indirect `/Default` is the default too.
            Some(value) => match (value.id(), value.object()) {
                (_, Some(Object::Name(name))) if name.as_bytes() == b"Default" => Ident::Default,
                (Some(id), _) => Ident::Object(id),
                (None, object) => {
                    Ident::Direct(object.map_or(0, |object| std::ptr::from_ref(object) as usize))
                }
            },
        };
        if let Some((found, _)) = self.idents.get(&ident) {
            return *found;
        }
        let found = match (ident, value) {
            (Ident::Default, _) | (_, None) => Some(self.push(Entry {
                halftone: HalftoneData {
                    default: true,
                    halftone_type: None,
                    frequency: None,
                    angle: None,
                    spot_function: None,
                    transfer: None,
                    components: Vec::new(),
                },
                objects: Vec::new(),
                tree: None,
                value: None,
                pages: Vec::new(),
            })),
            (_, Some(value)) => self.distinct(reader, value, texts),
        };
        let held = matches!(ident, Ident::Direct(_))
            .then(|| value.cloned())
            .flatten();
        self.idents.insert(ident, (found, held));
        found
    }

    fn push(&mut self, entry: Entry) -> usize {
        self.entries.push(entry);
        self.entries.len() - 1
    }

    /// A halftone value not met before by identity: equal by value to a known one (its record
    /// digest, no `cut`), or a new entry.
    fn distinct(
        &mut self,
        reader: &mut Reader<'_>,
        value: &Value,
        texts: &mut Texts,
    ) -> Option<usize> {
        let what = match value.id() {
            Some(id) => format!("halftone {} {}", id.num, id.r#gen),
            None => "halftone".to_string(),
        };
        let built = tree::value(
            reader.doc,
            &mut self.budget,
            value,
            &what,
            &mut reader.notes,
        );
        let object = value.id().map(crate::read::object);
        if !built.cut
            && let Some(&index) = self.digests.get(&built.digest)
        {
            if let (Some(object), Some(entry)) = (object, self.entries.get_mut(index))
                && !entry.objects.contains(&object)
            {
                entry.objects.push(object);
            }
            return Some(index);
        }
        if self.entries.len() >= HALFTONES {
            if !self.limited {
                self.limited = true;
                reader.note(
                    LIMIT,
                    format!(
                        "screening: more than {HALFTONES} distinct halftones in the call; the paints under the further ones are not recorded"
                    ),
                );
            }
            return None;
        }
        // The entry stays for the call, whatever becomes of the page.
        let halftone = texts.kept(|texts| read_halftone(reader, value, &what, texts));
        let index = self.push(Entry {
            halftone,
            objects: object.into_iter().collect(),
            tree: Some(built.tree),
            value: Some(value.clone()),
            pages: Vec::new(),
        });
        if !built.cut {
            self.digests.insert(built.digest, index);
        }
        Some(index)
    }

    /// The box of the painted object in the page's default user space, clipped (D7).
    fn bbox(&mut self, reader: &mut Reader<'_>, paint: &Paint<'_>) -> Option<[f64; 4]> {
        let state = paint.state;
        let ctm = &state.ctm.exact;
        let own = match &paint.kind {
            PaintKind::Path {
                path, fill, stroke, ..
            } => {
                let user = points_box(&path.segments)?;
                if *stroke {
                    let line = &state.line;
                    let factor = if line.join == 0 {
                        std::f64::consts::SQRT_2.max(line.miter)
                    } else {
                        std::f64::consts::SQRT_2
                    };
                    let grow = line.width.abs() / 2.0 * factor;
                    let grown = [
                        user[0] - grow,
                        user[1] - grow,
                        user[2] + grow,
                        user[3] + grow,
                    ];
                    Some(through(ctm, grown))
                } else if fill.is_some() {
                    let mut out: Option<[f64; 4]> = None;
                    for (x, y) in segment_points(&path.segments) {
                        let (x, y) = apply(ctm, x, y);
                        out = Some(union_point(out, x, y));
                    }
                    out
                } else {
                    None
                }
            }
            PaintKind::Text { font, glyphs } => {
                let glyph_box = self.font_box(reader, font);
                let mut out: Option<[f64; 4]> = None;
                for glyph in glyphs.iter() {
                    if let Some(matrix) = &glyph.matrix {
                        let one = through(&matrix.exact, glyph_box);
                        out = Some(match out {
                            Some(known) => union(known, one),
                            None => one,
                        });
                    }
                }
                out
            }
            PaintKind::Image(_) => Some(through(ctm, [0.0, 0.0, 1.0, 1.0])),
            PaintKind::Shading { shading, .. } => {
                match four(reader, shading, b"BBox", "shading /BBox") {
                    Some(bbox) => Some(through(ctm, bbox)),
                    None => Some(self.clip(&state.clip)?),
                }
            }
        }?;
        if !own.iter().all(|value| value.is_finite()) {
            return None;
        }
        let clip = self.clip(&state.clip)?;
        let cut = [
            own[0].max(clip[0]),
            own[1].max(clip[1]),
            own[2].min(clip[2]),
            own[3].min(clip[3]),
        ];
        if cut[0] > cut[2] || cut[1] > cut[3] {
            return None;
        }
        Some([
            (cut[0] * 1000.0).floor() / 1000.0,
            (cut[1] * 1000.0).floor() / 1000.0,
            (cut[2] * 1000.0).ceil() / 1000.0,
            (cut[3] * 1000.0).ceil() / 1000.0,
        ])
    }

    /// The box of a clip chain, cached per node; `None`: empty.
    fn clip(&mut self, clip: &Arc<Clip>) -> Option<[f64; 4]> {
        // The chain from `clip` down to a cached node or the page, walked without recursion.
        let mut chain: Vec<Arc<Clip>> = Vec::new();
        let mut node = clip.clone();
        let mut known: Option<Option<[f64; 4]>> = None;
        loop {
            if let Some((_, found)) = self.clips.get(&(Arc::as_ptr(&node) as usize)) {
                known = Some(*found);
                break;
            }
            let parent = match &*node {
                Clip::Page => None,
                Clip::Path { parent, .. } | Clip::Text { parent, .. } => Some(parent.clone()),
            };
            chain.push(node);
            match parent {
                Some(parent) => node = parent,
                None => break,
            }
        }
        let mut current = known;
        while let Some(node) = chain.pop() {
            let found = match &*node {
                Clip::Page => Some(self.crop),
                Clip::Path { path, ctm, .. } => {
                    let parent = current.flatten();
                    let mut own: Option<[f64; 4]> = None;
                    for (x, y) in segment_points(&path.segments) {
                        let (x, y) = apply(&ctm.exact, x, y);
                        own = Some(union_point(own, x, y));
                    }
                    match (parent, own) {
                        (Some(parent), Some(own)) => {
                            let cut = [
                                parent[0].max(own[0]),
                                parent[1].max(own[1]),
                                parent[2].min(own[2]),
                                parent[3].min(own[3]),
                            ];
                            (cut[0] <= cut[2] && cut[1] <= cut[3]).then_some(cut)
                        }
                        _ => None,
                    }
                }
                Clip::Text { .. } => current.flatten(),
            };
            self.clips
                .insert(Arc::as_ptr(&node) as usize, (node.clone(), found));
            current = Some(found);
        }
        current.flatten()
    }

    /// The glyph box in text space: `/FontBBox` × 0.001, else the estimate [0, −0.25, 1, 1].
    fn font_box(&mut self, reader: &mut Reader<'_>, font: &Arc<Font>) -> [f64; 4] {
        let address = Arc::as_ptr(font) as usize;
        if let Some((_, found)) = self.fonts.get(&address) {
            return *found;
        }
        let mut holder = Some(font.value.clone());
        if font.kind == FontKind::Type0 {
            holder = reader
                .get(&font.value, b"DescendantFonts", "font")
                .and_then(|array| array.item(0))
                .and_then(|first| reader.deref(first, "Type0 descendant"));
        }
        let found = holder
            .and_then(|holder| reader.get(&holder, b"FontDescriptor", "font"))
            .and_then(|descriptor| four(reader, &descriptor, b"FontBBox", "font /FontBBox"))
            .map(|bbox| bbox.map(|value| value * 0.001))
            .filter(|bbox| (bbox[2] - bbox[0]) * (bbox[3] - bbox[1]) != 0.0)
            .unwrap_or([0.0, -0.25, 1.0, 1.0]);
        self.fonts.insert(address, (font.clone(), found));
        found
    }

    /// The `info.limit` note of the call, once, if the inks of spaces ended.
    pub fn note(&self) -> Option<String> {
        self.ended.map(|page| {
            format!(
                "screening: more than {} names of colour spaces gone through in the call; from page {page} the inks of halftones are not complete",
                self.max_steps
            )
        })
    }

    /// The entries: the default first, then by first use; without the ones no page kept.
    pub fn finish(self) -> Vec<ScreenData> {
        let mut out: Vec<ScreenData> = Vec::new();
        let mut default = None;
        for entry in self.entries {
            if entry.pages.is_empty() {
                continue;
            }
            let data = ScreenData {
                halftone: entry.halftone,
                objects: entry.objects,
                tree: entry.tree,
                pages: entry.pages,
            };
            if data.halftone.default {
                default = Some(data);
            } else {
                out.push(data);
            }
        }
        if let Some(default) = default {
            out.insert(0, default);
        }
        out
    }
}

/// `/HT` of the `/ExtGState` of a shading pattern, `None` without one. One the operator `gs` would
/// leave unset (`device_check` of `ifpdf-content`) is none too, with a note.
fn own_halftone(reader: &mut Reader<'_>, pattern: &Value, id: Option<ObjId>) -> Option<Value> {
    let what = match id {
        Some(id) => format!("pattern {} {} /ExtGState", id.num, id.r#gen),
        None => "pattern /ExtGState".to_string(),
    };
    let state = reader.get(pattern, b"ExtGState", &what)?;
    let what = format!("{what} /HT");
    let halftone = reader.get(&state, b"HT", &what)?;
    // What a halftone in use has to note of its own values, its record notes.
    let mut silent = Reader::new(reader.doc);
    let why = match halftone.object() {
        Some(Object::Null) => return None,
        Some(Object::Name(name)) if name.as_bytes() == b"Default" => return Some(halftone),
        Some(Object::Name(_)) => "a name other than /Default",
        _ if halftone.dict().is_none() => "not a dictionary or stream",
        _ if silent
            .get(&halftone, b"HalftoneType", "")
            .is_none_or(|found| matches!(found.object(), Some(Object::Null))) =>
        {
            "no /HalftoneType"
        }
        _ if transfer_dictionary(&mut silent, &halftone) => "/TransferFunction is not a stream",
        _ => return Some(halftone),
    };
    reader.note(
        VALUE,
        format!(
            "{what}: {why}; the halftone at the start of the pattern's parent content stream is taken"
        ),
    );
    None
}

/// `/TransferFunction` of a halftone, or of one of its component dictionaries, is a dictionary.
fn transfer_dictionary(reader: &mut Reader<'_>, halftone: &Value) -> bool {
    fn plain(reader: &mut Reader<'_>, holder: &Value) -> bool {
        reader
            .get(holder, b"TransferFunction", "")
            .is_some_and(|found| found.stream().is_none() && found.dict().is_some())
    }
    if plain(reader, halftone) {
        return true;
    }
    let keys: Vec<Vec<u8>> = halftone
        .dict()
        .map(|dict| {
            dict.iter()
                .map(|(key, _)| key.as_bytes().to_vec())
                .collect()
        })
        .unwrap_or_default();
    keys.iter()
        .filter(|key| key.as_slice() != b"TransferFunction")
        .any(|key| {
            let part = reader.get(halftone, key, "");
            part.is_some_and(|part| part.dict().is_some() && plain(reader, &part))
        })
}

fn add_box(acc: &mut Acc, bbox: [f64; 4]) {
    acc.bounds = Some(match acc.bounds {
        Some(known) => union(known, bbox),
        None => bbox,
    });
    if acc.boxes.len() < BOXES {
        acc.boxes.push(bbox);
    }
}

fn union(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

fn union_point(known: Option<[f64; 4]>, x: f64, y: f64) -> [f64; 4] {
    match known {
        Some(known) => [
            known[0].min(x),
            known[1].min(y),
            known[2].max(x),
            known[3].max(y),
        ],
        None => [x, y, x, y],
    }
}

/// The control points of a path.
fn segment_points(segments: &[Segment]) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    for segment in segments {
        match *segment {
            Segment::Move(x, y) | Segment::Line(x, y) => out.push((x, y)),
            Segment::Curve(x1, y1, x2, y2, x3, y3) => {
                out.extend([(x1, y1), (x2, y2), (x3, y3)]);
            }
            Segment::Rect(x, y, w, h) => {
                out.extend([(x, y), (x + w, y), (x + w, y + h), (x, y + h)]);
            }
            Segment::Close => {}
        }
    }
    out
}

/// The user-space box of the control points.
fn points_box(segments: &[Segment]) -> Option<[f64; 4]> {
    let mut out = None;
    for (x, y) in segment_points(segments) {
        out = Some(union_point(out, x, y));
    }
    out
}

/// A box through a matrix: the box of its four corners.
fn through(m: &[f64; 6], b: [f64; 4]) -> [f64; 4] {
    let mut out = None;
    for (x, y) in [(b[0], b[1]), (b[2], b[1]), (b[2], b[3]), (b[0], b[3])] {
        let (x, y) = apply(m, x, y);
        out = Some(union_point(out, x, y));
    }
    out.unwrap_or(b)
}

/// Four numbers of a key, normalised to [left, bottom, right, top]; otherwise `None`.
fn four(reader: &mut Reader<'_>, holder: &Value, key: &[u8], what: &str) -> Option<[f64; 4]> {
    let found = reader.get(holder, key, what)?;
    let Some(Object::Array(items)) = found.object() else {
        return None;
    };
    let numbers: Vec<f64> = items.iter().filter_map(number).collect();
    let [a, b, c, d] = numbers.as_slice() else {
        return None;
    };
    Some([a.min(*c), b.min(*d), a.max(*c), b.max(*d)])
}

fn number(object: &Object) -> Option<f64> {
    match object {
        Object::Int(value) => Some(*value as f64),
        Object::Real(value) => Some(value.value()),
        _ => None,
    }
}

/// The type 5 key that screens `ink`: its own name, else `Default`; neither: a note.
fn component(reader: &mut Reader<'_>, value: Option<&Value>, ink: &[u8]) -> Option<String> {
    let dict = value?.dict()?;
    if dict.get(ink).is_some() {
        return Some(text::name(ink));
    }
    if dict.get(b"Default").is_some() {
        return Some("Default".to_string());
    }
    reader.note(
        VALUE,
        format!(
            "type 5 halftone: neither /{} nor /Default (ISO 32000-2 Table 132 requires /Default)",
            note_name(ink)
        ),
    );
    None
}

/// A number of a key; another type: a note.
fn read_number(reader: &mut Reader<'_>, holder: &Value, key: &[u8], what: &str) -> Option<f64> {
    let found = reader.get(holder, key, what)?;
    let value = found.object().and_then(number);
    if value.is_none() {
        reader.note(
            VALUE,
            format!("{what} /{}: not a number", String::from_utf8_lossy(key)),
        );
    }
    value
}

fn halftone_type(reader: &mut Reader<'_>, value: &Value, what: &str) -> Option<u32> {
    let found = reader.integer(value, b"HalftoneType", what)?;
    let found = u32::try_from(found).ok();
    if found.is_none() {
        reader.note(VALUE, format!("{what} /HalftoneType: out of range"));
    }
    found
}

/// The type 1 fields: frequency, angle, spot function, transfer.
fn type1(
    reader: &mut Reader<'_>,
    value: &Value,
    what: &str,
    texts: &mut Texts,
) -> ComponentHalftone {
    let frequency = read_number(reader, value, b"Frequency", what);
    let angle = read_number(reader, value, b"Angle", what);
    let spot_function = reader.get(value, b"SpotFunction", what).and_then(|found| {
        if found.stream().is_some() || found.dict().is_some() {
            return Some(SpotFunction::Function);
        }
        match found.object() {
            Some(Object::Name(name)) => texts
                .name(Kind::Spot, name.as_bytes())
                .map(SpotFunction::Name),
            Some(Object::Array(items)) => {
                let Ok(names) = texts.array(Kind::Spot, items) else {
                    reader.note(
                        VALUE,
                        format!("{what} /SpotFunction: an array of non-names"),
                    );
                    return None;
                };
                names.map(SpotFunction::Names)
            }
            _ => {
                reader.note(VALUE, format!("{what} /SpotFunction: a wrong type"));
                None
            }
        }
    });
    let transfer = reader
        .get(value, b"TransferFunction", what)
        .and_then(|found| {
            if found.stream().is_some() || found.dict().is_some() {
                return Some(Transfer::Function);
            }
            match found.object() {
                Some(Object::Name(name)) if name.as_bytes() == b"Identity" => {
                    Some(Transfer::Identity)
                }
                _ => {
                    reader.note(VALUE, format!("{what} /TransferFunction: a wrong type"));
                    None
                }
            }
        });
    ComponentHalftone {
        halftone_type: Some(1),
        frequency,
        angle,
        spot_function,
        transfer,
    }
}

/// The standard entries of a halftone (D4), read without failing the page.
fn read_halftone(
    reader: &mut Reader<'_>,
    value: &Value,
    what: &str,
    texts: &mut Texts,
) -> HalftoneData {
    let mut data = HalftoneData {
        default: false,
        halftone_type: None,
        frequency: None,
        angle: None,
        spot_function: None,
        transfer: None,
        components: Vec::new(),
    };
    if value.dict().is_none() {
        reader.note(VALUE, format!("{what}: not a dictionary or stream"));
        return data;
    }
    data.halftone_type = halftone_type(reader, value, what);
    match data.halftone_type {
        Some(1) => {
            let fields = type1(reader, value, what, texts);
            data.frequency = fields.frequency;
            data.angle = fields.angle;
            data.spot_function = fields.spot_function;
            data.transfer = fields.transfer;
        }
        Some(5) => {
            let mut keys: Vec<Vec<u8>> = value
                .dict()
                .map(|dict| {
                    dict.iter()
                        .map(|(key, _)| key.as_bytes().to_vec())
                        .filter(|key| {
                            !matches!(key.as_slice(), b"Type" | b"HalftoneType" | b"HalftoneName")
                        })
                        .collect()
                })
                .unwrap_or_default();
            keys.sort();
            for key in keys {
                if !texts.take(Kind::Component, key.len()) {
                    continue;
                }
                let place = format!("{what} /{}", note_name(&key));
                let halftone = match reader.get(value, &key, &place) {
                    Some(part) if part.dict().is_some() => {
                        match halftone_type(reader, &part, &place) {
                            Some(1) => type1(reader, &part, &place, texts),
                            other => {
                                if other == Some(5) {
                                    reader.note(
                                        VALUE,
                                        format!(
                                            "{place}: a type 5 inside a type 5 (ISO 32000-2 Table 132 forbids it)"
                                        ),
                                    );
                                } else if let Some(other) = other
                                    && !matches!(other, 6 | 10 | 16)
                                {
                                    reader.note(
                                        VALUE,
                                        format!("{place}: unknown /HalftoneType {other}"),
                                    );
                                }
                                ComponentHalftone {
                                    halftone_type: other,
                                    frequency: None,
                                    angle: None,
                                    spot_function: None,
                                    transfer: None,
                                }
                            }
                        }
                    }
                    _ => {
                        reader.note(VALUE, format!("{place}: not a halftone dictionary"));
                        ComponentHalftone {
                            halftone_type: None,
                            frequency: None,
                            angle: None,
                            spot_function: None,
                            transfer: None,
                        }
                    }
                };
                data.components.push(ComponentData {
                    colorant: text::name(&key),
                    halftone,
                });
            }
        }
        Some(6 | 10 | 16) | None => {}
        Some(other) => reader.note(VALUE, format!("{what}: unknown /HalftoneType {other}")),
    }
    data
}

/// The point `(x, y)` through the matrix `[a b c d e f]`.
fn apply(m: &[f64; 6], x: f64, y: f64) -> (f64, f64) {
    let [a, b, c, d, e, f] = *m;
    (a * x + c * y + e, b * x + d * y + f)
}
