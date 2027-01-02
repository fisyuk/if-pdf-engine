//! The prepared page: every call the interpreter made to the device in a fresh render of a
//! window at one level, in order, with its arguments and answers as an owned copy, so that a
//! later window of that level replays them without the content walk. The calls depend on the
//! resolution (the gs matrix chain, the glyph chain, the tiles a cell runs for); everything the
//! device derives is recomputed at replay.

use std::collections::{HashMap, HashSet};
use std::mem::size_of;
use std::sync::Arc;

use ifpdf_content::{
    Clip, Color, ColorOwned, ColorSpace, Flow, Font, GState, GStateOwned, Glyph, Lookup, Operator,
    OperatorOwned, Paint, PaintKindOwned, PaintOwned, Pos, Scope, ScopeOwned, Sink, SoftMask, Tile,
    Tiling, TilingOwned,
};
use ifpdf_model::{Name, Object, Omitted, Repaired, Resources};

use crate::device::{AreaRecord, CullFacts, Device, Nodes, OpKind, OpName, Run, Site, site_bytes};
use crate::kept::Charge;
use crate::kept::{arc_block, block, block_of, vec_block as block_vec};
use crate::live::Live;

/// The bytes a recording asks its store for at a time.
const CHUNK: u64 = 1 << 20;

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
    /// An operator the device reads the name of.
    Named(OpName),
    /// An operator the device reads nothing of, and the quiet ones right after it.
    Quiet,
    Paint {
        paint: Box<PaintOwned>,
        state: Arc<GStateOwned>,
        flow: Flow,
        /// The drawing's path sites with their outside work.
        sites: Option<Arc<[Site]>>,
    },
    Enter {
        scope: Box<ScopeOwned>,
        flow: Flow,
        /// The place of the operator before it, that of a record born at the scope
        /// (`Device::scope_record`): a replay passes operators and tells the others without one.
        at: Option<Pos>,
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
    /// `next`: the tiles of the next area of the show ([`Device::tiles_next`]), not more of the one
    /// before.
    TilesAgain {
        answer: Option<usize>,
        next: bool,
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

/// Calls a replay may pass without visiting them: `first..=last`, which end with a paint the
/// window cull can answer by its box alone and that paint's operator. Every other call of it
/// changes nothing a later one reads but the compositor's `q` depth.
#[derive(Clone, Copy)]
struct Span {
    /// The paint's box and what stays of it where a window culls it.
    facts: CullFacts,
    first: u32,
    last: u32,
    /// The least `q` depth inside the span and the depth after it, from the depth before it.
    low: i8,
    net: i8,
}

/// What came of the last paint of a recording until the operator after it.
#[derive(Clone, Copy)]
enum Painted {
    /// Its operator came, or there was none.
    Done,
    /// The paint of the span in hand.
    Span(CullFacts),
    /// A replay visits the next operator: it follows a paint the cull does not answer, or a scope.
    Visit,
}

/// The spans of a recording and the one in hand.
struct Spans {
    list: Vec<Span>,
    /// The first call of the span in hand.
    first: usize,
    /// The compositor's `q` depth before the span in hand and the least one inside it.
    base: usize,
    low: usize,
    painted: Painted,
    /// The colourants an earlier `cs` or `CS` of the recording named: one that names no other
    /// registers nothing ([`ifpdf_color::Converter::register`]). The converter of the put is not
    /// asked: an image drawn there registers colourants too, and a served window may cull it.
    named: HashSet<Name>,
}

impl Spans {
    fn new(depth: usize) -> Spans {
        Spans {
            list: Vec::new(),
            first: 0,
            base: depth,
            low: depth,
            painted: Painted::Done,
            named: HashSet::new(),
        }
    }

    /// The next span starts at the call `next`, with `depth` `q` open.
    fn start(&mut self, next: usize, depth: usize) {
        self.first = next;
        self.base = depth;
        self.low = depth;
    }

    /// The call before `next` is a paint: with `facts` it is the paint of the span in hand. Two
    /// paints of one operator make no span.
    fn paint(&mut self, facts: Option<CullFacts>) {
        self.painted = match (self.painted, facts) {
            (Painted::Done, Some(facts)) => Painted::Span(facts),
            _ => Painted::Visit,
        };
    }

    /// The call before `next` is an operator that leaves `depth` `q` open; `pure`: it changes
    /// nothing else a later call reads; `own`: a paint may end with it.
    fn operator(&mut self, next: usize, depth: usize, pure: bool, own: bool) {
        self.low = self.low.min(depth);
        match std::mem::replace(&mut self.painted, Painted::Done) {
            Painted::Done if pure => return,
            Painted::Span(facts) if own => {
                let from = |depth: usize| i8::try_from(depth as i64 - self.base as i64).ok();
                let at = |call: usize| u32::try_from(call).ok();
                if let (Some(first), Some(last), Some(low), Some(net)) = (
                    at(self.first),
                    next.checked_sub(1).and_then(at),
                    from(self.low),
                    from(depth),
                ) {
                    self.list.push(Span {
                        facts,
                        first,
                        last,
                        low,
                        net,
                    });
                }
            }
            _ => {}
        }
        self.start(next, depth);
    }

    /// Whether every colourant `space` names was named before; from now on they are.
    fn names(&mut self, space: &ColorSpace) -> bool {
        match space {
            ColorSpace::Indexed { base, .. } => self.names(base),
            ColorSpace::Pattern { base: Some(base) } => self.names(base),
            ColorSpace::Separation { name, .. } => !self.named.insert(name.clone()),
            ColorSpace::DeviceN {
                names, colorants, ..
            } => {
                let before = self.named.len();
                self.named.extend(colorants.iter().chain(names).cloned());
                self.named.len() == before
            }
            _ => true,
        }
    }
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
    /// The same of the objects the walk left out: those of its content and of the runs that only
    /// take records. What a paint leaves out itself is born again by its device.
    omits: Vec<(usize, Omitted)>,
    /// The notes of the paints of the runs that only take records, which a replay does not make,
    /// each with the call it came before.
    notes: Vec<(usize, RunNotes)>,
    /// The spans in the order of their calls.
    spans: Vec<Span>,
    /// The whole areas of the record's clip nodes.
    areas: Option<Arc<AreaRecord>>,
    pub(crate) bytes: u64,
}

impl Calls {
    /// The clip areas of [`Calls::bytes`] ([`AreaRecord::areas`]).
    pub(crate) fn areas(&self) -> Vec<(usize, u64)> {
        (self.areas.as_ref()).map_or_else(Vec::new, |areas| areas.areas())
    }
}

/// The notes of a paint that only takes records: those of images and of shadings.
struct RunNotes {
    images: crate::image::Notes,
    shadings: crate::shading::Lifted,
}

impl RunNotes {
    /// The notes of `device` so far, taken off it.
    fn lift(device: &mut Device<'_>) -> RunNotes {
        RunNotes {
            images: std::mem::take(&mut device.images.notes),
            shadings: device.shading.lift_notes(),
        }
    }

    /// Tells `device` the notes.
    fn tell(&self, device: &mut Device<'_>) {
        device.images.notes.join(&self.images);
        device.shading.join_notes(&self.shadings);
    }

    fn is_empty(&self) -> bool {
        self.images.is_empty()
            && self.shadings.repairs.is_empty()
            && self.shadings.warnings.is_empty()
    }

    fn heap(&self) -> u64 {
        let warnings = self.shadings.warnings.iter().map(|(_, text)| text);
        (self.images.texts())
            .chain(&self.shadings.repairs)
            .chain(warnings)
            .map(|text| block(text.capacity() as u64) + size_of::<(&str, String)>() as u64)
            .sum()
    }
}

/// What a span says of its calls, read as they are visited.
#[cfg(debug_assertions)]
struct SpanCheck<'c> {
    spans: std::iter::Peekable<std::slice::Iter<'c, Span>>,
    /// The `q` depth before the span in hand and the least one inside it.
    depth: Option<(usize, usize)>,
    /// What the cull must find for the paint in hand, the last one of a span.
    facts: Option<CullFacts>,
}

#[cfg(debug_assertions)]
impl SpanCheck<'_> {
    fn new(calls: &Calls) -> SpanCheck<'_> {
        SpanCheck {
            spans: calls.spans.iter().peekable(),
            depth: None,
            facts: None,
        }
    }

    /// The call `at` comes to the device.
    fn before(&mut self, at: usize, device: &Device<'_>) {
        while self
            .spans
            .next_if(|span| (span.last as usize) < at)
            .is_some()
        {}
        if self
            .spans
            .peek()
            .is_some_and(|span| span.first as usize == at)
        {
            self.depth = Some((device.saves_open(), device.saves_open()));
        }
        self.facts = (self.spans.peek())
            .filter(|span| at + 1 == span.last as usize && device.facts_hold(&span.facts))
            .map(|span| span.facts);
    }

    /// The call `at` came to the device: the paint of a span read the facts of the record, or none
    /// where they do not hold in this window, and the span left the depths of the record.
    fn after(&mut self, at: usize, device: &Device<'_>) {
        let (Some(span), Some((base, low))) = (self.spans.peek(), self.depth.as_mut()) else {
            return;
        };
        if at + 1 == span.last as usize {
            assert_eq!(device.culled, self.facts, "the facts of call {at}");
        }
        let now = device.saves_open();
        *low = now.min(*low);
        if at == span.last as usize {
            let from = |depth: usize| depth as i64 - *base as i64;
            let (low, net) = (from(*low), from(now));
            assert_eq!(
                (low, net),
                (span.low.into(), span.net.into()),
                "the depths at {at}"
            );
            self.depth = None;
        }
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
    /// The page's resources: the device reads none of an event's, and the recording render
    /// binds its calls as a replay does.
    resources: &'a Resources<'r>,
    /// The nodes the device sees, as a replay's ([`Local`]), and the last state bound: held, for
    /// once the store refuses the page nothing else holds it, and the next state may take its place.
    local: Local,
    bound: Option<(Arc<GStateOwned>, GState<'r>)>,
    calls: Vec<Call>,
    /// The heap bytes of the kept calls beside the list itself.
    heap: u64,
    charge: Option<Charge>,
    charged: u64,
    /// The last state kept: equal consecutive states share it.
    last: Option<Arc<GStateOwned>>,
    /// The record's copies of the walk's live clip nodes and soft masks.
    clips: Live<Clip, Arc<Clip>>,
    masks: Live<SoftMask, Arc<SoftMask>>,
    deaths: Vec<(usize, Dead)>,
    repairs: Vec<(usize, Repaired)>,
    omits: Vec<(usize, Omitted)>,
    notes: Vec<(usize, RunNotes)>,
    spans: Spans,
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
        // A recording keeps the answers of the skip by box: path sites with their shading and
        // image records, spans, clip areas. Each is an answer of its own object, which a window
        // that misses the object's box takes in place of the device's work. A paint the put's
        // window culls keeps none and its replay does the device's work; a paint the replaying
        // window culls is culled before any site is asked.
        let (local, nodes) = Local::paired();
        device.keep_areas(nodes, charge.areas_budget());
        let spans = Spans::new(device.saves_open());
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
            clips: Live::new(),
            masks: Live::new(),
            deaths: Vec::new(),
            repairs: Vec::new(),
            omits: Vec::new(),
            notes: Vec::new(),
            spans,
        }
    }

    /// The calls kept with their charge, `None` when a chunk was refused.
    pub(crate) fn finish(mut self) -> Option<(Calls, Charge)> {
        let areas = self.device.take_areas();
        // The nodes alive at the end die with the walk.
        let end = self.calls.len();
        for copy in std::mem::replace(&mut self.clips, Live::new()).into_values() {
            self.deaths.push((end, Dead::Clip(address(&copy))));
        }
        for copy in std::mem::replace(&mut self.masks, Live::new()).into_values() {
            self.deaths.push((end, Dead::Mask(address(&copy))));
        }
        crate::kept::fit(&mut self.calls);
        crate::kept::fit(&mut self.deaths);
        crate::kept::fit(&mut self.repairs);
        crate::kept::fit(&mut self.omits);
        crate::kept::fit(&mut self.notes);
        crate::kept::fit(&mut self.spans.list);
        self.settle();
        let mut charge = self.charge.take()?;
        let bytes = self.held();
        // The areas take one charge of their own; refused, they are left out and the calls stay.
        //
        let areas = areas.filter(|areas| charge.grow(areas.bytes)).map(Arc::new);
        let bytes = bytes.saturating_add(areas.as_ref().map_or(0, |areas| areas.bytes));
        Some((
            Calls {
                calls: self.calls,
                deaths: self.deaths,
                repairs: self.repairs,
                omits: self.omits,
                notes: self.notes,
                spans: self.spans.list,
                areas,
                bytes,
            },
            charge,
        ))
    }

    /// A font query of the walk: it belongs to the text paint after it, which a replay visits.
    fn asks(&mut self) {
        self.sweep();
    }

    /// The nodes of the walk dropped since the last call die before the next one: those that a
    /// sweep meets ([`Live::sweep`]).
    fn sweep(&mut self) {
        let next = self.calls.len();
        let mut dead = Vec::new();
        (self.clips).sweep(|_, copy| dead.push(Dead::Clip(address(&copy))));
        (self.masks).sweep(|_, copy| dead.push(Dead::Mask(address(&copy))));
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
            Some((last, state)) if Arc::ptr_eq(last, owned) => state.clone(),
            _ => {
                let mut state = owned.bind(self.resources);
                self.local.state(&mut state, owned);
                self.bound = Some((Arc::clone(owned), state.clone()));
                state
            }
        }
    }

    /// The record's copy of the walk's clip node `node`, its chain copied up to the first node
    /// copied already. Each copy charges its node, its path's segments or its text clip's glyphs:
    /// once the walk ends the record alone holds them.
    fn clip(&mut self, node: &Arc<Clip>) -> Arc<Clip> {
        let mut chain = Vec::new();
        let mut current = Arc::clone(node);
        let mut top = loop {
            if let Some(copy) = self.clips.of(&current) {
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
            // The allocator's blocks: the node's `Arc`, its path's `Arc` and segments, or its
            // glyphs' `Arc<[_]>`.
            let held = match &*original {
                Clip::Page => 0,
                Clip::Path { path, .. } => {
                    block(std::mem::size_of_val(&**path) as u64 + 16) + block_vec(&path.segments)
                }
                Clip::Text { glyphs, .. } => block(std::mem::size_of_val(&**glyphs) as u64 + 16),
            };
            self.heap = self
                .heap
                .saturating_add(arc_block::<Clip>() + WATCHED + held);
            (self.clips).push(Arc::downgrade(&original), Arc::clone(&copy));
            top = Some(copy);
        }
        top.unwrap_or_else(|| Arc::clone(node))
    }

    /// The record's copy of the walk's soft mask `mask`.
    fn mask(&mut self, mask: &Arc<SoftMask>) -> Arc<SoftMask> {
        if let Some(copy) = self.masks.of(mask) {
            return Arc::clone(copy);
        }
        let copy = Arc::new((**mask).clone());
        self.heap = self.heap.saturating_add(arc_block::<SoftMask>() + WATCHED);
        (self.masks).push(Arc::downgrade(mask), Arc::clone(&copy));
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

    /// The heap charged so far and the blocks of the call, death, repair, omission and span lists at
    /// capacity.
    fn held(&self) -> u64 {
        let lists = block_vec(&self.calls)
            .saturating_add(block_vec(&self.deaths))
            .saturating_add(block_vec(&self.repairs))
            .saturating_add(block_vec(&self.omits))
            .saturating_add(block_vec(&self.notes))
            .saturating_add(block_vec(&self.spans.list));
        self.heap.saturating_add(lists)
    }

    /// The call just kept is not of a span; `leave`: it ends a scope, and a replay visits the
    /// operator after it.
    fn visited(&mut self, leave: bool) {
        self.spans.start(self.calls.len(), self.device.saves_open());
        if leave || !matches!(self.spans.painted, Painted::Done) {
            self.spans.painted = Painted::Visit;
        }
    }

    /// The call just kept is an operator ([`Spans::operator`]).
    fn spans_operator(&mut self, pure: bool, own: bool) {
        if self.keeping() {
            let (next, depth) = (self.calls.len(), self.device.saves_open());
            self.spans.operator(next, depth, pure, own);
        }
    }

    fn keeping(&self) -> bool {
        self.charge.is_some()
    }

    /// Keeps a repair told before the next call. A text shared with the last one is counted once.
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
        self.settle();
    }

    /// Keeps an omission told before the next call.
    fn keep_omitted(&mut self, record: Omitted) {
        if !self.keeping() {
            return;
        }
        self.heap = (self.heap).saturating_add(block(record.text.capacity() as u64));
        self.omits.push((self.calls.len(), record));
        self.settle();
    }

    /// Keeps the notes of a paint that only takes records.
    fn keep_notes(&mut self, notes: RunNotes) {
        if !self.keeping() || notes.is_empty() {
            return;
        }
        self.heap = self.heap.saturating_add(notes.heap());
        self.notes.push((self.calls.len(), notes));
        self.settle();
    }

    fn keep(&mut self, call: Call, heap: u64) {
        if !self.keeping() {
            return;
        }
        self.calls.push(call);
        self.heap = self.heap.saturating_add(heap);
        self.settle();
    }

    /// Charges what the record holds now, after every growth of it: a page of records with no
    /// call between them is bounded by the store as one of calls is.
    fn settle(&mut self) {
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
                self.omits = Vec::new();
                self.notes = Vec::new();
                self.spans.list = Vec::new();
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
                (Some(copy), Some(mask)) => {
                    (self.masks.of(mask)).is_some_and(|held| Arc::ptr_eq(held, copy))
                }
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
        let exact = self.device.exact_indices();
        let flow = self.device.operator(&owned.operator(&bound));
        drop(bound);
        // The operators that leave a later call nothing to read.
        let pure = match owned.name.as_slice() {
            b"cs" => self.spans.names(&op.state.fill.space),
            b"CS" => self.spans.names(&op.state.stroke.space),
            b"sc" | b"scn" | b"SC" | b"SCN" => self.device.exact_indices() == exact,
            _ => false,
        };
        // The intent and the black point an image's `Do` sets are gone at the next operator.
        let own = owned.name == b"Do"
            && matches!(self.spans.painted, Painted::Span(facts) if facts.image());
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
        self.spans_operator(pure, own);
        flow
    }
}

impl Recorder<'_, '_, '_> {
    /// `copy` is the record's copy of the walk's clip node `node`.
    fn copied(&self, copy: &Arc<Clip>, node: &Arc<Clip>) -> bool {
        (self.clips.of(node)).is_some_and(|held| Arc::ptr_eq(held, copy))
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
    fn omitted(&mut self, record: Omitted) {
        self.keep_omitted(record.clone());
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
        self.device.last_op = Some(op.span.from);
        self.sweep();
        let name = match OpKind::of(op.name) {
            OpKind::State => return self.operator_state(op),
            OpKind::Name(name) => Some(name),
            OpKind::Quiet => None,
        };
        // A quiet operator right after another of its span adds no call, unless a group was
        // open before the device took it (the operator itself closes the group).
        let joins = name.is_none()
            && matches!(self.spans.painted, Painted::Done)
            && self.calls.len() > self.spans.first
            && matches!(self.calls.last(), Some(Call::Quiet))
            && self.device.no_group_open();
        let flow = self.device.operator_stateless(name);
        if joins {
            return flow;
        }
        self.keep(name.map_or(Call::Quiet, Call::Named), 0);
        let pure = matches!(name, None | Some(OpName::Save | OpName::Restore));
        self.spans_operator(pure, name.is_none());
        flow
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if self.records > 0 {
            self.device.records_mended = self.keeping().then(Vec::new);
            self.device.records_omitted = self.keeping().then(Vec::new);
            let before = RunNotes::lift(self.device);
            let flow = self.device.paint(paint);
            let own = RunNotes::lift(self.device);
            before.tell(self.device);
            own.tell(self.device);
            self.keep_notes(own);
            for record in self.device.records_mended.take().unwrap_or_default() {
                self.keep_repair(record);
            }
            for record in self.device.records_omitted.take().unwrap_or_default() {
                self.keep_omitted(record);
            }
            return flow;
        }
        self.sweep();
        let (state, heap) = self.state(paint.state);
        let owned = paint.owned();
        let bound = self.bind(&state);
        if self.keeping() {
            self.device.log_sites();
        }
        let drawn = owned.paint(&bound, self.resources);
        let flow = self.device.paint(&drawn);
        let sites = self.device.take_sites();
        drop(bound);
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
            },
            heap,
        );
        self.spans.paint(self.device.culled);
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
        let scope = self.scope(scope);
        let device = &mut *self.device;
        let at = device.last_op;
        let flow = self.local.with_scope(&scope, |scope| device.enter(scope));
        let heap = size_of::<ScopeOwned>() as u64;
        self.keep(
            Call::Enter {
                scope: Box::new(scope),
                flow,
                at,
            },
            heap,
        );
        self.visited(false);
        flow
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        if self.records > 0 {
            self.records -= 1;
            return self.device.leave(scope);
        }
        self.sweep();
        let scope = self.scope(scope);
        let device = &mut *self.device;
        self.local.with_scope(&scope, |scope| device.leave(scope));
        let heap = size_of::<ScopeOwned>() as u64;
        let scope = Box::new(scope);
        self.keep(Call::Leave { scope }, heap);
        self.visited(true);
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
        self.visited(false);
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
        self.visited(false);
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
        self.visited(false);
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
        self.visited(false);
        answer
    }

    fn tiles(&mut self, tiling: &Tiling<'_>) -> Option<usize> {
        if self.records > 0 {
            return self.device.tiles(tiling);
        }
        self.sweep();
        let answer = self.device.tiles(tiling);
        if self.keeping() {
            let tiling = Box::new(tiling.owned());
            self.keep(
                Call::Tiles { tiling, answer },
                size_of::<TilingOwned>() as u64,
            );
            self.visited(false);
        }
        answer
    }

    fn tile(&mut self, index: usize) -> Option<Tile> {
        if self.records > 0 {
            return self.device.tile(index);
        }
        self.sweep();
        let answer = self.device.tile(index);
        self.keep(Call::Tile { index, answer }, 0);
        self.visited(false);
        answer
    }

    fn tiles_again(&mut self) -> Option<usize> {
        if self.records > 0 {
            return self.device.tiles_again();
        }
        self.sweep();
        let answer = self.device.tiles_again();
        let next = self.device.tiles_next();
        self.keep(Call::TilesAgain { answer, next }, 0);
        self.visited(false);
        answer
    }

    fn marked(&mut self, font: &Arc<Font>, glyphs: &[Glyph]) -> Option<[f64; 4]> {
        if self.records > 0 {
            return self.device.marked(font, glyphs);
        }
        self.sweep();
        let answer = self.device.marked(font, glyphs);
        if self.keeping() {
            let heap = std::mem::size_of_val(glyphs) as u64;
            let call = Call::Marked {
                font: Arc::clone(font),
                glyphs: glyphs.to_vec(),
                answer,
            };
            self.keep(call, heap);
            self.visited(false);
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
    /// A tiling fill went another way than in the recorded walk, without an error: the calls that
    /// follow are not those of this window, and what the device holds is no render.
    Departed,
}

/// Replay `calls` to `device` in order, each state and drawing bound to the page's
/// `resources`. The answers of the queries are compared with the recorded ones in debug
/// builds; the walk took the recorded ones, and the replay follows the walk.
///
///
/// The answers on tiles choose the calls that follow and depend on what is left of
/// [`crate::Limits::work`], which the window decides, so every build compares them. Where one
/// differs the replay ends before the next call: with the device's error, as the walk would have,
/// or as [`Replayed::Departed`].
///
/// The spans that follow one another and whose boxes all miss the window are passed in one run
/// (`whole` false): the device takes what they leave of its state at once ([`Device::pass_run`]),
/// and the replay goes on with the last call of the run, the operator of its last paint. A path
/// paint that is visited takes the put's answers for its sites outside the window (the shortcut).
///
///
/// The device takes a state bound once for the calls that share it; an operator whose state it
/// does not read comes without one ([`Device::operator_stateless`]).
pub(crate) fn replay<'r>(
    calls: &'r Calls,
    device: &mut Device<'_>,
    resources: &Resources<'r>,
    cancel: &ifpdf_host::Cancel,
    whole: bool,
) -> Replayed {
    let mut local = Local::default();
    // The whole clip areas of the put.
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
    let mut omits = calls.omits.iter().peekable();
    let mut notes = calls.notes.iter().peekable();
    let mut skip = 0usize;
    let mut ended = Replayed::Done;
    let mut spans = if whole { &[][..] } else { &calls.spans[..] };
    #[cfg(debug_assertions)]
    let mut check = SpanCheck::new(calls);
    let mut next = 0usize;
    let mut visited = 0usize;
    while next < calls.calls.len() {
        visited += 1;
        if visited.is_multiple_of(CANCEL_POLL) && cancel.is_cancelled() {
            ended = Replayed::Cancelled;
            break;
        }
        if skip == 0
            && let Some(last) = pass(&mut spans, next, device)
        {
            next = last;
        }
        let here = next;
        next += 1;
        let Some(call) = calls.calls.get(here) else {
            break;
        };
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
        while let Some((_, record)) = omits.next_if(|(when, _)| *when <= here) {
            if skip == 0 {
                device.omitted(record.clone());
            }
        }
        while let Some((_, told)) = notes.next_if(|(when, _)| *when <= here) {
            if skip == 0 {
                told.tell(device);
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
                    }
                }
                _ => {}
            }
            continue;
        }
        #[cfg(debug_assertions)]
        check.before(here, device);
        let mut same = true;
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
            } => {
                let state = lend(&mut bound, state, resources, &mut local);
                device.plan_sites(sites.as_ref());
                let answer = device.paint(&paint.paint(state, resources));
                device.plan_sites(None);
                debug_assert!(answer == *flow || answer == Flow::Stop, "paint {answer:?}");
                answer
            }
            Call::Enter { scope, flow, at } => {
                device.last_op = *at;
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
                same = device.tiles(&tiling.tiling()) == *answer;
                Flow::Continue
            }
            Call::TilesAgain { answer, next } => {
                same = device.tiles_again() == *answer && device.tiles_next() == *next;
                Flow::Continue
            }
            Call::Tile { index, answer } => {
                same = device.tile(*index) == *answer;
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
        // The device stopped the run (an error): the walk would have ended here.
        if flow == Flow::Stop {
            break;
        }
        if !same {
            if !device.stopped() {
                ended = Replayed::Departed;
            }
            break;
        }
        #[cfg(debug_assertions)]
        check.after(here, device);
    }
    if matches!(ended, Replayed::Done) {
        for (_, record) in repairs {
            device.repaired(record.clone());
        }
        for (_, record) in omits {
            device.omitted(record.clone());
        }
        for (_, told) in notes {
            told.tell(device);
        }
    }
    // The nodes alive at the end die with the replay, as the walk's die with the walk.
    drop(bound);
    drop(local);
    ended
}

/// The last call of the run of spans that starts at the call `here`, its effect applied: the
/// longest sequence without a gap whose paints the window culls by their boxes. `None`: no span
/// starts here, its box meets the window, its facts do not hold in it ([`Device::facts_hold`]), or
/// an open group reads its calls. `spans`: those not come to yet.
fn pass(spans: &mut &[Span], here: usize, device: &mut Device<'_>) -> Option<usize> {
    while let Some((span, rest)) = spans.split_first()
        && (span.first as usize) < here
    {
        *spans = rest;
    }
    if spans.first()?.first as usize != here || !device.no_group_open() {
        return None;
    }
    let mut run = Run::default();
    let mut last = None;
    while let Some((span, rest)) = spans.split_first()
        && last.is_none_or(|last: u32| span.first == last + 1)
        && device.culls(&span.facts)
    {
        run.add(span.facts, span.low, span.net);
        last = Some(span.last);
        *spans = rest;
    }
    device.pass_run(&run);
    last.map(|last| last as usize)
}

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
    /// The clip nodes of `clips` with their record copies, for the device.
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
        && owned.default_for_mask() == color.default_for_mask()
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

/// The allocator's blocks of a kept state beyond its shared `Arc`s: the state's `Arc` and its
/// patterns' owned forms with their start states.
fn state_bytes(state: &GStateOwned) -> u64 {
    let pattern = |color: &ColorOwned| {
        color.pattern.as_ref().map_or(0, |pattern| {
            arc_block::<ifpdf_content::PatternOwned>() + state_bytes(&pattern.start)
        })
    };
    arc_block::<GStateOwned>() + pattern(&state.fill) + pattern(&state.stroke)
}

/// The allocator's blocks of a kept state's colours: each colour's space and components,
/// unless the previous kept state `last` holds the same ones.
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

/// The allocator's blocks an owned operand owns beyond its own slot.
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

/// The allocator's blocks of an owned drawing beyond its shared `Arc`s.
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

#[cfg(test)]
pub(crate) mod tests {
    use ifpdf_model::{Bytes, Document, Limits, Painted};

    use super::{Call, Calls, Charge, Omitted, Recorder, Repaired, Replayed, replay};
    use crate::device::Device;
    use crate::kept::KeptDocument;

    /// The page of a document, its interpreter, a charge of a store and a maker of devices.
    pub(crate) type Stage<'s, 'd> = (
        &'s ifpdf_model::Page<'d>,
        &'s ifpdf_content::Interpreter<'d>,
        Charge,
        &'s dyn Fn() -> Device<'d>,
    );

    /// Tells a recorder under a store of `limit` bytes the records of `tell`, no call between
    /// them, then finishes it.
    fn recorded(limit: u64, tell: impl Fn(&mut Recorder<'_, '_, '_>)) -> Option<(Calls, Charge)> {
        let page = ["<< /Type /Page /Parent 2 0 R /MediaBox [0 0 4 4] >>".to_owned()];
        staged(limit, &page, false, |(page, _, charge, device)| {
            let mut device = device();
            let mut recorder = Recorder::new(&mut device, page.resources(), charge);
            tell(&mut recorder);
            recorder.finish()
        })
    }

    /// Runs `run` on the document whose objects from 3, the page, on are `objects`; `composing`: its
    /// devices have a compositor.
    pub(crate) fn staged<R>(
        limit: u64,
        objects: &[String],
        composing: bool,
        run: impl FnOnce(Stage<'_, '_>) -> R,
    ) -> R {
        staged_in(limit, objects, composing, &crate::Options::new(72), run)
    }

    /// [`staged`] under the options `options`.
    pub(crate) fn staged_in<R>(
        limit: u64,
        objects: &[String],
        composing: bool,
        options: &crate::Options,
        run: impl FnOnce(Stage<'_, '_>) -> R,
    ) -> R {
        let first = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        ]
        .map(str::to_owned);
        let objects = [&first[..], objects].concat();
        let size = objects.len() + 1;
        let mut pdf = String::from("%PDF-1.7\n");
        let mut table = format!("xref\n0 {size}\n0000000000 65535 f \n");
        for (k, body) in objects.iter().enumerate() {
            table.push_str(&format!("{:010} 00000 n \n", pdf.len()));
            pdf.push_str(&format!("{} 0 obj\n{body}\nendobj\n", k + 1));
        }
        let start = pdf.len();
        pdf.push_str(&format!(
            "{table}trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n"
        ));
        let doc = Document::open(Bytes::from(pdf.into_bytes()), &Limits::default()).unwrap();
        let doc = std::sync::Arc::new(doc);
        let kept = KeptDocument::new(doc.clone(), limit);
        let page = doc.page(1).unwrap().unwrap();
        let layout = crate::geometry::layout(&page, options).unwrap().value;
        let interpreter = ifpdf_content::Interpreter::new(
            &doc,
            ifpdf_content::Options {
                limits: options.content,
                annotations: options.annotations,
                device: layout.geometry.device,
            },
        )
        .unwrap()
        .value;
        let (census, _) = interpreter.inks_measured(&page);
        let limits = options.color.color();
        let planes = ifpdf_color::planes(&census.unwrap().inks, &limits).unwrap();
        let color = ifpdf_color::Options {
            profiles: std::sync::Arc::clone(&options.profiles.0),
            limits,
            draft: false,
            overrides: None,
            reading: ifpdf_color::Reading::Gs,
            bpc: options.bpc,
            keep_black: ifpdf_color::KeepBlack::OFF,
            icc_cmyk: ifpdf_color::IccCmyk::Convert,
            color_gs: ifpdf_color::ColorGs::NONE,
        };
        let library = ifpdf_font::Library::new(&options.fonts.limits().freetype).unwrap();
        let device = || {
            let library = composing.then_some(&library);
            let pass = crate::Pass::default();
            Device::new(
                &doc, &layout, options, &planes, &color, library, composing, false, &pass, None,
            )
            .unwrap()
        };
        run((&page, &interpreter, kept.charge(), &device))
    }

    /// The tiles of the next area of a show are not more tiles of the one before, equal as the
    /// counts may be: where the recorded walk went the other way, the replay ends.
    #[test]
    fn next_area_is_not_more_tiles() {
        let stream = |keys: &str, data: &str| {
            format!(
                "<< {keys} /Length {} >>\nstream\n{data}\nendstream",
                data.len()
            )
        };
        let objects = [
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 90 60] /Contents 4 0 R /Resources << \
             /Font << /F << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> \
             /ExtGState << /G << /ca 0.5 /TK false >> >> /Pattern << /P 5 0 R >> >> >>"
                .to_owned(),
            stream(
                "",
                "/G gs /Pattern cs /P scn BT /F 50 Tf 5 10 Td -15 Tc (HH) Tj ET",
            ),
            stream(
                "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 90 60] /XStep 90 \
                 /YStep 60 /Resources << >>",
                "1 0 0 0 k 0 0 90 60 re f",
            ),
        ];
        staged(
            u64::MAX,
            &objects,
            true,
            |(page, interpreter, charge, device)| {
                let mut first = device();
                let mut recorder = Recorder::new(&mut first, page.resources(), charge);
                interpreter.run_measured(page, &mut recorder).0.unwrap();
                let (mut calls, _charge) = recorder.finish().expect("the store holds the page");
                let again = |calls: &mut Calls| {
                    let next = calls.calls.iter_mut().filter_map(|call| match call {
                        Call::TilesAgain { answer, next } => answer.map(|_| next),
                        _ => None,
                    });
                    next.map(|next| std::mem::replace(next, false))
                        .collect::<Vec<_>>()
                };
                let ended = |calls: &Calls| {
                    let never = ifpdf_host::Cancel::default();
                    replay(calls, &mut device(), page.resources(), &never, true)
                };
                assert_eq!(ended(&calls), Replayed::Done);
                assert_eq!(again(&mut calls), [true], "one overlap, one area more");
                assert_eq!(ended(&calls), Replayed::Departed);
            },
        );
    }

    /// `sh` paints in the space of its own event: what the colour cache knows by its address is
    /// the event's `Arc`, held.
    #[test]
    fn sh_keeps_the_space_of_its_event() {
        let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 4 4] /Contents 4 0 R /Resources << \
             /Shading << /S << /ShadingType 2 /ColorSpace [/Separation /Spot /DeviceCMYK << \
             /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>] /Coords [0 0 4 0] \
             /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >> >> >> >>";
        let objects = [
            page.to_owned(),
            "<< /Length 5 >>\nstream\n/S sh\nendstream".to_owned(),
        ];
        staged(
            u64::MAX,
            &objects,
            false,
            |(page, interpreter, charge, device)| {
                let mut device = device();
                let mut recorder = Recorder::new(&mut device, page.resources(), charge);
                interpreter.run_measured(page, &mut recorder).0.unwrap();
                let (calls, _charge) = recorder.finish().expect("the store holds the page");
                let space = calls.calls.iter().find_map(|call| match call {
                    Call::Paint { paint, .. } => match &paint.kind {
                        ifpdf_content::PaintKindOwned::Shading { space, .. } => Some(space.clone()),
                        _ => None,
                    },
                    _ => None,
                });
                let space = space.expect("the event of `sh`");
                drop(calls);
                let held = std::sync::Arc::strong_count(&space);
                drop(device);
                assert_eq!(std::sync::Arc::strong_count(&space), 1);
                assert!(held > 1, "the cache of the device holds another");
            },
        );
    }

    /// The recorder knows the state last bound by its address, so it holds that state once the store
    /// refuses the page too: a freed place could be the next state's, painted as this one.
    #[test]
    fn state_last_bound_outlives_a_refusal() {
        let objects = [
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 4 4] /Contents 4 0 R >>".to_owned(),
            "<< /Length 22 >>\nstream\n1 0 0 0 k 0 0 4 4 re f\nendstream".to_owned(),
        ];
        let painted = |(page, interpreter, charge, device): Stage<'_, '_>| {
            let mut device = device();
            let mut recorder = Recorder::new(&mut device, page.resources(), charge);
            interpreter.run_measured(page, &mut recorder).0.unwrap();
            let (calls, _charge) = recorder.finish().expect("the store holds the page");
            calls.calls.iter().find_map(|call| match call {
                Call::Paint { state, .. } => Some(std::sync::Arc::clone(state)),
                _ => None,
            })
        };
        let painted = staged(u64::MAX, &objects, false, painted).expect("the event of `f`");
        staged(0, &objects, false, |(page, _, charge, device)| {
            let mut device = device();
            let mut recorder = Recorder::new(&mut device, page.resources(), charge);
            let (owned, heap) = recorder.state(&painted.bind(page.resources()));
            drop(recorder.bind(&owned));
            let bound = std::sync::Arc::downgrade(&owned);
            drop(owned);
            recorder.keep(Call::Quiet, heap);
            assert!(!recorder.keeping(), "the store refuses the page");
            assert!(bound.strong_count() > 0, "its address is free");
        });
    }

    /// A repair of the compositor is kept once, however often it is met.
    #[test]
    fn repair_of_a_mask_is_kept_once() {
        let content = "/G gs ".repeat(1000);
        let objects = [
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 4 4] /Contents 4 0 R /Resources << \
             /ExtGState << /G << /SMask << /S /Alpha /G 5 0 R >> >> >> >> >>"
                .to_owned(),
            format!(
                "<< /Length {} >>\nstream\n{content}\nendstream",
                content.len()
            ),
            "<< /Type /XObject /Subtype /Form /BBox [0 0 4 4] /Length 0 >>\nstream\n\nendstream"
                .to_owned(),
        ];
        staged(
            u64::MAX,
            &objects,
            true,
            |(page, interpreter, _, device)| {
                let mut device = device();
                interpreter.run_measured(page, &mut device).0.unwrap();
                let compose = device.compose.as_ref().expect("a compositor");
                assert_eq!(compose.repairs.len(), 1, "{:?}", compose.repairs.first());
            },
        );
    }

    /// The records of a page are charged as they come, no call between them: a store that holds
    /// them grants their bytes, a small one refuses the page within one chunk of its limit and
    /// the recorder drops them all.
    #[test]
    fn records_without_calls_are_charged() {
        const RECORDS: usize = 4096;
        const SMALL: u64 = 2 << 20;
        let text = "x".repeat(1024);
        let omit = |recorder: &mut Recorder<'_, '_, '_>| {
            recorder.keep_omitted(Omitted {
                kind: Painted::XObject,
                reason: "missing",
                clause: None,
                code: "pdf.missing_object",
                text: text.clone(),
                bounds: None,
                object: None,
                stream: None,
                offset: None,
                whole: false,
            });
        };
        let repair = |recorder: &mut Recorder<'_, '_, '_>| {
            let text = text.as_str().into();
            recorder.keep_repair(Repaired::new(Painted::Image, "data", "image.data", text));
        };
        let tells: [&dyn Fn(&mut Recorder<'_, '_, '_>); 2] = [&omit, &repair];
        for (k, tell) in tells.into_iter().enumerate() {
            let whole = recorded(u64::MAX, |recorder| {
                for _ in 0..RECORDS {
                    tell(recorder);
                    assert!(recorder.charged >= recorder.held(), "{k}");
                }
            });
            let (calls, _charge) = whole.expect("the store holds the page");
            assert_eq!(calls.omits.len() + calls.repairs.len(), RECORDS, "{k}");
            assert!(calls.bytes > SMALL, "{k}: {}", calls.bytes);

            let refused = recorded(SMALL, |recorder| {
                for _ in 0..RECORDS {
                    tell(recorder);
                    assert!(recorder.held() <= SMALL, "{k}: {}", recorder.held());
                }
                assert!(!recorder.keeping(), "{k}");
                assert!(recorder.omits.is_empty() && recorder.repairs.is_empty());
            });
            assert!(refused.is_none(), "{k}");
        }
    }
}
