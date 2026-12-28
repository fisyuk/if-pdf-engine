//! Screening per painted object: the halftone each colour of a counted painting event is painted
//! with — the one in effect (`paint.state.device.halftone`, ISO 32000-2 §10.6.5), for a shading
//! pattern that of the pattern ([`Screen::pattern`]) —, the inks painted under it per page, and
//! with boxes the placement of those objects in the page's default user space.
//!
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_content::{
    Clip, Color, ColorSpace, Font, FontKind, PROCESS_NAMES, Paint, PaintKind, PatternRef, Segment,
};
use ifpdf_model::{ObjId, Object, Value};

use crate::data::{
    ComponentData, ComponentHalftone, HalftoneData, InkScreen, Placed, ScreenData, ScreenPage,
    SpotFunction, Transfer,
};
use crate::pages::LIMIT;
use crate::read::{Reader, VALUE};
use crate::text;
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
    seen: BTreeMap<(usize, usize), Arc<ColorSpace>>,
    cells: usize,
    pending: Option<Pending>,
}

/// The `unmarked` bits of a paint's fill and stroke colours, in [`PROCESS_NAMES`] order:
/// Cyan 0, Magenta 1, Yellow 2, Black 3.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Opm {
    pub fill: u8,
    pub stroke: u8,
}

/// The spaces a counted paint paints (D5), shared by the screening and the layer inks, with
/// whether a colour is a tiling pattern, whose cells' paints give its inks.
pub(crate) struct Painted<'p> {
    pub spaces: Vec<PaintedSpace<'p>>,
    pub tiling: bool,
}

/// A space a paint paints.
#[derive(Clone, Copy)]
pub(crate) struct PaintedSpace<'p> {
    pub space: &'p ColorSpace,
    /// The `Arc` that holds the space, if any.
    pub hold: Option<&'p Arc<ColorSpace>>,
    /// The process components it leaves unmarked.
    pub unmarked: u8,
    /// The shading pattern the colour is: its halftone is not the one of the paint.
    pub pattern: Option<&'p PatternRef<'p>>,
}

/// The spaces of `paint` (D5): a path by its fill and stroke, a show by its `Tr` (a Type 3 font's
/// glyphs paint for themselves), an image by its space or an image mask by the fill colour, a
/// shading by its space; a shading pattern by its space, a tiling pattern by its cells. `None`: the
/// paint counts nowhere. A fill colour and a stencil carry `opm.fill`, a stroke colour
/// `opm.stroke`; an image, a shading and a shading pattern leave nothing unmarked (ISO 32000-2
/// §8.6.7: overprint mode does not apply to images and shadings).
pub(crate) fn painted<'p>(paint: &'p Paint<'_>, opm: Opm) -> Option<Painted<'p>> {
    let state = paint.state;
    let mut colors: Vec<(&Color<'_>, u8)> = Vec::new();
    let mut spaces: Vec<PaintedSpace<'p>> = Vec::new();
    let plain = |space: &'p ColorSpace, hold, unmarked| PaintedSpace {
        space,
        hold,
        unmarked,
        pattern: None,
    };
    match &paint.kind {
        PaintKind::Path { fill, stroke, .. } => {
            if fill.is_some() {
                colors.push((&state.fill, opm.fill));
            }
            if *stroke {
                colors.push((&state.stroke, opm.stroke));
            }
        }
        PaintKind::Text { font, .. } => {
            if font.type3.is_some() {
                return None;
            }
            let render = state.text.render;
            if matches!(render, 0 | 2 | 4 | 6) {
                colors.push((&state.fill, opm.fill));
            }
            if matches!(render, 1 | 2 | 5 | 6) {
                colors.push((&state.stroke, opm.stroke));
            }
        }
        PaintKind::Image(image) => {
            if image.masks.stencil {
                colors.push((&state.fill, opm.fill));
            } else if let Some(space) = &image.space {
                spaces.push(plain(space, Some(space), 0));
            }
        }
        PaintKind::Shading { space, .. } => spaces.push(plain(space, None, 0)),
    }
    if colors.is_empty() && spaces.is_empty() && !matches!(paint.kind, PaintKind::Image(_)) {
        return None;
    }
    let mut tiling = false;
    for (color, unmarked) in colors {
        match &color.pattern {
            Some(pattern) => match &pattern.shading {
                Some((space, _)) => spaces.push(PaintedSpace {
                    pattern: Some(pattern),
                    ..plain(space, Some(space), 0)
                }),
                None => tiling = true,
            },
            None => spaces.push(plain(&color.space, Some(&color.space), unmarked)),
        }
    }
    Some(Painted { spaces, tiling })
}

/// What inks a space paints (D5), by its leaf past the Indexed and Pattern bases.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Leaf {
    /// Separation or DeviceN: the names of the space.
    Named,
    /// DeviceGray: `Black`.
    Gray,
    /// A tiling pattern without a base: none.
    Nothing,
    /// Any other space: the four process inks.
    Process,
}

/// The leaf kind of `space` (D5).
pub(crate) fn leaf(space: &ColorSpace) -> Leaf {
    let mut leaf = space;
    while let ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } = leaf {
        leaf = base;
    }
    match leaf {
        ColorSpace::Separation { .. } | ColorSpace::DeviceN { .. } => Leaf::Named,
        ColorSpace::DeviceGray => Leaf::Gray,
        ColorSpace::Pattern { base: None } => Leaf::Nothing,
        _ => Leaf::Process,
    }
}

/// The process inks a paint in `space` marks, as bits in [`PROCESS_NAMES`] order, without the
/// components of `unmarked` (D1 (d)): none for a named space or a tiling pattern without a base,
/// `Black` for a final base DeviceGray (ISO 32000-2 §10.4.2.3), the four inks for any other space
/// (§10.2).
pub(crate) fn process(space: &ColorSpace, unmarked: u8) -> u8 {
    bits(leaf(space), unmarked)
}

/// [`process`] by the leaf kind.
fn bits(leaf: Leaf, unmarked: u8) -> u8 {
    match leaf {
        Leaf::Named | Leaf::Nothing => 0,
        Leaf::Gray => 1 << 3,
        Leaf::Process => 0b1111 & !unmarked,
    }
}

/// The process components a colour leaves unmarked, as bits in [`PROCESS_NAMES`] order: under
/// overprint on (`overprint`, the flag of the paint's side) and `/OPM 1` (`mode`), in a CMYK
/// blending space (`cmyk_group`, D2), the components of a DeviceCMYK or CalCMYK colour, or of an
/// ICCBased one with 4 components whose profile is the output intent's (`equal`, D1 (g)), that
/// are not `> 0` (ISO 32000-2 §8.6.7). A pattern colour, an Indexed space and any other space
/// leave none; a missing component is marked.
pub(crate) fn unmarked(
    color: &Color<'_>,
    overprint: bool,
    mode: u8,
    cmyk_group: bool,
    equal: bool,
) -> u8 {
    if color.pattern.is_some() || !overprint || mode != 1 || !cmyk_group {
        return 0;
    }
    let eligible = match &*color.space {
        ColorSpace::DeviceCMYK | ColorSpace::CalCMYK(_) => true,
        ColorSpace::IccBased { .. } => equal && color.space.components() == 4,
        _ => false,
    };
    if !eligible {
        return 0;
    }
    let mut out = 0;
    for plane in 0..PROCESS_NAMES.len() {
        let marked = color
            .components
            .get(plane)
            .is_none_or(|value| value.partial_cmp(&0.0) == Some(std::cmp::Ordering::Greater));
        if !marked {
            out |= 1 << plane;
        }
    }
    out
}

/// The ink names `space`, of leaf kind `leaf`, paints (D5), into `out`; the process inks without
/// the components of `unmarked`.
pub(crate) fn names(space: &ColorSpace, leaf: Leaf, unmarked: u8, out: &mut BTreeSet<Vec<u8>>) {
    match leaf {
        Leaf::Named => {
            let mut names = BTreeSet::new();
            crate::sink::inks(space, &mut names);
            out.extend(names.into_iter().map(|(_, name)| name));
        }
        _ => {
            let bits = bits(leaf, unmarked);
            for (plane, name) in PROCESS_NAMES.iter().enumerate() {
                if bits & (1 << plane) != 0 {
                    out.insert(name.to_vec());
                }
            }
        }
    }
}

impl Screen {
    pub fn new(boxes: bool) -> Screen {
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
            seen: BTreeMap::new(),
            cells: 0,
            pending: None,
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
    pub(crate) fn paint(&mut self, reader: &mut Reader<'_>, paint: &Paint<'_>, opm: Opm) {
        let state = paint.state;
        let Some(Painted { spaces, tiling }) = painted(paint, opm) else {
            return;
        };
        if self.cells == 0 {
            self.flush();
        }
        let current = state.device.halftone.as_ref();
        // The halftones the paint meets: it counts once under each.
        let mut hits = BTreeSet::new();
        for painted in &spaces {
            let index = match painted.pattern {
                Some(pattern) => self.pattern(reader, pattern),
                None => self.halftone(reader, current),
            };
            if let Some(index) = index {
                self.inks(index, painted.space, painted.hold, painted.unmarked);
                hits.insert(index);
            }
        }
        // An image whose space is not known. The cells of a tiling pattern count for themselves.
        if spaces.is_empty() && !tiling {
            hits.extend(self.halftone(reader, current));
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

    /// The inks of a space under halftone `index` (D5).
    fn inks(
        &mut self,
        index: usize,
        space: &ColorSpace,
        hold: Option<&Arc<ColorSpace>>,
        unmarked: u8,
    ) {
        let leaf = leaf(space);
        let acc = self.accs.entry(index).or_default();
        if leaf == Leaf::Named
            && let Some(hold) = hold
        {
            let address = Arc::as_ptr(hold) as usize;
            if self.seen.contains_key(&(index, address)) {
                return;
            }
            self.seen.insert((index, address), hold.clone());
        }
        names(space, leaf, unmarked, &mut acc.inks);
    }

    /// The entry of the halftone a shading pattern is painted with: `/HT` of its `/ExtGState`,
    /// which is in effect while it is painted, else the one at the start of its parent content
    /// stream, never the one at the paint (ISO 32000-2 §8.7.4.1, Table 75; gs does the same,
    /// `measure pattern_ht`). The pattern is read once per call.
    fn pattern(&mut self, reader: &mut Reader<'_>, pattern: &PatternRef<'_>) -> Option<usize> {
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
                    Some(value) => Own::Entry(self.halftone(reader, Some(&value))),
                    None => Own::None,
                };
                let held = pattern.id.is_none().then(|| pattern.pattern.clone());
                self.patterns.insert(ident, (own, held));
                own
            }
        };
        match own {
            Own::Entry(index) => index,
            Own::None => self.halftone(reader, pattern.start.device.halftone.as_ref()),
        }
    }

    /// The entry of the halftone in effect; `None` past [`HALFTONES`].
    fn halftone(&mut self, reader: &mut Reader<'_>, value: Option<&Value>) -> Option<usize> {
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
            (_, Some(value)) => self.distinct(reader, value),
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
    fn distinct(&mut self, reader: &mut Reader<'_>, value: &Value) -> Option<usize> {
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
        let halftone = read_halftone(reader, value, &what);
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
            text::name(ink)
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
fn type1(reader: &mut Reader<'_>, value: &Value, what: &str) -> ComponentHalftone {
    let frequency = read_number(reader, value, b"Frequency", what);
    let angle = read_number(reader, value, b"Angle", what);
    let spot_function = reader.get(value, b"SpotFunction", what).and_then(|found| {
        if found.stream().is_some() || found.dict().is_some() {
            return Some(SpotFunction::Function);
        }
        match found.object() {
            Some(Object::Name(name)) => Some(SpotFunction::Name(text::name(name.as_bytes()))),
            Some(Object::Array(items)) => {
                let names: Option<Vec<String>> = items
                    .iter()
                    .map(|item| match item {
                        Object::Name(name) => Some(text::name(name.as_bytes())),
                        _ => None,
                    })
                    .collect();
                if names.is_none() {
                    reader.note(
                        VALUE,
                        format!("{what} /SpotFunction: an array of non-names"),
                    );
                }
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
fn read_halftone(reader: &mut Reader<'_>, value: &Value, what: &str) -> HalftoneData {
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
            let fields = type1(reader, value, what);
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
                let place = format!("{what} /{}", text::name(&key));
                let halftone = match reader.get(value, &key, &place) {
                    Some(part) if part.dict().is_some() => {
                        match halftone_type(reader, &part, &place) {
                            Some(1) => type1(reader, &part, &place),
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
