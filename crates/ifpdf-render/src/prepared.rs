//! The prepared page (brief S1-215 P4 (C), `design.md`, 'The prepared page (C)'): every call the
//! interpreter made to the device in a fresh render of a window at one level, in order, with its
//! arguments and answers as an owned copy, so that a later window of that level replays them
//! without the content walk. The calls depend on the resolution (the gs matrix chain, the glyph
//! chain, the tiles a cell runs for); everything the device derives is recomputed at replay.

use std::collections::HashMap;
use std::mem::size_of;
use std::sync::{Arc, Weak};

use ifpdf_content::{
    Clip, Color, ColorOwned, ColorSpace, Flow, Font, GState, GStateOwned, Glyph, Lookup, Operator,
    OperatorOwned, Paint, PaintKindOwned, PaintOwned, Scope, ScopeOwned, Sink, SoftMask, Tile,
    Tiling, TilingOwned,
};
use ifpdf_model::{Object, Repaired, Resources};

use crate::device::{
    Agg, AreaRecord, ColorEnd, ColorOut, Device, FontEnd, Nodes, OpKind, OpName, Site, UnitBox,
    site_bytes, stroke_gradient,
};
use crate::kept::Charge;
use crate::kept::{arc_block, block, block_of, vec_block as block_vec};

/// The bytes a recording asks its store for at a time.
const CHUNK: u64 = 1 << 20;

/// S1-291: whether a recording keeps the page's ends: a closed page's colour outcomes and its
/// final colour values, a font-closed page's final font values. Never: only a window render
/// records (brief S1-215 P4 (C)), and its window's cull leaves out the colour and font work of
/// the objects it culls, so the ends of the put are of its own window (`row_extent_serves`); a
/// replay takes every paint's colour and font work to the device, as its fresh render does. The
/// replay's code for the ends stays.
const PAGE_ENDS: bool = false;

/// The replay polls the cancel flag once per this many calls, as the walk polls it once per 1024
/// counted operators.
const CANCEL_POLL: usize = 1024;

/// One call of the walk with its answer.
pub(crate) enum Call {
    /// An operator whose operands or state the device reads ([`OpKind::State`]).
    Operator {
        op: OperatorOwned,
        state: Arc<GStateOwned>,
        flow: Flow,
    },
    /// S1-238 (Q): an operator the device reads the name of.
    Named(OpName),
    /// S1-238 (Q): an operator the device reads nothing of, and the quiet ones right after it.
    Quiet,
    Paint {
        paint: Box<PaintOwned>,
        state: Arc<GStateOwned>,
        flow: Flow,
        /// The drawing's path sites with their outside work (brief S1-215 P4 (C), the shortcut).
        sites: Option<Arc<[Site]>>,
        /// The outcomes of its colour calls (brief S1-233 P2 (C)), equal consecutive ones shared.
        colors: Option<Arc<[ColorOut]>>,
    },
    Enter {
        scope: Box<ScopeOwned>,
        flow: Flow,
    },
    Leave {
        scope: Box<ScopeOwned>,
    },
    Width {
        font: Arc<Font>,
        code: u32,
        hidden: bool,
        answer: Option<f64>,
    },
    FontMatrix {
        font: Arc<Font>,
        answer: Option<[f32; 2]>,
    },
    SubstituteType1 {
        font: Arc<Font>,
        answer: Option<[f32; 2]>,
    },
    CidMatrix {
        font: Arc<Font>,
        code: u32,
        answer: Option<[f32; 4]>,
    },
    Tiles {
        tiling: Box<TilingOwned>,
        answer: Option<usize>,
    },
    TilesAgain {
        answer: Option<usize>,
    },
    Tile {
        index: usize,
        answer: Option<Tile>,
    },
    Marked {
        font: Arc<Font>,
        glyphs: Vec<Glyph>,
        answer: Option<[f64; 4]>,
    },
}

/// S1-233 (I): a skippable drawing unit of the record: the calls `start..=end` and its box at the
/// level (rows, columns; [`Device::unit_box`]). A unit is a paint with the calls since the
/// previous unit, scope entry or exit, and the operator call that follows the paint (the
/// interpreter gives a painting operator, `Do` included, after its paint); units that are not
/// skippable are not listed (they are always replayed).
#[derive(Clone, Copy)]
pub(crate) struct Unit {
    start: usize,
    end: usize,
    rows: (i32, i32),
    cols: (i32, i32),
    /// S1-233 P2 (J): the paint is under the page clip, sets no clip and strokes without a dash.
    jump: bool,
    /// S1-233 P3 (J): a text paint's unit, with the font queries before it: listed on a font-closed
    /// page alone.
    text: bool,
    /// The debug check: class (1) of S after the unit in the put.
    #[cfg(debug_assertions)]
    after: crate::device::ClassOne,
}

/// A shared node whose life the device watches, by the address of the record's copy.
#[derive(Clone, Copy)]
enum Dead {
    Clip(usize),
    Mask(usize),
}

/// The calls of one walk and the bytes they hold.
///
/// The device watches the life of clip nodes and soft masks (the clip cache's sweep,
/// `Device::bounds`, the compositor's mask records): what it holds and counts depends on whether
/// anybody else still holds them. The record therefore never holds the walk's own nodes: it holds
/// copies, and `deaths` the call before which each node of the walk was dropped; a replay hands the
/// device copies of its own and drops each before the same call.
pub(crate) struct Calls {
    pub(crate) calls: Vec<Call>,
    deaths: Vec<(usize, Dead)>,
    /// The repairs the walk told the device ([`Sink::repaired`]), each with the call it came
    /// before, and those the device found in a records run, whose events are not kept. A replay
    /// tells them at the same call; the repairs of a paint's own data (an image, a shading, a
    /// font) are born again by its device, for the objects its own window processes.
    repairs: Vec<(usize, Repaired)>,
    /// The skippable units in order (brief S1-233 (I)).
    units: Vec<Unit>,
    /// S1-233 P2: what a closed page's served call jumps by; `None` for an open page.
    closed: Option<Box<Closed>>,
    /// S1-233 P3A (A): the whole areas of the record's clip nodes.
    areas: Option<Arc<AreaRecord>>,
    /// S1-233 P3 (T2): the page is font-closed, and the put's final font values.
    fonts: bool,
    font_end: Option<Arc<FontEnd>>,
    pub(crate) bytes: u64,
}

impl Calls {
    /// S1-233 P2 (C): the put's final colour values of a closed page; its bytes join the record's.
    pub(crate) fn set_end(&mut self, end: ColorEnd) {
        if let Some(closed) = self.closed.as_mut() {
            self.bytes = self.bytes.saturating_add(end.bytes());
            closed.end = Some(end);
        }
    }

    /// S1-233 P2: the page is open after all (the end of the put reached the converter).
    pub(crate) fn open(&mut self) {
        if let Some(closed) = self.closed.take() {
            self.bytes = self.bytes.saturating_sub(closed.bytes);
        }
    }

    /// S1-233 P3 (T2): the put's final font values of a font-closed page; their bytes join the
    /// record's.
    pub(crate) fn set_fonts(&mut self, end: Option<FontEnd>) {
        if let Some(end) = end.filter(|_| self.fonts) {
            self.bytes = self.bytes.saturating_add(end.bytes());
            self.font_end = Some(Arc::new(end));
        }
    }

    /// The final font values of a font-closed page: its served calls may leave text paints out.
    pub(crate) fn font_end(&self) -> Option<&Arc<FontEnd>> {
        self.font_end.as_ref()
    }

    /// The final colour values of a closed page.
    pub(crate) fn end(&self) -> Option<&ColorEnd> {
        self.closed.as_ref()?.end.as_ref()
    }
}

/// A sink between the interpreter and the device that forwards every call and keeps its owned
/// form. The recording is charged to the store in chunks; once a chunk is refused it drops what it
/// kept and only forwards.
pub(crate) struct Recorder<'a, 'r, 'd> {
    /// The depth of a records run: its events go to the device, which
    /// births records and draws nothing, and are not kept (replays never push).
    records: u32,
    device: &'a mut Device<'d>,
    /// The page's resources: the device reads none of an event's (`design.md`, P4 audit (iv)),
    /// and the recording render binds its calls as a replay does.
    resources: &'a Resources<'r>,
    /// The nodes the device sees, as a replay's ([`Local`]), and the last state bound.
    local: Local,
    bound: Option<(*const GStateOwned, GState<'r>)>,
    calls: Vec<Call>,
    /// The heap bytes of the kept calls beside the list itself.
    heap: u64,
    charge: Option<Charge>,
    charged: u64,
    /// The last state kept: equal consecutive states share it.
    last: Option<Arc<GStateOwned>>,
    /// The walk's live clip nodes and soft masks by address: the node (weak, so that its address
    /// stays its own) and the record's copy.
    clips: HashMap<usize, (Weak<Clip>, Arc<Clip>)>,
    masks: HashMap<usize, (Weak<SoftMask>, Arc<SoftMask>)>,
    deaths: Vec<(usize, Dead)>,
    repairs: Vec<(usize, Repaired)>,
    /// S1-233 (I): the skippable units so far, the first call of the unit in hand, whether its
    /// calls so far allow a skip (no query, no `d1`, no `Do`) and, after a paint, its box until
    /// the paint's operator ends the unit.
    units: Vec<Unit>,
    start: usize,
    clean: bool,
    open: Option<(Option<UnitBox>, bool)>,
    /// S1-233 P2 (J): no call so far reaches the converter but a path paint's colour part.
    closed: bool,
    /// The last paint's colour outcomes kept, shared by an equal next one.
    colors: Option<Arc<[ColorOut]>>,
    /// S1-233 P3 (T2): no call so far makes the font engine's questions depend on the window: no
    /// text clip. No region does: a soft mask's is passed over by facts of the page alone.
    fonts: bool,
    /// The unit in hand holds a font query, and the paint open is a text one.
    asked: bool,
    text: bool,
}

/// The bytes a watched node costs the record beside its copy: its map entry and its death.
const WATCHED: u64 = 64;

fn address<T>(node: &Arc<T>) -> usize {
    Arc::as_ptr(node) as *const () as usize
}

impl<'a, 'r, 'd> Recorder<'a, 'r, 'd> {
    pub(crate) fn new(
        device: &'a mut Device<'d>,
        resources: &'a Resources<'r>,
        charge: Charge,
    ) -> Recorder<'a, 'r, 'd> {
        // S1-291: a recording keeps the answers of the skip by box: path sites with their shading
        // and image records, skippable units, clip areas. Each is an answer of its own object,
        // which a window that misses the object's box takes in place of the device's work. A
        // paint the put's window culls (S1-276 D1) keeps none and its replay does the device's
        // work; a paint the replaying window culls is culled before any site is asked.
        let (local, nodes) = Local::paired();
        device.keep_areas(nodes, charge.areas_budget());
        if PAGE_ENDS {
            device.watch_codes();
        }
        Recorder {
            records: 0,
            device,
            resources,
            local,
            bound: None,
            calls: Vec::new(),
            heap: 0,
            charge: Some(charge),
            charged: 0,
            last: None,
            clips: HashMap::new(),
            masks: HashMap::new(),
            deaths: Vec::new(),
            repairs: Vec::new(),
            units: Vec::new(),
            start: 0,
            clean: true,
            open: None,
            closed: PAGE_ENDS,
            colors: None,
            fonts: PAGE_ENDS,
            asked: false,
            text: false,
        }
    }

    /// The calls kept with their charge, `None` when a chunk was refused.
    pub(crate) fn finish(mut self) -> Option<(Calls, Charge)> {
        self.close();
        let areas = self.device.take_areas();
        let mut charge = self.charge.take()?;
        // The nodes alive at the end die with the walk.
        let end = self.calls.len();
        for (_, (_, copy)) in self.clips.drain() {
            self.deaths.push((end, Dead::Clip(address(&copy))));
        }
        for (_, (_, copy)) in self.masks.drain() {
            self.deaths.push((end, Dead::Mask(address(&copy))));
        }
        let fonts = self.fonts && self.device.fonts_closed();
        if !fonts {
            self.drop_texts();
        }
        crate::kept::fit(&mut self.calls);
        crate::kept::fit(&mut self.deaths);
        crate::kept::fit(&mut self.repairs);
        crate::kept::fit(&mut self.units);
        let closed = self
            .closed
            .then(|| Box::new(Closed::new(&self.calls, &self.units)));
        let bytes = (self.held()).saturating_add(closed.as_ref().map_or(0, |c| c.bytes));
        // S1-233 P3A (A): the areas take one charge of their own; refused, they are left out and
        // the calls stay.
        let areas = areas.filter(|areas| charge.grow(areas.bytes)).map(Arc::new);
        let bytes = bytes.saturating_add(areas.as_ref().map_or(0, |areas| areas.bytes));
        Some((
            Calls {
                calls: self.calls,
                deaths: self.deaths,
                repairs: self.repairs,
                units: self.units,
                closed,
                areas,
                fonts,
                font_end: None,
                bytes,
            },
            charge,
        ))
    }

    /// S1-233 P3 (T2): a page that is not font-closed keeps no text paint's outside record and
    /// lists no text unit: its text runs live in every call.
    fn drop_texts(&mut self) {
        self.units.retain(|unit| !unit.text);
        for call in &mut self.calls {
            if let Call::Paint { paint, sites, .. } = call
                && text_of(&paint.kind)
                && let Some(gone) = sites.take_if(|sites| !crate::device::path_sites(sites))
            {
                self.heap = self.heap.saturating_sub(site_bytes(&gone));
            }
        }
    }

    /// A font query of the walk: it belongs to the text paint after it.
    fn asks(&mut self) {
        self.sweep();
        self.close();
        self.asked = true;
    }

    /// The nodes of the walk dropped since the last call die before the next one.
    fn sweep(&mut self) {
        let next = self.calls.len();
        let mut dead = Vec::new();
        self.clips.retain(|_, (node, copy)| {
            let alive = node.strong_count() > 0;
            if !alive {
                dead.push(Dead::Clip(address(copy)));
            }
            alive
        });
        self.masks.retain(|_, (mask, copy)| {
            let alive = mask.strong_count() > 0;
            if !alive {
                dead.push(Dead::Mask(address(copy)));
            }
            alive
        });
        if dead.is_empty() {
            return;
        }
        self.bound = None;
        for node in dead {
            self.local.drop_node(node);
            if self.keeping() {
                self.deaths.push((next, node));
            }
        }
    }

    /// The state the device takes for the kept state `owned`: bound to the page's resources, with
    /// the nodes of [`Local`].
    fn bind(&mut self, owned: &Arc<GStateOwned>) -> GState<'r> {
        match &self.bound {
            Some((at, state)) if std::ptr::eq(*at, Arc::as_ptr(owned)) => state.clone(),
            _ => {
                let mut state = owned.bind(self.resources);
                self.local.state(&mut state, owned);
                self.bound = Some((Arc::as_ptr(owned), state.clone()));
                state
            }
        }
    }

    /// The record's copy of the walk's clip node `node`, its chain copied up to the first node
    /// copied already. Each copy charges its node, its path's segments or its text clip's glyphs:
    /// once the walk ends the record alone holds them (the diff review of S1-215 P4).
    fn clip(&mut self, node: &Arc<Clip>) -> Arc<Clip> {
        let mut chain = Vec::new();
        let mut current = Arc::clone(node);
        let mut top = loop {
            if let Some((_, copy)) = self.clips.get(&address(&current)) {
                break Some(Arc::clone(copy));
            }
            let parent = current.parent().cloned();
            chain.push(current);
            match parent {
                Some(parent) => current = parent,
                None => break None,
            }
        };
        while let Some(original) = chain.pop() {
            let copy = Arc::new(copy_clip(&original, top.take()));
            // The allocator's blocks (brief S1-234 P1, D3): the node's `Arc`, its path's `Arc` and
            // segments, or its glyphs' `Arc<[_]>`.
            let held = match &*original {
                Clip::Page => 0,
                Clip::Path { path, .. } => {
                    block(std::mem::size_of_val(&**path) as u64 + 16) + block_vec(&path.segments)
                }
                Clip::Text { glyphs, .. } => {
                    // Its build asks the font engine, and which clips a call builds depends on the
                    // window (S1-233 P3 (T2)).
                    self.fonts = false;
                    block(std::mem::size_of_val(&**glyphs) as u64 + 16)
                }
            };
            self.heap = self
                .heap
                .saturating_add(arc_block::<Clip>() + WATCHED + held);
            let entry = (Arc::downgrade(&original), Arc::clone(&copy));
            self.clips.insert(address(&original), entry);
            top = Some(copy);
        }
        top.unwrap_or_else(|| Arc::clone(node))
    }

    /// The record's copy of the walk's soft mask `mask`.
    fn mask(&mut self, mask: &Arc<SoftMask>) -> Arc<SoftMask> {
        if let Some((_, copy)) = self.masks.get(&address(mask)) {
            return Arc::clone(copy);
        }
        let copy = Arc::new((**mask).clone());
        self.heap = self.heap.saturating_add(arc_block::<SoftMask>() + WATCHED);
        let entry = (Arc::downgrade(mask), Arc::clone(&copy));
        self.masks.insert(address(mask), entry);
        copy
    }

    /// The owned state with the record's copies in place of the walk's nodes, its patterns'
    /// start states too.
    fn copies(&mut self, owned: &mut GStateOwned, state: &GState<'_>) {
        owned.clip = self.clip(&state.clip);
        owned.soft_mask = state.soft_mask.as_ref().map(|mask| self.mask(mask));
        for (color, from) in [
            (&mut owned.fill, &state.fill),
            (&mut owned.stroke, &state.stroke),
        ] {
            if let (Some(pattern), Some(original)) = (color.pattern.as_mut(), from.pattern.as_ref())
            {
                let mut copy = (**pattern).clone();
                let mut start = (*copy.start).clone();
                self.copies(&mut start, &original.start);
                copy.start = Arc::new(start);
                *pattern = Arc::new(copy);
            }
        }
    }

    /// The owned region with the record's copies in place of the walk's nodes.
    fn scope(&mut self, scope: &Scope<'_>) -> ScopeOwned {
        let mut owned = scope.owned();
        match (&mut owned, scope) {
            (
                ScopeOwned::SoftMask { mask, clip, .. },
                Scope::SoftMask {
                    mask: from,
                    clip: from_clip,
                    ..
                },
            ) => {
                *mask = self.mask(from);
                *clip = self.clip(from_clip);
            }
            (ScopeOwned::Form { caller, .. }, Scope::Form { caller: from, .. }) => {
                caller.soft_mask = from.soft_mask.as_ref().map(|mask| self.mask(mask));
            }
            _ => {}
        }
        owned
    }

    /// The heap charged so far and the call, death and unit lists' blocks at capacity (brief
    /// S1-234 P1, D3; S1-233 (I)).
    fn held(&self) -> u64 {
        let lists = block_vec(&self.calls)
            .saturating_add(block_vec(&self.deaths))
            .saturating_add(block_vec(&self.repairs))
            .saturating_add(block_vec(&self.units));
        self.heap.saturating_add(lists)
    }

    /// S1-233 (I): a paint's unit still open ends before the call in hand.
    fn close(&mut self) {
        if let Some((unit, jump)) = self.open.take() {
            self.unit_ends(unit, jump);
        }
    }

    /// S1-233 (I): the call just kept ends a unit; a paint's unit with a box is skippable.
    fn unit_ends(&mut self, unit: Option<UnitBox>, jump: bool) {
        let end = self.calls.len();
        let clean = self.clean && (self.text || !self.asked);
        if let (Some((rows, cols)), true, Some(end)) = (unit, clean, end.checked_sub(1)) {
            self.units.push(Unit {
                start: self.start,
                end,
                rows,
                cols,
                jump,
                text: self.text,
                #[cfg(debug_assertions)]
                after: self.device.class_one(),
            });
        }
        self.start = end;
        self.clean = true;
        self.asked = false;
        self.text = false;
    }

    fn keeping(&self) -> bool {
        self.charge.is_some()
    }

    /// Keeps a repair told before the next call. A text shared with the last one is counted once;
    /// the bytes are charged with the next call.
    fn keep_repair(&mut self, record: Repaired) {
        if !self.keeping() {
            return;
        }
        let shared =
            (self.repairs.last()).is_some_and(|(_, last)| Arc::ptr_eq(&last.text, &record.text));
        if !shared {
            self.heap = self
                .heap
                .saturating_add(block(record.text.len() as u64 + 16));
        }
        self.repairs.push((self.calls.len(), record));
    }

    fn keep(&mut self, call: Call, heap: u64) {
        if !self.keeping() {
            return;
        }
        self.calls.push(call);
        self.heap = self.heap.saturating_add(heap);
        let held = self.held();
        while self.charged < held {
            let granted = self
                .charge
                .as_mut()
                .is_some_and(|charge| charge.grow(CHUNK));
            if !granted {
                // The store cannot hold the page: nothing is kept; the charge drops with its bytes.
                self.charge = None;
                self.calls = Vec::new();
                self.repairs = Vec::new();
                self.units = Vec::new();
                self.last = None;
                self.heap = 0;
                self.device.take_areas();
                return;
            }
            self.charged = self.charged.saturating_add(CHUNK);
        }
    }

    /// The kept state of a call: the last one when `state` equals it.
    fn state(&mut self, state: &GState<'_>) -> (Arc<GStateOwned>, u64) {
        if let Some(last) = &self.last
            && self.copied(&last.clip, &state.clip)
            && match (&last.soft_mask, &state.soft_mask) {
                (None, None) => true,
                (Some(copy), Some(mask)) => self
                    .masks
                    .get(&address(mask))
                    .is_some_and(|(_, held)| Arc::ptr_eq(held, copy)),
                _ => false,
            }
            && same_state(last, state)
        {
            return (Arc::clone(last), 0);
        }
        let mut owned = state.owned();
        self.copies(&mut owned, state);
        let owned = Arc::new(owned);
        let heap = state_bytes(&owned) + colour_blocks(&owned, self.last.as_deref());
        self.last = Some(Arc::clone(&owned));
        (owned, heap)
    }

    /// An operator whose operands or state the device reads, kept with both.
    fn operator_state(&mut self, op: &Operator<'_>) -> Flow {
        let (state, heap) = self.state(op.state);
        let owned = op.owned();
        let bound = self.bind(&state);
        let flow = self.device.operator(&owned.operator(&bound));
        drop(bound);
        if matches!(owned.name.as_slice(), b"d1" | b"Do") {
            self.clean = false;
            self.closed = false;
        }
        let ends = self.open.take();
        let heap = heap
            + block_vec(&owned.name)
            + block_vec(&owned.operands)
            + owned.operands.iter().map(object_bytes).sum::<u64>();
        self.keep(
            Call::Operator {
                op: owned,
                state,
                flow,
            },
            heap,
        );
        if let Some((unit, jump)) = ends {
            self.unit_ends(unit, jump);
        }
        flow
    }
}

impl Recorder<'_, '_, '_> {
    /// `copy` is the record's copy of the walk's clip node `node`.
    fn copied(&self, copy: &Arc<Clip>, node: &Arc<Clip>) -> bool {
        (self.clips.get(&address(node))).is_some_and(|(_, held)| Arc::ptr_eq(held, copy))
    }
}

/// A copy of `node` under `parent`, the copy of its parent (the page clip for a node without one).
fn copy_clip(node: &Clip, parent: Option<Arc<Clip>>) -> Clip {
    let parent = || parent.unwrap_or_else(|| Arc::new(Clip::Page));
    match node {
        Clip::Page => Clip::Page,
        Clip::Path {
            path,
            ctm,
            rule,
            flatness,
            ..
        } => Clip::Path {
            parent: parent(),
            path: Arc::clone(path),
            ctm: *ctm,
            rule: *rule,
            flatness: *flatness,
        },
        Clip::Text {
            glyphs,
            flatness,
            implicit,
            ..
        } => Clip::Text {
            parent: parent(),
            glyphs: Arc::clone(glyphs),
            flatness: *flatness,
            implicit: *implicit,
        },
    }
}

impl<'r> Sink for Recorder<'_, 'r, '_> {
    fn omitted(&mut self, record: ifpdf_model::Omitted) {
        self.device.omitted(record)
    }

    fn takes_repairs(&self) -> bool {
        self.device.takes_repairs()
    }

    fn repaired(&mut self, record: Repaired) {
        self.keep_repair(record.clone());
        self.device.repaired(record)
    }

    fn takes_records(&self) -> bool {
        self.device.takes_records()
    }

    fn draws_broken_cmaps(&self) -> bool {
        self.device.draws_broken_cmaps()
    }

    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        if self.records > 0 {
            return self.device.operator(op);
        }
        self.sweep();
        let name = match OpKind::of(op.name) {
            OpKind::State => return self.operator_state(op),
            OpKind::Name(name) => Some(name),
            OpKind::Quiet => None,
        };
        // S1-238 (Q): a quiet operator right after another of its unit adds no call, unless a
        // group was open before the device took it (the operator itself closes the group).
        let joins = name.is_none()
            && self.open.is_none()
            && self.calls.len() > self.start
            && matches!(self.calls.last(), Some(Call::Quiet))
            && self.device.no_group_open();
        let flow = self.device.operator_stateless(name);
        if joins {
            return flow;
        }
        let ends = self.open.take();
        self.keep(name.map_or(Call::Quiet, Call::Named), 0);
        if let Some((unit, jump)) = ends {
            self.unit_ends(unit, jump);
        }
        flow
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if self.records > 0 {
            self.device.records_mended = self.keeping().then(Vec::new);
            let flow = self.device.paint(paint);
            for record in self.device.records_mended.take().unwrap_or_default() {
                self.keep_repair(record);
            }
            return flow;
        }
        self.sweep();
        self.close();
        let (state, heap) = self.state(paint.state);
        let owned = paint.owned();
        let bound = self.bind(&state);
        if self.keeping() {
            self.device.log_sites();
        }
        let drawn = owned.paint(&bound, self.resources);
        let flow = self.device.paint(&drawn);
        let sites = self.device.take_sites();
        let unit = self.device.unit_box(&drawn, sites.as_deref());
        // S1-233 P2 (J): a page with another paint is open; a unit is jumpable under the page
        // clip, setting no clip, its stroke without a dash (the stroke's memory room is then the
        // fill's: `dash_memory` 0).
        let pattern = |color: &Color<'_>| matches!(&*color.space, ColorSpace::Pattern { .. });
        // S1-233 P3 (J): a text paint of a font that is not Type 3 keeps it closed: its colour
        // calls run in every window, before any box is read.
        self.text = text_of(&owned.kind);
        if !(self.text || matches!(owned.kind, PaintKindOwned::Path { .. }))
            || pattern(&paint.state.fill)
            || pattern(&paint.state.stroke)
            || !self.device.plain_operators()
        {
            self.closed = false;
        }
        let jump = matches!(*paint.state.clip, Clip::Page)
            && (self.text
                || matches!(&owned.kind, PaintKindOwned::Path { clip: None, stroke, .. }
                if !*stroke || paint.state.line.dash.array.is_empty()));
        drop(bound);
        let colors = match self.device.take_colors() {
            Some(outs) if self.colors.as_deref() == Some(outs.as_slice()) => self.colors.clone(),
            Some(outs) => {
                let outs: Arc<[ColorOut]> = Arc::from(outs);
                self.heap = self.heap.saturating_add(ColorOut::bytes(&outs));
                self.colors = Some(Arc::clone(&outs));
                Some(outs)
            }
            None => None,
        };
        let heap = heap
            + block(size_of::<PaintOwned>() as u64)
            + paint_bytes(&owned)
            + sites.as_deref().map_or(0, site_bytes);
        self.keep(
            Call::Paint {
                paint: Box::new(owned),
                state,
                flow,
                sites,
                colors,
            },
            heap,
        );
        self.open = Some((unit, jump));
        flow
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        if self.records > 0
            || matches!(
                scope,
                Scope::Pattern {
                    records_only: true,
                    ..
                }
            )
        {
            self.records += 1;
            return self.device.enter(scope);
        }
        self.sweep();
        self.close();
        let scope = self.scope(scope);
        // The page's own region and a form's, without a group (P2 audit (a); the page's region
        // was not in its list).
        if !matches!(
            scope,
            ScopeOwned::Page { group: None } | ScopeOwned::Form { group: None, .. }
        ) {
            self.closed = false;
        }
        let device = &mut *self.device;
        let flow = self.local.with_scope(&scope, |scope| device.enter(scope));
        let heap = size_of::<ScopeOwned>() as u64;
        self.keep(
            Call::Enter {
                scope: Box::new(scope),
                flow,
            },
            heap,
        );
        self.unit_ends(None, false);
        flow
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        if self.records > 0 {
            self.records -= 1;
            return self.device.leave(scope);
        }
        self.sweep();
        self.close();
        let scope = self.scope(scope);
        let device = &mut *self.device;
        self.local.with_scope(&scope, |scope| device.leave(scope));
        let heap = size_of::<ScopeOwned>() as u64;
        let scope = Box::new(scope);
        self.keep(Call::Leave { scope }, heap);
        self.unit_ends(None, false);
    }

    /// The device keeps the default: nothing to replay.
    fn lookup(&mut self, lookup: &Lookup<'_>) {
        self.device.lookup(lookup);
    }

    fn width(&mut self, font: &Arc<Font>, code: u32, hidden: bool) -> Option<f64> {
        if self.records > 0 {
            return self.device.width(font, code, hidden);
        }
        self.asks();
        let answer = self.device.width(font, code, hidden);
        let call = Call::Width {
            font: Arc::clone(font),
            code,
            hidden,
            answer,
        };
        self.keep(call, 0);
        answer
    }

    fn font_matrix(&mut self, font: &Arc<Font>) -> Option<[f32; 2]> {
        if self.records > 0 {
            return self.device.font_matrix(font);
        }
        self.asks();
        let answer = self.device.font_matrix(font);
        let call = Call::FontMatrix {
            font: Arc::clone(font),
            answer,
        };
        self.keep(call, 0);
        answer
    }

    fn substitute_type1(&mut self, font: &Arc<Font>) -> Option<[f32; 2]> {
        if self.records > 0 {
            return self.device.substitute_type1(font);
        }
        self.asks();
        let answer = self.device.substitute_type1(font);
        let call = Call::SubstituteType1 {
            font: Arc::clone(font),
            answer,
        };
        self.keep(call, 0);
        answer
    }

    fn cid_matrix(&mut self, font: &Arc<Font>, code: u32) -> Option<[f32; 4]> {
        if self.records > 0 {
            return self.device.cid_matrix(font, code);
        }
        self.asks();
        let answer = self.device.cid_matrix(font, code);
        let call = Call::CidMatrix {
            font: Arc::clone(font),
            code,
            answer,
        };
        self.keep(call, 0);
        answer
    }

    fn tiles(&mut self, tiling: &Tiling<'_>) -> Option<usize> {
        if self.records > 0 {
            return self.device.tiles(tiling);
        }
        self.sweep();
        self.close();
        self.clean = false;
        self.closed = false;
        let answer = self.device.tiles(tiling);
        if self.keeping() {
            let tiling = Box::new(tiling.owned());
            self.keep(
                Call::Tiles { tiling, answer },
                size_of::<TilingOwned>() as u64,
            );
        }
        answer
    }

    fn tile(&mut self, index: usize) -> Option<Tile> {
        if self.records > 0 {
            return self.device.tile(index);
        }
        self.sweep();
        self.close();
        self.clean = false;
        self.closed = false;
        let answer = self.device.tile(index);
        self.keep(Call::Tile { index, answer }, 0);
        answer
    }

    fn tiles_again(&mut self) -> Option<usize> {
        if self.records > 0 {
            return self.device.tiles_again();
        }
        self.sweep();
        self.close();
        self.clean = false;
        self.closed = false;
        let answer = self.device.tiles_again();
        self.keep(Call::TilesAgain { answer }, 0);
        answer
    }

    fn marked(&mut self, font: &Arc<Font>, glyphs: &[Glyph]) -> Option<[f64; 4]> {
        if self.records > 0 {
            return self.device.marked(font, glyphs);
        }
        self.sweep();
        self.close();
        self.clean = false;
        self.closed = false;
        let answer = self.device.marked(font, glyphs);
        if self.keeping() {
            let heap = std::mem::size_of_val(glyphs) as u64;
            let call = Call::Marked {
                font: Arc::clone(font),
                glyphs: glyphs.to_vec(),
                answer,
            };
            self.keep(call, heap);
        }
        answer
    }
}

/// How a replay ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Replayed {
    /// Every call went to the device, or the device stopped the run as it stops a walk.
    Done,
    /// The cancel flag was set.
    Cancelled,
    /// S1-233 P2 (R): a closed page's served call met a gate it cannot decide, or a refusal: the
    /// call is rendered again without jumps and with the converter.
    Redo,
}

/// Replay `calls` to `device` in order, each state and drawing bound to the page's `resources`
/// (the device reads none of an event's resources: `design.md`, P4 audit (iv)). The answers of
/// the queries are compared with the recorded ones in debug builds; the walk took the recorded
/// ones, and the replay follows the walk.
///
/// S1-233 (I): a skippable unit whose box misses the window is skipped (`whole` false): its
/// operators and its paint reach the device as recorded, the paint's path sites served by the
/// put's outside records (the shortcut, without the device path).
///
/// S1-238 (Q): the device takes a state bound once for the calls that share it; an operator whose
/// state it does not read comes without one ([`Device::operator_stateless`]).
///
/// S1-233 P2: on a closed page with `jumps` (the caller took the converter off), every paint takes
/// its colour outcomes from the record, and the jumpable units whose box misses the window are
/// not visited: between two visited calls their run enters the device as one effect
/// ([`Device::jump`]).
pub(crate) fn replay<'r>(
    calls: &'r Calls,
    device: &mut Device<'_>,
    resources: &Resources<'r>,
    cancel: &ifpdf_host::Cancel,
    whole: bool,
    jumps: bool,
) -> Replayed {
    let mut local = Local::default();
    // S1-233 P3A (A): the whole clip areas of the put.
    if let Some(areas) = calls.areas.as_ref().filter(|_| !whole) {
        let (paired, nodes) = Local::paired();
        local = paired;
        device.serve_areas(nodes, Arc::clone(areas));
    }
    // The bound state of the last kept state, shared by the calls that share it; dropped with a
    // death, as it holds the replay's nodes.
    let mut bound: Bound<'r> = None;
    let mut deaths = calls.deaths.iter().peekable();
    let mut repairs = calls.repairs.iter().peekable();
    let mut skip = 0usize;
    let mut ended = Replayed::Done;
    // S1-233 (I): the window units are skipped outside, the next unit, the skipped unit in hand
    // (its last call) and the shortcuts before its paint.
    let window = if whole { None } else { device.skip_window() };
    let closed = (calls.closed.as_deref()).filter(|closed| jumps && closed.end.is_some());
    let parts = match (closed, window) {
        (Some(closed), Some((rows, cols))) => Some(closed.parts(&calls.units, rows, cols)),
        _ => None,
    };
    let (mut part, mut next) = (0usize, 0u32);
    let mut units = calls.units.iter().peekable();
    let mut skipping: Option<&Unit> = None;
    let mut visited = 0usize;
    let mut at = 0usize;
    while at < calls.calls.len() {
        if let (Some(parts), Some(closed)) = (&parts, closed) {
            while parts.get(part).is_some_and(|p| p.end <= at) {
                part += 1;
            }
            let Some(here) = parts.get(part) else {
                break;
            };
            if at <= here.start {
                let moved = at < here.start;
                at = here.start;
                if skip > 0 {
                    next = next.max(here.first);
                } else if here.first > next {
                    let dying = (&mut deaths, &mut local, &mut bound);
                    if !closed.jump(calls, device, (next, here.first), at, dying) {
                        return Replayed::Redo;
                    }
                    next = here.first;
                }
                if let Some(k) = here.unit {
                    next = k + 1;
                }
                if moved {
                    let from = calls.units.partition_point(|unit| unit.end < at);
                    units = calls.units.get(from..).unwrap_or(&[]).iter().peekable();
                    skipping = None;
                }
            }
        }
        let here = at;
        at += 1;
        let Some(call) = calls.calls.get(here) else {
            break;
        };
        visited += 1;
        if visited.is_multiple_of(CANCEL_POLL) && cancel.is_cancelled() {
            ended = Replayed::Cancelled;
            break;
        }
        while let Some((_, dead)) = deaths.next_if(|(when, _)| *when <= here) {
            bound = None;
            local.drop_node(*dead);
        }
        // Those of a region the device skips here fall with its calls.
        while let Some((_, record)) = repairs.next_if(|(when, _)| *when <= here) {
            if skip == 0 {
                device.repaired(record.clone());
            }
        }
        // A region the device skips here while the walk ran it: its calls do not reach the
        // device, as the walk would not have made them.
        if skip > 0 {
            match call {
                Call::Enter { .. } => skip += 1,
                Call::Leave { scope } => {
                    skip -= 1;
                    if skip == 0 {
                        local.with_scope(scope, |scope| device.leave(scope));
                        // The jumpable units inside the region are passed without their sums.
                        if let Some(parts) = &parts
                            && let Some(here) = parts.get(part)
                        {
                            next = next.max(here.first);
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        if let Some((rows, cols)) = window {
            if skipping.is_some_and(|unit| unit.end < here) {
                skipping = None;
            }
            while units.next_if(|unit| unit.end < here).is_some() {}
            if skipping.is_none()
                && let Some(unit) = units.peek()
                && unit.start == here
                && crate::device::box_misses((unit.rows, unit.cols), rows, cols)
            {
                skipping = Some(unit);
            }
        }
        let flow = match call {
            Call::Quiet => device.operator_stateless(None),
            Call::Named(name) => device.operator_stateless(Some(*name)),
            Call::Operator { op, state, flow } => {
                let state = lend(&mut bound, state, resources, &mut local);
                let answer = device.operator(&op.operator(state));
                debug_assert!(
                    answer == *flow || answer == Flow::Stop,
                    "operator {answer:?}"
                );
                answer
            }
            Call::Paint {
                paint,
                state,
                flow,
                sites,
                colors,
            } => {
                let state = lend(&mut bound, state, resources, &mut local);
                device.plan_sites(sites.as_ref());
                if closed.is_some() {
                    device.plan_colors(colors.as_ref());
                }
                let before = device.shortcuts_now();
                let answer = device.paint(&paint.paint(state, resources));
                device.plan_sites(None);
                device.plan_colors(None);
                debug_assert!(answer == *flow || answer == Flow::Stop, "paint {answer:?}");
                // Skipped where every site took the put's answer.
                let served = device.shortcuts_now() - before;
                if skipping.is_some()
                    && sites
                        .as_ref()
                        .is_some_and(|sites| served == sites.len() as u64)
                {
                    device.unit_skipped();
                }
                answer
            }
            Call::Enter { scope, flow } => {
                let answer = local.with_scope(scope, |scope| device.enter(scope));
                debug_assert!(answer == *flow || answer == Flow::Stop, "enter {answer:?}");
                if answer == Flow::Skip && *flow != Flow::Skip {
                    skip = 1;
                }
                answer
            }
            Call::Leave { scope } => {
                local.with_scope(scope, |scope| device.leave(scope));
                Flow::Continue
            }
            Call::Width {
                font,
                code,
                hidden,
                answer,
            } => {
                let now = device.width(font, *code, *hidden);
                debug_assert_eq!(now.map(f64::to_bits), answer.map(f64::to_bits));
                Flow::Continue
            }
            Call::FontMatrix { font, answer } => {
                let now = device.font_matrix(font);
                debug_assert_eq!(bits(now), bits(*answer));
                Flow::Continue
            }
            Call::SubstituteType1 { font, answer } => {
                let now = device.substitute_type1(font);
                debug_assert_eq!(bits(now), bits(*answer));
                Flow::Continue
            }
            Call::CidMatrix { font, code, answer } => {
                let now = device.cid_matrix(font, *code);
                debug_assert_eq!(bits(now), bits(*answer));
                Flow::Continue
            }
            Call::Tiles { tiling, answer } => {
                let now = device.tiles(&tiling.tiling());
                debug_assert_eq!(now, *answer);
                Flow::Continue
            }
            Call::TilesAgain { answer } => {
                let now = device.tiles_again();
                debug_assert_eq!(now, *answer);
                Flow::Continue
            }
            Call::Tile { index, answer } => {
                let now = device.tile(*index);
                debug_assert_eq!(now, *answer);
                Flow::Continue
            }
            Call::Marked {
                font,
                glyphs,
                answer,
            } => {
                let now = device.marked(font, glyphs);
                debug_assert_eq!(bits(now), bits(*answer));
                Flow::Continue
            }
        };
        // The device stopped the run (an error): the walk would have ended here. A closed page's
        // served call holds the converter's state of no call: it is rendered again.
        if flow == Flow::Stop {
            if closed.is_some() {
                return Replayed::Redo;
            }
            break;
        }
        // The debug check of S1-233 (I): class (1) of S after a skipped unit is the put's.
        #[cfg(debug_assertions)]
        if let Some(unit) = skipping.filter(|unit| unit.end == here) {
            debug_assert_eq!(device.class_one(), unit.after, "class (1) of S");
        }
    }
    // The run of jumped units after the last visited call.
    if let (Some(closed), Some(_), Replayed::Done) = (closed, &parts, ended)
        && skip == 0
    {
        let last = closed.jumps.len() as u32;
        let until = calls.calls.len().saturating_sub(1);
        let dying = (&mut deaths, &mut local, &mut bound);
        if next < last && !closed.jump(calls, device, (next, last), until, dying) {
            return Replayed::Redo;
        }
    }
    if matches!(ended, Replayed::Done) {
        for (_, record) in repairs {
            device.repaired(record.clone());
        }
    }
    // The nodes alive at the end die with the replay, as the walk's die with the walk.
    drop(bound);
    drop(local);
    ended
}

/// S1-233 P2 (R): the jumpable units' effects are joined per block of this many units in the
/// tree of [`Closed`].
const BLOCK: u32 = 32;

/// S1-233 P2 (X): the coarsest cell level: a cell of 256 · 2^23 pixels holds every box.
const LEVELS: u32 = 24;

/// What a closed page's served call jumps by (brief S1-233 P2 (J), (R), (X)): its jumpable units,
/// the calls outside them, the tree of the units' effects and the cells.
pub(crate) struct Closed {
    /// The jumpable units, indices of [`Calls::units`] in order.
    jumps: Vec<u32>,
    /// The calls outside jumpable units: `start..end` and the jumpable units before them.
    fixed: Vec<(u32, u32, u32)>,
    /// The effects of the blocks of [`BLOCK`] units: a tree of `2 · size` nodes, node `i` the join
    /// of nodes `2i` and `2i + 1`, the blocks from `size`.
    tree: Vec<Agg>,
    size: usize,
    /// The cells: the levels that hold units, the cells' keys in order with the start of each
    /// one's units in `members` (one more start at the end).
    /// Each level with the rows and columns its units' boxes span: a window's cells there are
    /// taken inside them.
    levels: Vec<(u32, UnitBox)>,
    keys: Vec<u64>,
    starts: Vec<u32>,
    members: Vec<u32>,
    /// The put's final colour values (brief S1-233 P2 (C)); a page without them is served as open.
    end: Option<ColorEnd>,
    bytes: u64,
}

/// One part of a closed page's served call: the calls `start..end`, the jumpable units before
/// them, and the unit's index where the part is a jumpable unit meeting the window.
struct Part {
    start: usize,
    end: usize,
    first: u32,
    unit: Option<u32>,
}

/// The key of a cell: its level, row and column.
fn cell_key(level: u32, row: i64, col: i64) -> u64 {
    let at = |v: i64| (v + (1 << 24)).clamp(0, (1 << 25) - 1) as u64;
    (u64::from(level) << 50) | (at(row) << 25) | at(col)
}

/// The row and column of a cell's key.
fn cell_of(key: u64) -> (i64, i64) {
    let at = |v: u64| (v & ((1 << 25) - 1)) as i64 - (1 << 24);
    (at(key >> 25), at(key))
}

/// The cells of a span `(a, z)` at a cell size `size`.
fn cells(span: (i32, i32), size: i64) -> std::ops::RangeInclusive<i64> {
    i64::from(span.0).div_euclid(size)..=i64::from(span.1.max(span.0)).div_euclid(size)
}

/// The number of cells of a span at a cell size.
fn cell_count(span: (i32, i32), size: i64) -> i64 {
    let cells = cells(span, size);
    cells.end() - cells.start() + 1
}

/// The span `a` inside `b`, `None` where they do not meet.
fn inside(a: (i32, i32), b: (i32, i32)) -> Option<(i32, i32)> {
    let span = (a.0.max(b.0), a.1.min(b.1));
    (span.0 <= span.1).then_some(span)
}

/// A text paint of a font that is not Type 3 (S1-233 P3 (J)).
fn text_of(kind: &PaintKindOwned) -> bool {
    matches!(kind, PaintKindOwned::Text { font, .. }
        if font.type3.is_none() && font.kind != ifpdf_content::FontKind::Type3)
}

/// The record's paint call of `unit`, with its sites and whether it fills.
fn paint_of<'c>(calls: &'c [Call], unit: &Unit) -> Option<(usize, &'c [Site], bool)> {
    (unit.start..=unit.end)
        .rev()
        .find_map(|at| match calls.get(at)? {
            Call::Paint { paint, sites, .. } => Some((
                at,
                sites.as_deref().unwrap_or(&[]),
                // A fill and a text paint are recognizer events.
                matches!(
                    paint.kind,
                    PaintKindOwned::Path { fill: Some(_), .. } | PaintKindOwned::Text { .. }
                ),
            )),
            _ => None,
        })
}

impl Closed {
    fn new(calls: &[Call], units: &[Unit]) -> Closed {
        let mut jumps = Vec::new();
        // The units' effects joined per block ([`BLOCK`]).
        let mut joined: Vec<Agg> = Vec::new();
        for (i, unit) in units.iter().enumerate() {
            let k = jumps.len() as u32;
            if let (true, Some((_, sites, fill))) = (unit.jump, paint_of(calls, unit))
                && let Some(agg) = Agg::unit(sites, fill, k)
            {
                jumps.push(i as u32);
                match joined.last_mut() {
                    Some(run) if !k.is_multiple_of(BLOCK) => run.add(&agg),
                    _ => joined.push(agg),
                }
            }
        }
        let mut fixed = Vec::new();
        let mut from = 0usize;
        for (k, unit) in Closed::units_of(&jumps, units).enumerate() {
            if unit.start > from {
                fixed.push((from as u32, unit.start as u32, k as u32));
            }
            from = unit.end + 1;
        }
        if from < calls.len() {
            fixed.push((from as u32, calls.len() as u32, jumps.len() as u32));
        }
        let size = joined.len().next_power_of_two();
        let mut tree = vec![Agg::default(); 2 * size];
        for (slot, run) in (tree.iter_mut().skip(size)).zip(joined) {
            *slot = run;
        }
        for i in (1..size).rev() {
            let join = match (tree.get(2 * i), tree.get(2 * i + 1)) {
                (Some(a), Some(b)) => a.then(b),
                _ => Agg::default(),
            };
            if let Some(slot) = tree.get_mut(i) {
                *slot = join;
            }
        }
        // (X): each unit in the cells its box touches at the least level where they are at
        // most 2 × 2.
        let mut pairs = Vec::with_capacity(2 * jumps.len());
        let mut spans: Vec<Option<UnitBox>> = vec![None; LEVELS as usize];
        for (k, unit) in Closed::units_of(&jumps, units).enumerate() {
            let level = (0..LEVELS)
                .find(|&level| {
                    let size = 256i64 << level;
                    cell_count(unit.rows, size) <= 2 && cell_count(unit.cols, size) <= 2
                })
                .unwrap_or(LEVELS - 1);
            if let Some(span) = spans.get_mut(level as usize) {
                *span = Some(match *span {
                    None => (unit.rows, unit.cols),
                    Some((r, c)) => (
                        (r.0.min(unit.rows.0), r.1.max(unit.rows.1)),
                        (c.0.min(unit.cols.0), c.1.max(unit.cols.1)),
                    ),
                });
            }
            let size = 256i64 << level;
            for row in cells(unit.rows, size) {
                for col in cells(unit.cols, size) {
                    pairs.push((cell_key(level, row, col), k as u32));
                }
            }
        }
        pairs.sort_unstable();
        let levels: Vec<(u32, UnitBox)> = (spans.into_iter().enumerate())
            .filter_map(|(level, span)| Some((level as u32, span?)))
            .collect();
        let (mut keys, mut starts, mut members) = (Vec::new(), Vec::new(), Vec::new());
        for (key, k) in pairs {
            if keys.last() != Some(&key) {
                keys.push(key);
                starts.push(members.len() as u32);
            }
            members.push(k);
        }
        starts.push(members.len() as u32);
        let bytes = block_vec(&jumps)
            .saturating_add(block_vec(&fixed))
            .saturating_add(block_vec(&tree))
            .saturating_add(block_vec(&levels))
            .saturating_add(block_vec(&keys))
            .saturating_add(block_vec(&starts))
            .saturating_add(block_vec(&members))
            .saturating_add(block(size_of::<Closed>() as u64));
        Closed {
            jumps,
            fixed,
            tree,
            size,
            levels,
            keys,
            starts,
            members,
            end: None,
            bytes,
        }
    }

    /// The parts a served call visits for the window's `rows` and `cols`: the calls outside
    /// jumpable units and the jumpable units of the cells touching the window whose box meets it,
    /// in recorded order (brief S1-233 P2 (X), 'The served replay of a closed page').
    fn parts(&self, units: &[Unit], rows: (i32, i32), cols: (i32, i32)) -> Vec<Part> {
        let mut meet = Vec::new();
        for &(level, (spans_rows, spans_cols)) in &self.levels {
            let Some((rows, cols)) = inside(rows, spans_rows).zip(inside(cols, spans_cols)) else {
                continue;
            };
            let size = 256i64 << level;
            let mut take = |at: usize| {
                if let (Some(&a), Some(&z)) = (self.starts.get(at), self.starts.get(at + 1)) {
                    let members = self.members.get(a as usize..z as usize);
                    meet.extend_from_slice(members.unwrap_or(&[]));
                }
            };
            let first = (self.keys).partition_point(|&key| key >> 50 < u64::from(level));
            let last = (self.keys).partition_point(|&key| key >> 50 <= u64::from(level));
            let count = cell_count(rows, size) * cell_count(cols, size);
            let (rows, cols) = (cells(rows, size), cells(cols, size));
            // A window at the page's edge is unbounded on that side and reaches the level's
            // farthest box: beyond the number of the level's keys its cells are found among them.
            if count > (last - first) as i64 {
                for (at, &key) in (self.keys.iter().enumerate()).take(last).skip(first) {
                    let (row, col) = cell_of(key);
                    if rows.contains(&row) && cols.contains(&col) {
                        take(at);
                    }
                }
                continue;
            }
            for row in rows {
                for col in cols.clone() {
                    if let Ok(at) = self.keys.binary_search(&cell_key(level, row, col)) {
                        take(at);
                    }
                }
            }
        }
        meet.sort_unstable();
        meet.dedup();
        meet.retain(|&k| {
            self.unit(units, k)
                .is_some_and(|unit| !crate::device::box_misses((unit.rows, unit.cols), rows, cols))
        });
        let mut parts = Vec::with_capacity(self.fixed.len() + meet.len());
        let mut meet = meet.into_iter().peekable();
        for &(start, end, first) in &self.fixed {
            while let Some(k) = meet.next_if(|&k| k < first) {
                let Some(unit) = self.unit(units, k) else {
                    continue;
                };
                parts.push(Part {
                    start: unit.start,
                    end: unit.end + 1,
                    first: k,
                    unit: Some(k),
                });
            }
            parts.push(Part {
                start: start as usize,
                end: end as usize,
                first,
                unit: None,
            });
        }
        for k in meet {
            let Some(unit) = self.unit(units, k) else {
                continue;
            };
            parts.push(Part {
                start: unit.start,
                end: unit.end + 1,
                first: k,
                unit: Some(k),
            });
        }
        parts
    }

    /// The units of `units` the indices `jumps` name, in order.
    fn units_of<'u>(jumps: &'u [u32], units: &'u [Unit]) -> impl Iterator<Item = &'u Unit> {
        jumps.iter().filter_map(|&i| units.get(i as usize))
    }

    /// Jumpable unit `k`.
    fn unit<'u>(&self, units: &'u [Unit], k: u32) -> Option<&'u Unit> {
        units.get(*self.jumps.get(k as usize)? as usize)
    }

    /// The effect of jumpable unit `k`.
    fn agg(&self, calls: &Calls, k: u32) -> Agg {
        self.unit(&calls.units, k)
            .and_then(|unit| paint_of(&calls.calls, unit))
            .and_then(|(_, sites, fill)| Agg::unit(sites, fill, k))
            .unwrap_or_default()
    }

    /// The joined effect of the jumpable units `a..b`: the blocks inside from the tree, the
    /// units at the edges one by one.
    fn fold(&self, calls: &Calls, a: u32, b: u32) -> Agg {
        let units = |range: std::ops::Range<u32>| {
            range.fold(Agg::default(), |run, k| run.then(&self.agg(calls, k)))
        };
        let (first, last) = (a.div_ceil(BLOCK), b / BLOCK);
        if first >= last {
            return units(a..b);
        }
        let (mut l, mut r) = (first as usize + self.size, last as usize + self.size);
        let (mut left, mut right) = (Agg::default(), Agg::default());
        while l < r {
            if l & 1 == 1 {
                left = left.then(self.tree.get(l).unwrap_or(&Agg::default()));
                l += 1;
            }
            if r & 1 == 1 {
                r -= 1;
                right = (self.tree.get(r).copied().unwrap_or_default()).then(&right);
            }
            l >>= 1;
            r >>= 1;
        }
        units(a..first * BLOCK)
            .then(&left.then(&right))
            .then(&units(last * BLOCK..b))
    }

    /// The jumpable units `a..b` into the device, split where a death of the record before
    /// `until` falls between their paints (a node's life is read by the device's memory).
    fn jump<'r>(
        &self,
        calls: &Calls,
        device: &mut Device<'_>,
        (mut a, b): (u32, u32),
        until: usize,
        dying: (&mut DeathIter<'_>, &mut Local, &mut Bound<'r>),
    ) -> bool {
        let (deaths, local, bound) = dying;
        let paint = |k: u32| {
            self.unit(&calls.units, k).map_or(usize::MAX, |unit| {
                paint_of(&calls.calls, unit).map_or(unit.end, |(at, ..)| at)
            })
        };
        while let Some(&&(when, dead)) = deaths.peek()
            && when <= until
        {
            // The paints grow with the units: the first unit whose paint is at or after the
            // death, by bisection.
            let (mut split, mut hi) = (a, b);
            while split < hi {
                let mid = split + (hi - split) / 2;
                if paint(mid) < when {
                    split = mid + 1;
                } else {
                    hi = mid;
                }
            }
            if split > a && !self.run(calls, device, a, split) {
                return false;
            }
            a = split;
            deaths.next();
            *bound = None;
            local.drop_node(dead);
        }
        b <= a || self.run(calls, device, a, b)
    }

    /// One run without deaths.
    fn run(&self, calls: &Calls, device: &mut Device<'_>, a: u32, b: u32) -> bool {
        let run = self.fold(calls, a, b);
        let gradient = run.last_stroke().and_then(|k| {
            let unit = self.unit(&calls.units, k)?;
            paint_of(&calls.calls, unit).and_then(|(_, sites, _)| stroke_gradient(sites))
        });
        device.jump(&run, gradient, u64::from(b - a))
    }
}

type DeathIter<'a> = std::iter::Peekable<std::slice::Iter<'a, (usize, Dead)>>;
type Bound<'r> = Option<(*const GStateOwned, GState<'r>)>;

/// The state the device takes for the kept state `owned`, with the replay's nodes: the last one
/// bound where the call before shared it.
fn lend<'b, 'r>(
    bound: &'b mut Bound<'r>,
    owned: &'r Arc<GStateOwned>,
    resources: &Resources<'r>,
    local: &mut Local,
) -> &'b GState<'r> {
    let at = Arc::as_ptr(owned);
    if !matches!(bound, Some((last, _)) if std::ptr::eq(*last, at)) {
        *bound = None;
    }
    let (_, state) = bound.get_or_insert_with(|| {
        let mut state = owned.bind(resources);
        local.state(&mut state, owned);
        (at, state)
    });
    state
}

/// The replay's own clip nodes and soft masks, by the address of the record's copy: one holder
/// each until its death, as the walk's states held the walk's.
#[derive(Default)]
struct Local {
    clips: HashMap<usize, Arc<Clip>>,
    masks: HashMap<usize, Arc<SoftMask>>,
    /// S1-233 P3A (A): the clip nodes of `clips` with their record copies, for the device.
    nodes: Option<Nodes>,
}

impl Drop for Local {
    fn drop(&mut self) {
        if let Some(nodes) = &self.nodes {
            nodes.clear();
        }
    }
}

impl Local {
    /// Nodes of its own that the device can pair with the record's.
    fn paired() -> (Local, Nodes) {
        let nodes = Nodes::default();
        let mut local = Local::default();
        local.nodes = Some(nodes.clone());
        (local, nodes)
    }

    fn drop_node(&mut self, dead: Dead) {
        match dead {
            Dead::Clip(at) => {
                let node = self.clips.remove(&at);
                if let (Some(nodes), Some(node)) = (&self.nodes, &node) {
                    nodes.forget(node);
                }
            }
            Dead::Mask(at) => drop(self.masks.remove(&at)),
        }
    }

    /// The replay's node for the record's copy `copy`, its chain made up to the first node made
    /// already.
    fn clip(&mut self, copy: &Arc<Clip>) -> Arc<Clip> {
        let mut chain = Vec::new();
        let mut current = copy;
        let mut top = loop {
            if let Some(node) = self.clips.get(&address(current)) {
                break Some(Arc::clone(node));
            }
            chain.push(current);
            match current.parent() {
                Some(parent) => current = parent,
                None => break None,
            }
        };
        while let Some(copy) = chain.pop() {
            let node = Arc::new(copy_clip(copy, top.take()));
            if let Some(nodes) = &self.nodes {
                nodes.pair(&node, copy);
            }
            self.clips.insert(address(copy), Arc::clone(&node));
            top = Some(node);
        }
        top.unwrap_or_else(|| Arc::new(Clip::Page))
    }

    fn mask(&mut self, copy: &Arc<SoftMask>) -> Arc<SoftMask> {
        Arc::clone(
            self.masks
                .entry(address(copy))
                .or_insert_with(|| Arc::new((**copy).clone())),
        )
    }

    /// The bound state with the replay's nodes in place of the record's copies.
    fn state(&mut self, state: &mut GState<'_>, owned: &GStateOwned) {
        state.clip = self.clip(&owned.clip);
        state.soft_mask = owned.soft_mask.as_ref().map(|mask| self.mask(mask));
        for (color, from) in [
            (&mut state.fill, &owned.fill),
            (&mut state.stroke, &owned.stroke),
        ] {
            if let (Some(pattern), Some(from)) = (color.pattern.as_mut(), from.pattern.as_ref())
                && let Some(pattern) = Arc::get_mut(pattern)
                && let Some(start) = Arc::get_mut(&mut pattern.start)
            {
                self.state(start, &from.start);
            }
        }
    }

    /// `f` on the region with the replay's nodes in place of the record's copies.
    fn with_scope<R>(&mut self, scope: &ScopeOwned, f: impl FnOnce(&Scope<'_>) -> R) -> R {
        match scope {
            ScopeOwned::SoftMask {
                mask,
                matrix,
                bbox,
                clip,
                group,
            } => {
                let mask = self.mask(mask);
                let clip = self.clip(clip);
                f(&Scope::SoftMask {
                    mask: &mask,
                    matrix: *matrix,
                    bbox: *bbox,
                    clip: &clip,
                    group: group.as_ref(),
                })
            }
            ScopeOwned::Form {
                form,
                matrix,
                bbox,
                group,
                caller,
            } => {
                let mut caller = caller.clone();
                caller.soft_mask = caller.soft_mask.as_ref().map(|mask| self.mask(mask));
                f(&Scope::Form {
                    form,
                    matrix: *matrix,
                    bbox: *bbox,
                    group: group.as_ref(),
                    caller: &caller,
                })
            }
            other => f(&other.scope()),
        }
    }
}

/// The bits of an answer of floats, for an exact comparison.
fn bits<T: Copy + IntoIterator>(answer: Option<T>) -> Option<Vec<u64>>
where
    T::Item: Into<f64>,
{
    answer.map(|values| {
        values
            .into_iter()
            .map(|value| value.into().to_bits())
            .collect()
    })
}

/// Two states the device cannot tell apart, but for their clip and soft mask (the record holds
/// copies of those; the caller compares them through its maps): every field it reads equal, the
/// shared parts the same `Arc`s. A colour with a pattern is never shared (its pattern is a new
/// `Arc` in each owned form).
fn same_state(owned: &GStateOwned, state: &GState<'_>) -> bool {
    owned.ctm == state.ctm
        && owned.base == state.base
        && same_color(&owned.fill, &state.fill)
        && same_color(&owned.stroke, &state.stroke)
        && owned.line.width.to_bits() == state.line.width.to_bits()
        && owned.line.cap == state.line.cap
        && owned.line.join == state.line.join
        && owned.line.miter.to_bits() == state.line.miter.to_bits()
        && Arc::ptr_eq(&owned.line.dash, &state.line.dash)
        && owned.intent == state.intent
        && owned.black_point == state.black_point
        && owned.flatness.to_bits() == state.flatness.to_bits()
        && owned.smoothness.map(f64::to_bits) == state.smoothness.map(f64::to_bits)
        && owned.stroke_adjust == state.stroke_adjust
        && owned.overprint == state.overprint
        && Arc::ptr_eq(&owned.blend, &state.blend)
        && owned.alpha == state.alpha
        && owned.text_knockout == state.text_knockout
        && Arc::ptr_eq(&owned.device, &state.device)
        && same_text(&owned.text, &state.text)
}

fn same_color(owned: &ColorOwned, color: &Color<'_>) -> bool {
    owned.pattern.is_none()
        && color.pattern.is_none()
        && Arc::ptr_eq(&owned.space, &color.space)
        && Arc::ptr_eq(&owned.components, &color.components)
        && owned.set_by == color.set_by
}

fn same_text(a: &ifpdf_content::TextState, b: &ifpdf_content::TextState) -> bool {
    let font = match (&a.font, &b.font) {
        (None, None) => true,
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        _ => false,
    };
    font && a.size.to_bits() == b.size.to_bits()
        && a.char_spacing.to_bits() == b.char_spacing.to_bits()
        && a.word_spacing.to_bits() == b.word_spacing.to_bits()
        && a.scale.to_bits() == b.scale.to_bits()
        && a.leading.to_bits() == b.leading.to_bits()
        && a.rise.to_bits() == b.rise.to_bits()
        && a.render == b.render
        && a.matrix == b.matrix
        && a.line == b.line
        && a.known == b.known
        && a.gs == b.gs
}

/// The allocator's blocks of a kept state beyond its shared `Arc`s (brief S1-234 P1, D3): the
/// state's `Arc` and its patterns' owned forms with their start states.
fn state_bytes(state: &GStateOwned) -> u64 {
    let pattern = |color: &ColorOwned| {
        color.pattern.as_ref().map_or(0, |pattern| {
            arc_block::<ifpdf_content::PatternOwned>() + state_bytes(&pattern.start)
        })
    };
    arc_block::<GStateOwned>() + pattern(&state.fill) + pattern(&state.stroke)
}

/// The allocator's blocks of a kept state's colours (brief S1-234 P1, D3): each colour's space
/// and components, unless the previous kept state `last` holds the same ones.
fn colour_blocks(state: &GStateOwned, last: Option<&GStateOwned>) -> u64 {
    let colour = |c: &ColorOwned, l: Option<&ColorOwned>| {
        let space = match l {
            Some(l) if Arc::ptr_eq(&l.space, &c.space) => 0,
            _ => arc_block::<ifpdf_content::ColorSpace>(),
        };
        let components = match l {
            Some(l) if Arc::ptr_eq(&l.components, &c.components) => 0,
            _ => crate::kept::arc_slice_block::<f64>(c.components.len()),
        };
        space + components
    };
    colour(&state.fill, last.map(|l| &l.fill)) + colour(&state.stroke, last.map(|l| &l.stroke))
}

/// The allocator's blocks an owned operand owns beyond its own slot (brief S1-234 P1, D3).
fn object_bytes(object: &Object) -> u64 {
    match object {
        Object::Str(bytes) => block(bytes.len() as u64),
        Object::Array(items) => {
            block_of::<Object>(items.len()) + items.iter().map(object_bytes).sum::<u64>()
        }
        Object::Dict(dict) => {
            let entry = size_of::<ifpdf_model::Name>() as u64 + 4 + size_of::<Object>() as u64;
            block(entry.saturating_mul(dict.iter().count() as u64))
                + dict
                    .iter()
                    .map(|(_, value)| object_bytes(value))
                    .sum::<u64>()
        }
        _ => 0,
    }
}

/// The allocator's blocks of an owned drawing beyond its shared `Arc`s (brief S1-234 P1, D3).
fn paint_bytes(paint: &PaintOwned) -> u64 {
    let spans = block_vec(&paint.spans);
    let kind = match &paint.kind {
        PaintKindOwned::Path { path, .. } => block_vec(&path.segments),
        PaintKindOwned::Text { glyphs, .. } => block_vec(glyphs),
        PaintKindOwned::Image(image) => {
            let inline = match &image.dict {
                ifpdf_content::Src::Inline(object) => {
                    block(size_of::<Object>() as u64) + object_bytes(object)
                }
                ifpdf_content::Src::Value(_) => 0,
            };
            block(size_of::<ifpdf_content::Image>() as u64) + inline
        }
        PaintKindOwned::Shading { .. } => block(size_of::<ifpdf_content::ColorSpace>() as u64),
    };
    spans + kind
}
