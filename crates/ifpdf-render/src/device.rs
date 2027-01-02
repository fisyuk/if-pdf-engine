//! The device: the interpreter's event sink, the clip by the nodes of the chain with a cache, the
//! `ifpdf-raster` fill, the `ifpdf-color` colour conversion and the painting of the planes by the
//! mask of the drawn ones — overprint on the raster. Text — the module [`text`], stroke — the
//! module [`stroke`].
//!

pub(crate) mod areas;
mod jump;
mod marked;

pub use marked::{Gauge, GaugeFonts};
pub(crate) mod stroke;

pub(crate) mod compose;
mod shows;
mod text;
pub(crate) mod tiles;
pub(crate) mod walks;

pub(crate) use tiles::{
    Gather, Masks, TILING_INHERIT_ALPHA, TILING_OVERLAP_ALPHA, TILING_TT1_SPACING,
};

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

use ifpdf_color::{Converter, Equivalent, Ink, Notes, Op, Painted, indexed_index};
use ifpdf_content::{
    Clip, Color, ColorSpace, Feature, FillRule, Flow, GState, Operator, Paint, PaintKind, Scope,
    Segment, Sink, Span,
};
use ifpdf_model::{Document, Name, Object};
use ifpdf_raster::clip::{ClipCache, clip, clip_with};
use ifpdf_raster::{Area, Coverage, Fill, Frame, Path, Rule, Runs, Work};

use crate::band::Band;
use crate::geometry::Layout;
use crate::list::{Job, Pipeline, Target};
use crate::live::Live;
use crate::{Bits, ColorSpent, Error, Features, Options, Plane, Plates, Samples, Spent};
pub(crate) use areas::{AreaRecord, Nodes};
pub(crate) use jump::Run;
/// The list entry of a font refusal, for the census test of the printed words.
#[cfg(test)]
pub(crate) use text::refused_font;

/// The largest number of exact Indexed indices per page (S7): beyond it — the index by the parse
/// float, as before. A record exists only for the tokens whose index by the standard changes the
/// float (beyond the precision of Annex C).
const EXACT_INDICES: usize = 4096;

/// S7: the remembered exact number of the Indexed index of the colour `color` (fill or stroke) by
/// its `set_by`; `None` — the index by the parse float.
fn exact_of(exact: &BTreeMap<Span, f64>, color: &Color<'_>) -> Option<f64> {
    color.set_by.and_then(|span| exact.get(&span).copied())
}

/// The process planes; after them — the spot colourants in order of registration and the shared
/// buffer of the free slots.
const PROCESS: [&[u8]; 4] = [b"Cyan", b"Magenta", b"Yellow", b"Black"];
/// The planes of an RGB device.
const DEVICE_RGB: [&[u8]; 3] = [b"Red", b"Green", b"Blue"];

/// The records of the clip cache and the budget of its bytes (R7): beyond it the long-unneeded ones
/// are evicted; the removal of an ownerless record — before every insertion.
const CACHE_ENTRIES: usize = 256;

/// The unbuilt clip nodes whose box one walk of [`Device::lazy_clip`] computes at most; past
/// them it builds the area, charged as every build.
const LAZY_WALK: usize = 64;

/// One decision of [`Device::lazy_clip`] by clip node ([`Device::bounds`]).
type Decision = (Weak<Clip>, Option<ifpdf_raster::PixelRect>);

/// Bytes of one sample.
fn sample_bytes(bits: Bits) -> u64 {
    match bits {
        Bits::Eight => 1,
        Bits::Sixteen => 2,
    }
}

/// The memory estimate of all the page's planes: `count` planes with a buffer (W·H·(4 + spot
/// colourants + shared buffer)·(1 or 2) bytes).
pub(crate) fn planes_memory(geometry: &crate::Geometry, bits: Bits, count: usize) -> u64 {
    (count as u64)
        .saturating_mul(u64::from(geometry.width))
        .saturating_mul(u64::from(geometry.height))
        .saturating_mul(sample_bytes(bits))
}

/// cv → the 8-bit sample a paint writes into a band: on the composite CMYK device
/// ([`Options::contone_samples`] with [`crate::Process::Cmyk`] and [`Bits::Eight`]) the nearest
/// of the 256 levels, [`ifpdf_color::quant::device_eight`], as gs `tiff32nc`; elsewhere cv >> 8,
/// [`ifpdf_color::quant::eight`], as the gs `tiffsep` plates.
pub(crate) fn band_eight(options: &Options) -> fn(u16) -> u8 {
    let composite = options.contone_samples
        && options.process == crate::Process::Cmyk
        && options.bits == Bits::Eight;
    if composite {
        ifpdf_color::quant::device_eight
    } else {
        ifpdf_color::quant::eight
    }
}

/// cv → 8 bits of the compositor's top buffer: on a CMYK device the band's `eight`
/// ([`band_eight`]) in the device buffer and a group buffer, in a soft mask [`Converter::eight`]
/// (cv >> 8 in the mask's gray, rounding in a nested group; a shading there keeps cv >> 8,
/// `Compose::shading_eight`); on an RGB or gray device [`Converter::eight`].
///
fn compose_eight(band: fn(u16) -> u8, converter: &Converter<'_>) -> fn(u16) -> u8 {
    if converter.device_additive() || converter.target().in_mask() {
        converter.eight()
    } else {
        band
    }
}

/// The painting of a set of pixels with the current values and the mask of the drawn ones — one for
/// fill, text and stroke: the page limit `pixels` (phase A), the write into the band and the
/// removal of 'smooth colour' from the written pixels. The fields are parts of the device: the
/// stroke collects it itself, next to the memory held by the recognizer.
///
pub(crate) struct Painter<'a> {
    pub(crate) target: &'a mut Target,
    pub(crate) values: &'a [u16],
    pub(crate) mask: &'a [bool],
    pub(crate) pixels: &'a mut u64,
    pub(crate) limit: u64,
}

impl Painter<'_> {
    pub(crate) fn put(&mut self, runs: &Runs) -> Result<(), Error> {
        // A span costs about 8 samples beside its own.
        let spans = (runs.spans() as u64).saturating_mul(8);
        let pixels = (self.pixels.saturating_add(runs.count())).saturating_add(spans);
        if pixels > self.limit {
            return Err(Error::Limit {
                what: "pixels",
                need: pixels,
                limit: self.limit,
            });
        }
        *self.pixels = pixels;
        self.target.put(runs, self.values, self.mask)
    }
}

/// The result of the fill list after phase B.
#[derive(Default)]
struct ListEnd {
    /// The compositor plates by bands ([`compose::BlendCmd::Finish`]).
    planes: Vec<Option<Result<compose::Planes, Error>>>,
    /// The lcms link of the group buffer failed in some band.
    failed: bool,
    /// The error at the end of phase A ([`compose::Compose::seal`]).
    sealed: Option<Error>,
    /// The work `pixels` of composing the page in bands.
    finish_pixels: u64,
    /// The work of the bands of this pass (without the work of the past passes).
    pub(crate) bands: crate::BandWork,
    /// The threads of assembling a page from bands ([`crate::band::join`]).
    threads: usize,
    /// The compositor work of the bands and the past passes, apart from phase A's.
    ///
    b: WorkB,
}

/// The compositor work of phase B (the band replays) and of the past passes, kept apart from phase
/// A's: a page record holds phase A's alone.
#[derive(Clone, Copy, Default)]
struct WorkB {
    pixels: u64,
    touched: u64,
    gs_differs: [u64; ifpdf_blend::GS_ERRORS],
    luminosity_differs: u64,
    ko_iso_zero: u64,
    peak: u64,
}

/// The colour counters of the page: from the converter, or the snapshot after it is taken off.
#[derive(Clone, Copy, Default)]
pub(crate) struct ColorSnap {
    color: ColorSpent,
    names: u64,
    icc_alternate: u64,
    group_cie: u64,
    bpc_iso: u64,
    bpc_key: u64,
}

/// What phase A's counters read of the thread count through DCT decodes in bands. A decode's
/// working memory is its decoders' sets, one per thread, and lives inside the decode alone, so the
/// peak at any count is known from the live bytes beside it; a decode whose band fails is charged
/// once more on several threads.
#[derive(Clone, Default)]
pub(crate) struct Bands {
    /// The live bytes before a decode and one decoder's set; a pair that another one reaches in
    /// both is dropped. Ascending by set, so descending by live bytes.
    needs: Vec<(u64, u64)>,
    /// The second charges that a render on several threads pays.
    second: u64,
    /// The largest charge of one such decode.
    charge: u64,
    /// The charge at another count is not known: only a render of the same count counts so.
    unknown: bool,
}

impl Bands {
    /// The working memory of a decode beside `used` live bytes: `set` per thread.
    pub(crate) fn need(&mut self, used: u64, set: u64) {
        if self.needs.iter().any(|&(u, s)| u >= used && s >= set) {
            return;
        }
        self.needs.retain(|&(u, s)| u > used || s > set);
        let at = self.needs.partition_point(|&(_, s)| s < set);
        self.needs.insert(at, (used, set));
    }

    /// The charge of a decode or of the record served in its place: `second`, that a decode on
    /// several threads is charged once more; `known`, that the charge at every count is known.
    pub(crate) fn charged(&mut self, charge: u64, second: bool, known: bool) {
        if second {
            self.second = self.second.saturating_add(charge);
        }
        self.charge = self.charge.max(charge);
        self.unknown |= !known;
    }

    /// The peak of the decodes on `threads`, 0 as 1 ([`Options::threads`]).
    fn memory(&self, threads: usize) -> u64 {
        let threads = threads.max(1) as u64;
        (self.needs.iter())
            .map(|&(used, set)| used.saturating_add(set.saturating_mul(threads)))
            .fold(0, u64::max)
    }

    /// The second charges on `threads`.
    fn second(&self, threads: usize) -> u64 {
        if threads > 1 { self.second } else { 0 }
    }

    /// Whether a render on `threads` other than the put's counts by these numbers. Whether a band
    /// fails depends on the data alone only where the decoders' sets fit `codec_memory`; the last
    /// pair has the largest one.
    fn serves(&self, threads: usize, codec_memory: u64) -> bool {
        let set = self.needs.last().map_or(0, |&(_, set)| set);
        !self.unknown && (threads <= 1 || set.saturating_mul(threads as u64) <= codec_memory)
    }
}

/// Phase A's state of the device that the assembly after phase B reads: a fresh render takes it
/// out into its page record and puts it back; a served render puts the record's into its own
/// device.
#[derive(Clone)]
pub(crate) struct StateA {
    /// The device counters of phase A; `memory` is their peak above the planes' memory without
    /// the decodes in bands, `image_work` is without their second charges ([`StateA::bands`]).
    spent: Spent,
    /// The live memory above the planes' and the compositor's at the end of phase A.
    live: u64,
    compose: Option<compose::StateA>,
    fonts: Option<crate::FontSpent>,
    /// The colour counters when the bands are collected, and after the converter is taken off.
    early: ColorSnap,
    late: ColorSnap,
    equivalents: Vec<Option<[u16; 4]>>,
    /// The memory limit phase A passed under, and the planes' memory beside it:
    /// [`StateA::within`].
    limit: u64,
    planes: u64,
    /// The thread count phase A ran for: [`StateA::bands`] may tie its counters to it.
    threads: usize,
    /// The DCT images that can decode in bands, drawn by their decode or from a record: the
    /// counters are rebuilt for any count they are known at; the live bytes are above the
    /// planes' memory.
    bands: Bands,
    /// The `codec_memory` limit, under which the bands ran ([`Bands::serves`]).
    codec_memory: u64,
}

impl StateA {
    /// The allocator's blocks of its tables.
    pub(crate) fn tables(&self) -> u64 {
        crate::kept::vec_block(&self.equivalents) + crate::kept::vec_block(&self.bands.needs)
    }

    /// Whether a render of the planes' memory `planes` under the memory limit `limit` passes every
    /// memory check that phase A passed: under the limit of phase A, as before; under another,
    /// where neither the limit nor its room beside the planes is below phase A's. The counters of
    /// phase A hold its peaks, not the needs its checks compared (a fill's estimate before its
    /// allocation), so a smaller room is not known to pass; such a render takes its own phase A.
    ///
    pub(crate) fn within(&self, planes: u64, limit: u64) -> bool {
        limit == self.limit
            || (limit >= self.limit
                && limit.saturating_sub(planes) >= self.limit.saturating_sub(self.planes))
    }

    /// Phase A's largest memory need above the planes' memory on `threads`: the device's peak, and
    /// the compositor's, whose budget is the limit less the planes' memory.
    pub(crate) fn need(&self, threads: usize) -> u64 {
        let compose = self.compose.as_ref().map_or(0, compose::StateA::peak);
        (self.spent.memory)
            .max(self.bands.memory(threads))
            .max(compose)
    }

    /// Phase A's need with what it holds after phase A: a pass-local record's bytes are in
    /// `live` whole, its last chunk included.
    pub(crate) fn need_held(&self, threads: usize) -> u64 {
        self.need(threads).max(self.live)
    }

    /// Phase A's `pixels`: the input of the cheap-page decision.
    pub(crate) fn pixels(&self) -> u64 {
        self.spent.pixels
    }

    /// Phase A's `image_work` on `threads`.
    pub(crate) fn image_work(&self, threads: usize) -> u64 {
        (self.spent.image_work).saturating_add(self.bands.second(threads))
    }

    /// Whether phase A of a render on `threads` counts by these counters: at the count it ran for,
    /// and at another where the decodes in bands do not tie them to it.
    pub(crate) fn serves_threads(&self, threads: usize) -> bool {
        let threads = threads.max(1);
        threads == self.threads || self.bands.serves(threads, self.codec_memory)
    }
}

pub(crate) struct Device<'d> {
    pub(crate) doc: &'d Document,
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// The rows of the pass: the plates — only them.
    rows: std::ops::Range<u32>,
    /// The page columns the buffers hold: the plates are as wide.
    cols: std::ops::Range<u32>,
    /// The work of the bands of the past passes: to the work of this one (additive counters B, R4).
    carry: crate::BandWork,
    bits: Bits,
    /// cv → the 8-bit sample of the bands and of the compositor's device and group buffers on a
    /// CMYK device ([`band_eight`]).
    eight: fn(u16) -> u8,
    /// The 16-bit plates of a page without the compositor are the screen input of `tiffsep1`
    /// (`Options::screen`): [`Device::plate_screen`].
    screen: bool,
    //
    //
    //
    pub(crate) codes: bool,
    frame: Frame,
    base: Arc<Area>,
    /// The page's own base area where it is no rectangle, the page being turned
    /// ([`crate::Options::turn`]), and its box: [`Device::page_rect`].
    turned: Option<(Arc<Area>, ifpdf_raster::PixelRect)>,
    cache: ClipCache<Clip>,
    /// The cut areas by clip node beside the whole areas of [`Device::cache`]: those known by rows
    /// ([`Area::Cut`], [`Device::held_clip`]), in a rough render those built over the base
    /// `page ∩ H` ([`Device::held_area_of`]); the bytes count in [`Device::memory_now`].
    cut_cache: ClipCache<Clip>,
    /// The decisions of [`Device::lazy_clip`] by clip node, the newest last, at most
    /// [`CACHE_ENTRIES`]: the node's own box where neither it nor an unbuilt ancestor up to a built
    /// one must be built, `None` where one must. A weak key keeps the node's address, not its path;
    /// the bytes count in [`Device::memory_now`].
    bounds: Vec<Decision>,
    /// The text clips without an outline (spaces) over a clip known by rows, the newest last, at
    /// most [`CACHE_ENTRIES`], each with that clip, which it equals. The keys and the bytes as those
    /// of [`Device::bounds`].
    same: Vec<(Weak<Clip>, Weak<Clip>)>,
    /// The facts of the tall clips that the passes walked so far.
    pub(crate) walks: walks::Walks,
    /// Where the pixels are written: a band for the whole page — at once, or a fill list for the
    /// bands.
    pub(crate) target: Target,
    /// The fill list after the pass: the compositor plates of the bands, the lcms link failure, the
    /// error at the end of phase A.
    list: ListEnd,
    /// The colour conversion of the page; taken by [`Device::take_notes`].
    pub(crate) converter: Option<Converter<'d>>,
    /// [`Options::icc_cmyk`] replaces some spaces.
    replaces: bool,
    /// DeviceCMYK in the place of every space it replaces.
    cmyk: Arc<ColorSpace>,
    /// Its answer for the last fill and the last stroke space ([`Device::paint_replaced`]).
    replaced: [Option<Replaced>; 2],
    /// The rendering intent of the state at `Do`: set by the event `operator` of the operator
    /// `Do` — it arrives right before entering the form; cleared by `operator` of any other
    /// operator and by `enter` of any region (an annotation region too), the other events of the
    /// sink (`paint`, `leave`, `lookup`, …) do not touch it. None — the intent of the initial
    /// state (the annotation appearance).
    pub(crate) do_intent: Option<ifpdf_color::Intent>,
    /// `/UseBlackPtComp` of the state at `Do` (ISO 32000-2 §11.6.6): the buffer of the
    /// group goes to its parent with it.
    pub(crate) do_black_point: Option<ifpdf_content::BlackPoint>,
    /// The drawing values and mask — a buffer per page.
    pub(crate) ink: Ink,
    /// The plane painting mask by the bits `ink.drawn` (R9: overprint on the raster).
    pub(crate) mask: Vec<bool>,
    /// The capacity S, the free slots, whether there is a shared buffer.
    capacity: usize,
    free: usize,
    shared: bool,
    /// The drawing spaces with a not-ready kind of colour conversion (`R5+`).
    pub(crate) unready: Features,
    /// The CMYK equivalents of the named planes ([`Device::equivalents`]).
    equivalents: Vec<Option<[u16; 4]>>,
    /// The colour conversion work after the converter is taken off.
    color: ColorSpent,
    /// The count of the kind Ts5 at the render depth: a snapshot when the converter is taken
    /// off, like [`Device::color`]; there is no field in the public `ColorSpent`.
    ///
    names: u64,
    /// Count of kind C7 after the converter is taken: [`Device::icc_alternate_spent`].
    icc_alternate: u64,
    /// Count of kind C10 after the converter is taken: [`Device::group_cie_spent`].
    group_cie: u64,
    /// Count of kind C12 after the converter is taken:
    /// [`Device::bpc_iso_spent`].
    bpc_iso: u64,
    /// Count of kind C11 after the converter is taken:
    /// [`Device::bpc_key_spent`].
    bpc_key: u64,
    pub(crate) limits: crate::Limits,
    planes_memory: u64,
    draft: bool,
    /// [`crate::Options::viewer_appearances`]: off, the run's record of an annotation a reader
    /// draws by its own means is not kept ([`Sink::omitted`]).
    viewer_appearances: bool,
    /// The cancel flag of the run: the loops over the rows of one image poll it.
    pub(crate) cancel: ifpdf_host::Cancel,
    /// The store of decoded page parts: the image records.
    pub(crate) kept: Option<crate::KeptDocument>,
    pub(crate) spent: Spent,
    error: Option<Error>,
    unexpected: Features,
    /// The pixels painted twice by the last raster in the compositor
    /// ([`ifpdf_raster::Work::double`]): taken by the object's painting (a 'by the standard'
    /// record).
    double: u64,
    /// The gs mode: the pixels of the last fill in the compositor that more than one row segment
    /// touches — (row, column) once per extra segment ([`ifpdf_raster::fill_twice`]); taken by the
    /// object's painting. Outside the gs mode — empty.
    twice: Vec<(i32, i32)>,
    /// A part of `B`, `b` (a fill or a stroke) is running: the flag 'transparent painting' follows
    /// its own rules there ([`compose::Op`]).
    in_fill_stroke: bool,
    /// Whether a later state may read what the paint in hand draws in a `d1` glyph past H
    /// ([`Device::frame_asks`]); `true` until its site has asked.
    frame_reads: bool,
    /// The path went through the guard frame (a point beyond ±2²³ px): outside the gs reference
    /// (R4).
    far: bool,
    /// The page images: the decompression counter and the kinds along the way.
    pub(crate) images: crate::image::Page<'d>,
    /// The records of the objects the page leaves out: the interpreter's, handed
    /// by [`Sink::omitted`], and the device's own ([`Device::omit`]).
    pub(crate) omitted: ifpdf_model::Omissions,
    /// The records of the objects it draws with a repair, by [`Sink::repaired`].
    pub(crate) repaired: ifpdf_model::RepairedSet,
    /// Those of [`Sink::repaired`] that are notes ([`ifpdf_model::Repaired::is_note`]).
    pub(crate) noted: ifpdf_model::RepairedSet,
    /// The outer paints of the cells and glyphs being run: the first is the
    /// outermost, by which the device folds its own records.
    outers: Vec<ifpdf_content::Outer>,
    /// The device's records born inside the cells and glyphs of the outer paint that can still
    /// paint ([`Folds`]).
    folded: Folds<(Option<ifpdf_model::ObjId>, Option<usize>, &'static str)>,
    /// The same of its repair records, by the cause's place, the reason and the note's text.
    folded_mends: Folds<MendKey>,
    /// The place of the operator outside a cell and a glyph whose object the device left out
    /// whole: the interpreter's repairs of that object give no record ([`Sink::repaired`]).
    left: Option<(Option<ifpdf_model::ObjId>, usize)>,
    /// The repairs of the paint in hand: they wait for its end, since an object left out whole
    /// gives none.
    mends: Mends,
    /// The font repairs the show in hand has told: a show comes in several paints.
    font_said: Vec<Arc<str>>,
    /// The repairs found in the paint in hand of a records run, for a recording that asks for
    /// them: a replay makes no such run.
    pub(crate) records_mended: Option<Vec<ifpdf_model::Repaired>>,
    /// The same of the objects such a paint leaves out.
    pub(crate) records_omitted: Option<Vec<ifpdf_model::Omitted>>,
    /// What the window cull answered for the last paint before its box test, `None` where a
    /// guard kept the paint.
    pub(crate) culled: Option<CullFacts>,
    /// The colour the converter left out at the paint in hand: the sides
    /// (1 the fill, 2 the stroke) and the first record's reason and note.
    colour_out: ColourOut,
    /// The page's media box: the bounds of a `sh` record ([`Paint::omitted`]).
    pub(crate) media: ifpdf_model::Rect,
    /// The page's resources: a `d1` glyph's union painted by a shading pattern binds its kept
    /// state to them at the glyph's end; the device reads none of them.
    pub(crate) resources: Option<ifpdf_model::Resources<'d>>,
    /// The place of the last operator: the place of a record born at a scope (`gs`, `Do`).
    pub(crate) last_op: Option<ifpdf_content::Pos>,
    /// The soft masks the compositor leaves out: the paints drawn under
    /// one birth its record.
    mask_drops: Live<ifpdf_content::SoftMask, MaskDrop>,
    /// The mask being opened is left out (reason, code, text, per paint): [`Device::mask_drop`].
    mask_left: Option<(&'static str, &'static str, String, bool)>,
    /// The note of a group colour space §11.6.6 excludes, for the record of what it leaves out.
    group_text: Option<String>,
    //
    pub(crate) recipe: crate::Recipe,
    /// Text: the fonts of the page render; `None` — the text census gave none.
    text: Option<text::Text<'d>>,
    /// The fonts of the marked-box query of own appearance text.
    marks: marked::Marks<'d>,
    /// S7: the exact number of the Indexed index by the `set_by` of the fill and stroke colour —
    /// only where the index by the standard from the token and from the gs parse float differ.
    ///
    exact_index: BTreeMap<Span, f64>,
    /// The transparency compositor: `Some` — on by the page resources, all drawing goes through
    /// it.
    pub(crate) compose: Option<compose::Compose>,
    /// `Keys::no_glyph_cache`: every FreeType glyph of a fill is the outline fill of
    /// compositor rule T1 on every buffer, and a Type 3 `d1` glyph takes the branch of a
    /// refused cache.
    pub(crate) no_glyph_cache: bool,
    /// [`crate::Options::image_filter`]: read by the painters of images and stencil masks in
    /// `image.rs` only.
    pub(crate) image_filter: crate::ImageFilter,
    /// The image sample rules of the options.
    pub(crate) samples: crate::image::SampleRules,
    /// The rollbacks of the transparency rules (tests A3).
    rollback: crate::Rollback,
    /// The page stroke: the recognizer memory, the count, the defaults.
    strokes: stroke::Strokes,
    /// Depth of Type 3 glyph procedures being run: inside one every object is text for the colour
    /// keys (`Keys::color`).
    glyph_scopes: u32,
    /// The depth of a records run's cell (`Scope::Pattern` with `records_only`) and the scopes
    /// inside it: nothing is drawn, registered or answered with tiles; only records are born.
    pub(crate) records_depth: u32,
    /// The page shadings.
    pub(crate) shading: crate::shading::Page,
    /// The areas drawn with tiling patterns, waiting for tiles.
    tiling_queue: tiles::Queue,
    /// The last answer of [`Device::tiles_again`] began such an area, not more tiles of the one
    /// before.
    tiling_next: bool,
    /// Implicit groups of `B`, `b`, `Tr` 2, 6 with a tiling part, open across events.
    ///
    fs_open: Vec<tiles::FsOpen>,
    /// The stroke area of a grouped `Tr` 2, 6 whose tiling stroke paints at its cell: the
    /// group of the paint's fill also holds it ([`Device::compose_fill_stroke_by`]).
    fs_want: Option<ifpdf_raster::Runs>,
    /// The implicit group the next tiling fill area opens if a late stroke follows.
    fs_next: Option<compose::FsSpec>,
    /// The glyphs of a show painted glyph by glyph with a tiling part in the implicit group:
    /// the overlap watch's glyphs across its paints.
    fs_seen: std::collections::VecDeque<text::Seen>,
    /// The patterns whose tiles are running: a stack (a pattern in a pattern cell).
    tilings: Vec<tiles::Active>,
    /// The cells that place their images as the page does ([`Device::cell_as_page`]).
    cell_signs: tiles::CellSigns,
    /// The offset of the current tile, whole pixels (rule 3): for all paths and images.
    offset: (i32, i32),
    /// The records 'by the standard, gs differently' of the tiling patterns (`pdf.by_standard`),
    /// without repeats.
    pub(crate) tiling_standard: Vec<String>,
    /// `ca`, `CA` of the first drawing with a tiling pattern by key (pattern, M on the device) —
    /// for the gs mode rules under the compositor (the gs cache).
    tiling_first: std::collections::HashMap<(Option<ifpdf_model::ObjId>, [u32; 6]), (f64, f64)>,
    /// The cell sample of the tile acceleration, with its lattice and a row of a band, once for all
    /// threads: the largest of the page, in the memory estimate.
    ///
    pub(crate) sample_memory: u64,
    /// The DCT images of phase A that can decode in bands on the render's threads: their working
    /// memory is here, not in `spent.memory`.
    pub(crate) bands: Bands,
    /// Text and stencil with a tiling pattern: the parts of the region instead of painting
    /// ([`Device::tiling_collect_begin`]).
    tiling_parts: Option<Vec<ifpdf_raster::Runs>>,
    /// The stencil segments with a tiling pattern before the region part.
    tiling_spans: Vec<[i32; 3]>,
    /// A text stroke with a tiling pattern per glyph: the depth of the tiles, the frame of the
    /// strokes of the previous glyphs of the show and the stroke pattern — for counting the
    /// divergences from gs at the fill of the next glyph (the show batches are different
    /// drawings). Cleared by an operator outside the cells: a show ends with its own operator.
    ///
    pub(crate) text_stroked: Option<(usize, ifpdf_raster::PixelRect, Option<ifpdf_model::ObjId>)>,
    /// Phase A's live memory above the planes' and the compositor's, once its state is put
    /// ([`Device::put_a`]).
    live: Option<u64>,
    /// The capture of a pass-local page record in its first pass: its bytes are held memory in
    /// every check of phase A until [`Device::take_a`] moves them into `live`, which every served
    /// pass puts back (D4).
    held: Option<Arc<std::sync::Mutex<crate::list::Capture>>>,
    /// The font counters of phase A, once its state is put.
    fonts: Option<crate::FontSpent>,
    /// The window's cut of image sampling and shading drawing.
    ///
    pub(crate) image_cut: ImageCut,
    /// The call's phase-A workers of image draws ([`crate::ahead`]), their test parameters (from
    /// [`AHEAD`]) and counters.
    pub(crate) ahead: crate::ahead::Call,
    /// The test switch from [`BY_SPAN`].
    #[cfg(test)]
    pub(crate) by_span: bool,
    /// The last cut composed path's cut runs are empty and its search found its uncut runs
    /// nonempty, for [`Device::compose_look`] (taken there; reset by each path site).
    pub(crate) uncut: bool,
    /// The box of the uncut area of the last stroke painted by a shading pattern whose area holds
    /// H's rows alone, for [`crate::shading::pattern_area`] (taken there).
    pub(crate) region: Option<Region>,
    /// The rows that the next stroke pass builds of the area a tiling pattern paints
    /// ([`Device::tiling_rows`]; taken by the pass).
    wide: Option<tiles::Wide>,
    /// The region of text or a stencil being collected holds some rows alone
    /// ([`tiles::Gather`]).
    pub(crate) gather: Option<tiles::Gather>,
    /// The bytes that a walk or a build in hand holds outside every place that
    /// [`Device::memory_now`] counts ([`Device::beside`]).
    aside: u64,
    /// What a stroke pass built with [`tiles::Wide::tall`], or what the region of
    /// [`Device::region`] is built from where its shading has a `/BBox` (taken with the area).
    pub(crate) source: Option<Box<tiles::Source>>,
    /// The path sites of the drawing in hand, kept for a prepared page or replayed from one.
    ///
    sites: Sites,
    /// The whole clip areas a put keeps, or a served call takes.
    areas: Option<areas::Areas>,
}

/// The cut of image sampling to a window's held area: a plain draw after its warm row, a valued
/// draw with its values pass; and of a shading draw's drawing rectangle.
///
#[derive(Clone, Debug)]
pub(crate) struct ImageCut {
    /// H: the window's held columns and rows in page device pixels; the page without a window.
    held: ifpdf_raster::PixelRect,
    /// E: the bounding box of the uncut sampled areas of the eligible draws (image draws, and
    /// shading draws by their uncut drawing rectangle).
    extent: Option<ifpdf_raster::PixelRect>,
    /// An eligible draw's area was not inside H: its sampling (an image) or its drawing
    /// rectangle (a shading) was cut; or a window cut an eligible path's fill ranges; or a rough
    /// render built a clip area over the window ([`Device::held_area_of`]). Set by
    /// [`ImageCut::mark_cut`] only; the capture of the fill list reads it to bound itself.
    ///
    cut: Arc<AtomicBool>,
    /// The open page, form and soft mask groups with their own colour space (D3 (ii)).
    pub(crate) spaced: u32,
    /// Whether each of the open page, form and soft mask scopes counts in [`ImageCut::spaced`]: its
    /// exit takes the answer of its entry.
    scopes: Vec<bool>,
    /// A window is held ([`ImageCut::hold`]): without one no path is cut.
    window: bool,
    /// The page raster's rows ([`half`]).
    height: i32,
    /// The page raster's columns ([`window_cols`]).
    width: i32,
    /// The joined facts of the eligible paths the window did not cut ([`PathExtent`]).
    paths: ifpdf_raster::RowCut,
    /// An eligible path of a window met its clip unbuilt where a window under half of the page's
    /// rows reads it through [`Device::lazy_clip`], which counts the boxes of unbuilt clips: the
    /// counters of such a phase A differ between windows of either side of [`half`].
    ///
    unbuilt: bool,
    /// A rough window render ([`crate::Options::rough_window`]); never without a window. What
    /// misses H is left out by its box whatever later objects read of it, and the clips are
    /// built over H only.
    rough: bool,
    /// The window leaves nothing out and cuts nothing ([`ImageCut::hold_all`]).
    all: bool,
    /// The window has no pixel of the page ([`crate::Cut::off_page`]).
    off_page: bool,
}

/// What the window cull reads of a paint before it asks any window ([`Device::cull_facts`]): the
/// paint's box and the state changes that stay of it where a window culls it. They depend on the
/// page, the level and the order of the calls, and on the window in one thing: a paint of
/// [`compose::CullOp::Needs`] has facts only where an object before it set `op_seen`.
///
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CullFacts {
    /// The box of what the paint can touch, page device pixels.
    drawn: ifpdf_raster::PixelRect,
    /// The converter's kind and black point.
    kind: ifpdf_color::Kind,
    black_point: ifpdf_content::BlackPoint,
    /// An event for the memory of the §5.4 recogniser ([`stroke::Strokes::is_event`]).
    event: bool,
    /// Its stroke erases that memory ([`Device::stroke_cull_memory`]).
    erases: bool,
    /// What it is to the compositor's `op_seen` ([`Device::cull_overprint`]).
    op: compose::CullOp,
    /// A path: it may move the last drawn set ([`Device::last_open`]).
    path: bool,
}

/// The clip of a cut window's path ([`Device::lazy_clip`]).
pub(crate) enum LazyClip {
    /// Built.
    Area(Arc<Area>),
    /// Unbuilt: its area lies in this box.
    Bound(ifpdf_raster::PixelRect),
}

/// The box of a region cut to the window, and the rows it was built in.
pub(crate) type Region = (ifpdf_raster::PixelRect, (i32, i32));

/// A box at the level, its rows and columns ([`box_misses`]).
type RowsCols = ((i32, i32), (i32, i32));

/// A fill walk's runs, work, double painting pixels and cut facts ([`Device::fill_walk`]).
type FillWalk = (Runs, Work, Vec<(i32, i32)>, ifpdf_raster::RowCut);

/// What the device reads of an operator event, by the operator's name. The live walk
/// ([`Sink::operator`]) and the prepared page sort by the one function [`OpKind::of`]: an operator
/// whose state the device is to read has to be listed there first.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OpKind {
    /// Its operands or its graphics state: the colour operators (the colourant registration,
    /// [`Device::remember_index`]), `d1` (the glyph's frame), `Do` (the intent and the black point).
    State,
    /// Its name alone: the compositor's levels and text objects ([`Device::compose_operator`]).
    Name(OpName),
    /// Nothing but that an operator came.
    Quiet,
}

/// The operators the compositor acts on by name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OpName {
    /// `q`.
    Save,
    /// `Q`.
    Restore,
    /// `BT`.
    BeginText,
    /// `ET`.
    EndText,
    /// `Tj`, `TJ`, `'`, `"`.
    Show,
}

impl OpKind {
    pub(crate) fn of(name: &[u8]) -> OpKind {
        match name {
            b"cs" | b"CS" | b"sc" | b"scn" | b"SC" | b"SCN" | b"d0" | b"d1" | b"Do" => {
                OpKind::State
            }
            b"q" => OpKind::Name(OpName::Save),
            b"Q" => OpKind::Name(OpName::Restore),
            b"BT" => OpKind::Name(OpName::BeginText),
            b"ET" => OpKind::Name(OpName::EndText),
            b"Tj" | b"TJ" | b"'" | b"\"" => OpKind::Name(OpName::Show),
            _ => OpKind::Quiet,
        }
    }
}

/// One path site of a drawing (a call of [`Device::fill_runs`] or of the stroker pass) as the
/// prepared page keeps it, in the order the drawing reaches its sites.
#[derive(Clone)]
pub(crate) struct Site {
    stroke: bool,
    /// Where the put took the miss path for it: its work outside the window.
    outside: Option<Outside>,
}

/// The work of a path site outside the window, which a replayed window whose rows the drawing's
/// box misses takes in place of the walker or the stroker.
///
#[derive(Clone)]
enum Outside {
    Fill(FillOutside),
    Stroke(Box<StrokeOutside>),
    /// A draw by a shading, its place among the kept records
    /// ([`Device::keep_shade`]).
    Shade(u32),
    /// A reading of an image's stream, its place among the kept records
    /// ([`Device::keep_image`]).
    Image(u32),
}

/// A fill's outside work: the walker's answer, which for a range that misses the window does not
/// depend on the window (`ifpdf_raster::fill_rows`).
#[derive(Clone)]
struct FillOutside {
    /// The rows outside which it paints nothing ([`ifpdf_raster::reach_rows`]).
    rows: (i32, i32),
    /// The columns outside which it paints nothing ([`ifpdf_raster::reach_cols`]).
    cols: (i32, i32),
    /// The clip it walked under: an unbuilt clip's box ([`LazyClip::Bound`]), or `None`: the
    /// clip's area.
    clip: Option<ifpdf_raster::PixelRect>,
    /// The work and memory the walk needs ([`ifpdf_raster::Need`]): under at least that room
    /// its comparisons pass as they passed.
    limits: (u64, u64),
    work: Work,
    cut: ifpdf_raster::RowCut,
}

/// A stroke's outside work: its own share of the page's stroke counters (sums as its share, maxima
/// as its peaks, the thin frame it left) and the recognizer memory after it.
#[derive(Clone)]
struct StrokeOutside {
    /// The rows and columns of its box widened by its reach.
    rows: (i32, i32),
    cols: (i32, i32),
    /// The box of the unbuilt clip it met ([`LazyClip::Bound`]), `None` where the clip was
    /// built (a replay meeting the same box takes `empty` without the path).
    bound: Option<ifpdf_raster::PixelRect>,
    /// It ran under the empty stand-in of an unbuilt clip it does not reach; otherwise under the
    /// clip's area.
    empty: bool,
    /// The fill work and memory the stroke needs ([`ifpdf_raster::StrokeWork::need`]).
    ///
    limits: (u64, u64),
    own: ifpdf_raster::StrokeWork,
    gradient: ifpdf_raster::Gradient,
    cut: ifpdf_raster::RowCut,
}

/// Whether the rows `[y0, y1)` miss the window's rows (the columns likewise).
fn misses((y0, y1): (i32, i32), (w0, w1): (i32, i32)) -> bool {
    y1 <= w0 || y0 >= w1
}

/// The path sites of the drawing in hand.
#[derive(Default)]
struct Sites {
    /// A put: the sites of the drawing so far.
    log: Option<Vec<Site>>,
    /// A replay: the drawing's sites and the next one's index.
    plan: Option<(Arc<[Site]>, usize)>,
    /// The sites served by the shortcut ([`crate::KeptStats::shortcuts`]).
    shortcuts: u64,
    /// The paints a replay passed in runs ([`crate::KeptStats::units_skipped`]).
    units: u64,
    /// The shading draws (G) and the image readings (P2 (M)) take the put's records, and the
    /// numbers that did ([`crate::KeptStats::shadings`], [`crate::KeptStats::images`]).
    ///
    records: bool,
    shades_taken: u64,
    images_taken: u64,
}

/// The bytes the prepared page holds for the sites `sites`, an `Arc<[Site]>`: the allocator's
/// blocks of the list and of each boxed stroke outside.
pub(crate) fn site_bytes(sites: &[Site]) -> u64 {
    let boxed = sites
        .iter()
        .filter(|site| matches!(site.outside, Some(Outside::Stroke(_))))
        .count();
    crate::kept::arc_slice_block::<Site>(sites.len()).saturating_add((boxed as u64).saturating_mul(
        crate::kept::block(std::mem::size_of::<StrokeOutside>() as u64),
    ))
}

/// The held rows `held` inside the page raster of `height` rows are at least half of its rows.
/// Where it holds no eligible path is cut, and a record whose row extent lies outside the held rows
/// still serves. Read by the device and by [`crate::PageRecord::serves`], so the put and the serve
/// cannot disagree.
///
pub(crate) fn half(held: &ifpdf_raster::PixelRect, height: i32) -> bool {
    let rows = i64::from(held.y1.min(height)) - i64::from(held.y0.max(0));
    2 * rows.max(0) >= i64::from(height)
}

/// The box of two boxes.
fn joined(
    a: Option<ifpdf_raster::PixelRect>,
    b: Option<ifpdf_raster::PixelRect>,
) -> Option<ifpdf_raster::PixelRect> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.join(&b)),
        (a, b) => a.or(b),
    }
}

/// The question of [`Device::region_box`]: as [`Device::search_clip`]'s, its answer a box and the
/// work, not counted yet and without the bytes given.
pub(crate) type BoxProbe<'p, D> = dyn FnMut(
        &mut D,
        &Area,
        (ifpdf_raster::Rows, u64),
    ) -> Result<(Option<ifpdf_raster::PixelRect>, Work), Error>
    + 'p;

/// The row window W of the held area `held` in a page raster of `height` rows: its rows, unbounded
/// on a side where they reach the raster's edge. A fill range reaches one row past the raster
/// where a path meets its bottom edge (§4.2 item 3); a window holding the raster's last row builds
/// it as the whole page does, so a window of every row cuts no path. Read by the device and by
/// [`crate::PageRecord::serves`].
pub(crate) fn window_rows(held: &ifpdf_raster::PixelRect, height: i32) -> (i32, i32) {
    (
        if held.y0 <= 0 { i32::MIN } else { held.y0 },
        if held.y1 >= height { i32::MAX } else { held.y1 },
    )
}

/// The column window of the held area `held` in a page raster of `width` columns: its columns,
/// unbounded on a side where they reach the raster's edge, as [`window_rows`] for rows.
pub(crate) fn window_cols(held: &ifpdf_raster::PixelRect, width: i32) -> (i32, i32) {
    (
        if held.x0 <= 0 { i32::MIN } else { held.x0 },
        if held.x1 >= width { i32::MAX } else { held.x1 },
    )
}

/// The row window of an eligible path whose box misses the held area's columns: no row, so its
/// walk builds none and gives the answer of a window that misses its rows, which does not depend
/// on that window (`ifpdf_raster::fill_rows`).
pub(crate) const NO_ROWS: (i32, i32) = (i32::MIN, i32::MIN);

/// The box `drawn` (its rows and columns) misses the window's rows `window` or its columns
/// `cols`.
pub(crate) fn box_misses(
    (rows, cols): ((i32, i32), (i32, i32)),
    window: (i32, i32),
    cols_w: (i32, i32),
) -> bool {
    misses(rows, window) || misses(cols, cols_w)
}

/// What the eligible paths of a page record ask of a window that is to serve it: that a fresh
/// render there cuts none of them.
#[derive(Clone, Copy)]
pub(crate) struct PathExtent {
    //
    //
    paths: ifpdf_raster::RowCut,
    /// The page raster (variant (B)'s predicate, [`half`]).
    width: i32,
    height: i32,
}

impl PathExtent {
    /// The held area `held` cuts none of the paths: it holds at least half of the page's rows, or
    /// its rows hold every range and its rows and columns meet every piece of every stroke.
    pub(crate) fn inside(&self, held: &ifpdf_raster::PixelRect) -> bool {
        let rows = window_rows(held, self.height);
        let cols = window_cols(held, self.width);
        self.half(held)
            || (self.paths.rows).is_none_or(|(a, z)| a >= rows.0 && z <= rows.1)
                && (self.paths.reach).is_none_or(|reach| reach.met(rows, cols))
    }

    /// [`half`] in the page's raster.
    pub(crate) fn half(&self, held: &ifpdf_raster::PixelRect) -> bool {
        half(held, self.height)
    }
}

impl ImageCut {
    fn new(width: u32, height: u32) -> ImageCut {
        ImageCut {
            held: ifpdf_raster::PixelRect {
                x0: 0,
                y0: 0,
                x1: i32::try_from(width).unwrap_or(i32::MAX),
                y1: i32::try_from(height).unwrap_or(i32::MAX),
            },
            extent: None,
            cut: Arc::new(AtomicBool::new(false)),
            spaced: 0,
            scopes: Vec::new(),
            window: false,
            height: i32::try_from(height).unwrap_or(i32::MAX),
            width: i32::try_from(width).unwrap_or(i32::MAX),
            paths: ifpdf_raster::RowCut::default(),
            unbuilt: false,
            rough: false,
            all: false,
            off_page: false,
        }
    }

    /// The window's held area H, page device pixels; `rough`: the render is a rough one;
    /// `off_page`: the window misses the page, and H is a stand-in.
    pub(crate) fn hold(&mut self, held: ifpdf_raster::PixelRect, rough: bool, off_page: bool) {
        self.held = held;
        self.window = true;
        self.rough = rough;
        self.off_page = off_page;
    }

    /// H is the page, and no paint is culled: a paint past the window decides the colours of later
    /// ones. [`ImageCut::holds_page`] alone does not say so: a window that holds the page culls what
    /// its clip hides.
    pub(crate) fn hold_all(&mut self) {
        self.held = self.page();
        self.all = true;
    }

    /// The page raster.
    fn page(&self) -> ifpdf_raster::PixelRect {
        ifpdf_raster::PixelRect {
            x0: 0,
            y0: 0,
            x1: self.width,
            y1: self.height,
        }
    }

    /// Whether the render is a rough window render.
    pub(crate) fn rough(&self) -> bool {
        self.rough
    }

    /// Whether rendering is clipped to a window.
    pub(crate) fn window(&self) -> bool {
        self.window
    }

    /// Whether `rect` lies completely inside the held area H.
    pub(crate) fn contains(&self, rect: &ifpdf_raster::PixelRect) -> bool {
        inside(rect, &self.held)
    }

    /// H is the whole page raster: no window, or one that holds the page.
    pub(crate) fn holds_page(&self) -> bool {
        inside(&self.page(), &self.held)
    }

    /// The held area H.
    pub(crate) fn held(&self) -> ifpdf_raster::PixelRect {
        self.held
    }

    /// The window left something out.
    pub(crate) fn mark_cut(&mut self) {
        self.cut.store(true, Ordering::Relaxed);
    }

    /// The row window of a path: H's rows for an eligible one (`eligible`); `None` without a
    /// window, for an excluded path, or where [`half`] keeps paths whole.
    pub(crate) fn path_window(&self, eligible: bool) -> ifpdf_raster::Rows {
        (eligible && self.rows_cut()).then(|| window_rows(&self.held, self.height))
    }

    /// The held area's columns, read with [`ImageCut::path_window`]'s rows.
    pub(crate) fn path_cols(&self) -> (i32, i32) {
        window_cols(&self.held, self.width)
    }

    /// Whether the render's eligible paths take the window's rows: a window under half of the
    /// page's rows. Only such a render reads the clips of its eligible paths through
    /// [`Device::lazy_clip`], whose boxes go into its work and memory. A rough render takes
    /// them in every window.
    pub(crate) fn rows_cut(&self) -> bool {
        self.window && (self.rough || !half(&self.held, self.height))
    }

    /// The side of [`half`] whose counters phase A holds, where they depend on it
    /// ([`ImageCut::unbuilt`]): whether its eligible paths took the window's rows.
    pub(crate) fn unbuilt(&self) -> Option<bool> {
        self.unbuilt.then(|| self.rows_cut())
    }

    /// The facts of an eligible path's fills (`eligible`): a cut one cuts the record, an uncut
    /// one adds its range rows and a stroke's reach to the extent; an excluded path adds nothing.
    pub(crate) fn path(&mut self, eligible: bool, cut: ifpdf_raster::RowCut) {
        if !eligible {
            return;
        }
        if cut.cut {
            self.mark_cut();
        } else {
            self.paths.add(cut);
        }
    }

    /// What the eligible paths ask of a window that cuts none of them ([`ImageCut::path`]).
    pub(crate) fn paths(&self) -> PathExtent {
        PathExtent {
            paths: self.paths,
            width: self.width,
            height: self.height,
        }
    }

    /// The uncut sampled area `rect` of an eligible draw joins E; its sampling is `rect` ∩ H (a
    /// shading draw: its drawing rectangle).
    pub(crate) fn take(&mut self, rect: ifpdf_raster::PixelRect) -> ifpdf_raster::PixelRect {
        if rect.is_empty() {
            return rect;
        }
        self.extent = Some(match self.extent {
            Some(e) => ifpdf_raster::PixelRect {
                x0: e.x0.min(rect.x0),
                y0: e.y0.min(rect.y0),
                x1: e.x1.max(rect.x1),
                y1: e.y1.max(rect.y1),
            },
            None => rect,
        });
        if !inside(&rect, &self.held) {
            self.mark_cut();
        }
        rect.intersect(&self.held)
    }

    /// The window holds no pixel of `rect`.
    pub(crate) fn misses(&self, rect: &ifpdf_raster::PixelRect) -> bool {
        rect.intersect(&self.held).is_empty()
    }

    /// An eligible draw's sampling or drawing rectangle was cut.
    pub(crate) fn cut(&self) -> bool {
        self.cut.load(Ordering::Relaxed)
    }

    /// E: `None` when no eligible draw sampled.
    pub(crate) fn extent(&self) -> Option<ifpdf_raster::PixelRect> {
        self.extent
    }
}

/// `a` lies inside `b`.
pub(crate) fn inside(a: &ifpdf_raster::PixelRect, b: &ifpdf_raster::PixelRect) -> bool {
    a.x0 >= b.x0 && a.y0 >= b.y0 && a.x1 <= b.x1 && a.y1 <= b.y1
}

/// A page, form or soft mask group with its own colour space other than a Device one. The space
/// is the one the interpreter hands over after its `/Default*` selection (ISO 32000-2 §8.6.5.6):
/// a Device `/CS` remapped through `/DefaultGray`, `/DefaultRGB` or `/DefaultCMYK` arrives as
/// the default's space and still counts.
///
///
/// `replaced` answers whether a space is read as DeviceCMYK ([`Options::icc_cmyk`]): it does not
/// count. A soft mask group is not asked for: its sources are never replaced. `None`: not such a
/// scope.
fn spaced(
    scope: &Scope<'_>,
    mut replaced: impl FnMut(&ColorSpace) -> Result<bool, Error>,
) -> Result<Option<bool>, Error> {
    let (group, asked) = match scope {
        Scope::Page { group } | Scope::Form { group, .. } => (group, true),
        Scope::SoftMask { group, .. } => (group, false),
        _ => return Ok(None),
    };
    for space in group
        .iter()
        .flat_map(|g| [&g.space, &g.color_space])
        .flatten()
    {
        let device = matches!(
            **space,
            ColorSpace::DeviceGray | ColorSpace::DeviceRGB | ColorSpace::DeviceCMYK
        );
        if !(device || asked && replaced(space)?) {
            return Ok(Some(true));
        }
    }
    Ok(Some(false))
}

/// A colour space and whether [`Options::icc_cmyk`] reads it as DeviceCMYK, in a soft mask or
/// outside one: held, so that its address is not reused.
struct Replaced {
    space: Arc<ColorSpace>,
    in_mask: bool,
    answer: bool,
}

/// What [`Device::new`] derives from the geometry, the options, the pass and the planes before it
/// builds anything: a page record serves only a render whose phase B takes the fill list, and its
/// memory proof reads the planes' memory.
pub(crate) struct Shape {
    pass_rows: std::ops::Range<u32>,
    cols: std::ops::Range<u32>,
    names: Vec<Name>,
    /// The planes' memory of the device ([`Device::memory_now`]).
    pub(crate) memory: u64,
    /// The memory budget of the compositor: the limit less the planes' memory it does not hold.
    compose_memory: u64,
    /// The band rows.
    rows: u32,
    /// Phase B takes the fill list ([`Target::List`]).
    pub(crate) list: bool,
}

pub(crate) fn shape(
    g: &crate::Geometry,
    options: &Options,
    planes: &ifpdf_color::Planes,
    composing: bool,
    pass: &crate::Pass,
) -> Shape {
    // The rows of the pass (R2, R3): the buffers of the plates, bands and compositor — only
    // them.
    let pass_rows = pass.rows.clone().unwrap_or(0..g.height);
    let pass_rows = pass_rows.start.min(g.height)..pass_rows.end.min(g.height);
    // The page columns the buffers hold: a window's inside the page, otherwise all; the device
    // matrix, the clip and every painter stay the page's.
    let cols = pass.cols.clone().unwrap_or(0..g.width);
    let cols = cols.start.min(g.width)..cols.end.min(g.width);
    let rows_geometry = crate::Geometry {
        width: cols.end - cols.start,
        height: pass_rows.end - pass_rows.start,
        ..*g
    };
    // An RGB or gray device: the device planes and, with `alpha`, the alpha; no spot
    // colourants.
    let mut names: Vec<Name> = match options.process {
        crate::Process::Cmyk => PROCESS.iter().map(|name| Name::new(*name)).collect(),
        crate::Process::Rgb => DEVICE_RGB.iter().map(|name| Name::new(*name)).collect(),
        crate::Process::Gray => vec![Name::new(b"Gray")],
    };
    if options.process == crate::Process::Rgb && options.alpha {
        names.push(Name::new(b"Alpha"));
    }
    names.extend(planes.spots().iter().cloned());
    if planes.shared() {
        names.push(Name::new(b""));
    }
    let device_planes = options.process != crate::Process::Cmyk;
    let count = if device_planes {
        names.len()
    } else {
        planes.count()
    };
    let memory = planes_memory(&rows_geometry, options.bits, count);
    let smooth_memory = if options.smooth_mask {
        u64::from(rows_geometry.width) * u64::from(rows_geometry.height)
    } else {
        0
    };
    let memory = memory.saturating_add(smooth_memory);
    // The compositor: the plates are the planes of its page buffer, it counts their memory
    // (output in place); the device planes are not allocated.
    let planes_estimate = planes_memory(&rows_geometry, options.bits, count);
    // A streaming pass: the bands of the pass are joined into a copy at the output
    // (`crate::band::join`), so the base memory keeps room for it — the plates twice without
    // the compositor, once beside its page buffer (which holds the plates); the compositor,
    // the pipeline and every fill take only what is left. A page in memory
    // ([`crate::render`]) keeps its budgets: the compositor and the pipeline beside the mask.
    let join = if pass.streaming { planes_estimate } else { 0 };
    let memory = memory.saturating_add(join);
    let base = match (pass.streaming, composing) {
        (true, false) => memory,
        _ => memory.saturating_sub(planes_estimate),
    };
    let compose_memory = options.limits.memory.saturating_sub(base);
    let memory = if composing {
        memory.saturating_sub(planes_estimate)
    } else {
        memory
    };
    // The fill list: more than one band — phase B by bands. One thread — one band per pass: the
    // bands are needed for the threads, the passes hold the memory; the whole page — a write at
    // once, without a list. An explicit band height (tests A2, measurements) — at any number of
    // threads. A window render takes the list also where it holds the whole page in one band, so
    // that a store keeps its page record: by the options alone, whether they name a store or not,
    // since `Spent` with a store equals `Spent` without one. A rough window's render has no page
    // record and stays on the path of its rows.
    //
    let rows = match options.band_rows {
        0 if options.threads <= 1 => rows_geometry.height.max(1),
        0 => crate::list::band_rows(rows_geometry.width, names.len(), options.bits, composing),
        rows => rows,
    };
    let whole = pass_rows == (0..g.height);
    // Cut columns: the compositor's page buffer lives only in the band replays, which hold
    // them; the page compositor itself keeps the page.
    let cut = cols != (0..g.width) && composing;
    Shape {
        pass_rows,
        cols,
        names,
        memory,
        compose_memory,
        rows,
        list: g.height > rows || !whole || cut || options.window.is_some() && !options.rough_window,
    }
}

impl<'d> Device<'d> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        doc: &'d Document,
        layout: &Layout,
        options: &Options,
        planes: &ifpdf_color::Planes,
        color: &ifpdf_color::Options,
        library: Option<&'d ifpdf_font::Library>,
        composing: bool,
        gs_raster: bool,
        pass: &crate::Pass,
        kept: Option<crate::KeptDocument>,
    ) -> Result<Device<'d>, Error> {
        let g = &layout.geometry;
        let Shape {
            pass_rows,
            cols,
            names,
            memory,
            compose_memory,
            rows,
            list,
        } = shape(g, options, planes, composing, pass);
        // The links of the store, by the colour configuration.
        let table = kept.as_ref().map(|kept| kept.links(options));
        let mut converter = Converter::with_table(doc, planes, color, table)?;
        // The page of a CMYK device in the space of the proof profile, and its way back.
        let proof = match composing {
            true => converter.compose_under_proof()?,
            false => None,
        };
        let frame = Frame::new(g.width, g.height).ok_or(Error::Limit {
            what: "size",
            need: u64::from(g.width.max(g.height)),
            limit: u64::from(ifpdf_raster::MAX_SIDE),
        })?;
        // The free slots of `psdcmyk16` (planes 4 + S) — in the 16-bit compositor buffer by one
        // unnamed spot colourant (they are always equal; with `All` — its plane): its colourant is
        // given by blending and knockout, as for an unpainted spot colourant, and with it the
        // buffer is 'with spot colourants' for O1 (measurement M5). The output — the shared buffer
        // of the free slots. 8 bit (`tiffsep` does not output them) — without it.
        //
        let spot_channels = compose::spot_channels(
            planes.spots().len(),
            planes.free(),
            options.bits == Bits::Sixteen,
        );
        // Kind `luminosity` in the set — the gs integer rule of the
        // non-separable modes.
        let luminosity_gs = options
            .color_gs
            .union(options.rollback.color_gs)
            .has(ifpdf_color::ColorKind::Luminosity);
        let device_planes = options.process != crate::Process::Cmyk;
        // Cv → 8 bits of every band and of the compositor on a CMYK device.
        let eight = band_eight(options);
        let mut compose = composing.then(|| {
            let mut compose = compose::Compose::new(
                g.width,
                g.height,
                spot_channels,
                compose_memory,
                options.limits.pixels,
                options.bits == Bits::Sixteen,
                options.gs_mode,
                (options.rollback.softlight16_iso, luminosity_gs),
                None,
            );
            if device_planes {
                compose.set_device(converter.output_space(), options.alpha, !gs_raster);
            } else {
                //
                //
                compose.set_glyph_bitmap(options.glyph_bitmap_in_compositor || !gs_raster);
                compose.set_plain(!gs_raster);
                if let Some(back) = proof {
                    compose.set_proof(converter.output_space(), back);
                }
            }
            compose.set_eight(compose_eight(eight, &converter));
            // The screen input reads the option.
            compose.set_screen(options.screen);
            compose
        });
        if memory > options.limits.memory {
            return Err(Error::Limit {
                what: "memory",
                need: memory,
                limit: options.limits.memory,
            });
        }
        // The CMYK plates of a page without the compositor are the screen input themselves
        // (`tiffsep1`); with the compositor (a gray device) it maps the paints.
        let screen = options.screen && !composing;
        let (target, sink) = if list {
            let mut jobs = Vec::new();
            let mut y0 = pass_rows.start;
            while y0 < pass_rows.end {
                let y1 = y0.saturating_add(rows).min(pass_rows.end);
                let band = Band::new(
                    g.width,
                    g.height,
                    y0..y1,
                    options.bits,
                    options.limits.memory,
                    names.iter().cloned(),
                    options.smooth_mask,
                    eight,
                )
                .with_screen(screen)
                .with_cols(cols.clone())
                .with_cancel(options.cancel.clone());
                let replay = composing.then(|| {
                    compose::Replay::new(
                        cols.clone(),
                        g.height,
                        y0..y1,
                        (
                            options.bits == Bits::Sixteen,
                            options.gs_mode,
                            options.rollback.softlight16_iso,
                            luminosity_gs,
                        ),
                        compose_memory,
                    )
                });
                jobs.push(Job::new(band, replay));
                y0 = y1;
            }
            // A cheap page: without the compositor and the 'smooth colour' mask, the band height
            // is its own; a short list is repeated by one band for the whole pass
            // ([`Pipeline::settle`]).
            let single =
                (options.band_rows == 0 && !composing && !options.smooth_mask && jobs.len() > 1)
                    .then(|| {
                        let band = Band::new(
                            g.width,
                            g.height,
                            pass_rows.clone(),
                            options.bits,
                            options.limits.memory,
                            names.iter().cloned(),
                            false,
                            eight,
                        )
                        .with_screen(screen)
                        .with_cols(cols.clone())
                        .with_cancel(options.cancel.clone());
                        Job::new(band, None)
                    });
            let pipe = Pipeline::new(
                jobs,
                options.threads,
                (options.limits.pixels, pass.carry.pixels),
                compose_memory,
            )
            .with_cancel(options.cancel.clone());
            let pipe = Arc::new(match single {
                Some(job) => pipe.with_single(job),
                None => pipe,
            });
            let planes = names.len();
            let sink = |pipe: &Arc<Pipeline>| {
                crate::list::Sink::new(Arc::clone(pipe), planes, options.bits)
            };
            let compose_sink = composing.then(|| sink(&pipe));
            (Target::List(sink(&pipe)), compose_sink)
        } else {
            // The 'smooth colour' mask of the side: a source per pixel, a write by another
            // drawing removes it.
            let band = Band::new(
                g.width,
                g.height,
                0..g.height,
                options.bits,
                options.limits.memory,
                names,
                options.smooth_mask,
                eight,
            )
            .with_screen(screen)
            .with_cols(cols.clone())
            .with_cancel(options.cancel.clone());
            (Target::Band(band), None)
        };
        if let (Some(compose), Some(sink)) = (compose.as_mut(), sink) {
            compose.set_sink(sink);
        }
        let mut device = Device {
            doc,
            width: g.width,
            height: g.height,
            rows: pass_rows,
            cols,
            carry: pass.carry,
            bits: options.bits,
            eight,
            screen,
            codes: screen && options.process == crate::Process::Cmyk && planes.spots().is_empty(),
            frame,
            // A window keeps the page's default clip: painters derive geometry from the clip box
            // (the shading layout `R`, the stroke bounds), so a clip cut by the window would change
            // pixels inside it. The bands hold only the window's rows and the output only its
            // columns.
            base: Arc::new(Area::Rect(layout.clip)),
            turned: None,
            cache: ClipCache::new(CACHE_ENTRIES, options.limits.clip_cache),
            cut_cache: ClipCache::new(CACHE_ENTRIES, options.limits.clip_cache),
            bounds: Vec::new(),
            same: Vec::new(),
            walks: walks::Walks::default(),
            target,
            list: ListEnd {
                threads: options.threads.max(1),
                ..ListEnd::default()
            },
            converter: Some(converter),
            replaces: options.icc_cmyk != crate::IccCmyk::Convert,
            cmyk: Arc::new(ColorSpace::DeviceCMYK),
            replaced: [None, None],
            ink: Ink::new(planes),
            mask: vec![false; planes.count()],
            capacity: planes.capacity(),
            free: planes.free(),
            shared: planes.shared(),
            unready: Features::new(),
            exact_index: BTreeMap::new(),
            equivalents: Vec::new(),
            compose,
            // `-dNOCACHE`, beside the compositor setup.
            no_glyph_cache: options.keys.no_glyph_cache,
            image_filter: options.image_filter,
            samples: crate::image::SampleRules::new(options),
            rollback: options.rollback,
            shading: crate::shading::Page::new(layout.geometry.device),
            color: ColorSpent::default(),
            names: 0,
            icc_alternate: 0,
            group_cie: 0,
            bpc_iso: 0,
            bpc_key: 0,
            do_intent: None,
            do_black_point: None,
            limits: options.limits,
            planes_memory: memory,
            draft: options.draft,
            viewer_appearances: options.viewer_appearances,
            cancel: options.cancel.clone(),
            kept,
            spent: Spent {
                memory,
                fill_gs_differs: u64::from(layout.widened),
                ..Spent::default()
            },
            error: None,
            unexpected: Features::new(),
            tiling_queue: tiles::Queue::default(),
            tiling_next: false,
            fs_open: Vec::new(),
            fs_want: None,
            fs_next: None,
            fs_seen: std::collections::VecDeque::new(),
            tilings: Vec::new(),
            cell_signs: tiles::CellSigns::new(options),
            offset: (0, 0),
            tiling_standard: Vec::new(),
            tiling_first: std::collections::HashMap::new(),
            sample_memory: 0,
            bands: Bands::default(),
            tiling_parts: None,
            text_stroked: None,
            tiling_spans: Vec::new(),
            gather: None,
            aside: 0,
            double: 0,
            twice: Vec::new(),
            in_fill_stroke: false,
            frame_reads: true,
            far: false,
            images: crate::image::Page::new(&options.limits, options.draft),
            omitted: ifpdf_model::Omissions::default(),
            repaired: ifpdf_model::RepairedSet::default(),
            noted: ifpdf_model::RepairedSet::default(),
            outers: Vec::new(),
            folded: Folds::default(),
            folded_mends: Folds::default(),
            left: None,
            mends: Mends::default(),
            font_said: Vec::new(),
            records_mended: None,
            records_omitted: None,
            culled: None,
            colour_out: ColourOut::default(),
            last_op: None,
            mask_drops: Live::new(),
            mask_left: None,
            group_text: None,
            resources: None,
            media: ifpdf_model::Rect {
                left: 0.0,
                bottom: 0.0,
                right: 0.0,
                top: 0.0,
            },
            recipe: options.profiles.recipe(),
            text: match library {
                Some(library) => {
                    let limits = options.fonts.limits();
                    let fonts = ifpdf_font::Fonts::new(doc, library, &limits)
                        .map_err(|e| Error::Pdf(font_error(&e)))?;
                    Some(text::Text::new(fonts, options.axes()))
                }
                None => None,
            },
            marks: marked::Marks::new(doc, library, options.fonts.limits()),
            strokes: stroke::Strokes::new(layout, options, composing),
            glyph_scopes: 0,
            records_depth: 0,
            live: None,
            held: None,
            fonts: None,
            image_cut: ImageCut::new(g.width, g.height),
            ahead: crate::ahead::Call::new(AHEAD.with(std::cell::Cell::get)),
            #[cfg(test)]
            by_span: BY_SPAN.with(std::cell::Cell::get),
            uncut: false,
            region: None,
            wide: None,
            source: None,
            sites: Sites::default(),
            areas: None,
        };
        for crop in layout.turned.iter().chain(&layout.crop) {
            let path = crop.path();
            // On the finished picture, then times k: the matrix turns by right angles only, so the
            // area is a rectangle. The slanted clips of a turned page have k 1.
            let k = crop.times;
            let (base, frame) = if k == 1 {
                (Arc::clone(&device.base), device.frame)
            } else {
                let by = i32::from(k);
                let r = layout.clip;
                let page = ifpdf_raster::PixelRect {
                    x0: r.x0 / by,
                    y0: r.y0 / by,
                    x1: r.x1 / by,
                    y1: r.y1 / by,
                };
                let (w, h) = (g.width / u32::from(k), g.height / u32::from(k));
                let frame = Frame::new(w, h).unwrap_or(device.frame);
                (Arc::new(Area::Rect(page)), frame)
            };
            let limits = device.raster_limits();
            let result = clip(&base, &path, Rule::NonZero, 1.0, &frame, &limits)
                .map_err(|e| device.raster_error(e))?;
            if let Some((area, work)) = result {
                device.account(&work)?;
                device.base = Arc::new(match area {
                    area if k == 1 => area,
                    area => Area::Rect(crate::geometry::finer(area.outer(), k)),
                });
            }
        }
        if layout.turned.is_some() {
            let base = Arc::clone(&device.base);
            let outer = base.outer();
            device.turned = Some((base, outer));
        }
        Ok(device)
    }

    /// The rectangle that holds the base area: the area itself, or the box of a turned page's while
    /// the base is that page's own; none for another area, that of a pattern cell. Its readers take
    /// rows and columns from it to build a clip in; the pixels stay the base's.
    fn page_rect(&self) -> Option<ifpdf_raster::PixelRect> {
        match (&*self.base, &self.turned) {
            (Area::Rect(page), _) => Some(*page),
            (_, Some((base, outer))) if Arc::ptr_eq(base, &self.base) => Some(*outer),
            _ => None,
        }
    }

    /// The page's work: the render, the colour conversion (the memory of the colour caches — as a
    /// summand) and the fonts.
    pub(crate) fn spent(&self) -> Spent {
        let mut spent = self.spent;
        spent.memory = (spent.memory).max(self.bands.memory(self.list.threads));
        if let Some(compose) = &self.compose {
            let work = &self.merged(&compose.work);
            spent.pixels = spent.pixels.saturating_add(work.pixels);
            // `memory_now` already holds the live memory of the compositor: the peak takes its
            // place.
            spent.memory = spent.memory.max(
                self.memory_now()
                    .saturating_sub(work.memory)
                    .saturating_add(work.peak),
            );
            spent.masks = work.masks;
            spent.touched = work.touched;
        }
        spent.color = self.color_spent();
        spent.memory = spent.memory.saturating_add(spent.color.memory);
        for (kind, n) in [
            (
                ifpdf_color::ColorKind::Gray,
                spent
                    .color
                    .gray_exact
                    .saturating_add(spent.color.gray_first),
            ),
            (ifpdf_color::ColorKind::LabWhite, spent.color.lab_white),
            (ifpdf_color::ColorKind::Cal, spent.color.cal),
            (ifpdf_color::ColorKind::IntentDo, spent.color.intent_do),
            (ifpdf_color::ColorKind::Names, self.names_spent()),
            (
                ifpdf_color::ColorKind::IccAlternate,
                self.icc_alternate_spent(),
            ),
            (ifpdf_color::ColorKind::GroupCie, self.group_cie_spent()),
            (ifpdf_color::ColorKind::Bpc, self.bpc_key_spent()),
            (ifpdf_color::ColorKind::BpcIso, self.bpc_iso_spent()),
        ] {
            if let Some(slot) = spent.color_gs_differs.get_mut(kind.index()) {
                *slot = n;
            }
        }
        if let Some(text) = &self.text {
            spent.fonts = crate::FontSpent::of(&text.spent());
        } else if let Some(fonts) = self.fonts {
            spent.fonts = fonts;
        }
        spent
    }

    /// The compositor work of phase A with phase B's.
    fn merged(&self, work: &ifpdf_blend::Work) -> ifpdf_blend::Work {
        let b = &self.list.b;
        let mut work = work.clone();
        work.pixels = work.pixels.saturating_add(b.pixels);
        work.touched = work.touched.saturating_add(b.touched);
        for (x, y) in work.gs_differs.iter_mut().zip(b.gs_differs) {
            *x = x.saturating_add(y);
        }
        work.luminosity_differs = work.luminosity_differs.saturating_add(b.luminosity_differs);
        work.ko_iso_zero = work.ko_iso_zero.saturating_add(b.ko_iso_zero);
        work.peak = work.peak.saturating_add(b.peak);
        work
    }

    /// The colour counters now.
    pub(crate) fn color_snap(&self) -> ColorSnap {
        ColorSnap {
            color: self.color_spent(),
            names: self.names_spent(),
            icc_alternate: self.icc_alternate_spent(),
            group_cie: self.group_cie_spent(),
            bpc_iso: self.bpc_iso_spent(),
            bpc_key: self.bpc_key_spent(),
        }
    }

    /// The colour counters from `snap`, the converter off.
    fn set_snap(&mut self, snap: ColorSnap) {
        self.converter = None;
        self.color = snap.color;
        self.names = snap.names;
        self.icc_alternate = snap.icc_alternate;
        self.group_cie = snap.group_cie;
        self.bpc_iso = snap.bpc_iso;
        self.bpc_key = snap.bpc_key;
    }

    /// Phase A's state out of the device, after phase A and the steps after it that read no
    /// window, pass or band layout; `early` — the colour counters when the bands were collected.
    /// The device keeps none of it until [`Device::put_a`].
    pub(crate) fn take_a(&mut self, early: ColorSnap) -> StateA {
        let late = self.color_snap();
        let compose_live = self.compose.as_ref().map_or(0, |c| c.work.memory);
        let live = self
            .memory_now()
            .saturating_sub(self.planes_memory)
            .saturating_sub(compose_live);
        // A pass-local capture's bytes are in `live` from now on.
        self.held = None;
        // So are the boxes of unbuilt clips.
        self.bounds = Vec::new();
        self.same = Vec::new();
        let mut spent = std::mem::take(&mut self.spent);
        spent.memory = spent.memory.saturating_sub(self.planes_memory);
        // The numbers of any thread count. With the work left for one more decode than the page
        // takes, every decode of every count had room for its second charge: none refused, and
        // none fell to one thread.
        let threads = self.list.threads;
        let mut bands = std::mem::take(&mut self.bands);
        for (used, _) in &mut bands.needs {
            *used = used.saturating_sub(self.planes_memory);
        }
        spent.image_work = spent.image_work.saturating_sub(bands.second(threads));
        let most = (spent.image_work.saturating_add(bands.second)).saturating_add(bands.charge);
        bands.unknown |= most > self.limits.image_work;
        let compose = self.compose.as_mut().map(compose::Compose::take_a);
        let fonts = self
            .text
            .take()
            .map(|text| crate::FontSpent::of(&text.spent()));
        self.set_snap(ColorSnap::default());
        self.live = Some(0);
        StateA {
            spent,
            live,
            compose,
            fonts,
            early,
            late,
            equivalents: std::mem::take(&mut self.equivalents),
            limit: self.limits.memory,
            planes: self.planes_memory,
            threads,
            bands,
            codec_memory: self.limits.codec_memory,
        }
    }

    /// Phase A's state of a page record into the device: its counters at this device's thread
    /// count, its memory above this device's planes' memory, the colour counters `early` or after
    /// the converter is taken off.
    pub(crate) fn put_a(&mut self, a: &StateA, late: bool) {
        self.spent = Spent {
            memory: self.planes_memory.saturating_add(a.spent.memory),
            image_work: a.image_work(self.list.threads),
            ..a.spent
        };
        // [`Device::spent`] takes their peak at this device's count.
        self.bands = a.bands.clone();
        for (used, _) in &mut self.bands.needs {
            *used = used.saturating_add(self.planes_memory);
        }
        self.live = Some(a.live);
        if let (Some(compose), Some(state)) = (self.compose.as_mut(), a.compose.as_ref()) {
            compose.put_a(state);
        }
        self.text = None;
        self.fonts = a.fonts;
        self.set_snap(if late { a.late } else { a.early });
        self.equivalents = a.equivalents.clone();
    }

    /// Capture the fill list for a page record: the device's sink and the compositor's; `None` off
    /// the fill list. `limit`: the store's. `bound`: the bytes of a record whose render was cut
    /// ([`ImageCut::cut`]), `u64::MAX` for none.
    pub(crate) fn capture(
        &mut self,
        limit: u64,
        bound: u64,
    ) -> Option<Arc<std::sync::Mutex<crate::list::Capture>>> {
        let Target::List(sink) = &mut self.target else {
            return None;
        };
        let cut = Arc::clone(&self.image_cut.cut);
        let capture = Arc::new(std::sync::Mutex::new(crate::list::Capture::bounded(
            limit, cut, bound,
        )));
        sink.capture(&capture, 0);
        if let Some(sink) = self.compose.as_mut().and_then(compose::Compose::sink_mut) {
            sink.capture(&capture, 1);
        }
        Some(capture)
    }

    /// Capture the fill list for a pass-local page record: as [`Device::capture`], but past
    /// `limit` bytes or `walk` commands and runs the capture stops the run, and its bytes are
    /// held memory of this device; `None` off the fill list.
    pub(crate) fn capture_local(
        &mut self,
        limit: u64,
        walk: u64,
    ) -> Option<Arc<std::sync::Mutex<crate::list::Capture>>> {
        let Target::List(sink) = &mut self.target else {
            return None;
        };
        let capture = Arc::new(std::sync::Mutex::new(crate::list::Capture::stopping(
            limit, walk,
        )));
        sink.capture(&capture, 0);
        if let Some(sink) = self.compose.as_mut().and_then(compose::Compose::sink_mut) {
            sink.capture(&capture, 1);
        }
        self.held = Some(Arc::clone(&capture));
        Some(capture)
    }

    /// A page record's fill list through this device's sinks, by its own band layout; `false` — a
    /// hand-over saw the cancel flag. `local`: a pass of a pass-local record, which skips what
    /// misses its rows.
    pub(crate) fn replay(&mut self, capture: &crate::list::Capture, local: bool) -> bool {
        let Target::List(sink) = &mut self.target else {
            return true;
        };
        let compose = self.compose.as_mut().and_then(compose::Compose::sink_mut);
        capture.replay(&mut [Some(sink), compose], local)
    }

    /// The end of a served phase A: the windows to the bands and the cheap-page decision by
    /// the record's `pixels`; the record holds the page composition.
    pub(crate) fn seal_kept(&mut self, pixels: u64) {
        if let Some(compose) = self.compose.as_mut() {
            compose.flush();
        }
        if let Target::List(sink) = &mut self.target {
            sink.flush();
            sink.pipe().settle(pixels <= crate::list::CHEAP_PIXELS);
        }
    }

    /// The drawing refusals of the page; a font refusal leaves its show out.
    pub(crate) fn refused(&self) -> Vec<crate::census::Refused> {
        self.shading.refused.clone()
    }

    /// The text warnings: substitution of a non-embedded font, a type not by the key (class 2).
    pub(crate) fn take_text_warnings(&mut self) -> Vec<ifpdf_model::Warning> {
        self.text
            .as_mut()
            .map(text::Text::take_warnings)
            .unwrap_or_default()
    }

    fn color_spent(&self) -> ColorSpent {
        match &self.converter {
            Some(converter) => {
                let spent = converter.spent();
                //
                //
                //
                let d = usize::from(self.bits == Bits::Sixteen && !self.screen);
                ColorSpent {
                    function_ops: spent.function_ops,
                    links: spent.links,
                    decoded: spent.decoded,
                    memory: spent.memory,
                    gray_exact: spent.gray_exact.get(d).copied().unwrap_or(0),
                    gray_device: spent.gray_device.get(d).copied().unwrap_or(0),
                    gray_profile: spent.gray_profile.get(d).copied().unwrap_or(0),
                    gray_first: spent.gray_first.get(d).copied().unwrap_or(0),
                    lab_white: spent.lab_white.get(d).copied().unwrap_or(0),
                    cal: spent.cal.get(d).copied().unwrap_or(0),
                    intent_do: spent.intent_do.get(d).copied().unwrap_or(0),
                }
            }
            None => self.color,
        }
    }

    /// The count of the kind Ts5 at the render depth: from the converter, after it is taken off — a
    /// snapshot.
    fn names_spent(&self) -> u64 {
        match &self.converter {
            Some(converter) => {
                let d = usize::from(self.bits == Bits::Sixteen && !self.screen);
                converter.spent().names.get(d).copied().unwrap_or(0)
            }
            None => self.names,
        }
    }

    /// Count of kind C7 at the render depth: from the converter, after it is taken — the
    /// kept one.
    fn icc_alternate_spent(&self) -> u64 {
        match &self.converter {
            Some(converter) => {
                let d = usize::from(self.bits == Bits::Sixteen && !self.screen);
                converter.spent().icc_alternate.get(d).copied().unwrap_or(0)
            }
            None => self.icc_alternate,
        }
    }

    /// Count of kind C11 (`/UseBlackPtComp`) at the depth of the render.
    fn bpc_key_spent(&self) -> u64 {
        match &self.converter {
            Some(converter) => {
                let d = usize::from(self.bits == Bits::Sixteen && !self.screen);
                converter.spent().bpc_key.get(d).copied().unwrap_or(0)
            }
            None => self.bpc_key,
        }
    }

    /// Count of kind C12 (ISO 18619) at the depth of the render.
    fn bpc_iso_spent(&self) -> u64 {
        match &self.converter {
            Some(converter) => {
                let d = usize::from(self.bits == Bits::Sixteen);
                converter.spent().bpc_iso.get(d).copied().unwrap_or(0)
            }
            None => self.bpc_iso,
        }
    }

    /// Count of kind C10 (ISO 32000-2 §11.7.2) at the depth of the render.
    fn group_cie_spent(&self) -> u64 {
        match &self.converter {
            Some(converter) => {
                let d = usize::from(self.bits == Bits::Sixteen);
                converter.spent().group_cie.get(d).copied().unwrap_or(0)
            }
            None => self.group_cie,
        }
    }

    /// The colour conversion records of the page: warnings, gs complaints, not-ready kinds.
    pub(crate) fn take_notes(&mut self) -> Notes {
        self.color = self.color_spent();
        self.names = self.names_spent();
        self.icc_alternate = self.icc_alternate_spent();
        self.group_cie = self.group_cie_spent();
        self.bpc_iso = self.bpc_iso_spent();
        self.bpc_key = self.bpc_key_spent();
        self.converter
            .take()
            .map(Converter::finish)
            .unwrap_or_default()
    }

    /// The CMYK equivalents of the named planes `planes` — after the pass, before the converter
    /// is taken off ([`Device::take_notes`]): an equivalent that cannot be computed is the
    /// converter's `pdf.content` note, never a refusal; such a plane has no equivalent.
    ///
    pub(crate) fn equivalents(&mut self, planes: &ifpdf_color::Planes) -> Result<(), Error> {
        let Some(converter) = self.converter.as_mut() else {
            return Ok(());
        };
        let mut equivalents = Vec::with_capacity(planes.named());
        for plane in 0..planes.named() {
            match converter.equivalent_cmyk(plane)? {
                Equivalent::Frac(frac) => equivalents.push(Some(frac)),
                // A tint function with fewer results: the plate stays without an equivalent, its
                // note is drawn, never a refusal. An equivalent that cannot be computed: the
                // plate is painted, the composite lacks the ink, the note is the converter's.
                //
                Equivalent::Free | Equivalent::Drawn | Equivalent::Unready => {
                    equivalents.push(None)
                }
            }
        }
        self.equivalents = equivalents;
        Ok(())
    }

    /// The flags of the spaces whose colour conversion is a not-ready kind (`R5+`).
    pub(crate) fn unready(&self) -> Features {
        self.unready.clone()
    }

    /// The end of the page's run: open implicit groups close and the watch's glyphs of
    /// their shows go, then the run's error.
    pub(crate) fn take_error(&mut self) -> Option<Error> {
        self.fs_close_all();
        self.fs_seen_drop();
        self.error.take()
    }

    pub(crate) fn unexpected(&self) -> Features {
        self.unexpected.clone()
    }

    /// There was a path with a point beyond ±2²³ pixels.
    pub(crate) fn far(&self) -> bool {
        self.far
    }

    /// A point beyond ±2²³ pixels (a shading).
    pub(crate) fn mark_far(&mut self) {
        self.far = true;
    }

    /// The render's threads ([`crate::Options::threads`], at least 1): image decodes take them
    /// too.
    pub(crate) fn threads(&self) -> usize {
        self.list.threads
    }

    pub(crate) fn frame(&self) -> &Frame {
        &self.frame
    }

    /// The memory estimate now: the planes, the clip cache, the mesh cache.
    pub(crate) fn memory_now(&self) -> u64 {
        let live = self.live.unwrap_or_else(|| {
            self.cache
                .memory()
                .saturating_add(self.cut_cache.memory())
                .saturating_add(self.shading.memory())
                .saturating_add(self.base.memory())
                .saturating_add(self.text.as_ref().map_or(0, text::Text::held))
                .saturating_add(self.sample_memory)
                .saturating_add(self.images.cache_memory())
                .saturating_add(self.cell_signs.memory())
        });
        let held = self.held.as_ref().map_or(0, |capture| {
            capture.lock().unwrap_or_else(|e| e.into_inner()).held()
        });
        // A weak key holds its node's allocation, not its contents.
        let decision = size_of::<Decision>() + size_of::<Clip>() + 2 * size_of::<usize>();
        let bounds = (self.bounds.capacity() as u64).saturating_mul(decision as u64);
        let same = 2 * size_of::<Weak<Clip>>() + size_of::<Clip>() + 2 * size_of::<usize>();
        let same = (self.same.capacity() as u64).saturating_mul(same as u64);
        let bounds = bounds.saturating_add(same);
        // The marks of a cell being recorded.
        let record = match &self.target {
            Target::Record(record) => record.bytes(),
            _ => 0,
        };
        self.planes_memory
            .saturating_add(record)
            .saturating_add(live)
            .saturating_add(self.sources_memory())
            .saturating_add(held)
            .saturating_add(bounds)
            .saturating_add(self.compose.as_ref().map_or(0, |c| c.work.memory))
    }

    /// The limits of one fill or region: the remainder of the page's work and memory, the bytes an
    /// image draw holds (`images.held`: its output, its colour cache) counted.
    pub(crate) fn raster_limits(&self) -> ifpdf_raster::Limits {
        ifpdf_raster::Limits {
            edges: self.limits.edges,
            records: self.limits.records,
            work: self.limits.work.saturating_sub(self.spent.work),
            memory: self
                .limits
                .memory
                .saturating_sub(self.memory_now().saturating_add(self.images.held)),
        }
    }

    /// [`Device::raster_limits`] beside `held` bytes that [`Device::memory_now`] does not count.
    pub(crate) fn limits_beside(&self, held: u64) -> ifpdf_raster::Limits {
        let mut limits = self.raster_limits();
        limits.memory = limits.memory.saturating_sub(held);
        limits
    }

    /// A rasterizer refusal — in the numbers of the page.
    pub(crate) fn raster_error(&self, error: ifpdf_raster::Error) -> Error {
        let ifpdf_raster::Error::Limit { what, need, .. } = error;
        match what {
            "work" => Error::Limit {
                what,
                need: self.spent.work.saturating_add(need),
                limit: self.limits.work,
            },
            "memory" => Error::Limit {
                what,
                need: self.memory_now().saturating_add(need),
                limit: self.limits.memory,
            },
            "edges" => Error::Limit {
                what,
                need,
                limit: self.limits.edges as u64,
            },
            _ => Error::Limit {
                what,
                need,
                limit: self.limits.records,
            },
        }
    }

    /// Keep the path sites of the next drawing.
    pub(crate) fn log_sites(&mut self) {
        self.sites.log = Some(Vec::new());
    }

    /// The path sites of the drawing that ended, `None` where it reached none.
    ///
    pub(crate) fn take_sites(&mut self) -> Option<Arc<[Site]>> {
        self.sites
            .log
            .take()
            .filter(|log| !log.is_empty())
            .map(Arc::from)
    }

    /// The path sites the next drawing reached in the put (`None` after it).
    ///
    pub(crate) fn plan_sites(&mut self, plan: Option<&Arc<[Site]>>) {
        self.sites.plan = plan.map(|plan| (Arc::clone(plan), 0));
    }

    /// The start of a path site: its index in a put's log, and in a replay its outside work on
    /// record. The sites are counted per drawing from the start of each site function, so a put
    /// and a replay align; a site of another kind has no record.
    fn site(&mut self, stroke: bool) -> (Option<usize>, Option<Outside>) {
        let at = self.sites.log.as_mut().map(|log| {
            log.push(Site {
                stroke,
                outside: None,
            });
            log.len() - 1
        });
        let planned = self.sites.plan.as_mut().and_then(|(plan, next)| {
            let site = plan.get(*next);
            *next += 1;
            site.filter(|site| site.stroke == stroke)
                .and_then(|site| site.outside.clone())
        });
        (at, planned)
    }

    /// The last site is built once more, as the same one.
    fn site_again(&mut self) {
        if let Some(log) = &mut self.sites.log {
            log.pop();
        }
        if let Some((_, next)) = &mut self.sites.plan {
            *next = next.saturating_sub(1);
        }
    }

    /// The sites the replay served by the shortcut so far and the paints it passed in runs,
    /// taken.
    pub(crate) fn take_shortcuts(&mut self) -> (u64, u64) {
        (
            std::mem::take(&mut self.sites.shortcuts),
            std::mem::take(&mut self.sites.units),
        )
    }

    /// No implicit group of a `B`, `b` is open, so a quiet operator right after another changes
    /// nothing the first did not.
    pub(crate) fn no_group_open(&self) -> bool {
        self.fs_open.is_empty()
    }

    /// An operator whose operands and state the device does not read
    /// ([`OpKind::Name`] with its name, [`OpKind::Quiet`] without).
    pub(crate) fn operator_stateless(&mut self, name: Option<OpName>) -> Flow {
        if self.stopped() {
            return Flow::Stop;
        }
        self.fs_operator();
        if let Some(name) = name
            && let Err(error) = self.compose_operator(name)
        {
            return self.fail(error);
        }
        self.operator_common();
        self.do_intent = None;
        self.do_black_point = None;
        Flow::Continue
    }

    /// The part of [`Sink::operator`] every operator takes after the compositor's.
    fn operator_common(&mut self) {
        // An operator of a cell or a glyph runs before the outer paint's own is over.
        if self.outers.is_empty() {
            self.left = None;
            self.font_said.clear();
        }
        if self
            .text_stroked
            .is_some_and(|(depth, ..)| depth == self.tilings_depth())
        {
            self.text_stroked = None;
        }
        // The end of a show (its operator event): the watch's glyphs of its paints go.
        if !self.fs_seen.is_empty() && self.fs_open.is_empty() {
            self.fs_seen_drop();
        }
    }

    /// A put: the outside work of the site at `at`.
    fn keep_site(&mut self, at: usize, outside: Outside) {
        if let Some(site) = self.sites.log.as_mut().and_then(|log| log.get_mut(at)) {
            site.outside = Some(outside);
        }
    }

    /// The work of a fill or region — into the page's count.
    pub(crate) fn account(&mut self, work: &Work) -> Result<(), Error> {
        self.spent.edges = self.spent.edges.max(work.edges);
        self.spent.records = self.spent.records.max(work.records);
        self.spent.work = self.spent.work.saturating_add(work.total());
        let touched = u64::from(work.touched > 0);
        self.spent.fill_gs_differs = self.spent.fill_gs_differs.saturating_add(touched);
        let memory = self.memory_now().saturating_add(work.memory);
        self.spent.memory = self.spent.memory.max(memory);
        if self.spent.work > self.limits.work {
            return Err(Error::Limit {
                what: "work",
                need: self.spent.work,
                limit: self.limits.work,
            });
        }
        Ok(())
    }

    /// The clip region of a node: from the nearest ancestor in the cache or from the page clip down
    /// the chain, without recursion; each computed node goes into the cache.
    pub(crate) fn area(&mut self, node: &Arc<Clip>) -> Result<Arc<Area>, Error> {
        self.area_on(node, None)
    }

    /// The clip region of a node above the base `base` instead of the device base — the whole
    /// chain, bypassing the cache (the cell frame of a tiling pattern without a pattern drawing
    /// region).
    pub(crate) fn area_over(
        &mut self,
        node: &Arc<Clip>,
        base: Arc<Area>,
    ) -> Result<Arc<Area>, Error> {
        self.area_on(node, Some(base))
    }

    fn area_on(&mut self, node: &Arc<Clip>, over: Option<Arc<Area>>) -> Result<Arc<Area>, Error> {
        let cached = over.is_none();
        if cached {
            self.whole_base()?;
        }
        let base = over.unwrap_or_else(|| Arc::clone(&self.base));
        let mut chain: Vec<Arc<Clip>> = Vec::new();
        let mut current = Arc::clone(node);
        let mut area = loop {
            if let Clip::Page = *current {
                break Arc::clone(&base);
            }
            if cached && let Some(area) = self.cache.get(&current) {
                break area;
            }
            let parent = match current.parent() {
                Some(parent) => Arc::clone(parent),
                None => break Arc::clone(&base),
            };
            chain.push(current);
            current = parent;
        };
        while let Some(node) = chain.pop() {
            area = self.build_node(&node, area, &base, cached)?;
            if cached {
                self.cache.insert(node, Arc::clone(&area));
            }
            self.spent.memory = self.spent.memory.max(self.memory_now());
        }
        Ok(area)
    }

    /// The area of the clip node `node` over its parent's area `area` (`base` for the page clip).
    /// `whole`: a chain over the device's base, not over another one or the held area; outside a
    /// tiling cell, whose base is its tile's, it is the node's whole area on the page, which a put
    /// keeps and a served call takes from the record.
    fn build_node(
        &mut self,
        node: &Arc<Clip>,
        area: Arc<Area>,
        base: &Arc<Area>,
        whole: bool,
    ) -> Result<Arc<Area>, Error> {
        crate::image::charge(self, crate::limits::CLIP_NODE)?;
        let whole = whole && !self.in_tile();
        if whole && let Some(area) = self.kept_area(node)? {
            return Ok(area);
        }
        Ok(match &**node {
            Clip::Path {
                path,
                ctm,
                rule,
                flatness,
                ..
            } => {
                let raster = raster_path(&path.segments, ctm.gs, self.offset);
                let far = raster.beyond_fixed();
                self.far |= far;
                let limits = self.raster_limits();
                let (rule, coverage) = (raster_rule(*rule), self.path_coverage());
                let frame = &self.frame;
                let result = clip_with(&area, &raster, rule, coverage, *flatness, frame, &limits)
                    .map_err(|e| self.raster_error(e))?;
                match result {
                    Some((next, work)) => {
                        self.account(&work)?;
                        let next = Arc::new(next);
                        if whole {
                            self.keep_area(node, &next, &work, far);
                        }
                        next
                    }
                    // No path and no current point — the clip does not change (G10).
                    None => area,
                }
            }
            // A text clip.
            Clip::Text {
                glyphs,
                flatness,
                implicit,
                ..
            } => self.text_clip_area(area, glyphs, *flatness, *implicit)?,
            Clip::Page => Arc::clone(base),
        })
    }

    /// The clip of `node` for a reader of a cut window that knows the node's own box `bound`
    /// ([`LazyClip::Bound`]): [`Device::held_clip`], which keeps the box of the whole. The raster
    /// scans a path from the box of the clip it is built over, so an area over the base `page ∩ H` may
    /// lack or move a pixel at the end of a span also where `bound` lies in H. Such an area only a
    /// rough render takes ([`Device::held_area_of`]), in a tile not even that: the cell's own clips
    /// tell its pixels.
    pub(crate) fn cut_clip(
        &mut self,
        node: &Arc<Clip>,
        bound: ifpdf_raster::PixelRect,
    ) -> Result<Arc<Area>, Error> {
        if self.image_cut.rough
            && !self.in_tile()
            && let Some(page) = self.page_rect()
        {
            if self.image_cut.misses(&bound) {
                self.image_cut.mark_cut();
                return Ok(Arc::new(Area::Runs(Runs::default())));
            }
            return self.held_area_of(node, self.image_cut.held.intersect(&page));
        }
        self.held_clip(node)
    }

    /// The clip area of `node` in a rough render, built over the base within `held` (page ∩ H; of a
    /// turned page its box ∩ H). A whole area in the cache is cut to it; the cut areas go to
    /// [`Device::cut_cache`]. The build makes the render's work depend on H, so it cuts the record
    /// ([`ImageCut::cut`]).
    fn held_area_of(
        &mut self,
        node: &Arc<Clip>,
        held: ifpdf_raster::PixelRect,
    ) -> Result<Arc<Area>, Error> {
        let base = Arc::new(text::meet(&self.base, &Area::Rect(held)));
        let mut chain: Vec<Arc<Clip>> = Vec::new();
        let mut current = Arc::clone(node);
        // The cut area the chain starts from.
        let mut area = loop {
            if let Clip::Page = *current {
                break Arc::clone(&base);
            }
            if let Some(area) = self.cut_cache.get(&current) {
                break area;
            }
            if let Some(area) = self.cache.get(&current) {
                let area = Arc::new(text::meet(&area, &base));
                self.cut_cache.insert(current, Arc::clone(&area));
                break area;
            }
            let parent = match current.parent() {
                Some(parent) => Arc::clone(parent),
                None => break Arc::clone(&base),
            };
            chain.push(current);
            current = parent;
        };
        while let Some(node) = chain.pop() {
            area = self.build_node(&node, area, &base, false)?;
            self.image_cut.mark_cut();
            self.cut_cache.insert(node, Arc::clone(&area));
            self.spent.memory = self.spent.memory.max(self.memory_now());
        }
        Ok(area)
    }

    /// The clip area a draw reads: [`Device::area`], in a rough render cut to the held area
    /// ([`Device::clip_of`]).
    pub(crate) fn draw_area(&mut self, node: &Arc<Clip>) -> Result<Arc<Area>, Error> {
        if self.image_cut.rough {
            self.clip_of(node)
        } else {
            self.frame_clip(node)
        }
    }

    /// The clip of `node` for a fact reader that does not walk a path (the image draw, `sh`, a soft
    /// mask's frame): in a cut window and a draw in page device coordinates, by
    /// [`Device::lazy_clip`] and [`Device::cut_clip`]; otherwise the whole area. As a path's draw,
    /// it notes a clip it meets unbuilt ([`Device::note_unbuilt`]).
    pub(crate) fn clip_of(&mut self, node: &Arc<Clip>) -> Result<Arc<Area>, Error> {
        let cuttable = self.cuttable();
        self.note_unbuilt(cuttable, node);
        // The area of a tall tile: what needs its rows past H asks [`Device::whole_base`].
        if matches!((&**node, &*self.base), (Clip::Page, Area::Cut { .. })) {
            return Ok(Arc::clone(&self.base));
        }
        if !self.image_cut.rows_cut() || !cuttable {
            return self.frame_clip(node);
        }
        match self.lazy_clip(node)? {
            LazyClip::Area(area) => Ok(area),
            LazyClip::Bound(bound) => self.cut_clip(node, bound),
        }
    }

    /// A fill of the path `path` by the rule `rule` in the state `state` with the values and the
    /// mask `ink`, `mask`.
    fn fill(
        &mut self,
        path: &ifpdf_content::Path,
        rule: FillRule,
        state: &GState<'_>,
    ) -> Result<(), Error> {
        let runs = self.fill_runs(path, rule, state, true)?;
        if runs.is_empty() && !self.uncut {
            return Ok(());
        }
        if self.composing() {
            let result = self.compose_marks(runs, state);
            // The list R4 — of this fill only, and when there was no painting (a glyph collection).
            self.twice = Vec::new();
            return result;
        }
        self.put_runs(&runs)
    }

    /// What a later object or the text object's group reads of its rows past the window is a yes
    /// or no that a search answers ([`Device::uncut_reads`]); its notes are those of the
    /// window's rows.
    ///
    pub(crate) fn path_cut(&self, state: &GState<'_>, stroke: bool) -> bool {
        let color = if stroke { &state.stroke } else { &state.fill };
        !matches!(&*color.space, ColorSpace::Pattern { .. }) && self.on_page()
    }

    /// A draw lands in page pixels and may be cut to H: [`Device::cuttable`], a tile of more rows
    /// than a block and than H, or a Type 3 glyph that no glyph cache takes, on either.
    ///
    pub(crate) fn on_page(&self) -> bool {
        self.cuttable()
            || !self.tiling_collecting()
                && self.glyph_on_page()
                && (self.tall_tile() || !self.in_tile() && self.offset() == (0, 0))
    }

    /// The paths a window may cull among those it cuts ([`Device::cull_facts`]): under the
    /// compositor those with no reader of the whole path ([`Device::whole_path_readers`]), or
    /// with overprint alone, in mode Normal and not a part of `B`, `b`.
    fn path_cull(&self, state: &GState<'_>, stroke: bool) -> bool {
        if !self.cuttable() || !self.path_cut(state, stroke) {
            return false;
        }
        // A rough render cuts the paths whose runs a consumer of the compositor reads whole.
        if self.image_cut.rough || !self.composing() {
            return true;
        }
        let (other, overprint) = self.whole_path_readers(state, stroke);
        !other
            && (!overprint
                || (compose::mode_of(&state.blend) == ifpdf_blend::Mode::Normal
                    && !self.in_fill_stroke))
    }

    /// The look [`Device::uncut_reads`] asks about a path: a part of `B`, `b` leaves the mask to
    /// the pair's group, which takes it whatever the parts paint ([`compose::Look::of_part`]).
    fn path_look(&self, look: compose::Look) -> compose::Look {
        match self.in_fill_stroke {
            true => look.of_part(),
            false => look,
        }
    }

    /// The uncut nonemptiness of a cut composed fill of the device path `raster` whose window
    /// `rows` built no span ([`ifpdf_raster::fill_search`]): its clip node read as the uncut
    /// call reads it, the work into the page's count.
    fn fill_search_uncut(
        &mut self,
        raster: &ifpdf_raster::Path,
        clip: &Arc<Clip>,
        (rule, coverage, variant, flatness): (Rule, Coverage, ifpdf_raster::Variant, f64),
        rows: (i32, i32),
    ) -> Result<bool, Error> {
        let reach = ifpdf_raster::reach_rows(raster, 0.0);
        self.search_clip(clip, rows, &mut |dev, area, (within, held)| {
            if let (Some(within), Some(reach)) = (within, reach)
                && misses(reach, within)
            {
                return Ok(false);
            }
            let limits = dev.limits_beside(held);
            let fill = Fill {
                rule,
                coverage,
                variant,
                flatness,
                clip: area,
                frame: &dev.frame,
                limits: &limits,
            };
            let (any, mut work) = ifpdf_raster::fill_search(raster, &fill, Some(rows), within)
                .map_err(|e| dev.raster_error(e))?;
            work.memory = work.memory.saturating_add(held);
            dev.account(&work)?;
            Ok(any)
        })
    }

    /// H's rows for the area that a shading pattern paints, an object of its own or a part of `B`,
    /// `b` in page device coordinates. `road`: the clip of a site that a rough render sends down the
    /// exact road, `None` for a path filled by the shading, which has a rough road of its own
    /// ([`Device::exact_road`]). Asked once for an object: what reads the region later takes the rows
    /// from [`Device::region`].
    pub(crate) fn region_rows(&mut self, road: Option<&Clip>) -> ifpdf_raster::Rows {
        if !self.exact_road(road) || !self.on_page() {
            return None;
        }
        // The box is looked for in such a window alone, so the counters depend on its side.
        self.image_cut.unbuilt |= self.image_cut.window;
        self.image_cut.path_window(true)
    }

    /// Whether a region painted by a pattern is built as in an exact render: always in one, and in a
    /// rough one where that builds it whole, in a tile and under the page's own clip `road`.
    pub(crate) fn exact_road(&self, road: Option<&Clip>) -> bool {
        !self.image_cut.rough || self.in_tile() || matches!(road, Some(Clip::Page))
    }

    /// The area of the uncut box `outer` whose rows of the window `rows` are `runs`.
    pub(crate) fn region_area(
        &mut self,
        runs: Runs,
        outer: ifpdf_raster::PixelRect,
        rows: (i32, i32),
    ) -> Area {
        // A stroke leaves out what lies beside the window's columns too.
        if runs.bounds() == Some(outer) {
            return Area::Runs(runs);
        }
        self.image_cut.mark_cut();
        let y0 = rows.0.clamp(outer.y0, outer.y1);
        let held = ifpdf_raster::PixelRect {
            y0,
            y1: rows.1.clamp(y0, outer.y1),
            ..outer
        };
        Area::Cut { outer, held, runs }
    }

    /// The box of the pixels that the uncut fill of the device path `raster` in `state` marks,
    /// as `variant`, and the work that finds it, which no window changes.
    pub(crate) fn fill_box_uncut(
        &mut self,
        raster: &ifpdf_raster::Path,
        state: &GState<'_>,
        rule: FillRule,
        variant: ifpdf_raster::Variant,
    ) -> Result<(Option<ifpdf_raster::PixelRect>, areas::Tally), Error> {
        let how = (
            raster_rule(rule),
            self.path_coverage(),
            variant,
            state.flatness,
        );
        self.fill_walk_uncut(raster, &state.clip, how, &mut tiles::box_seen)
    }

    /// The box that the boxes `seen` gives of the blocks of the pixels that the uncut fill of the
    /// device path `raster` marks under the clip `clip` make, and the work, with that of `seen`.
    fn fill_walk_uncut(
        &mut self,
        raster: &ifpdf_raster::Path,
        clip: &Arc<Clip>,
        (rule, coverage, variant, flatness): (Rule, Coverage, ifpdf_raster::Variant, f64),
        seen: &mut tiles::Seen<'_>,
    ) -> Result<(Option<ifpdf_raster::PixelRect>, areas::Tally), Error> {
        let how = (rule, coverage, variant, flatness);
        self.fill_walk_rows(raster, clip, how, None, seen)
    }

    /// [`Device::fill_walk_uncut`] of the rows `only` alone (`None`: of all).
    fn fill_walk_rows(
        &mut self,
        raster: &ifpdf_raster::Path,
        clip: &Arc<Clip>,
        (rule, coverage, variant, flatness): (Rule, Coverage, ifpdf_raster::Variant, f64),
        only: ifpdf_raster::Rows,
        seen: &mut tiles::Seen<'_>,
    ) -> Result<(Option<ifpdf_raster::PixelRect>, areas::Tally), Error> {
        let reach = ifpdf_raster::reach_rows(raster, 0.0);
        self.region_box(clip, &mut |dev, area, (within, held)| {
            let within = match (within, only) {
                (Some(a), Some(b)) => Some((a.0.max(b.0), a.1.min(b.1))),
                (a, b) => a.or(b),
            };
            if within.is_some_and(|(from, to)| from >= to) {
                return Ok((None, Work::default()));
            }
            if let (Some(within), Some(reach)) = (within, reach)
                && misses(reach, within)
            {
                return Ok((None, Work::default()));
            }
            let limits = dev.limits_beside(held);
            let fill = Fill {
                rule,
                coverage,
                variant,
                flatness,
                clip: area,
                frame: &dev.frame,
                limits: &limits,
            };
            let mut taken = tiles::Taken::new(seen, &limits);
            let walk =
                ifpdf_raster::fill_walk(raster, &fill, within, &mut |runs| taken.block(runs));
            taken.done(walk).map_err(|e| dev.raster_error(e))
        })
    }

    /// The box that `probe` finds under the clip `node`, a block of a cut clip's rows at a time
    /// ([`Device::search_clip`]), and the work of it all as one.
    pub(crate) fn region_box(
        &mut self,
        node: &Arc<Clip>,
        probe: &mut BoxProbe<'_, Self>,
    ) -> Result<(Option<ifpdf_raster::PixelRect>, areas::Tally), Error> {
        self.held_clip(node)?;
        let before = self.spent.work;
        // The peaks of the search alone, then those of the page again.
        let peaks = (self.spent.edges, self.spent.records, self.spent.memory);
        (self.spent.edges, self.spent.records, self.spent.memory) = Default::default();
        let mut outer: Option<ifpdf_raster::PixelRect> = None;
        let mut peak = Work::default();
        let found = self.search_clip(node, NO_ROWS, &mut |dev, area, block| {
            let spent = dev.spent.work.saturating_sub(before);
            let (own, work) = probe(dev, area, block)?;
            peak.need.work = peak.need.work.max(spent.saturating_add(work.need.work));
            peak.need.memory = (peak.need.memory).max(work.need.memory.saturating_add(block.1));
            dev.account(&Work {
                memory: work.memory.saturating_add(block.1),
                ..work
            })?;
            outer = joined(outer, own);
            Ok(false)
        });
        (peak.edges, peak.records) = (self.spent.edges, self.spent.records);
        peak.memory = self.spent.memory.saturating_sub(self.memory_now());
        self.spent.edges = self.spent.edges.max(peaks.0);
        self.spent.records = self.spent.records.max(peaks.1);
        self.spent.memory = self.spent.memory.max(peaks.2);
        found?;
        let total = self.spent.work.saturating_sub(before);
        Ok((outer, areas::Tally { peak, total }))
    }

    /// The box of a clip node's own path, its counting in the page's work; `None`: the node must be
    /// built ([`Device::lazy_clip`]).
    fn own_box(
        &mut self,
        path: &ifpdf_content::Path,
        ctm: [f32; 6],
        flatness: f64,
    ) -> Result<Option<ifpdf_raster::PixelRect>, Error> {
        let raster = raster_path(&path.segments, ctm, self.offset);
        if raster.beyond_fixed() {
            return Ok(None);
        }
        let limits = self.raster_limits();
        let (own, work) = ifpdf_raster::clip::clip_bound(&raster, flatness, &self.frame, &limits);
        self.account(&work)?;
        Ok(own)
    }

    /// The box of the clip `node` as its paths alone tell it, built or not: what is culled by it,
    /// and so noted, must not hang on what a paint before had to build, which a served window need
    /// not. The box of all the nodes of the chain; of the area where one must be built.
    fn chain_box(&mut self, node: &Arc<Clip>) -> Result<ifpdf_raster::PixelRect, Error> {
        let mut bound: Option<ifpdf_raster::PixelRect> = None;
        let mut current = Arc::clone(node);
        for _ in 0..LAZY_WALK {
            let Clip::Path {
                parent,
                path,
                ctm,
                flatness,
                ..
            } = &*current
            else {
                break;
            };
            let own = match self.decision(&current) {
                Some(own) => own,
                None => {
                    let own = self.own_box(path, ctm.gs, *flatness)?;
                    self.decide(&current, own);
                    own
                }
            };
            let Some(own) = own else {
                bound = None;
                break;
            };
            bound = Some(bound.map_or(own, |bound| bound.intersect(&own)));
            let parent = Arc::clone(parent);
            current = parent;
        }
        match (&*current, bound) {
            (Clip::Page, Some(bound)) => Ok(bound),
            _ => Ok(self.area(node)?.outer()),
        }
    }

    /// The clip of `node` for a path of a cut window: its area where it is built (the page, the
    /// cache) or must be built for an exact answer; otherwise, unbuilt, a box its area lies in
    /// ([`ifpdf_raster::clip::clip_bound`] of the node's own path). Every unbuilt node of the
    /// chain keeps the outputs its build makes beside the area: a path beyond the fixed range
    /// (its `far`), a text clip, a path without subpaths and a plan over the `edges` limit (the
    /// build's refusal) are built as before.
    ///
    /// The walk stops at the first node built or decided before ([`Device::bounds`]), computes
    /// the box of at most [`LAZY_WALK`] nodes and builds the area past them; each box's counting
    /// goes into the page's work. A node's decision does not change: the reasons to build are
    /// its own path's, and an ancestor once built made its outputs.
    ///
    pub(crate) fn lazy_clip(&mut self, node: &Arc<Clip>) -> Result<LazyClip, Error> {
        // The unbuilt nodes the walk computed, innermost first, with their own boxes.
        let mut walked: Vec<(Arc<Clip>, ifpdf_raster::PixelRect)> = Vec::new();
        let mut first = None;
        let mut current = Arc::clone(node);
        let build = loop {
            if let Clip::Page = *current {
                break false;
            }
            if let Some(area) = self.cache.get(&current) {
                if walked.is_empty() {
                    return Ok(LazyClip::Area(area));
                }
                break false;
            }
            if let Some(decided) = self.decision(&current) {
                first = first.or(decided);
                break decided.is_none();
            }
            if walked.len() == LAZY_WALK {
                break true;
            }
            let Clip::Path {
                parent,
                path,
                ctm,
                flatness,
                ..
            } = &*current
            else {
                break true;
            };
            let Some(own) = self.own_box(path, ctm.gs, *flatness)? else {
                break true;
            };
            first = first.or(Some(own));
            let parent = Arc::clone(parent);
            walked.push((current, own));
            current = parent;
        };
        // The outermost first, so that a full list drops them before the innermost.
        for (key, own) in walked.into_iter().rev() {
            self.decide(&key, (!build).then_some(own));
        }
        self.spent.memory = self.spent.memory.max(self.memory_now());
        match first {
            Some(bound) if !build => Ok(LazyClip::Bound(bound)),
            // A node that must be built is built over the held area; the page is itself.
            _ if self.image_cut.rough && self.cuttable() && !matches!(**node, Clip::Page) => {
                match self.page_rect() {
                    Some(page) => self
                        .held_area_of(node, self.image_cut.held.intersect(&page))
                        .map(LazyClip::Area),
                    None => self.area(node).map(LazyClip::Area),
                }
            }
            _ => self.held_clip(node).map(LazyClip::Area),
        }
    }

    /// The workers phase A's image work may use, `threads − 1` on the one-band target and the
    /// fill list, with or without a window; none on the bands after a pass or a tiling cell's
    /// record.
    pub(crate) fn ahead_workers(&self) -> usize {
        match self.target {
            Target::Band(_) | Target::List(_) => self.list.threads.saturating_sub(1),
            Target::Bands(_) | Target::Record(_) => 0,
        }
    }

    /// Every other target with workers takes D1–D3.
    ///
    ///
    pub(crate) fn ahead_band(&self) -> bool {
        matches!(self.target, Target::Band(_)) && !self.image_cut.window
    }

    /// The part of `rect` in the rows of the pass: a draw that holds all its pixels at once holds no
    /// other ones. A cell and a glyph have rows of their own.
    pub(crate) fn pass_part(&self, rect: ifpdf_raster::PixelRect) -> ifpdf_raster::PixelRect {
        if !self.cuttable() {
            return rect;
        }
        let y0 = rect
            .y0
            .max(i32::try_from(self.rows.start).unwrap_or(i32::MAX));
        let y1 = rect
            .y1
            .min(i32::try_from(self.rows.end).unwrap_or(i32::MAX));
        ifpdf_raster::PixelRect {
            y0,
            y1: y1.max(y0),
            ..rect
        }
    }

    /// A draw paints in page device coordinates: not into a tiling cell or its region, not
    /// inside a Type 3 glyph, without a tile shift.
    pub(crate) fn cuttable(&self) -> bool {
        !self.in_tile()
            && !self.tiling_collecting()
            && !self.in_glyph()
            && !self.glyph_collecting()
            && self.offset() == (0, 0)
    }

    /// Whether the window culls the paint `paint`: its box misses H, or its box cut by the box of
    /// its clip does. Then it keeps the state transitions later objects read (the converter's
    /// event and kind, the §5.4 recogniser, `op_seen`, `ImageCut::cut`) and nothing else of it
    /// runs: no colour call, no decoding, no record. `Some` where the paint is handled: culled,
    /// or failed in its clip call (made before the test instead of after it, as the paint makes
    /// it: [`Device::lazy_clip`] for a path of a window under half of the page's rows,
    /// [`Device::clip_of`]'s call for an image or `sh`, [`Device::area`] otherwise; a drawn
    /// paint's own call then finds it built or decided).
    ///
    /// The kinds culled (D3): a fill (its control points through the CTM), a stroke and a fill
    /// with a stroke (the same widened by the stroke's reach, where its §5.4 transition needs no
    /// walk, [`Device::stroke_cull_memory`]), an image (the unit square through the CTM, its
    /// masks with it), `sh` (its `/BBox` through the CTM, the page without one) and a glyph run
    /// ([`Device::cull_show`]).
    ///
    ///
    ///
    ///
    ///
    ///
    ///
    ///
    /// A fill of a path by a shading pattern is culled where its records are proved to be none
    /// ([`Device::cull_shaded`]).
    ///
    /// A rough render culls by the boxes alone: also a paint coloured by a shading pattern, a paint
    /// whose readers, overprint state or §5.4 transition keep it otherwise (its soft mask is taken
    /// as its draw takes it, [`Device::touch_mask`]).
    fn cull(&mut self, paint: &Paint<'_>) -> Option<Flow> {
        self.culled = None;
        if !self.image_cut.window
            || self.image_cut.all
            || !paint.visible
            || self.records_depth > 0
            || !self.cuttable()
            || self.fs_pending()
        {
            return None;
        }
        // The answer [`Device::stroke_cull_memory`] reads.
        if let PaintKind::Path { stroke: true, .. } = &paint.kind
            && let Err(error) = self.paint_replaced(1, &paint.state.stroke.space)
        {
            return Some(self.fail(error));
        }
        if let PaintKind::Text { font, glyphs } = &paint.kind {
            self.text.as_ref()?;
            return match self.cull_show(paint, font, glyphs) {
                Ok(true) => Some(Flow::Continue),
                Ok(false) => None,
                Err(error) => Some(self.fail(error)),
            };
        }
        if let PaintKind::Path {
            path,
            fill: Some(_),
            stroke: false,
            ..
        } = &paint.kind
            && !self.image_cut.rough
            && let Some(pattern) = shading_fill_pattern(paint.state)
        {
            return self.cull_shaded(paint, path, &pattern);
        }
        let facts = self.cull_facts(paint)?;
        self.culled = Some(facts);
        if facts.path && (self.first_open() || self.last_open(facts.op != compose::CullOp::Free)) {
            return None;
        }
        match self.cull_misses(&facts.drawn, &paint.state.clip) {
            Ok(true) => {}
            Ok(false) => return None,
            Err(error) => return Some(self.fail(error)),
        }
        let masked = match &paint.kind {
            PaintKind::Image(image) => Some(image.masks.soft),
            PaintKind::Path { .. } => Some(paint.state.soft_mask.is_some()),
            _ => None,
        };
        if let Err(error) = self.first_beside(&facts.drawn, paint.state, masked) {
            return Some(self.fail(error));
        }
        self.leave_culled(&facts);
        if self.image_cut.rough {
            self.touch_mask(paint.state.soft_mask.as_ref());
        }
        Some(Flow::Continue)
    }

    /// The box `drawn` misses the held area, or its part in the box of the clip `node` does.
    fn cull_misses(
        &mut self,
        drawn: &ifpdf_raster::PixelRect,
        node: &Arc<Clip>,
    ) -> Result<bool, Error> {
        if self.image_cut.misses(drawn) {
            return Ok(true);
        }
        let clip = self.cull_clip(node)?;
        Ok(self.image_cut.misses(&drawn.intersect(&clip)))
    }

    /// [`Device::cull`] of a fill of `path` by the shading `pattern`: its box misses the window,
    /// and its state ([`Device::shade_state_quiet`]) and its dictionary
    /// ([`crate::shading::quiet`]) prove that its drawing would leave nothing of its own. `None`:
    /// the paint runs. [`Device::culled`] stays `None`, so the prepared page keeps no span for
    /// the fill and a served window asks the same here.
    ///
    fn cull_shaded(
        &mut self,
        paint: &Paint<'_>,
        path: &ifpdf_content::Path,
        pattern: &ifpdf_content::PatternRef<'_>,
    ) -> Option<Flow> {
        let state = paint.state;
        if !self.shade_state_quiet(state) {
            return None;
        }
        let op = self.cull_overprint(state, false, None)?;
        let raster = raster_path(&path.segments, state.ctm.gs, (0, 0));
        if raster.beyond_fixed() {
            return None;
        }
        let facts = CullFacts {
            drawn: fill_box(&raster)?,
            kind: ifpdf_color::Kind::Vector,
            black_point: state.black_point,
            event: stroke::Strokes::is_event(&paint.kind),
            erases: false,
            op,
            path: true,
        };
        match self.cull_misses(&facts.drawn, &state.clip) {
            Ok(true) => {}
            Ok(false) => return None,
            Err(error) => return Some(self.fail(error)),
        }
        // The verdict asks for the space under the profiles of the object's kind.
        self.set_converter(&facts);
        if !crate::shading::quiet(self, paint, pattern) {
            return None;
        }
        if let Err(error) = self.first_beside(&facts.drawn, state, None) {
            return Some(self.fail(error));
        }
        self.leave_culled(&facts);
        Some(Flow::Continue)
    }

    /// A culled object of the box `drawn` as the page's first paint ([`Device::first_left`]),
    /// where the box has a pixel of the page and of its clip's box.
    fn first_beside(
        &mut self,
        drawn: &ifpdf_raster::PixelRect,
        state: &GState<'_>,
        masked: Option<bool>,
    ) -> Result<(), Error> {
        if self.first_unknown() && self.on_the_page(drawn, state)? {
            self.first_left(state, masked)?;
        }
        Ok(())
    }

    /// Whether the box `drawn` has a pixel of the page and of the box of its clip.
    fn on_the_page(
        &mut self,
        drawn: &ifpdf_raster::PixelRect,
        state: &GState<'_>,
    ) -> Result<bool, Error> {
        let page = ifpdf_raster::PixelRect {
            x0: 0,
            y0: 0,
            x1: self.width as i32,
            y1: self.height as i32,
        };
        let clip = self.cull_clip(&state.clip)?;
        Ok(!drawn.intersect(&page).intersect(&clip).is_empty())
    }

    /// Whether an image drawn to its end counts as the page's first paint though the window has no
    /// pixel of it: by its box, as a culled one does ([`Device::first_beside`]), and not where it was
    /// left out whole.
    pub(crate) fn image_beside(&mut self, state: &GState<'_>) -> Result<bool, Error> {
        if !self.first_unknown() || self.images.left_whole() {
            return Ok(false);
        }
        if !self.cuttable() {
            return Ok(true);
        }
        match cull_box(&state.ctm.gs.map(f64::from)) {
            Some(drawn) => self.on_the_page(&drawn, state),
            None => Ok(true),
        }
    }

    /// The converter at a paint of these facts: its colour event, kind and black point. Set twice
    /// with no colour call between them, it is as set once.
    fn set_converter(&mut self, facts: &CullFacts) {
        if let Some(converter) = self.converter.as_mut() {
            converter.event();
            converter.set_kind(Some(facts.kind));
            converter.set_black_point(facts.black_point);
        }
    }

    /// What stays of a culled paint of these facts: the converter's colour event, kind and black
    /// point, the §5.4 memory, the compositor's `op_seen` and the mark that the window cut. Paints
    /// culled in a row leave what one with the flags of all of them and the kind and black point
    /// of the last does ([`Device::pass_run`]).
    fn leave_culled(&mut self, facts: &CullFacts) {
        self.set_converter(facts);
        if facts.event {
            self.strokes.mark_event();
        }
        if facts.erases {
            self.strokes.forget_culled();
        }
        if facts.op == compose::CullOp::Sets {
            self.cull_op_seen();
        }
        self.image_cut.mark_cut();
    }

    /// The guards of [`Device::cull`] past the ones of its place, and the box, for a paint other
    /// than a glyph run: `None` where the paint is not culled in any window.
    fn cull_facts(&self, paint: &Paint<'_>) -> Option<CullFacts> {
        let state = paint.state;
        let rough = self.image_cut.rough;
        // A colour that keeps the paint: any pattern, in a rough render a tiling one.
        let pattern = |color: &Color<'_>| {
            matches!(&*color.space, ColorSpace::Pattern { .. }) && (!rough || tiling_color(color))
        };
        // The object's box, whether it has a stroke part, the stroke's §5.4 transition and the
        // image's space for its overprint.
        let mut memory = None;
        let mut image_space = None;
        let (drawn, stroke) = match &paint.kind {
            PaintKind::Path {
                path,
                fill,
                stroke: false,
                ..
            } if fill.is_some()
                && !pattern(&state.fill)
                && (rough || self.path_cull(state, false)) =>
            {
                let raster = raster_path(&path.segments, state.ctm.gs, (0, 0));
                (fill_box(&raster), false)
            }
            PaintKind::Path {
                path,
                fill,
                stroke: true,
                ..
            } if !pattern(&state.stroke)
                && (fill.is_none() || !pattern(&state.fill))
                && (rough
                    || self.path_cull(state, true)
                        && (fill.is_none() || self.path_cull(state, false))) =>
            {
                // A fill with a stroke under the compositor with overprint: a temporary
                // group.
                if !rough && fill.is_some() && self.whole_path_readers(state, true).1 {
                    return None;
                }
                memory = match self.stroke_cull_memory(path, state) {
                    None if rough => Some(false),
                    None => return None,
                    known => known,
                };
                (self.stroke_box(path, state), true)
            }
            PaintKind::Image(image) if !(image.masks.stencil && pattern(&state.fill)) => {
                image_space = if image.masks.stencil {
                    Some(&*state.fill.space)
                } else {
                    image.space.as_deref()
                };
                (cull_box(&state.ctm.gs.map(f64::from)), false)
            }
            PaintKind::Shading { shading, .. } => {
                let ctm = state.ctm.gs.map(f64::from);
                let drawn = match crate::shading::bbox_of(self.doc, shading) {
                    Some(bbox) => rect_through(&bbox, &ctm).map(|r| pixel_box(&r)),
                    None => Some(ifpdf_raster::PixelRect {
                        x0: 0,
                        y0: 0,
                        x1: self.width as i32,
                        y1: self.height as i32,
                    }),
                };
                (drawn, false)
            }
            _ => (None, false),
        };
        let drawn = drawn?;
        if !rough && self.whole_path_readers(state, stroke).0 {
            return None;
        }
        let image = match &paint.kind {
            PaintKind::Image(_) => Some(image_space),
            _ => None,
        };
        let op = match self.cull_overprint(state, stroke, image) {
            None if rough => compose::CullOp::Free,
            None => return None,
            Some(op) => op,
        };
        Some(CullFacts {
            drawn,
            kind: match &paint.kind {
                PaintKind::Image(_) => ifpdf_color::Kind::Image,
                _ => ifpdf_color::Kind::Vector,
            },
            black_point: state.black_point,
            event: stroke::Strokes::is_event(&paint.kind),
            erases: memory == Some(true),
            op,
            path: matches!(paint.kind, PaintKind::Path { .. }),
        })
    }

    /// Whether a rough render leaves out the form or group of the box `bbox` under
    /// `matrix` as a whole: its box misses the held area.
    pub(crate) fn rough_misses(&self, bbox: &ifpdf_model::Rect, matrix: &[f64; 6]) -> bool {
        self.image_cut.rough
            && self.cuttable()
            && self.records_depth == 0
            && rect_through(bbox, matrix)
                .is_some_and(|rect| self.image_cut.misses(&pixel_box(&rect)))
    }

    /// The box of the clip `node` from the clip call the paint makes, made before the cull's test:
    /// an unbuilt clip's own box where [`Device::lazy_clip`] gives one, the built area's box
    /// otherwise. A culled path ([`Device::path_cull`] holds) and an image or `sh` in page device
    /// coordinates ([`Device::clip_of`]) make the same call: [`Device::lazy_clip`] in a window
    /// under half of the page's rows, [`Device::area`] otherwise, the unbuilt clip noted first.
    ///
    fn cull_clip(&mut self, node: &Arc<Clip>) -> Result<ifpdf_raster::PixelRect, Error> {
        self.note_unbuilt(true, node);
        if self.image_cut.rows_cut() && !self.image_cut.rough {
            return self.chain_box(node);
        }
        if self.image_cut.rows_cut() {
            return Ok(match self.lazy_clip(node)? {
                LazyClip::Bound(bound) => bound,
                LazyClip::Area(area) => area.outer(),
            });
        }
        Ok(self.area(node)?.outer())
    }

    /// An eligible path of a window (`lazy`: one that a window under half of the page's rows
    /// reads through [`Device::lazy_clip`]) meets its clip `node` unbuilt
    /// ([`ImageCut::unbuilt`]). The cache's access only precedes the one of [`Device::lazy_clip`]
    /// or [`Device::area`] on the same node, so its order stays.
    pub(crate) fn note_unbuilt(&mut self, lazy: bool, node: &Arc<Clip>) {
        if lazy
            && self.image_cut.window
            && !self.image_cut.unbuilt
            && !matches!(**node, Clip::Page)
            && self.cache.get(node).is_none()
        {
            self.image_cut.unbuilt = true;
        }
    }

    /// The decision of [`Device::lazy_clip`] on `node`, if one is held ([`Device::bounds`]).
    fn decision(&self, node: &Arc<Clip>) -> Option<Option<ifpdf_raster::PixelRect>> {
        self.bounds
            .iter()
            .find(|(key, _)| std::ptr::eq(key.as_ptr(), Arc::as_ptr(node)))
            .map(|(_, own)| *own)
    }

    /// Holds the decision `own` on `node`: the decisions of dropped nodes go first, then, at
    /// [`CACHE_ENTRIES`], the oldest.
    fn decide(&mut self, node: &Arc<Clip>, own: Option<ifpdf_raster::PixelRect>) {
        self.bounds.retain(|(key, _)| key.strong_count() > 0);
        if self.bounds.len() >= CACHE_ENTRIES {
            self.bounds.remove(0);
        }
        self.bounds.push((Arc::downgrade(node), own));
    }

    /// The fill walk of the device path `raster` under the clip area `area` in the window `rows`:
    /// the runs, the work, the double painting pixels (the gs mode's list) and the cut facts.
    fn fill_walk(
        &self,
        raster: &Path,
        (rule, variant, listed): (Rule, ifpdf_raster::Variant, bool),
        state: &GState<'_>,
        area: &Area,
        rows: ifpdf_raster::Rows,
    ) -> Result<FillWalk, ifpdf_raster::Error> {
        let limits = self.raster_limits();
        let fill = Fill {
            rule,
            coverage: self.path_coverage(),
            variant,
            flatness: state.flatness,
            clip: area,
            frame: &self.frame,
            limits: &limits,
        };
        if listed {
            let (runs, work, twice, cut) = ifpdf_raster::fill_twice_rows(raster, &fill, rows)?;
            Ok((runs, work, twice, cut))
        } else {
            let (runs, work, cut) = ifpdf_raster::fill_rows(raster, &fill, rows)?;
            Ok((runs, work, Vec::new(), cut))
        }
    }

    /// The fill set of a path under the clip of the drawing moment, with the work count;
    /// `eligible` — the caller's site may build only the window's rows (a fill painted by a
    /// pattern may not).
    fn fill_runs(
        &mut self,
        path: &ifpdf_content::Path,
        rule: FillRule,
        state: &GState<'_>,
        eligible: bool,
    ) -> Result<Runs, Error> {
        self.twice = Vec::new();
        self.uncut = false;
        self.frame_asks(state, false);
        let eligible = eligible && self.path_cut(state, false);
        let rows = self.image_cut.path_window(eligible);
        // The device path is built only where it is read: a replayed site with the put's outside
        // record takes its box from the record (the box depends on the path alone).
        let raster = Geometry::lazy(&path.segments, state.ctm.gs, self.offset);
        // The fill variant — by the object's state in the compositor (a measurement of step 5v), by
        // the rule of the device and the page without transparency, as for a stroke; a Type 3 glyph
        // with a cache is rasterized without transparency.
        let composed = self.composing() && !self.glyph_collecting();
        let variant = if composed {
            let op = if self.in_fill_stroke {
                compose::Op::FillOfB
            } else {
                compose::Op::Fill
            };
            self.paint_variant(state, op)
        } else {
            ifpdf_raster::Variant::Opaque
        };
        // The gs mode: the pixels of double painting — as a list. The `B` parts are outside R4
        // (the record [`compose::Part::double`]): they have no list.
        let listed = composed && self.gs_mode() && !self.rollback.gs_single_paint;
        let how = (raster_rule(rule), variant, listed && !self.in_fill_stroke);
        // A cut path (its own `far` unset) under an unbuilt clip walks under the clip's box;
        // where it builds no row of the window, the clip's area would give none either and is not
        // read. Its `edges` refusal is the clip's: where the walk under the box refuses, the clip
        // is built and the walk runs as before.
        let (mut walked, mut built) = (None, None);
        // A replayed fill whose box misses the window and whose walk the put kept takes the
        // walker's answer on record, under the same clip (a box or the area) and limits no
        // smaller than the walk's need (the walker's checks pass where they passed).
        //
        let (at, planned) = self.site(false);
        // A record is kept only for a path within the fixed range (its window was cut).
        let recorded = match &planned {
            Some(Outside::Fill(fill)) if rows.is_some() => Some((fill.rows, fill.cols)),
            _ => None,
        };
        let far = recorded.is_none() && raster.get().beyond_fixed();
        let window = rows.filter(|_| !far);
        // A cut path's box, its rows and columns. One whose box misses the held area's columns
        // builds no row of the window: it takes the miss path as one that misses its rows.
        let cols = self.image_cut.path_cols();
        let drawn = window.and_then(|_| {
            recorded.or_else(|| {
                Some((
                    ifpdf_raster::reach_rows(raster.get(), 0.0)?,
                    ifpdf_raster::reach_cols(raster.get(), 0.0)?,
                ))
            })
        });
        let rows = match drawn {
            Some((_, across)) if misses(across, cols) => Some(NO_ROWS),
            _ => rows,
        };
        let shortcut = |clip: Option<ifpdf_raster::PixelRect>, limits: &ifpdf_raster::Limits| match (
            &planned, window,
        ) {
            (Some(Outside::Fill(fill)), Some(window))
                if fill.clip == clip
                    && box_misses((fill.rows, fill.cols), window, cols)
                    && limits.work >= fill.limits.0
                    && limits.memory >= fill.limits.1 =>
            {
                Some((Runs::default(), fill.work, Vec::new(), fill.cut))
            }
            _ => None,
        };
        let mut put = None;
        // The clip's own box, where the clip is unbuilt.
        let mut lazy = None;
        self.note_unbuilt(eligible && !far, &state.clip);
        if window.is_some() {
            match self.lazy_clip(&state.clip)? {
                LazyClip::Bound(bound) => {
                    lazy = Some(bound);
                    let limits = self.raster_limits();
                    walked = shortcut(Some(bound), &limits);
                    if walked.is_some() {
                        self.sites.shortcuts += 1;
                    } else {
                        put = Some(Some(bound));
                        walked = self
                            .fill_walk(raster.get(), how, state, &Area::Rect(bound), rows)
                            .ok()
                            .filter(|(runs, ..)| runs.is_empty());
                    }
                }
                LazyClip::Area(area) => built = Some(area),
            }
        }
        // The area the walk ran under, for a put's second walk.
        let mut used = None;
        let (runs, work, twice, cut) = match walked {
            Some(walked) => walked,
            None => {
                let area = match (built, lazy) {
                    (Some(area), _) => area,
                    (None, Some(bound)) => self.cut_clip(&state.clip, bound)?,
                    (None, None) => self.draw_area(&state.clip)?,
                };
                let area = self.glyph_cut(area)?;
                if area.is_empty() {
                    return Ok(Runs::default());
                }
                used = Some(Arc::clone(&area));
                self.far |= far;
                let limits = self.raster_limits();
                match shortcut(None, &limits) {
                    Some(answer) => {
                        self.sites.shortcuts += 1;
                        answer
                    }
                    None => {
                        put = Some(None);
                        self.fill_walk(raster.get(), how, state, &area, rows)
                            .map_err(|e| self.raster_error(e))?
                    }
                }
            }
        };
        // A put keeps the walker's answer for a fill whose box misses the window.
        if let (Some(at), Some(clip), Some(window), Some(drawn)) = (at, put, window, drawn)
            && runs.is_empty()
            && twice.is_empty()
            && box_misses(drawn, window, cols)
        {
            let fill = FillOutside {
                rows: drawn.0,
                cols: drawn.1,
                clip,
                limits: (work.need.work, work.need.memory),
                work,
                cut,
            };
            self.keep_site(at, Outside::Fill(fill));
        } else if let (Some(at), Some(_), Some(_), Some(drawn)) = (at, put, window, drawn) {
            // A put keeps for a fill it painted the record a window missing its box would make
            // (one answer for every such window): a second walk over no row, under the clip's
            // box where the clip is unbuilt, else under the area the walk read. It is off the
            // books: neither `Spent` nor a room check takes it, and one that fails keeps no
            // record.
            let under = match (lazy, &used) {
                (Some(bound), _) => Some((Arc::new(Area::Rect(bound)), Some(bound))),
                (None, Some(area)) => Some((Arc::clone(area), None)),
                (None, None) => None,
            };
            if let Some((area, clip)) = under
                && let Ok((none, work, again, cut)) =
                    self.fill_walk(raster.get(), how, state, &area, Some(NO_ROWS))
                && none.is_empty()
                && again.is_empty()
            {
                let fill = FillOutside {
                    rows: drawn.0,
                    cols: drawn.1,
                    clip,
                    limits: (work.need.work, work.need.memory),
                    work,
                    cut,
                };
                self.keep_site(at, Outside::Fill(fill));
            }
        }
        self.twice = twice;
        self.image_cut.path(eligible, cut);
        self.account(&work)?;
        self.double = if composed { work.double } else { 0 };
        if composed
            && let Some(rows) = rows
            && cut.nonempty(&runs).is_none()
            && self.uncut_reads(&self.path_look(compose::Look::of(state)))
        {
            let how = (how.0, self.path_coverage(), how.1, state.flatness);
            self.uncut = self.fill_search_uncut(raster.get(), &state.clip, how, rows)?;
        }
        Ok(runs)
    }

    /// The painting of a set with the current values and the mask: fill, text ([`Painter`]).
    pub(crate) fn put_runs(&mut self, runs: &Runs) -> Result<(), Error> {
        self.painter().put(runs)
    }

    /// The painting by the device fields ([`Painter`]).
    pub(crate) fn painter(&mut self) -> Painter<'_> {
        Painter {
            target: &mut self.target,
            values: &self.ink.values,
            mask: &self.mask,
            pixels: &mut self.spent.pixels,
            limit: self.limits.pixels,
        }
    }

    /// The 'smooth colour' mask to hand out: the rows of the pass.
    pub(crate) fn take_smooth(&mut self) -> Option<crate::SmoothMask> {
        let sources = match &mut self.target {
            Target::Band(band) => band.take_smooth(),
            Target::Bands(bands) => {
                let mut joined: Option<Vec<Option<crate::Smooth>>> = None;
                for band in bands.iter_mut() {
                    let part = band.take_smooth()?;
                    match joined.as_mut() {
                        Some(all) => all.extend(part),
                        None => joined = Some(part),
                    }
                }
                joined
            }
            Target::List(_) | Target::Record(_) => None,
        };
        sources.map(|sources| crate::SmoothMask {
            width: self.cols.end - self.cols.start,
            height: self.rows.end - self.rows.start,
            sources,
        })
    }

    /// The work of the bands of this pass (R2, R4).
    pub(crate) fn bands(&self) -> crate::BandWork {
        self.list.bands
    }

    /// The pipe of the bands of the fill list; `None` — a write at once into the page band.
    pub(crate) fn pipe(&self) -> Option<Arc<Pipeline>> {
        match &self.target {
            Target::List(sink) => Some(Arc::clone(sink.pipe())),
            _ => None,
        }
    }

    /// The end of phase A of the fill list: the page composition — the last command, the windows —
    /// to the bands (before [`Pipeline::close`]).
    pub(crate) fn seal(&mut self) {
        if let Some(compose) = self.compose.as_mut() {
            self.list.sealed = compose.seal().err();
        }
        if let Some(compose) = self.compose.as_mut() {
            compose.flush();
        }
        if let Target::List(sink) = &mut self.target {
            sink.flush();
            sink.pipe()
                .settle(self.spent.pixels <= crate::list::CHEAP_PIXELS);
        }
    }

    /// The bands after phase B: the counters of the band compositor — into the work of A (additive,
    /// R4), the band error — as the device error (earlier than the error of A: A got farther than
    /// it).
    pub(crate) fn collect(&mut self, pipe: &Pipeline) -> Option<Error> {
        let (jobs, error) = pipe.finish();
        let mut bands = Vec::with_capacity(jobs.len());
        for job in jobs {
            let (band, replay) = job.into_parts();
            if let Some(replay) = replay {
                let own = &mut self.list.bands;
                own.pixels = own.pixels.saturating_add(replay.work.pixels);
                own.touched = own.touched.saturating_add(replay.work.touched);
                for (x, y) in own.gs_differs.iter_mut().zip(replay.work.gs_differs) {
                    *x = x.saturating_add(y);
                }
                own.luminosity_differs = own
                    .luminosity_differs
                    .saturating_add(replay.work.luminosity_differs);
                own.ko_iso_zero = own.ko_iso_zero.saturating_add(replay.work.ko_iso_zero);
                if self.compose.is_some() {
                    let (a, b) = (&mut self.list.b, &replay.work);
                    a.pixels = a
                        .pixels
                        .saturating_add(b.pixels.saturating_sub(replay.finish_pixels));
                    a.touched = a.touched.saturating_add(b.touched);
                    for (x, y) in a.gs_differs.iter_mut().zip(b.gs_differs) {
                        *x = x.saturating_add(y);
                    }
                    a.luminosity_differs =
                        a.luminosity_differs.saturating_add(b.luminosity_differs);
                    a.ko_iso_zero = a.ko_iso_zero.saturating_add(b.ko_iso_zero);
                    a.peak = a.peak.saturating_add(b.peak);
                }
                self.list.failed |= replay.failed;
                self.list.finish_pixels =
                    self.list.finish_pixels.saturating_add(replay.finish_pixels);
                self.list.planes.push(replay.planes);
            }
            bands.push(band);
        }
        // The work of the bands of the past passes (R2): the result of the pass — the result of the
        // page.
        if self.compose.is_some() {
            let (a, carry) = (&mut self.list.b, &self.carry);
            a.pixels = a.pixels.saturating_add(carry.pixels);
            a.touched = a.touched.saturating_add(carry.touched);
            for (x, y) in a.gs_differs.iter_mut().zip(carry.gs_differs) {
                *x = x.saturating_add(y);
            }
            a.luminosity_differs = a
                .luminosity_differs
                .saturating_add(carry.luminosity_differs);
            a.ko_iso_zero = a.ko_iso_zero.saturating_add(carry.ko_iso_zero);
        }
        self.target = Target::Bands(bands);
        error
    }

    /// The compositor plates into a band (output in place, R4): the free-slot spot colourant of the
    /// 16-bit buffer (`Device::new`) — the shared buffer.
    fn adopt(&self, band: &mut Band, planes: compose::Planes) -> Option<Samples> {
        match planes {
            compose::Planes::U8(planes) => {
                band.adopt_u8(&mut planes.into_iter());
                None
            }
            compose::Planes::U16(mut planes) => {
                let free = if planes.len() > band.planes() && self.free > 0 && !self.shared {
                    planes.pop().map(Samples::U16)
                } else {
                    None
                };
                band.adopt_u16(&mut planes.into_iter());
                free
            }
        }
    }

    /// The plates: an unpainted plane — zeros. With `stream` a pass painted in bands is not
    /// joined: the third value is its bands in row order, each with its page rows, as plates of
    /// the pass's plane list (an unpainted plane — the zeros `join` would write), and the first
    /// value has the planes without samples. Otherwise the third value is empty.
    ///
    #[allow(clippy::type_complexity)]
    pub(crate) fn finish(
        mut self,
        stream: bool,
    ) -> Result<(Plates, Spent, Vec<(std::ops::Range<u32>, Plates)>), Error> {
        let mut spent = self.spent();
        if let Some(error) = self.list.sealed.take() {
            return Err(error);
        }
        let mut page_planes = None;
        if let Some(compose) = self.compose.take() {
            spent.image_drawn_close = compose.image_drawn_close;
            // Output in place (R4): the planes of the page buffer — the plates.
            let (planes, work) = compose.finish()?;
            let work = self.merged(&work);
            // The peak with the output (the conversion of the page buffer in `finish`).
            spent.memory = spent.memory.max(
                self.memory_now()
                    .saturating_add(work.peak)
                    .saturating_add(spent.color.memory),
            );
            spent.pixels = self
                .spent
                .pixels
                .saturating_add(work.pixels)
                .saturating_add(self.list.finish_pixels);
            // One limit for the page: each part was held to it as it grew, here their sum.
            //
            if spent.pixels > self.limits.pixels {
                return Err(Error::Limit {
                    what: "pixels",
                    need: spent.pixels,
                    limit: self.limits.pixels,
                });
            }
            spent.masks = work.masks;
            spent.touched = work.touched;
            spent.compose_gs_differs = work.gs_differs;
            spent.ko_iso_zero = work.ko_iso_zero;
            // Points where the non-separable modes by ISO 32000-2 §11.3.5.3 and by the gs
            // integer rule differ.
            if let Some(slot) = spent
                .color_gs_differs
                .get_mut(ifpdf_color::ColorKind::Luminosity.index())
            {
                *slot = work.luminosity_differs;
            }
            page_planes = Some(planes);
        }
        let target = std::mem::replace(&mut self.target, Target::Bands(Vec::new()));
        let mut chunks = Vec::new();
        let (planes, shared) = match target {
            Target::Band(mut band) => {
                let free_places = page_planes.and_then(|planes| self.adopt(&mut band, planes));
                let (planes, shared) = band.finish(self.shared, &self.equivalents)?;
                (planes, shared.or(free_places))
            }
            Target::Bands(bands) if stream && !bands.is_empty() => {
                let mut list = std::mem::take(&mut self.list.planes).into_iter();
                let width = self.cols.end - self.cols.start;
                for mut band in bands {
                    let mut free_places = None;
                    if page_planes.is_some()
                        && let Some(Some(planes)) = list.next()
                    {
                        free_places = self.adopt(&mut band, planes?);
                    }
                    let at = |y: usize| u32::try_from(y).unwrap_or(u32::MAX);
                    let rows = band.rows();
                    let rows = at(rows.start)..at(rows.end);
                    let (planes, shared) = band.finish(self.shared, &self.equivalents)?;
                    chunks.push((
                        rows.clone(),
                        Plates {
                            width,
                            height: rows.end - rows.start,
                            bits: self.bits,
                            planes,
                            capacity: self.capacity,
                            free: self.free,
                            shared: shared.or(free_places),
                        },
                    ));
                }
                if self.list.failed {
                    return Err(Error::Pdf(ifpdf_model::Error::new(
                        ifpdf_model::ErrorKind::Unsupported,
                        "compositor: the colour transform of the group buffer failed".to_string(),
                    )));
                }
                // `join` keeps the shared buffer only when every band has it.
                if chunks.iter().any(|(_, chunk)| chunk.shared.is_none()) {
                    for (_, chunk) in &mut chunks {
                        chunk.shared = None;
                    }
                }
                let empty = |samples: &Samples| match samples {
                    Samples::U8(_) => Samples::U8(Vec::new()),
                    Samples::U16(_) => Samples::U16(Vec::new()),
                };
                let head = chunks.first().map(|(_, chunk)| {
                    let planes = chunk
                        .planes
                        .iter()
                        .map(|plane| Plane {
                            name: plane.name.clone(),
                            samples: empty(&plane.samples),
                            equivalent: plane.equivalent,
                        })
                        .collect();
                    (planes, chunk.shared.as_ref().map(empty))
                });
                head.unwrap_or_default()
            }
            Target::Bands(bands) => {
                let mut list = std::mem::take(&mut self.list.planes).into_iter();
                let mut parts = Vec::with_capacity(bands.len());
                for mut band in bands {
                    let mut free_places = None;
                    if page_planes.is_some()
                        && let Some(Some(planes)) = list.next()
                    {
                        free_places = self.adopt(&mut band, planes?);
                    }
                    let mut part = band.part(self.shared, &self.equivalents);
                    part.or_free(free_places);
                    parts.push(part);
                }
                let joined = crate::band::join(parts, self.list.threads)?;
                if self.list.failed {
                    return Err(Error::Pdf(ifpdf_model::Error::new(
                        ifpdf_model::ErrorKind::Unsupported,
                        "compositor: the colour transform of the group buffer failed".to_string(),
                    )));
                }
                joined
            }
            Target::List(_) | Target::Record(_) => {
                return Err(Error::Pdf(ifpdf_model::Error::new(
                    ifpdf_model::ErrorKind::Unsupported,
                    "paint list: bands are not assembled".to_string(),
                )));
            }
        };
        Ok((
            Plates {
                width: self.cols.end - self.cols.start,
                height: self.rows.end - self.rows.start,
                bits: self.bits,
                planes,
                capacity: self.capacity,
                free: self.free,
                shared,
            },
            spent,
            chunks,
        ))
    }

    /// S7: the exact number of the Indexed index for `sc`/`scn` (the fill colour) and `SC`/`SCN`
    /// (the stroke colour) — if the index by the standard from the token and from the gs parse
    /// float (the colour components) differ. The key — the `set_by` of the colour: it survives
    /// `q`/`Q`.
    fn remember_index(&mut self, op: &Operator<'_>, color: &Color<'_>) {
        let (ColorSpace::Indexed { hival, .. }, Some(Object::Real(real)), Some(span), Some(&gs)) = (
            &*color.space,
            op.operands.first(),
            color.set_by,
            color.components.first(),
        ) else {
            return;
        };
        let exact = real.value();
        if indexed_index(exact, *hival) != indexed_index(gs, *hival)
            && self.exact_index.len() < EXACT_INDICES
        {
            self.exact_index.insert(span, exact);
        }
    }

    /// The colour conversion of the fill: the values and the mask of the drawn ones — into
    /// `ink`, `mask`; `Ok(false)` — nothing to draw (nothing, a 'draft' cancel, a gs complaint
    /// or a not-ready kind — their list after the pass).
    pub(crate) fn color(&mut self, state: &GState<'_>) -> Result<bool, Error> {
        let color = &state.fill;
        if let ColorSpace::Pattern { .. } = &*color.space {
            // A tiling pattern for text and stencil goes by region collection, a shading pattern
            // for text — by the glyph region; here — bypassing them (a stencil, a glyph `d1`):
            // the guard leaves the object out with its record, not a silent skip.
            //
            match color.pattern.as_ref() {
                Some(p) if p.tiling => self.tiling_aside(),
                Some(p) if p.shading.is_some() => self.pattern_aside(1),
                _ => {
                    self.unexpected.insert(space_feature(&color.space));
                }
            }
            return Ok(false);
        }
        let Some(converter) = self.converter.as_mut() else {
            return Ok(false);
        };
        let exact = exact_of(&self.exact_index, color);
        let before = converter.last_note().map(|note| note.0);
        match converter.paint_exact(color, exact, state, Op::Fill, &mut self.ink)? {
            Painted::Ink => {}
            Painted::Nothing => {
                self.colour_nothing(1, before, &color.space);
                return Ok(false);
            }
            painted @ (Painted::Cancelled | Painted::Refused) => {
                self.colour_left(1, painted, before, &color.space);
                return Ok(false);
            }
            Painted::Unready => {
                self.unready.insert(space_feature(&color.space));
                self.colour_left(1, Painted::Unready, before, &color.space);
                return Ok(false);
            }
        }
        let mut any = false;
        for (plane, slot) in self.mask.iter_mut().enumerate() {
            *slot = self.ink.is_drawn(plane);
            any |= *slot;
        }
        Ok(any)
    }

    fn fail(&mut self, error: Error) -> Flow {
        self.error = Some(error);
        match self.stopped() {
            true => Flow::Stop,
            false => Flow::Continue,
        }
    }

    /// Whether the run is over: an error stands. A refusal of memory while the marks of a cell are
    /// kept is none: they give way, the run of the cell goes on, and what it painted is thrown away,
    /// for the tiles then go one by one.
    pub(crate) fn stopped(&mut self) -> bool {
        if let Some(Error::Limit {
            what: "memory",
            need,
            ..
        }) = self.error
            && let Target::Record(record) = &mut self.target
            && !record.cells.is_empty()
        {
            record.give_way(Some(need));
            self.error = None;
        }
        self.error.is_some()
    }

    /// The guard of a fill of text or a stencil mask with a tiling pattern past the region
    /// collection: the paint in hand left out as a kind the engine does not draw yet
    /// ([`Device::unmodelled_paint`]).
    pub(crate) fn tiling_aside(&mut self) {
        self.unmodelled_paint(1, TILING_TEXT_MASK);
    }

    /// The guard of a pattern bypassing the region: a shading pattern in [`Device::color`] (an
    /// `ImageMask` stencil, a glyph `d1`, `side` 1) and a pattern colour in the stroke colour
    /// conversion (`side` 2), the paint in hand left out as a kind the engine does not draw yet
    /// ([`Device::unmodelled_paint`]).
    pub(crate) fn pattern_aside(&mut self, side: u8) {
        self.unmodelled_paint(side, PATTERN_ASIDE);
    }

    /// An object of a kind the engine does not draw yet: the paint in hand left out on `side` (1
    /// the fill, 2 the stroke), its record of reason `unmodelled` born at the paint's end with the
    /// note [`UNMODELLED`] naming `kind`, once per page and kind.
    pub(crate) fn unmodelled_paint(&mut self, side: u8, kind: &str) {
        let text = unmodelled_text(kind);
        self.shading.warn(UNMODELLED, text.clone());
        if self.colour_out.note.is_none() {
            self.colour_out.note = Some(("unmodelled", UNMODELLED, text));
        }
        self.colour_out.sides |= side;
    }

    /// A fill of a path with a tiling pattern: the fill set (path ∩ clip) — into the queue before
    /// the interpreter's tiles.
    fn tiling_fill(
        &mut self,
        path: &ifpdf_content::Path,
        rule: FillRule,
        state: &GState<'_>,
    ) -> Result<(), Error> {
        let area = self.tiling_fill_area(path, rule, state)?;
        self.tiling_area(false, fill_pattern(state), area, state);
        Ok(())
    }

    /// The area of [`Device::tiling_fill`], cut where [`Device::tiling_rows`] says.
    fn tiling_fill_area(
        &mut self,
        path: &ifpdf_content::Path,
        rule: FillRule,
        state: &GState<'_>,
    ) -> Result<tiles::Built, Error> {
        if let Some(wide) = self.tiling_rows(state, false, false)?
            && let Some(built) = self.tiling_cut(path, rule, state, wide)?
        {
            return Ok(built);
        }
        let runs = self.fill_runs(path, rule, state, false)?;
        Ok((Area::Runs(runs), None))
    }

    /// The area of [`Device::tiling_fill`] in the rows of `wide` with the box of it all, and what it
    /// is built from for a tall tile; `None`: it is to be built whole ([`Device::source_rect`] does
    /// not tell, a path beyond the fixed range).
    fn tiling_cut(
        &mut self,
        path: &ifpdf_content::Path,
        rule: FillRule,
        state: &GState<'_>,
        wide: tiles::Wide,
    ) -> Result<Option<tiles::Built>, Error> {
        let rows = wide.rows;
        let raster = raster_path(&path.segments, state.ctm.gs, self.offset);
        if raster.beyond_fixed() {
            return Ok(None);
        }
        let composed = self.composing() && !self.glyph_collecting();
        let variant = if composed {
            self.paint_variant(state, compose::Op::Fill)
        } else {
            ifpdf_raster::Variant::Opaque
        };
        let mut area = Area::Runs(Runs::default());
        let found = self.fill_box_uncut(&raster, state, rule, variant)?;
        let how = (raster_rule(rule), variant, state.flatness);
        let source = tiles::Source::fill(raster.clone(), Arc::clone(&state.clip), how);
        if let (Some(outer), _) = found {
            let clip = self.wide_clip(&state.clip, rows)?;
            let limits = self.raster_limits();
            let fill = Fill {
                rule: raster_rule(rule),
                coverage: self.path_coverage(),
                variant,
                flatness: state.flatness,
                clip: &clip,
                frame: &self.frame,
                limits: &limits,
            };
            let (runs, work, _) = ifpdf_raster::fill_rows(&raster, &fill, Some(rows))
                .map_err(|e| self.raster_error(e))?;
            self.account(&work)?;
            area = match tiles::tiling_whole(&runs, &outer) {
                true => match self.source_rect(&source, &outer)? {
                    Some(true) => Area::Rect(outer),
                    Some(false) => self.region_area(runs, outer, rows),
                    None => return Ok(None),
                },
                false => self.region_area(runs, outer, rows),
            };
        }
        // The site that the build of the whole area takes.
        self.site(false);
        (self.twice, self.double, self.uncut) = (Vec::new(), 0, false);
        let source = (wide.tall && !matches!(area, Area::Rect(_))).then(|| Box::new(source));
        Ok(Some((area, source)))
    }
}

/// The values of a paint of the 16-bit plates that are the screen input, as `screen` maps them
/// ([`Device::plate_screen`]).
pub(crate) fn plate_screen(values: &mut [u16], screen: compose::ScreenValue) {
    for v in values {
        *v = screen.of(*v, ifpdf_color::quant::eight);
    }
}

impl Device<'_> {
    /// The values of a paint written straight to the 16-bit plates of a page that are the screen
    /// input of `tiffsep1` (`Options::screen`, no compositor) as `screen` maps them, 8-bit
    /// samples by [`ifpdf_color::quant::eight`] as the 8-bit plates write them, a gated 8-bit
    /// plate byte as its code; the values themselves elsewhere. The band maps the fills, strokes,
    /// glyphs, shadings and tiling cells itself; images and stencil masks come here.
    ///
    pub(crate) fn plate_screen(&self, values: &mut [u16], screen: compose::ScreenValue) {
        if self.plate_input() {
            plate_screen(values, screen);
        }
    }

    /// The 16-bit plates of a page without the compositor are the screen input of `tiffsep1`:
    /// [`Device::plate_screen`] maps the values, a map of image colours by [`plate_screen`] itself
    /// (a worker has no device).
    pub(crate) fn plate_input(&self) -> bool {
        self.screen
    }

    /// The paints of the page go to the screen input of a 1-bit device: the 16-bit plates
    /// themselves or the buffer of a gray device (`Options::screen`).
    pub(crate) fn screen_input(&self) -> bool {
        self.screen || self.compose.as_ref().is_some_and(|c| c.screen_input())
    }

    /// A stroke of a path under the compositor: with a tiling pattern — by a region before the
    /// tiles, with a shading pattern — by a shading object, otherwise — by a compositor object.
    ///
    fn compose_path_stroke(
        &mut self,
        path: &ifpdf_content::Path,
        state: &GState<'_>,
    ) -> Result<(), Error> {
        if tiling_color(&state.stroke) {
            Device::stroke(self, path, state)
        } else if let Some(pattern) = stroke::shading_pattern(state) {
            let in_b = self.in_fill_stroke;
            self.compose_stroke_shading(path, state, &pattern, in_b)
        } else {
            self.compose_path(path, None, true, state)
        }
    }
}

//
pub(crate) const TILING_LATER: &str = "R9 tiling";
/// The code of the note born with a record of reason `unmodelled`: an object of a kind the
/// engine does not draw yet.
pub(crate) const UNMODELLED: &str = "render.unmodelled";

/// The text of the [`UNMODELLED`] note of the kind `kind`.
pub(crate) fn unmodelled_text(kind: &str) -> String {
    format!("not drawn yet: {kind}")
}
/// A kind the engine does not draw yet (guard): a fill of text or stencil with a tiling pattern
/// bypassing the region collection (`Tr` 2, 6 the interpreter divides into a fill and a stroke).
const TILING_TEXT_MASK: &str = "fill of text or a stencil mask with a tiling pattern";

/// The paint `paint` in the state `state`.
fn with_state<'r>(paint: &Paint<'r>, state: &'r GState<'r>) -> Paint<'r> {
    Paint {
        kind: match paint.kind {
            PaintKind::Path {
                path,
                fill,
                stroke,
                clip,
            } => PaintKind::Path {
                path,
                fill,
                stroke,
                clip,
            },
            PaintKind::Text { font, glyphs } => PaintKind::Text { font, glyphs },
            PaintKind::Image(image) => PaintKind::Image(image),
            PaintKind::Shading { shading, space } => PaintKind::Shading { shading, space },
        },
        state,
        visible: paint.visible,
        spans: paint.spans,
        resources: paint.resources,
        layers: paint.layers,
        default_in_mask: paint.default_in_mask,
    }
}

/// The colour is a tiling pattern.
pub(crate) fn tiling_color(color: &Color<'_>) -> bool {
    matches!(&*color.space, ColorSpace::Pattern { .. })
        && color.pattern.as_ref().is_some_and(|p| p.tiling)
}

/// The pattern object of the fill colour: the region key in the tile queue.
pub(crate) fn fill_pattern(state: &GState<'_>) -> Option<ifpdf_model::ObjId> {
    state.fill.pattern.as_ref().and_then(|p| p.id)
}

/// A fill with a type 2 pattern colour.
fn shading_fill(state: &GState<'_>) -> bool {
    shading_fill_pattern(state).is_some()
}

/// The shading pattern of a colour, if it is one.
fn shading_side<'a>(color: &Color<'a>) -> Option<Arc<ifpdf_content::PatternRef<'a>>> {
    match &*color.space {
        ColorSpace::Pattern { .. } => color
            .pattern
            .as_ref()
            .filter(|p| p.shading.is_some())
            .cloned(),
        _ => None,
    }
}

/// The shading pattern of the fill colour, if there is one.
pub(crate) fn shading_fill_pattern<'a>(
    state: &GState<'a>,
) -> Option<Arc<ifpdf_content::PatternRef<'a>>> {
    shading_side(&state.fill)
}

/// A kind of the pattern guard the engine does not draw yet: a pattern that reached the colour
/// conversion bypassing the drawing region; drawing a stencil and a glyph `d1` with a pattern — an
/// open item.
const PATTERN_ASIDE: &str = "pattern outside the drawing area: stencil mask or d1 glyph";

impl Device<'_> {
    /// A paint event; `late` — the late stroke of an open implicit group.
    fn paint_event(&mut self, paint: &Paint<'_>, late: bool) -> Flow {
        //
        //
        if let Some(converter) = self.converter.as_mut() {
            converter.event();
            // The kind of the object for the colour keys.
            converter.set_kind(Some(match &paint.kind {
                _ if self.glyph_scopes > 0 => ifpdf_color::Kind::Text,
                PaintKind::Text { .. } => ifpdf_color::Kind::Text,
                PaintKind::Image(_) => ifpdf_color::Kind::Image,
                PaintKind::Path { .. } | PaintKind::Shading { .. } => ifpdf_color::Kind::Vector,
            }));
            converter.set_black_point(paint.state.black_point);
        }
        if paint.visible {
            // The stroke recognizer memory: fill, image, text.
            self.strokes.mark(&paint.kind);
        }
        match &paint.kind {
            PaintKind::Path {
                path, fill, stroke, ..
            } => {
                if !paint.visible {
                    return Flow::Continue;
                }
                // The late stroke of an open implicit group.
                if late && fill.is_none() && *stroke {
                    return match self.compose_late_stroke(path, paint.state) {
                        Ok(()) => Flow::Continue,
                        Err(error) => self.fail(error),
                    };
                }
                // A path with a stroke under the compositor (step 5v): the stroke is one object,
                // `B` and `b` — the implicit group of ISO 32000-1 §11.7.4.4.
                if *stroke && self.composing() {
                    let grouped = match fill {
                        Some(_) => match self.fill_stroke_grouped(paint.state) {
                            Ok(grouped) => grouped,
                            Err(error) => return self.fail(error),
                        },
                        None => false,
                    };
                    // A fill with a type 2 pattern colour (step 5g): without an implicit group
                    // (`ca` = `CA` = 1, Normal, no mask) — the shading, then the stroke as its own
                    // object; in a group — a kind without a model. The stroke is rasterized as a
                    // part of `B` (there is no group — both parts lack the flag 'transparent
                    // painting', also at `OP`); the rollback — a single `S`.
                    //
                    if let Some(rule) = fill
                        && shading_fill(paint.state)
                    {
                        let state = paint.state;
                        if grouped {
                            // The implicit group of the solid `B` with a shading part; a
                            // tiling stroke paints at its cell (R3).
                            let fill_pattern = state.fill.pattern.clone();
                            let stroke_pattern = stroke::shading_pattern(state);
                            let stroke_by = match stroke_pattern.as_deref() {
                                _ if tiling_color(&state.stroke) => stroke::By::Tiling,
                                Some(pattern) => stroke::By::Shading(pattern),
                                None => stroke::By::Solid,
                            };
                            return match self.compose_pattern_path(
                                path,
                                *rule,
                                state,
                                fill_pattern
                                    .as_deref()
                                    .map_or(stroke::By::Solid, stroke::By::Shading),
                                stroke_by,
                            ) {
                                Ok(()) => Flow::Continue,
                                Err(error) => self.fail(error),
                            };
                        }
                        let result = match &state.fill.pattern {
                            Some(pattern) => {
                                let pattern = Arc::clone(pattern);
                                crate::shading::pattern_fill(self, path, *rule, state, &pattern)
                            }
                            None => Ok(()),
                        };
                        let result = result.and_then(|()| {
                            self.in_fill_stroke = !self.rollback.pattern_b_stroke_alone;
                            let stroke = self.compose_path_stroke(path, state);
                            self.in_fill_stroke = false;
                            stroke
                        });
                        return match result {
                            Ok(()) => Flow::Continue,
                            Err(error) => self.fail(error),
                        };
                    }
                    // A stroke with a shading pattern: the fill — a compositor object, the stroke
                    // — a shading object on the stroke region; `B`, `b` under transparency (the
                    // implicit group §11.7.4.4) — a kind without a model. A `d1` glyph that
                    // collects its shape takes a lone stroke into it: crossing strokes are
                    // painted once.
                    let shape = fill.is_none()
                        && self.glyph_collecting()
                        && self.strokes_by_fill(paint.state);
                    if let Some(pattern) = stroke::shading_pattern(paint.state).filter(|_| !shape) {
                        let state = paint.state;
                        if let Some(rule) = fill
                            && grouped
                        {
                            // The implicit group of the solid `B` with a shading stroke; a
                            // tiling fill paints at its cell (R3).
                            let fill_by = if tiling_color(&state.fill) {
                                stroke::By::Tiling
                            } else {
                                stroke::By::Solid
                            };
                            return match self.compose_pattern_path(
                                path,
                                *rule,
                                state,
                                fill_by,
                                stroke::By::Shading(&pattern),
                            ) {
                                Ok(()) => Flow::Continue,
                                Err(error) => self.fail(error),
                            };
                        }
                        let result = match fill {
                            Some(rule) => self.compose_path(path, Some(*rule), false, state),
                            None => Ok(()),
                        };
                        let in_b = fill.is_some() && !self.rollback.pattern_b_stroke_alone;
                        let result = result.and_then(|()| {
                            self.compose_stroke_shading(path, state, &pattern, in_b)
                        });
                        return match result {
                            Ok(()) => Flow::Continue,
                            Err(error) => self.fail(error),
                        };
                    }
                    // A stroke with a tiling pattern: the fill — a compositor object, the stroke —
                    // a region before the tiles; `B`, `b` under transparency (the implicit group
                    // §11.7.4.4) — a kind without a model.
                    if tiling_color(&paint.state.stroke) {
                        // The implicit group with a tiling stroke, open until its cell.
                        //
                        if let Some(rule) = fill
                            && grouped
                        {
                            let fill_by = if tiling_color(&paint.state.fill) {
                                stroke::By::Tiling
                            } else {
                                stroke::By::Solid
                            };
                            return match self.compose_pattern_path(
                                path,
                                *rule,
                                paint.state,
                                fill_by,
                                stroke::By::Tiling,
                            ) {
                                Ok(()) => Flow::Continue,
                                Err(error) => self.fail(error),
                            };
                        }
                        let result = match fill {
                            Some(rule) => self.compose_path(path, Some(*rule), false, paint.state),
                            None => Ok(()),
                        };
                        return match result.and_then(|()| Device::stroke(self, path, paint.state)) {
                            Ok(()) => Flow::Continue,
                            Err(error) => self.fail(error),
                        };
                    }
                    return match self.compose_path(path, *fill, *stroke, paint.state) {
                        Ok(()) => Flow::Continue,
                        Err(error) => self.fail(error),
                    };
                }
                // `B`, `b`: a fill, then a stroke — two drawings, each with its own colour and
                // flag.
                if let Some(rule) = fill {
                    //
                    //
                    if let Some(pattern) = &paint.state.fill.pattern
                        && shading_fill(paint.state)
                    {
                        let pattern = Arc::clone(pattern);
                        if let Err(error) =
                            crate::shading::pattern_fill(self, path, *rule, paint.state, &pattern)
                        {
                            return self.fail(error);
                        }
                    } else if tiling_color(&paint.state.fill) {
                        // Under transparency the group a late stroke may follow: the frame of
                        // the solid `B`; the mask's group holds the stroke too (the frame and
                        // a pixel's margin of the stroke edge).
                        let grouped = self.composing()
                            && match self.fill_stroke_grouped(paint.state) {
                                Ok(grouped) => grouped,
                                Err(error) => return self.fail(error),
                            };
                        if grouped {
                            let frame = self.fill_stroke_frame(path, paint.state);
                            let drawn = compose::grown(&frame, 2, self.width, self.height);
                            self.fs_next = Some(compose::FsSpec::of(paint.state, frame, drawn));
                        }
                        let filled = self.tiling_fill(path, *rule, paint.state);
                        self.fs_next = None;
                        if let Err(error) = filled {
                            return self.fail(error);
                        }
                    } else {
                        match self.color(paint.state) {
                            Ok(true) => {
                                if let Err(error) = Device::fill(self, path, *rule, paint.state) {
                                    return self.fail(error);
                                }
                            }
                            Ok(false) => {}
                            Err(error) => return self.fail(error),
                        }
                    }
                }
                if *stroke && let Err(error) = Device::stroke(self, path, paint.state) {
                    return self.fail(error);
                }
                Flow::Continue
            }
            PaintKind::Text { font, glyphs } => {
                // A font refusal in the show leaves it out with one record.
                if let Some(text) = self.text.as_mut() {
                    text.take_left();
                }
                let drawn = self.paint_text(paint, font, glyphs);
                if let Some(text) = self.text.as_mut() {
                    text.loads_end();
                }
                let left = self.text.as_mut().and_then(text::Text::take_left);
                if let Some((reason, code, text, whole)) = left {
                    self.omit_paint(paint, reason, code, text, whole);
                }
                match drawn {
                    Ok(()) => Flow::Continue,
                    Err(error) => self.fail(error),
                }
            }
            PaintKind::Image(image) => {
                if !paint.visible {
                    return Flow::Continue;
                }
                match crate::image::draw(self, paint, image, false) {
                    Ok(()) => Flow::Continue,
                    Err(error) => self.fail(error),
                }
            }
            PaintKind::Shading { shading, space } => {
                if !paint.visible {
                    return Flow::Continue;
                }
                match crate::shading::sh(self, paint, shading, space) {
                    Ok(()) => Flow::Continue,
                    Err(error) => self.fail(error),
                }
            }
        }
    }

    /// `space` as the page reads it: the DeviceCMYK in its place where [`Options::icc_cmyk`]
    /// replaces it. For a space that enters the device as a value of its own, an image's or a
    /// shading's; a colour's is [`Device::paint_replaced`].
    pub(crate) fn read_space(&mut self, space: Arc<ColorSpace>) -> Result<Arc<ColorSpace>, Error> {
        let replaced = match self.converter.as_mut() {
            Some(converter) if self.replaces => converter.read_as_device_cmyk(&space)?,
            _ => false,
        };
        Ok(if replaced {
            Arc::clone(&self.cmyk)
        } else {
            space
        })
    }

    /// Whether the fill (`side` 0) or stroke (1) colour space `space` is replaced, by the answer
    /// kept for the last one.
    fn paint_replaced(&mut self, side: usize, space: &Arc<ColorSpace>) -> Result<bool, Error> {
        if !self.replaces || !matches!(**space, ColorSpace::IccBased { .. }) {
            return Ok(false);
        }
        let in_mask = self.compose_in_mask();
        if let Some(Some(last)) = self.replaced.get(side)
            && last.in_mask == in_mask
            && Arc::ptr_eq(&last.space, space)
        {
            return Ok(last.answer);
        }
        let answer = self.cmyk_replaced(space)?;
        if let Some(last) = self.replaced.get_mut(side) {
            *last = Some(Replaced {
                space: Arc::clone(space),
                in_mask,
                answer,
            });
        }
        Ok(answer)
    }

    /// [`Device::paint_replaced`] of a stroke colour, where the last answer is of `space`.
    pub(super) fn stroke_replaced(&self, space: &Arc<ColorSpace>) -> bool {
        self.replaced[1].as_ref().is_some_and(|last| {
            last.answer && last.in_mask == self.compose_in_mask() && Arc::ptr_eq(&last.space, space)
        })
    }

    /// The state of a paint under overprint with DeviceCMYK in the place of the spaces
    /// [`Options::icc_cmyk`] replaces: overprint alone reads the name of a colour's space
    /// (`compose::overprint_space`), the converter answers for the rest by itself. It never sees a
    /// swapped space, so the profile of a painted one is met here. `None`: the paint keeps its
    /// state.
    fn overprint_state<'s>(&mut self, paint: &Paint<'s>) -> Result<Option<GState<'s>>, Error> {
        let state = paint.state;
        if !self.replaces || !(state.overprint.fill || state.overprint.stroke) {
            return Ok(None);
        }
        let fill = self.paint_replaced(0, &state.fill.space)?;
        let stroke = self.paint_replaced(1, &state.stroke.space)?;
        if !fill && !stroke {
            return Ok(None);
        }
        let (fills, strokes) = match &paint.kind {
            _ if !paint.visible => (false, false),
            PaintKind::Path { fill, stroke, .. } => (fill.is_some(), *stroke),
            PaintKind::Text { .. } => (
                matches!(state.text.render & 3, 0 | 2),
                matches!(state.text.render & 3, 1 | 2),
            ),
            PaintKind::Image(image) => (image.masks.stencil, false),
            PaintKind::Shading { .. } => (false, false),
        };
        if let Some(converter) = self.converter.as_mut() {
            if fill && fills {
                converter.read_as_device_cmyk(&state.fill.space)?;
            }
            if stroke && strokes {
                converter.read_as_device_cmyk(&state.stroke.space)?;
            }
        }
        let mut state = state.clone();
        if fill {
            state.fill.space = Arc::clone(&self.cmyk);
        }
        if stroke {
            state.stroke.space = Arc::clone(&self.cmyk);
        }
        Ok(Some(state))
    }

    fn enter_event(&mut self, scope: &Scope<'_>) -> Flow {
        let own = spaced(scope, |space| match self.converter.as_mut() {
            Some(converter) => Ok(converter.cmyk_replaced(space)?),
            None => Ok(false),
        });
        match own {
            Ok(Some(own)) => {
                self.image_cut.spaced += u32::from(own);
                self.image_cut.scopes.push(own);
            }
            Ok(None) => {}
            Err(error) => {
                if self.fail(error) == Flow::Stop {
                    return Flow::Stop;
                }
                // The exit from the region takes its entry back.
                self.image_cut.scopes.push(false);
            }
        }
        // A pattern tile: the base and the tile offset.
        if let Scope::Pattern { tile: Some(_), .. } = scope {
            self.tile_enter();
        }
        // A stroke in a Type 3 glyph — its own rule of a thin non-zero: the depth is the
        // stroke's; the exit — also after skipping the region.
        if let Scope::Glyph { .. } = scope {
            self.strokes.enter_glyph();
            self.glyph_scopes += 1;
        }
        // The compositor: groups and masks open at the region entry; the region is open also
        // when skipped — its exit closes what is open.
        let levels = self.compose_open().0;
        let run = match self.compose_enter(scope) {
            Ok(run) => run,
            Err(error) => return self.fail(error),
        };
        self.images.enter(scope, self.compose_open().0 > levels);
        if !run {
            return Flow::Skip;
        }
        // A form whose box misses the window of a rough render (with the compositor:
        // [`Device::compose_enter`]).
        if !self.composing()
            && let Scope::Form { matrix, bbox, .. } = scope
            && self.rough_misses(bbox, &matrix.gs.map(f64::from))
        {
            self.image_cut.mark_cut();
            return Flow::Skip;
        }
        // A soft mask without the compositor (16 bit, 'draft'): the content of the mask group does
        // not go to the plates.
        if matches!(scope, Scope::SoftMask { .. }) && !self.composing() {
            return Flow::Skip;
        }
        // A Type 3 glyph: in mode 3 — a skip.
        if let Scope::Glyph { render, .. } = scope {
            return if self.enter_glyph(*render) {
                Flow::Continue
            } else {
                Flow::Skip
            };
        }
        if !self.draft {
            return Flow::Continue;
        }
        // 'Draft': a pattern cell without device tiles — a not-ready drawing (R10); the tiles of
        // the ready kinds are drawn, the not-ready ones are refused before the cell
        // (`refuse_tiling`). Soft masks are drawn by the compositor.
        match scope {
            Scope::Pattern {
                tile: None,
                pattern,
                outer,
                ..
            } => {
                // No note at this skip: the record takes the user words of its kind.
                let uncoloured = matches!(
                    pattern.key(b"PaintType").as_ref().and_then(|v| v.object()),
                    Some(Object::Int(2))
                );
                let feature = if uncoloured {
                    ifpdf_content::Feature::TilingUncolored
                } else {
                    ifpdf_content::Feature::TilingColored
                };
                let text = crate::census::kind_text(TILING_LATER, feature, None);
                self.omit(ifpdf_model::Omitted {
                    kind: outer.kind,
                    reason: "draft",
                    clause: ifpdf_content::clause_of(&text),
                    code: crate::image::DRAFT,
                    text,
                    bounds: outer.bounds,
                    object: outer.object,
                    stream: outer.stream,
                    offset: outer.offset,
                    whole: false,
                });
                Flow::Skip
            }
            _ => Flow::Continue,
        }
    }

    fn leave_event(&mut self, scope: &Scope<'_>) {
        if let Scope::Page { .. } | Scope::Form { .. } | Scope::SoftMask { .. } = scope
            && self.image_cut.scopes.pop() == Some(true)
        {
            self.image_cut.spaced = self.image_cut.spaced.saturating_sub(1);
        }
        if let Scope::Glyph { .. } = scope {
            self.strokes.leave_glyph();
            self.glyph_scopes = self.glyph_scopes.saturating_sub(1);
            if let Err(error) = self.leave_glyph()
                && self.error.is_none()
            {
                self.error = Some(error);
            }
        }
        if self.error.is_none()
            && let Err(error) = self.compose_leave(scope)
        {
            self.error = Some(error);
        }
        self.images.leave(scope);
        if let Scope::Pattern { tile: Some(at), .. } = scope {
            self.tile_leave(at.index, at.count);
        }
    }
}

/// The device's side of the glyph gauge it shares with [`marked::Gauge`].
impl<'d> marked::Meter<'d> for Device<'d> {
    fn marks(&mut self) -> &mut marked::Marks<'d> {
        &mut self.marks
    }

    fn raster_limits(&self) -> ifpdf_raster::Limits {
        Device::raster_limits(self)
    }

    fn raster_error(&self, error: ifpdf_raster::Error) -> Error {
        Device::raster_error(self, error)
    }

    fn account(&mut self, work: &Work) -> Result<(), Error> {
        Device::account(self, work)
    }

    fn fail(&mut self, error: Error) {
        self.error.get_or_insert(error);
    }
}

/// The colour the converter left out at the paint in hand ([`Device::colour_left`]).
#[derive(Default)]
struct ColourOut {
    sides: u8,
    note: Option<(&'static str, &'static str, String)>,
}

/// A soft mask the compositor leaves out, of the state of the paints under it.
pub(crate) struct MaskDrop {
    /// The record: the mask's (born once, at the first paint drawn under it), or the note of
    /// every paint under it, each left out whole (`per_paint`).
    record: ifpdf_model::Omitted,
    per_paint: bool,
    said: bool,
}

/// The box of `rect` through `m`; None where not finite.
pub(crate) fn rect_through(rect: &ifpdf_model::Rect, m: &[f64; 6]) -> Option<ifpdf_model::Rect> {
    let mut out: Option<ifpdf_model::Rect> = None;
    for (x, y) in [
        (rect.left, rect.bottom),
        (rect.right, rect.bottom),
        (rect.right, rect.top),
        (rect.left, rect.top),
    ] {
        let (x, y) = (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]);
        let r = out.get_or_insert(ifpdf_model::Rect {
            left: x,
            bottom: y,
            right: x,
            top: y,
        });
        r.left = r.left.min(x);
        r.bottom = r.bottom.min(y);
        r.right = r.right.max(x);
        r.top = r.top.max(y);
    }
    out.filter(|r| {
        [r.left, r.bottom, r.right, r.top]
            .iter()
            .all(|v| v.is_finite())
    })
}

/// The box of a fill of the device path `raster` ([`Device::cull`]).
fn fill_box(raster: &Path) -> Option<ifpdf_raster::PixelRect> {
    let (y0, y1) = ifpdf_raster::reach_rows(raster, 0.0)?;
    let (x0, x1) = ifpdf_raster::reach_cols(raster, 0.0)?;
    Some(ifpdf_raster::PixelRect { x0, y0, x1, y1 })
}

/// The box of an image's unit square through the matrix `m`, rounded out to whole pixels and
/// widened by 2 pixels each way; `None` where not finite.
fn cull_box(m: &[f64; 6]) -> Option<ifpdf_raster::PixelRect> {
    let unit = ifpdf_model::Rect {
        left: 0.0,
        bottom: 0.0,
        right: 1.0,
        top: 1.0,
    };
    Some(pixel_box(&rect_through(&unit, m)?))
}

/// The device rectangle `r` rounded out to whole pixels and widened by 2 pixels each way.
///
fn pixel_box(r: &ifpdf_model::Rect) -> ifpdf_raster::PixelRect {
    let side = |v: f64| {
        let v = v.clamp(f64::from(i32::MIN / 2), f64::from(i32::MAX / 2));
        v as i32
    };
    ifpdf_raster::PixelRect {
        x0: side(r.left.floor()) - 2,
        y0: side(r.bottom.floor()) - 2,
        x1: side(r.right.ceil()) + 2,
        y1: side(r.top.ceil()) + 2,
    }
}

/// Whether `paint` is a `sh` or paints with a shading pattern: the shading's sites take its
/// context.
fn shaded_paint(paint: &Paint<'_>) -> bool {
    let pattern = |color: &Color<'_>| {
        matches!(&*color.space, ColorSpace::Pattern { .. })
            && color.pattern.as_ref().is_some_and(|p| p.shading.is_some())
    };
    match &paint.kind {
        PaintKind::Shading { .. } => true,
        PaintKind::Path { fill, stroke, .. } => {
            (fill.is_some() && pattern(&paint.state.fill))
                || (*stroke && pattern(&paint.state.stroke))
        }
        PaintKind::Text { .. } => {
            let render = paint.state.text.render;
            (matches!(render, 0 | 2 | 4 | 6) && pattern(&paint.state.fill))
                || (matches!(render, 1 | 2 | 5 | 6) && pattern(&paint.state.stroke))
        }
        PaintKind::Image(image) => image.masks.stencil && pattern(&paint.state.fill),
    }
}

impl Device<'_> {
    /// A record born at a scope: kind Form, `object` the form, bounds its
    /// `/BBox` through `matrix` (its `/Matrix` and `ctm.exact`), the place of the operator that
    /// entered it.
    pub(crate) fn scope_record(
        &self,
        reason: &'static str,
        code: &'static str,
        text: String,
        form: &ifpdf_model::Value,
        bbox: &ifpdf_model::Rect,
        matrix: &[f64; 6],
    ) -> ifpdf_model::Omitted {
        ifpdf_model::Omitted {
            kind: ifpdf_model::Painted::Form,
            reason,
            clause: ifpdf_content::clause_of(&text),
            code,
            text,
            bounds: rect_through(bbox, matrix),
            object: form.id(),
            stream: self.last_op.map(|at| at.stream.id()),
            offset: self.last_op.map(|at| at.offset as usize),
            whole: true,
        }
    }

    /// The soft mask `holder` left out with `record`: the first paint drawn under it
    /// births the record (`per_paint` false), or each paint its own, left out whole.
    pub(crate) fn mask_drop(
        &mut self,
        holder: &Arc<ifpdf_content::SoftMask>,
        record: ifpdf_model::Omitted,
        per_paint: bool,
    ) {
        self.mask_drops.sweep(|_, _| {});
        // The first of a mask answers for it: what it has said is not said again.
        if self.mask_drops.number(holder).is_some() {
            return;
        }
        let drop = MaskDrop {
            record,
            per_paint,
            said: false,
        };
        self.mask_drops.push(Arc::downgrade(holder), drop);
    }

    /// The records of the soft masks left out that `paint` is drawn under.
    fn mask_records(&mut self, paint: &Paint<'_>) {
        let Some(holder) = paint.state.soft_mask.as_ref() else {
            return;
        };
        let number = self.mask_drops.number(holder);
        let Some(drop) = number.and_then(|number| self.mask_drops.get_mut(number)) else {
            return;
        };
        if drop.per_paint {
            let (reason, code, text) = (
                drop.record.reason,
                drop.record.code,
                drop.record.text.clone(),
            );
            self.omit_paint(paint, reason, code, text, true);
        } else if !drop.said {
            drop.said = true;
            let record = drop.record.clone();
            self.omit(record);
        }
    }

    /// The `matrix` record: a stroke whose device matrix `ctm.gs` is not
    /// finite is not drawn; the record takes the page note `pdf.gs_limit`.
    fn matrix_record(&mut self, paint: &Paint<'_>) {
        let PaintKind::Path { fill, stroke, .. } = &paint.kind else {
            return;
        };
        if !*stroke || paint.state.ctm.gs.iter().all(|v| v.is_finite()) {
            return;
        }
        let whole = fill.is_none();
        self.omit_paint(
            paint,
            "matrix",
            "pdf.gs_limit",
            crate::STROKE_BEYOND_GS.into(),
            whole,
        );
    }

    /// A paint of a records run: nothing drawn; an image's keys and
    /// data and a shading's checks birth their records.
    fn records_paint(&mut self, paint: &Paint<'_>) -> Flow {
        if !paint.visible {
            return Flow::Continue;
        }
        let checked = match &paint.kind {
            PaintKind::Image(image) => crate::image::draw(self, paint, image, true),
            // `sh`, and the shading patterns of a path's or a show's fill and stroke.
            PaintKind::Shading { .. } | PaintKind::Path { .. } | PaintKind::Text { .. } => {
                self.shaded_check(paint)
            }
        };
        match checked {
            Ok(()) => Flow::Continue,
            Err(error) => self.fail(error),
        }
    }

    /// The checks of the shadings `paint` paints ([`shaded_paint`]): `sh`'s, the fill's and the
    /// stroke's shading patterns.
    fn shaded_check(&mut self, paint: &Paint<'_>) -> Result<(), Error> {
        let (fill, stroke) = match &paint.kind {
            PaintKind::Shading { shading, space } => {
                return crate::shading::check(self, shading, Arc::clone(space));
            }
            PaintKind::Path { fill, stroke, .. } => (fill.is_some(), *stroke),
            PaintKind::Text { .. } => {
                let render = paint.state.text.render;
                (
                    matches!(render, 0 | 2 | 4 | 6),
                    matches!(render, 1 | 2 | 5 | 6),
                )
            }
            PaintKind::Image(_) => (true, false),
        };
        for pattern in [
            fill.then(|| shading_side(&paint.state.fill)).flatten(),
            stroke.then(|| shading_side(&paint.state.stroke)).flatten(),
        ]
        .into_iter()
        .flatten()
        {
            self.pattern_check(&pattern)?;
        }
        Ok(())
    }

    /// The checks of a shading pattern's shading ([`crate::shading::check`]).
    fn pattern_check(&mut self, pattern: &ifpdf_content::PatternRef<'_>) -> Result<(), Error> {
        let Some((space, _)) = &pattern.shading else {
            return Ok(());
        };
        match crate::shading::resolve(self.doc, pattern.pattern.key(b"Shading"))? {
            Some(value) => crate::shading::check(self, &value, Arc::clone(space)),
            None => Ok(()),
        }
    }

    /// The one way the device births its own records: inside a cell or a
    /// glyph the outer paint's record, once per occurrence, inner place and reason.
    pub(crate) fn omit(&mut self, record: ifpdf_model::Omitted) {
        self.mends.out |= record.whole;
        let Some(outer) = self.outers.first() else {
            if let (true, Some(offset)) = (record.whole, record.offset) {
                self.left = Some((record.stream, offset));
            }
            self.omitted.push(record);
            return;
        };
        let first = self
            .folded
            .first(outer, (record.stream, record.offset, record.reason));
        let folded = ifpdf_model::Omitted {
            kind: outer.kind,
            bounds: outer.bounds,
            object: outer.object,
            stream: outer.stream,
            offset: outer.offset,
            whole: false,
            ..record
        };
        if first {
            if self.records_depth > 0
                && let Some(kept) = self.records_omitted.as_mut()
            {
                kept.push(folded.clone());
            }
            self.omitted.push(folded);
        }
    }

    /// The paint in hand is drawn with a repair, `reason`, noted under (`code`, `text`): its
    /// record is born at the paint's end ([`Device::mends_end`]).
    pub(crate) fn mend(&mut self, reason: &'static str, code: &'static str, text: Arc<str>) {
        let mend = (reason, code, text);
        if !self.mends.held.contains(&mend) {
            self.mends.held.push(mend);
        }
    }

    /// The records of the repairs of `paint`, drawn: `held` in the order of their notes. A font's
    /// repair is of the whole show, told once, its place the show's own; another is of the paint's
    /// own data. Inside a cell or a glyph the record is the outer paint's, once per occurrence and
    /// repair, as [`Device::omit`] folds the omissions.
    fn mends_end(&mut self, paint: &Paint<'_>, held: Vec<Mend>) {
        let at = ifpdf_content::Paint::omitted(paint, self.media, "", "", String::new());
        for (reason, code, text) in held {
            let outer = self.outers.first();
            if reason == "font" && outer.is_none() {
                if self.font_said.contains(&text) {
                    continue;
                }
                self.font_said.push(Arc::clone(&text));
            }
            let own = (at.stream, at.offset);
            let mut record = ifpdf_model::Repaired::new(at.kind, reason, code, text);
            record.clause = ifpdf_content::clause_of(&record.text);
            (record.bounds, record.object) = (at.bounds, at.object);
            (record.stream, record.offset) = own;
            (record.cause_stream, record.cause_offset) = own;
            if let Some(outer) = outer {
                record.kind = outer.kind;
                (record.bounds, record.object) = (outer.bounds, outer.object);
                (record.stream, record.offset) = (outer.stream, outer.offset);
                if reason == "font" {
                    (record.cause_stream, record.cause_offset) = (outer.stream, outer.offset);
                }
                let cause = (record.cause_stream, record.cause_offset);
                let key = (cause.0, cause.1, reason, Arc::clone(&record.text));
                if !self.folded_mends.first(outer, key) {
                    continue;
                }
            }
            if self.records_depth > 0
                && let Some(kept) = self.records_mended.as_mut()
            {
                kept.push(record.clone());
            }
            self.repaired.push(record);
        }
    }

    /// The record of `paint` left out for `reason` with the note (`code`, `text`) born with it
    /// ([`Device::omit`]).
    pub(crate) fn omit_paint(
        &mut self,
        paint: &Paint<'_>,
        reason: &'static str,
        code: &'static str,
        text: String,
        whole: bool,
    ) {
        let record = ifpdf_content::Paint::omitted(paint, self.media, reason, code, text);
        self.omit(ifpdf_model::Omitted { whole, ..record });
    }

    /// The colour of the paint in hand left out on `side` (1 the fill, 2 the stroke) as
    /// `painted` says: the record takes the note the converter pushed since
    /// `before` (its code and text; `render.draft` for a kind not ready), else, a draft skip with
    /// no note, `render.draft` and the user words of its kind ([`crate::census::kind_text`]).
    pub(crate) fn colour_left(
        &mut self,
        side: u8,
        painted: Painted,
        before: Option<u64>,
        space: &ColorSpace,
    ) {
        if self.colour_out.note.is_none() {
            let note = self
                .converter
                .as_ref()
                .and_then(Converter::last_note)
                .filter(|note| Some(note.0) != before)
                .map(|(_, code, text)| (code, text.to_string()));
            self.colour_out.note = Some(match (painted, note) {
                // A kind the engine does not draw yet.
                (Painted::Unready, Some((_, text))) => ("unmodelled", UNMODELLED, text),
                (Painted::Unready, None) => (
                    "unmodelled",
                    UNMODELLED,
                    unmodelled_text(&crate::census::kind_text("R5+", space_feature(space), None)),
                ),
                (_, Some((code, text))) => ("colour", code, text),
                (_, None) => (
                    "draft",
                    crate::image::DRAFT,
                    crate::census::kind_text("gs-repair", ifpdf_content::Feature::GsRepair, None),
                ),
            });
        }
        self.colour_out.sides |= side;
    }

    /// The colour of the paint in hand paints nothing with a note the converter pushed since
    /// `before` (a broken space): its record, as
    /// [`Device::colour_left`] takes it, where [`nothing_here`] says.
    pub(crate) fn colour_nothing(&mut self, side: u8, before: Option<u64>, space: &ColorSpace) {
        if self.noted_since(before) && nothing_here(space) {
            self.colour_left(side, Painted::Nothing, before, space);
        }
    }

    /// Whether the converter pushed a note since `before` (its count of notes then).
    pub(crate) fn noted_since(&self, before: Option<u64>) -> bool {
        self.converter
            .as_ref()
            .and_then(Converter::last_note)
            .is_some_and(|note| Some(note.0) != before)
    }

    /// The note [`Device::colour_left`] kept, taken for a record born elsewhere (a shading's).
    pub(crate) fn colour_out_take(&mut self) -> Option<(&'static str, &'static str, String)> {
        self.colour_out.note.take()
    }

    /// The outer paint of a cell or a glyph scope entered (`true`) or left.
    fn outer_track(&mut self, scope: &Scope<'_>, enter: bool) {
        if let Scope::Pattern { outer, .. } | Scope::Glyph { outer, .. } = scope {
            if enter {
                self.outers.push((*outer).clone());
            } else {
                self.outers.pop();
            }
        }
    }

    /// The entry of `scope` into a records run: the records-only cell
    /// and every scope inside it; `false` outside one.
    pub(crate) fn records_enter(&mut self, scope: &Scope<'_>) -> bool {
        if self.records_depth > 0
            || matches!(
                scope,
                Scope::Pattern {
                    records_only: true,
                    ..
                }
            )
        {
            self.records_depth += 1;
            return true;
        }
        false
    }

    /// The exit of a scope of a records run; `false` outside one.
    pub(crate) fn records_leave(&mut self) -> bool {
        if self.records_depth > 0 {
            self.records_depth -= 1;
            return true;
        }
        false
    }
}

/// Whether the device births the record of a colour in `space` that paints nothing with a new
/// note: not for a space the standard makes paint nothing, whatever note its reading pushed
/// ([`standard_nothing`]: an ICCBased drawn by its `/Alternate` Separation `/None` notes the
/// substitution), nor for a CalRGB or CalGray, whose faults the interpreter records at the
/// paint.
pub(crate) fn nothing_here(space: &ColorSpace) -> bool {
    !standard_nothing(space) && !matches!(space, ColorSpace::CalRGB(_) | ColorSpace::CalGray(_))
}

/// A space the standard makes paint nothing: a Separation `/None` (ISO 32000-2 8.6.6.4), a
/// DeviceN of `/None` names only (8.6.6.5), or one whose colour reaches such a space through an
/// ICCBased `/Alternate` (Table 65) or an Indexed base (8.6.6.3).
fn standard_nothing(space: &ColorSpace) -> bool {
    match space {
        ColorSpace::Separation { name, cut, .. } => !cut && ifpdf_content::no_ink(name.as_bytes()),
        ColorSpace::DeviceN { names, .. } => names
            .iter()
            .all(|name| ifpdf_content::no_ink(name.as_bytes())),
        ColorSpace::IccBased {
            alternate: Some(alternate),
            ..
        } => standard_nothing(alternate),
        ColorSpace::Indexed { base, .. } => standard_nothing(base),
        _ => false,
    }
}

impl Sink for Device<'_> {
    fn omitted(&mut self, record: ifpdf_model::Omitted) {
        if !self.viewer_appearances && crate::own_appearance_out(record.code, &record.text) {
            return;
        }
        self.omitted.push(record);
    }

    fn takes_repairs(&self) -> bool {
        true
    }

    fn repaired(&mut self, record: ifpdf_model::Repaired) {
        if !self.viewer_appearances && crate::own_appearance_out(record.code, &record.text) {
            return;
        }
        // The device left the object out whole: its omission stands alone.
        if let (Some(left), Some(offset)) = (self.left, record.offset)
            && left == (record.stream, offset)
        {
            return;
        }
        let set = if record.is_note() {
            &mut self.noted
        } else {
            &mut self.repaired
        };
        set.push(record);
    }

    /// The device takes the records of a cell no tile ran.
    fn takes_records(&self) -> bool {
        true
    }

    fn draws_broken_cmaps(&self) -> bool {
        true
    }

    /// `cs`, `CS` — the colourant registration event for the page's gray link: the equivalent of
    /// a spot colourant with an alternate gray builds it at the intent of the moment of setting,
    /// as the gs link cache.
    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        self.last_op = Some(op.span.from);
        if self.records_depth > 0 {
            return Flow::Continue;
        }
        match OpKind::of(op.name) {
            OpKind::State => {}
            OpKind::Name(name) => return self.operator_stateless(Some(name)),
            OpKind::Quiet => return self.operator_stateless(None),
        }
        if self.stopped() {
            return Flow::Stop;
        }
        self.fs_operator();
        self.operator_common();
        self.do_intent = (op.name == b"Do").then(|| ifpdf_color::intent_of(&op.state.intent));
        self.do_black_point = (op.name == b"Do").then_some(op.state.black_point);
        let space = match op.name {
            b"cs" => &op.state.fill.space,
            b"CS" => &op.state.stroke.space,
            // A `d0` glyph shown at `/TK false`: its knockout group.
            //
            b"d0" => {
                return match self.compose_glyph_group(op.state, false) {
                    Ok(()) => Flow::Continue,
                    Err(error) => self.fail(error),
                };
            }
            // The Type 3 glyph cache frame; a glyph the cache refuses, its knockout group
            // under the show's mask.
            b"d1" => {
                let opened = self.glyph_d1(op.operands, op.state);
                return match opened.and_then(|()| self.compose_glyph_group(op.state, true)) {
                    Ok(()) => Flow::Continue,
                    Err(error) => self.fail(error),
                };
            }
            b"sc" | b"scn" => {
                self.remember_index(op, &op.state.fill);
                return Flow::Continue;
            }
            b"SC" | b"SCN" => {
                self.remember_index(op, &op.state.stroke);
                return Flow::Continue;
            }
            _ => return Flow::Continue,
        };
        let Some(converter) = self.converter.as_mut() else {
            return Flow::Continue;
        };
        converter.set_black_point(op.state.black_point);
        match converter.register(space, ifpdf_color::intent_of(&op.state.intent)) {
            Ok(()) => Flow::Continue,
            Err(error) => self.fail(error.into()),
        }
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if self.stopped() {
            return Flow::Stop;
        }
        self.frame_reads = true;
        // A stroke in a `d1` glyph has the nonstroking colour of the show, whatever branch
        // paints it.
        let stroked;
        let inked;
        let mut cell = None;
        let paint = match self.glyph_stroke_state(paint) {
            Some(own) => {
                // The interpreter sends the cell of a tiling pattern that no longer paints.
                let color = &paint.state.stroke;
                cell = tiling_color(color).then(|| color.pattern.as_ref().and_then(|p| p.id));
                stroked = own;
                inked = with_state(paint, &stroked);
                &inked
            }
            None => paint,
        };
        // A paint of a `d0` glyph under its own soft mask inside the show's.
        if paint.visible {
            self.glyph_own_mask_note(paint.state);
        }
        // A paint whose box misses the window's held area is culled before any other
        // call; a stroke part that can write the §5.4 memory is noted first.
        if paint.visible
            && match &paint.kind {
                PaintKind::Path { stroke, .. } => *stroke,
                PaintKind::Text { .. } => matches!(paint.state.text.render & 3, 1 | 2),
                _ => false,
            }
        {
            let tile = self.in_tile();
            self.strokes.note_writer(paint.state, tile);
        }
        // Before the cull, which looks at every glyph and may load it.
        if let PaintKind::Text { glyphs, .. } = &paint.kind
            && paint.visible
        {
            let work = (glyphs.len() as u64).saturating_mul(crate::limits::GLYPH);
            if let Err(error) = crate::image::charge(self, work) {
                return self.fail(error);
            }
        }
        if let Some(flow) = self.cull(paint) {
            return flow;
        }
        let state;
        let swapped;
        let paint = match self.overprint_state(paint) {
            Ok(None) => paint,
            Ok(Some(own)) => {
                state = own;
                swapped = with_state(paint, &state);
                &swapped
            }
            Err(error) => return self.fail(error),
        };
        // The paint's records: a stroke whose device matrix is not finite;
        // a shading's sites take the paint's context.
        if paint.visible {
            self.matrix_record(paint);
            if !self.mask_drops.is_empty() {
                self.mask_records(paint);
            }
        }
        let shaded = paint.visible && shaded_paint(paint);
        let reached = std::mem::replace(&mut self.shading.reached, false);
        if shaded {
            self.shading.at = Some(paint.omitted(self.media, "", "", String::new()));
            self.shading.born = None;
        }
        let colour_out = std::mem::take(&mut self.colour_out);
        self.mends = Mends::default();
        let flow = if self.records_depth > 0 {
            // A records run draws nothing: its paints' checks birth their records.
            self.records_paint(paint)
        } else {
            // The open implicit group of a `B`, `b`, `Tr` 2, 6 with a tiling part: this
            // paint is its late stroke, or the group closes.
            let late = self.fs_paint();
            let flow = self.paint_event(paint, late);
            if let Some(pattern) = cell {
                let nothing = (
                    ifpdf_raster::Area::Runs(ifpdf_raster::Runs::default()),
                    None,
                );
                self.tiling_area(true, pattern, nothing, paint.state);
            }
            self.fs_paint_done();
            flow
        };
        let out = std::mem::replace(&mut self.colour_out, colour_out);
        if paint.visible
            && let Some((reason, code, text)) = out.note
        {
            let asked = match &paint.kind {
                PaintKind::Path { fill, stroke, .. } => {
                    u8::from(fill.is_some()) | (u8::from(*stroke) << 1)
                }
                PaintKind::Text { .. } => match paint.state.text.render & 3 {
                    0 => 1,
                    1 => 2,
                    _ => 3,
                },
                _ => out.sides,
            };
            self.omit_paint(paint, reason, code, text, out.sides & asked == asked);
        }
        let hit = std::mem::replace(&mut self.shading.reached, reached);
        // A shaded paint that met an empty area (a text or stroke area, the glyph cut, the
        // window's clip) before its shading's draw: its checks run here.
        let flow = match flow {
            Flow::Continue
                if shaded && !hit && self.records_depth == 0 && self.shading.born.is_none() =>
            {
                match self.shaded_check(paint) {
                    Ok(()) => flow,
                    Err(error) => self.fail(error),
                }
            }
            flow => flow,
        };
        if shaded {
            self.shading.at = None;
            if let Some(record) = self.shading.born.take() {
                self.omit(record);
            }
            for (code, text) in std::mem::take(&mut self.shading.mended) {
                self.mend("shading", code, text.into());
            }
        }
        let mends = std::mem::take(&mut self.mends);
        if paint.visible && !mends.out && !mends.held.is_empty() {
            self.mends_end(paint, mends.held);
        }
        flow
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        if self.stopped() {
            return Flow::Stop;
        }
        self.outer_track(scope, true);
        if self.records_enter(scope) {
            return Flow::Continue;
        }
        self.fs_event();
        self.enter_event(scope)
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        self.outer_track(scope, false);
        if self.records_leave() {
            return;
        }
        self.fs_event();
        self.leave_event(scope);
    }

    fn tiles(&mut self, tiling: &ifpdf_content::Tiling<'_>) -> Option<usize> {
        // No tiles in a records run: a nested cell runs for records too.
        if self.stopped() || self.records_depth > 0 {
            return Some(0);
        }
        let depth = self.tilings_depth();
        let ours = self.fs_tiles();
        let count = self.tiles_begin(tiling);
        if ours {
            self.fs_tiles_begun(depth);
        }
        count
    }

    fn tiles_again(&mut self) -> Option<usize> {
        if self.stopped() || self.records_depth > 0 {
            return None;
        }
        self.tiles_again_answer()
    }

    fn tile(&mut self, index: usize) -> Option<ifpdf_content::Tile> {
        if self.records_depth > 0 {
            return None;
        }
        self.tile_at(index)
    }

    /// The code width from the font program. The limit — a page error: the run stops at the next
    /// event. A model refusal for a hidden glyph — `None` without an error: the position does not
    /// shift.
    fn width(&mut self, font: &Arc<ifpdf_content::Font>, code: u32, hidden: bool) -> Option<f64> {
        let text = self.text.as_mut()?;
        match text.width(font, code) {
            Ok(width) => width,
            Err(Error::Pdf(_)) if hidden => None,
            Err(error) => {
                self.error.get_or_insert(error);
                None
            }
        }
    }

    /// FontMatrix·(1, 0) of a Type 1 or CFF program for the width of the gs chain. A font
    /// refusal — `None`: the drawing handles it.
    fn font_matrix(&mut self, font: &Arc<ifpdf_content::Font>) -> Option<[f32; 2]> {
        self.text.as_mut()?.font_matrix(font)
    }

    /// FontMatrix·(1, 0) of the Type 1 substitute program of a non-embedded simple font for the
    /// program width of the gs chain.
    fn substitute_type1(&mut self, font: &Arc<ifpdf_content::Font>) -> Option<[f32; 2]> {
        self.text.as_mut()?.substitute_type1(font)
    }

    /// The FontMatrix of a CIDFontType0 glyph for the `/W` width of the gs chain. A font
    /// refusal — `None`: the drawing handles it.
    fn cid_matrix(&mut self, font: &Arc<ifpdf_content::Font>, code: u32) -> Option<[f32; 4]> {
        self.text.as_mut()?.cid_matrix(font, code)
    }

    /// The marked box of own appearance text: the device's glyph images in the measuring
    /// space, with a font memory of their own.
    fn marked(
        &mut self,
        font: &Arc<ifpdf_content::Font>,
        glyphs: &[ifpdf_content::Glyph],
    ) -> Option<[f64; 4]> {
        marked::marked(self, font, glyphs)
    }
}

/// An error creating the page's fonts — as a model error.
fn font_error(refusal: &ifpdf_font::Refusal) -> ifpdf_model::Error {
    ifpdf_model::Error::new(
        ifpdf_model::ErrorKind::Unsupported,
        format!("page fonts: {refusal}"),
    )
}

/// A plane of zeros; an OS refusal — the page's `memory` limit `limit`, not an abort (R11).
/// The device path from the interpreter's segments and the CTM of the drawing moment (§2), with the
/// tile offset of the pattern by a whole number of pixels `offset`.
pub(crate) fn raster_path(segments: &[Segment], ctm: [f32; 6], offset: (i32, i32)) -> Path {
    raster_path_of(segments, ctm, offset)
}

/// A device path given or built on its first read ([`raster_path`]).
pub(crate) enum Geometry<'a> {
    Ready(&'a Path),
    Lazy {
        segments: &'a [Segment],
        ctm: [f32; 6],
        offset: (i32, i32),
        path: std::cell::OnceCell<Path>,
    },
}

impl<'a> Geometry<'a> {
    pub(crate) fn lazy(segments: &'a [Segment], ctm: [f32; 6], offset: (i32, i32)) -> Self {
        Geometry::Lazy {
            segments,
            ctm,
            offset,
            path: std::cell::OnceCell::new(),
        }
    }

    pub(crate) fn get(&self) -> &Path {
        match self {
            Geometry::Ready(path) => path,
            Geometry::Lazy {
                segments,
                ctm,
                offset,
                path,
            } => path.get_or_init(|| raster_path_of(segments, *ctm, *offset)),
        }
    }
}

fn raster_path_of(segments: &[Segment], ctm: [f32; 6], offset: (i32, i32)) -> Path {
    let mut path = Path::new(ctm).with_offset(offset.0, offset.1);
    for segment in segments {
        match *segment {
            Segment::Move(x, y) => path.move_to(x, y),
            Segment::Line(x, y) => path.line_to(x, y),
            Segment::Curve(x1, y1, x2, y2, x3, y3) => path.curve_to(x1, y1, x2, y2, x3, y3),
            Segment::Rect(x, y, w, h) => path.rect(x, y, w, h),
            Segment::Close => path.close(),
        }
    }
    path
}

pub(crate) fn raster_rule(rule: FillRule) -> Rule {
    match rule {
        FillRule::NonZero => Rule::NonZero,
        FillRule::EvenOdd => Rule::EvenOdd,
    }
}

/// The space flag — for a not-ready kind of colour conversion and the guard, if the census did not
/// give it.
pub(crate) fn space_feature(space: &ColorSpace) -> Feature {
    match space {
        ColorSpace::DeviceGray => Feature::DeviceGray,
        ColorSpace::DeviceCMYK => Feature::DeviceCmyk,
        ColorSpace::DeviceRGB => Feature::DeviceRgb,
        ColorSpace::CalGray(_) => Feature::CalGray,
        ColorSpace::CalRGB(_) => Feature::CalRgb,
        ColorSpace::CalCMYK(_) => Feature::CalCmyk,
        ColorSpace::Lab(_) => Feature::Lab,
        ColorSpace::IccBased { .. } => Feature::IccBased,
        ColorSpace::Indexed { .. } => Feature::Indexed,
        ColorSpace::Pattern { .. } => Feature::TilingColored,
        ColorSpace::Separation { .. } => Feature::Separation,
        ColorSpace::DeviceN { .. } => Feature::DeviceN,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`crate::Options::threads`] 0 renders as one thread, so the decodes in bands need the memory
    /// of one.
    #[test]
    fn bands_at_no_threads_are_one() {
        let mut bands = Bands::default();
        bands.need(100, 32);
        assert_eq!((bands.memory(0), bands.memory(1)), (132, 132));
    }

    /// A file of one 4 × 4 pt page with the content `content` and an Indexed `/IC` (base
    /// DeviceCMYK, 4 entries).
    fn indexed_page(content: &[u8]) -> Vec<u8> {
        page_of(4, content)
    }

    /// A file of one `side` × `side` pt page with the content `content` and an Indexed `/IC`.
    fn page_of(side: u32, content: &[u8]) -> Vec<u8> {
        let objects: [Vec<u8>; 4] = [
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {side} {side}] /Resources << \
                 /ColorSpace << /IC [/Indexed /DeviceCMYK 3 <00000000 40000000 80000000 \
                 c0000000>] >> >> /Contents 4 0 R >>"
            )
            .into_bytes(),
            [
                format!("<< /Length {} >>\nstream\n", content.len()).as_bytes(),
                content,
                b"\nendstream",
            ]
            .concat(),
        ];
        let mut pdf = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (k, body) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n", k + 1).as_bytes());
            pdf.extend_from_slice(body);
            pdf.extend_from_slice(b"\nendobj\n");
        }
        let xref = pdf.len();
        pdf.extend_from_slice(b"xref\n0 5\n0000000000 65535 f \n");
        for offset in offsets {
            pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!("trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        pdf
    }

    /// S7 for the stroke: `SC` with the token 2.4999999 (exactly 2.5 in float — index 3)
    /// remembers the exact number, the index by it — 2; a whole fill index is not remembered. It
    /// takes the number through [`exact_of`] of the stroke colour.
    ///
    #[test]
    fn stroke_index_from_lexeme() {
        let bytes = indexed_page(b"/IC CS 2.4999999 SC /IC cs 1 sc 0 0 1 1 re f");
        let doc = Document::open(
            ifpdf_model::Bytes::from(bytes),
            &ifpdf_model::Limits::default(),
        )
        .unwrap();
        let page = doc.page(1).unwrap().unwrap();
        let options = Options::new(72);
        let layout = crate::geometry::layout(&page, &options).unwrap().value;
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
            profiles: Arc::clone(&options.profiles.0),
            limits,
            draft: false,
            overrides: None,
            reading: ifpdf_color::Reading::Gs,
            bpc: options.bpc,
            keep_black: ifpdf_color::KeepBlack::OFF,
            icc_cmyk: ifpdf_color::IccCmyk::Convert,
            color_gs: ifpdf_color::ColorGs::NONE,
        };
        let mut device = Device::new(
            &doc,
            &layout,
            &options,
            &planes,
            &color,
            None,
            false,
            false,
            &crate::Pass::default(),
            None,
        )
        .unwrap();
        interpreter.run_measured(&page, &mut device).0.unwrap();
        let exact: Vec<f64> = device.exact_index.values().copied().collect();
        assert_eq!(exact, [2.4999999]);
        assert_eq!(indexed_index(2.4999999, 3), 2);
        let float: f32 = "2.4999999".parse().unwrap();
        assert_eq!(indexed_index(f64::from(float), 3), 3);
    }

    /// Each guard of a pattern past its drawing area ([`Device::tiling_aside`],
    /// [`Device::pattern_aside`] for the fill and the stroke) leaves no refusal of the page and
    /// leaves the paint in hand out as one record of reason `unmodelled`, its note
    /// `render.unmodelled` naming the kind once. No page reaches the guards.
    #[test]
    fn pattern_guards_leave_the_object_out() {
        let bytes = page_of(4, b"0 0 1 1 re f");
        let doc = Document::open(
            ifpdf_model::Bytes::from(bytes),
            &ifpdf_model::Limits::default(),
        )
        .unwrap();
        let page = doc.page(1).unwrap().unwrap();
        let options = Options::new(72);
        let layout = crate::geometry::layout(&page, &options).unwrap().value;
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
            profiles: Arc::clone(&options.profiles.0),
            limits,
            draft: false,
            overrides: None,
            reading: ifpdf_color::Reading::Gs,
            bpc: options.bpc,
            keep_black: ifpdf_color::KeepBlack::OFF,
            icc_cmyk: ifpdf_color::IccCmyk::Convert,
            color_gs: ifpdf_color::ColorGs::NONE,
        };
        let guards = [
            (0, 1, TILING_TEXT_MASK),
            (1, 1, PATTERN_ASIDE),
            (1, 2, PATTERN_ASIDE),
        ];
        for (guard, side, kind) in guards {
            let mut device = Device::new(
                &doc,
                &layout,
                &options,
                &planes,
                &color,
                None,
                false,
                false,
                &crate::Pass::default(),
                None,
            )
            .unwrap();
            for _ in 0..2 {
                if guard == 0 {
                    device.tiling_aside();
                } else {
                    device.pattern_aside(side);
                }
            }
            assert!(device.refused().is_empty(), "{kind}");
            let text = unmodelled_text(kind);
            assert_eq!(device.colour_out.sides, side, "{kind}");
            assert_eq!(
                device.colour_out_take(),
                Some(("unmodelled", UNMODELLED, text.clone())),
                "{kind}"
            );
            assert_eq!(device.shading.warnings, [(UNMODELLED, text)], "{kind}");
        }
    }

    /// The bands of the pass list (`None` — a write at once, without a list).
    fn list_spans(
        doc: &Document,
        page: &ifpdf_model::Page<'_>,
        options: &Options,
    ) -> Option<Vec<(i64, i64)>> {
        let layout = crate::geometry::layout(page, options).unwrap().value;
        let interpreter = ifpdf_content::Interpreter::new(
            doc,
            ifpdf_content::Options {
                limits: options.content,
                annotations: options.annotations,
                device: layout.geometry.device,
            },
        )
        .unwrap()
        .value;
        let (census, _) = interpreter.inks_measured(page);
        let limits = options.color.color();
        let planes = ifpdf_color::planes(&census.unwrap().inks, &limits).unwrap();
        let color = ifpdf_color::Options {
            profiles: Arc::clone(&options.profiles.0),
            limits,
            draft: false,
            overrides: None,
            reading: ifpdf_color::Reading::Gs,
            bpc: options.bpc,
            keep_black: ifpdf_color::KeepBlack::OFF,
            icc_cmyk: ifpdf_color::IccCmyk::Convert,
            color_gs: ifpdf_color::ColorGs::NONE,
        };
        let device = Device::new(
            doc,
            &layout,
            options,
            &planes,
            &color,
            None,
            false,
            false,
            &crate::Pass::default(),
            None,
        )
        .unwrap();
        device.pipe().map(|pipe| pipe.band_spans())
    }

    /// One thread — one band per pass, the whole page — a write at once without a list; an explicit
    /// band height (A2) and more than one thread — the list by bands; a window of the whole page —
    /// the list, a rough one without it.
    ///
    #[test]
    fn one_thread_is_one_band_unless_rows_given() {
        let bytes = page_of(2000, b"0 0 0 1 k 0 0 500 500 re f");
        let doc = Document::open(
            ifpdf_model::Bytes::from(bytes),
            &ifpdf_model::Limits::default(),
        )
        .unwrap();
        let page = doc.page(1).unwrap().unwrap();
        let whole = Some(crate::Window {
            x: 0,
            y: 0,
            width: 2000,
            height: 2000,
        });
        for (threads, band_rows, window, rough, list) in [
            (1, 0, None, false, false),
            (1, 7, None, false, true),
            (4, 0, None, false, true),
            (1, 0, whole, false, true),
            (1, 0, whole, true, false),
        ] {
            let mut options = Options::new(72);
            options.threads = threads;
            options.band_rows = band_rows;
            options.window = window;
            options.rough_window = rough;
            assert!(
                crate::list::band_rows(2000, 4, Bits::Eight, false) < 2000,
                "a page taller than the default band"
            );
            assert_eq!(
                list_spans(&doc, &page, &options).is_some(),
                list,
                "threads {threads}, rows in a band {band_rows}, window {window:?}, rough {rough}"
            );
        }
    }

    /// The default band height and the output do not depend on the number of threads: at T = 2, 4
    /// and 8 the list bands are `list::band_rows` rows each (the last — the remainder), at T = 1 —
    /// a write at once by one band; the plates and `Spent` (except `memory`) are the same at T = 1,
    /// 2, 4 and 8.
    ///
    #[test]
    fn default_bands_and_output_do_not_depend_on_threads() {
        let bytes = page_of(
            2000,
            b"0 0 0 1 k 0 0 500 500 re f 0.5 0.2 0 0 k 100 300 1800 1500 re f \
              0 0.7 0.3 0 k 0 1100 2000 37 re f",
        );
        let doc = Document::open(
            ifpdf_model::Bytes::from(bytes),
            &ifpdf_model::Limits::default(),
        )
        .unwrap();
        let page = doc.page(1).unwrap().unwrap();
        let rows = i64::from(crate::list::band_rows(2000, 4, Bits::Eight, false));
        assert!(rows < 2000, "a page taller than the default band");
        let mut want = None;
        for threads in [1, 2, 4, 8] {
            let mut options = Options::new(72);
            options.threads = threads;
            let spans = list_spans(&doc, &page, &options);
            if threads == 1 {
                assert_eq!(spans, None, "one thread — writes at once");
            } else {
                let spans = spans.expect("band list");
                assert!(
                    spans.iter().all(|&(a, b)| b - a == rows || b == 2000),
                    "threads {threads}: bands {spans:?}, default {rows} rows"
                );
            }
            let rendered = crate::render(&doc, &page, &options).expect("render");
            let mut spent = rendered.spent;
            spent.memory = 0;
            let got = (rendered.plates, format!("{spent:?}"));
            match &want {
                None => want = Some(got),
                Some(w) => assert!(
                    *w == got,
                    "threads {threads}: output differs from one thread"
                ),
            }
        }
    }

    /// The fonts of the text paints of a run in order; every event goes on to the device (T2).
    struct Grab<'a, 'd> {
        device: &'a mut Device<'d>,
        fonts: Vec<Arc<ifpdf_content::Font>>,
    }

    impl Sink for Grab<'_, '_> {
        fn omitted(&mut self, record: ifpdf_model::Omitted) {
            self.device.omitted(record)
        }
        fn takes_repairs(&self) -> bool {
            self.device.takes_repairs()
        }
        fn repaired(&mut self, record: ifpdf_model::Repaired) {
            self.device.repaired(record)
        }
        fn draws_broken_cmaps(&self) -> bool {
            self.device.draws_broken_cmaps()
        }
        fn operator(&mut self, op: &Operator<'_>) -> Flow {
            self.device.operator(op)
        }
        fn paint(&mut self, paint: &Paint<'_>) -> Flow {
            if let PaintKind::Text { font, .. } = &paint.kind
                && !self.fonts.iter().any(|f| Arc::ptr_eq(f, font))
            {
                self.fonts.push(Arc::clone(font));
            }
            self.device.paint(paint)
        }
        fn enter(&mut self, scope: &Scope<'_>) -> Flow {
            self.device.enter(scope)
        }
        fn leave(&mut self, scope: &Scope<'_>) {
            self.device.leave(scope)
        }
        fn width(
            &mut self,
            font: &Arc<ifpdf_content::Font>,
            code: u32,
            hidden: bool,
        ) -> Option<f64> {
            self.device.width(font, code, hidden)
        }
        fn font_matrix(&mut self, font: &Arc<ifpdf_content::Font>) -> Option<[f32; 2]> {
            self.device.font_matrix(font)
        }
    }

    //
    //
    //
    //
    //
    #[test]
    fn marked_box_matches_the_gauges() {
        with_gauge(|device, fonts| {
            // The box of `text` at `size` in points of the measuring space (10 pixels a point).
            let mut measure = |font: &Arc<ifpdf_content::Font>, text: &[u8], size: f64| {
                let [x0, y0, x1, y1] = gauge(device, font, text, size).unwrap();
                let scale = ifpdf_content::MARK_PPI / 72.0;
                ((x1 - x0) / scale, (y1 - y0) / scale)
            };
            for (size, h) in [(9.0, 8.1), (12.0, 10.8), (20.0, 18.0)] {
                let (_, got) = measure(&fonts[0], b"Hy", size);
                assert!((got - h).abs() < 1e-6, "h at {size}: {got}");
            }
            // The bitmap gauges at 45 and 50 (whole 720 ppi pixels) and every outline gauge (a
            // whole number of pixels plus one half), to ± 0.0005 pt; 45 and 58 are the edges of the
            // sizes drawn.
            //
            let mut wrong = Vec::new();
            for (font, name, gauges) in [
                (
                    0,
                    "Helvetica",
                    &[
                        (45.0, 40.3),
                        (50.0, 44.8),
                        (55.0, 49.15),
                        (58.0, 51.85),
                        (60.0, 53.75),
                        (75.0, 67.15),
                        (90.0, 80.55),
                        (95.0, 84.95),
                        (96.0, 85.75),
                        (97.0, 86.65),
                    ][..],
                ),
                (
                    1,
                    "Times-Bold",
                    &[(90.0, 78.25), (95.0, 82.55), (97.0, 84.25)][..],
                ),
                (
                    2,
                    "Courier",
                    &[(90.0, 77.95), (95.0, 82.15), (97.0, 83.85)][..],
                ),
            ] {
                for &(size, h) in gauges {
                    let (_, got) = measure(&fonts[font], b"Hy", size);
                    if (got - h).abs() > 0.0005 {
                        wrong.push(format!("{name} {size}: h {got}, gs {h}"));
                    }
                }
            }
            assert!(wrong.is_empty(), "{wrong:#?}");
            for (text, size, w) in [
                (&b"DRAFT"[..], 30.0, 102.3),
                (&b"CONFIDENTIAL"[..], 20.0, 153.7),
                (&b"FOR PUBLIC"[..], 18.0, 108.8),
            ] {
                let (got, _) = measure(&fonts[1], text, size);
                assert!((got - w).abs() < 1e-6, "W of {text:?} at {size}: {got}");
            }
        });
    }

    /// A glyph too large to fill is measured by its outline: "Hy" at 1000 pt has 1000 / 97 of
    /// the box at 97 pt, and the page's spent work does not change; at 97 pt the work of the
    /// fill goes into the page's count.
    #[test]
    fn marked_box_of_a_huge_glyph() {
        with_gauge(|device, fonts| {
            let before = device.spent.work;
            let huge = gauge(device, &fonts[0], b"Hy", 1000.0).unwrap();
            assert_eq!(device.spent.work, before);
            assert!(device.error.is_none());
            let filled = gauge(device, &fonts[0], b"Hy", 97.0).unwrap();
            assert!(device.spent.work > before);
            for side in [0, 1] {
                let grown = (huge[side + 2] - huge[side]) / (filled[side + 2] - filled[side]);
                let ratio = grown / (1000.0 / 97.0);
                assert!((ratio - 1.0).abs() < 0.01, "{huge:?}, {filled:?}");
            }
        });
    }

    /// A [`Gauge`](marked::Gauge) with no work left answers the unbounded box to an outline,
    /// and to a bitmap after it, so a flattening refuses the text.
    #[test]
    fn a_failed_gauge_is_unbounded() {
        with_gauge(|device, fonts| {
            let mut options = Options::new(72);
            options.limits.work = 0;
            let library = marked::GaugeFonts::new(&options).unwrap();
            let doc = device.doc;
            let mut failed = library.gauge(doc);
            for size in [97.0, 12.0] {
                let glyphs = ifpdf_content::marking_glyphs(b"H", &[722.0], size, 100.0);
                assert_eq!(failed.marked(&fonts[0], &glyphs), Some(marked::REFUSED));
                assert!(failed.error().is_some());
            }
        });
    }

    /// The device's answer to the marked-box query of `text` at `size` (no `Tz`).
    fn gauge(
        device: &mut Device<'_>,
        font: &Arc<ifpdf_content::Font>,
        text: &[u8],
        size: f64,
    ) -> Option<[f64; 4]> {
        let widths: Vec<f64> = text
            .iter()
            .map(|&code| device.width(font, u32::from(code), false).unwrap())
            .collect();
        let glyphs = ifpdf_content::marking_glyphs(text, &widths, size, 100.0);
        device.marked(font, &glyphs)
    }

    /// A device on a page that shows `/Type1` Helvetica, Times-Bold and Courier by name, after its
    /// run; `body` gets it and the three fonts in that order.
    fn with_gauge(body: impl FnOnce(&mut Device<'_>, &[Arc<ifpdf_content::Font>])) {
        let content: &[u8] = b"BT /H 12 Tf (Hy) Tj /T 30 Tf (D) Tj /C 12 Tf (Hy) Tj ET";
        let objects: [Vec<u8>; 4] = [
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << \
              /H << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> \
              /T << /Type /Font /Subtype /Type1 /BaseFont /Times-Bold >> \
              /C << /Type /Font /Subtype /Type1 /BaseFont /Courier >> >> >> /Contents 4 0 R >>"
                .to_vec(),
            [
                format!("<< /Length {} >>\nstream\n", content.len()).as_bytes(),
                content,
                b"\nendstream",
            ]
            .concat(),
        ];
        let mut pdf = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (k, body) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n", k + 1).as_bytes());
            pdf.extend_from_slice(body);
            pdf.extend_from_slice(b"\nendobj\n");
        }
        let xref = pdf.len();
        pdf.extend_from_slice(b"xref\n0 5\n0000000000 65535 f \n");
        for offset in offsets {
            pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!("trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        let doc = Document::open(
            ifpdf_model::Bytes::from(pdf),
            &ifpdf_model::Limits::default(),
        )
        .unwrap();
        let page = doc.page(1).unwrap().unwrap();
        let options = Options::new(72);
        let layout = crate::geometry::layout(&page, &options).unwrap().value;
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
            profiles: Arc::clone(&options.profiles.0),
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
        let mut device = Device::new(
            &doc,
            &layout,
            &options,
            &planes,
            &color,
            Some(&library),
            false,
            false,
            &crate::Pass::default(),
            None,
        )
        .unwrap();
        let mut grab = Grab {
            device: &mut device,
            fonts: Vec::new(),
        };
        interpreter.run_measured(&page, &mut grab).0.unwrap();
        let fonts = std::mem::take(&mut grab.fonts);
        assert_eq!(fonts.len(), 3);
        body(&mut device, &fonts);
    }
}

/// A repair of a paint: the reason, and the code and the text of its note.
type Mend = (&'static str, &'static str, Arc<str>);

/// A repair record born inside a cell or a glyph: the cause's place, the reason, the note's text.
type MendKey = (
    Option<ifpdf_model::ObjId>,
    Option<usize>,
    &'static str,
    Arc<str>,
);

/// What the device repaired of the paint in hand ([`Device::mend`]).
#[derive(Debug, Default)]
struct Mends {
    held: Vec<Mend>,
    /// The paint was left out whole.
    out: bool,
}

/// The device's records born inside the cells and glyphs of one outer paint
/// ([`ifpdf_content::Outer::occurrence`]), by the key `K` (of an omission its inner stream, inner
/// offset and reason): tiles and glyph repeats add nothing. Only the outer paint that can still
/// paint is kept: the interpreter runs all its cells and glyphs before the next outer paint opens,
/// so a new occurrence drops the keys of the one before, and the set holds at most the inner sites
/// of one paint.
#[derive(Debug, Default)]
struct Folds<K> {
    occurrence: u64,
    keys: std::collections::HashSet<K>,
}

impl<K: Eq + std::hash::Hash> Folds<K> {
    /// Whether the record of `outer` under `key` is its first.
    fn first(&mut self, outer: &ifpdf_content::Outer, key: K) -> bool {
        if outer.occurrence != self.occurrence {
            self.keys.clear();
            self.occurrence = outer.occurrence;
        }
        let first = self.keys.insert(key);
        #[cfg(test)]
        FOLD_PEAK.with(|peak| peak.set(peak.get().max(self.keys.len())));
        first
    }
}

thread_local! {
    /// The carrier of the phase-A workers' test parameters, which [`Device::new`] copies: `None`
    /// (the target's production values) unless an in-crate test sets a floor, rows and `wait`
    /// over them.
    pub(crate) static AHEAD: std::cell::Cell<Option<crate::ahead::Params>> =
        const { std::cell::Cell::new(None) };
    /// The counters each call adds here at its end, on the calling thread.
    pub(crate) static AHEAD_COUNTS: std::cell::Cell<crate::ahead::Counts> =
        const { std::cell::Cell::new(crate::ahead::Counts::ZERO) };
}

#[cfg(test)]
thread_local! {
    /// The images of the devices made on this thread are drawn span by span: no row commands,
    /// no raw values, no runs of a mask. [`Device::new`] copies it, phase A reads it.
    pub(crate) static BY_SPAN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
thread_local! {
    /// The largest [`Folds`] of the devices on this thread.
    pub(crate) static FOLD_PEAK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod folds {
    use std::sync::Arc;

    use super::FOLD_PEAK;

    /// `n` fills off the page with a tiling pattern whose cell draws an image of DCT data that
    /// holds no image (a device site): no tile is drawn, the records run births one record per
    /// fill, and the device's fold set never holds more than the cell's one inner site.
    #[test]
    fn folds_hold_the_sites_of_one_paint() {
        let n = 300;
        let content = format!("/Pattern cs /P0 scn\n{}", "-50 -50 10 10 re f\n".repeat(n));
        let cell = "q 10 0 0 10 0 0 cm /Im Do Q";
        let objects: Vec<Vec<u8>> = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Pattern << /P0 5 0 R >> >> /Contents 4 0 R >>".to_vec(),
            format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()).into_bytes(),
            format!(
                "<< /Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << /XObject << /Im 6 0 R >> >> /Length {} >>\nstream\n{cell}\nendstream",
                cell.len()
            )
            .into_bytes(),
            [
                &b"<< /Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /DCTDecode /Length 4 >>\nstream\n"[..],
                b"\xff\xd8\xff\xd9",
                b"\nendstream",
            ]
            .concat(),
        ];
        let mut bytes = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (index, object) in objects.iter().enumerate() {
            offsets.push(bytes.len());
            bytes.extend(format!("{} 0 obj\n", index + 1).as_bytes());
            bytes.extend(object);
            bytes.extend(b"\nendobj\n");
        }
        let xref = bytes.len();
        bytes.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
        for offset in offsets {
            bytes.extend(format!("{offset:010} 00000 n \n").as_bytes());
        }
        bytes.extend(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .as_bytes(),
        );
        let doc = Arc::new(
            ifpdf_model::Document::open(
                ifpdf_model::Bytes::from(bytes),
                &ifpdf_model::Limits::default(),
            )
            .expect("open"),
        );
        let page = doc.page(1).expect("page 1").expect("page");
        FOLD_PEAK.with(|peak| peak.set(0));
        let rendered = crate::render(&doc, &page, &crate::Options::new(72)).expect("render");
        let inner = rendered
            .omitted
            .list
            .iter()
            .filter(|record| record.reason == "image_data")
            .count();
        assert_eq!(inner, n, "one record per fill: {:?}", rendered.omitted);
        let peak = FOLD_PEAK.with(std::cell::Cell::get);
        assert!(
            (1..=1).contains(&peak),
            "the device's fold set held {peak} keys for one inner site"
        );
    }
}
