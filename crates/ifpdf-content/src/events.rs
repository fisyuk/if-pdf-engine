//! The run events: the sink, the operators, drawing, regions and spans.
use std::sync::Arc;

use ifpdf_model::{
    Annotation, Category, ObjId, Object, OcKind, Omitted, Painted, Rect, Repaired, Resources, Value,
};

use crate::color::ColorSpace;
use crate::font::{Font, Glyph};
use crate::image::Image;
use crate::matrix::Matrix;
use crate::state::{Alpha, Clip, FillRule, GState, Group, Overprint, Path, SoftMask};

/// The stream that holds the place: part `i` of the `/Contents` array with its object, or the
/// stream of an object: a form, a cell, a glyph, `/AP`, a mask group.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum StreamRef {
    Contents { part: u32, id: ObjId },
    Object(ObjId),
}

impl StreamRef {
    /// The object of the stream.
    pub fn id(&self) -> ObjId {
        match self {
            StreamRef::Contents { id, .. } | StreamRef::Object(id) => *id,
        }
    }
}

/// The place in the decompressed stream.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct Pos {
    pub stream: StreamRef,
    pub offset: u64,
}

/// A segment: from `from` inclusive to `to` exclusive. The ends may lie in different `/Contents`
/// parts: the parts are split only at tokens (Table 30, §7.7.3.3).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct Span {
    pub from: Pos,
    pub to: Pos,
}

/// The answer of the sink.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Flow {
    Continue,
    /// Only for `enter`: the region is not executed; `leave` still arrives.
    Skip,
    /// The run ends; the result is what was collected up to this place.
    Stop,
}

/// The sink of the events of a page run.
pub trait Sink {
    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        let _ = op;
        Flow::Continue
    }
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let _ = paint;
        Flow::Continue
    }
    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        let _ = scope;
        Flow::Continue
    }
    fn leave(&mut self, scope: &Scope<'_>) {
        let _ = scope;
    }
    /// The outcome of a resource search by name: the interpreter reports every search,
    /// successful and refused.
    fn lookup(&mut self, lookup: &Lookup<'_>) {
        let _ = lookup;
    }
    /// The width of the code `code` from the font program, where the PDF has no widths or they are
    /// dropped: `w0` in thousandths of the text unit, like `/Widths`. `None` means no answer: the
    /// positions up to the new line are unknown. `hidden` is a glyph of hidden content
    /// (§8.11.3.1): a model refusal in the program is not a page error but `None`, the position
    /// does not move.
    fn width(&mut self, font: &Arc<Font>, code: u32, hidden: bool) -> Option<f64> {
        let _ = (font, code, hidden);
        None
    }

    /// FontMatrix·(1, 0) of a Type 1 or CFF program of a simple font (a, b as `f32`): for such
    /// programs gs carries the `/Widths` width through k = 0.001/|FontMatrix·(1, 0)|, and
    /// FontMatrix is the length of the vector, both components. `None`: the program is not Type 1
    /// or CFF, or unknown: the width is W·0.001.
    ///
    fn font_matrix(&mut self, font: &Arc<Font>) -> Option<[f32; 2]> {
        let _ = font;
        None
    }

    /// FontMatrix·(1, 0) of the Type 1 substitute program of a non-embedded simple font whose
    /// widths come from the program (a, b as `f32`): with (0.001, 0), gs advances such a glyph
    /// by trunc(256·W·C), C = f32(FontMatrix × M), W the program width in font units. `None`:
    /// another program kind, an embedded program, or unknown; the width then goes as
    /// f32(W/1000) through M.
    fn substitute_type1(&mut self, font: &Arc<Font>) -> Option<[f32; 2]> {
        let _ = font;
        None
    }

    /// The matrix M = FD × CIDFont (the linear part xx, xy, yx, yy as `f32`) of the glyph of the
    /// code `code` of a Type0 with a CIDFontType0 (CFF) program: gs carries the `/W` width back
    /// through M⁻¹ and forward by the symbol matrix M × S. `None`: CIDFontType2, the program is
    /// unknown or not CFF: the width is W/1000 through S (§12.4).
    fn cid_matrix(&mut self, font: &Arc<Font>, code: u32) -> Option<[f32; 4]> {
        let _ = (font, code);
        None
    }
    /// The tiles of the cell of a tiling pattern after drawing: the sink (the device) knows the
    /// grid and answers with the number of tiles in drawing order; each is then given by
    /// [`Sink::tile`], without a list in memory (at the limit of 2²⁴ tiles the list would take more
    /// than a gigabyte). `None`: one execution of the cell with the CTM of the pattern and the
    /// `BBox` clip, as without tiles.
    fn tiles(&mut self, tiling: &Tiling<'_>) -> Option<usize> {
        let _ = tiling;
        None
    }
    /// The tile `index` of the last answer of [`Sink::tiles`] (the numbers ascend, once each): the
    /// initial CTM of the cell and the integer offset. `None`: the tile is not executed.
    fn tile(&mut self, index: usize) -> Option<Tile> {
        let _ = index;
        None
    }
    /// After the last tile of the answer of [`Sink::tiles`] (or of the previous `tiles_again`):
    /// more tiles of the same cell, the numbers again from 0; `None` or 0 means the cell is over.
    /// So the sink, having executed the sample of the cell once, can go on to the tiles one by
    /// one; the number goes into the `tiles` limit, as with [`Sink::tiles`].
    ///
    fn tiles_again(&mut self) -> Option<usize> {
        None
    }
    /// The box the glyph images of `glyphs` mark: each glyph drawn by the sink's own glyph
    /// placement at its gs chain, which the caller gives in a space of [`crate::MARK_PPI`] with no
    /// page matrix (the y axis down, [`crate::marking_glyphs`]); the union of a bitmap's pixel box
    /// and of an outline's path box, `[x0, y0, x1, y1]` in the pixels of that space. `None`: the
    /// sink measures nothing (the default), or no glyph marks anything. A box that is not finite
    /// is a gauge that failed: the text is not drawn, the annotation gives
    /// [`crate::Feature::AnnotationSynth`]. A large glyph has a finite box; a caller asks for no
    /// size above [`crate::MARK_SIZE`].
    fn marked(&mut self, font: &Arc<Font>, glyphs: &[Glyph]) -> Option<[f64; 4]> {
        let _ = (font, glyphs);
        None
    }

    /// An object the run leaves out: once per occurrence, at the branch where the
    /// object is not drawn, after its note. No default body: a sink that drops records says so
    /// with `{}`, a sink that wraps another forwards.
    fn omitted(&mut self, record: Omitted);

    /// Whether the sink takes the records of a cell no tile ran: `true` gives the paint whose
    /// tiling cell the sink ran for no tile one more entry of the cell, `tile: None` and
    /// `records_only: true`, where nothing is drawn and only the records of its content are born
    /// (the set of a paint stays the same whether its tiles ran or not). `false`, the default:
    /// the cell is not entered.
    fn takes_records(&self) -> bool {
        false
    }

    /// Whether the sink draws what gs draws for a Type 0 font whose CMap is broken input: `true`
    /// gives it the stand-in of a `Tf` whose CMap is unknown ([`Font::stands_in`]) and the font of a
    /// CMap stream without any mapping read as codes of 4 bytes, each CID 0. `false`, the default,
    /// is for a consumer that judges the document's own font: both stay a refusal
    /// ([`Font::cmap_fault`]). A sink that wraps another forwards; one that feeds two asks its lead.
    fn draws_broken_cmaps(&self) -> bool {
        false
    }

    /// Whether the sink takes [`Sink::repaired`]: `false`, the default, and the run marks and
    /// births nothing.
    fn takes_repairs(&self) -> bool {
        false
    }

    /// An object the run draws with a repair: once per occurrence and cause, after its paint, only
    /// where [`Sink::takes_repairs`] is `true`. A sink that wraps another forwards both.
    ///
    /// The notes come here too: the objects a warning concerns that itself skipped, replaced or
    /// reread nothing. [`Repaired::is_note`] tells them apart, by a reason of
    /// [`ifpdf_model::NOTE_REASONS`] instead of [`ifpdf_model::REPAIR_REASONS`].
    fn repaired(&mut self, record: Repaired) {
        let _ = record;
    }

    /// A form region of the page, only under [`crate::Interpreter::set_census_forms`]: the
    /// `Do` of a form and an annotation's `/AP` appearance stream, entered or skipped as a
    /// repeat; no other region sends it.
    fn form_region(&mut self, region: &FormRegion<'_>) {
        let _ = region;
    }

    /// What a repeatable region takes from the page around it, beyond the repeat key: one bit per
    /// cause, only under [`crate::Interpreter::set_census_values`], and then before [`Sink::enter`]
    /// and [`Sink::form_region`] of the region `scope`, once per state. The states are the one the
    /// key is built from (for a form that of the caller at `Do`, for a pattern cell its start),
    /// then the start of each colour pattern the region inherits. The region runs again when a word
    /// has a bit that no run under its key had for that state.
    fn inherited(&mut self, scope: &Scope<'_>, state: &GState<'_>) -> u128 {
        let _ = (scope, state);
        0
    }

    /// A level pushed on the run's marked content stack (`BMC`, `BDC`, the gs marks), only under
    /// [`crate::Interpreter::set_census_forms`]: `Some` for a `BDC /OC` whose property the run
    /// evaluated.
    fn oc_mark(&mut self, oc: Option<OcValue<'_>>) {
        let _ = oc;
    }

    /// The top level of the run's marked content stack popped (`EMC`), under the same switch as
    /// [`Sink::oc_mark`].
    fn oc_unmark(&mut self) {}
}

/// A tiling pattern after drawing: what the sink needs for the grid (ISO 32000-1 §8.7.3.1, Table
/// 75).
#[derive(Debug)]
pub struct Tiling<'r> {
    pub pattern: &'r Value,
    /// The pattern matrix × the base matrix of the parent stream: pattern space → device.
    pub matrix: Matrix,
    /// `/BBox` (normalized) and the steps are numbers as gs reads them (`f32`).
    pub bbox: Rect,
    pub xstep: f64,
    pub ystep: f64,
    /// `/TilingType` 1–3 (otherwise 1) and `/PaintType` 2.
    pub tiling_type: u8,
    pub uncolored: bool,
    /// A stroke cell (`S`, `B`, `b`), not a fill cell.
    pub stroke: bool,
    /// Transparency in the pattern resources.
    pub transparency: CellTransparency,
    /// A cell of a fill `B`, `b` or of text `Tr` 2, 6: the stroke of the same operator goes after
    /// the tiles (under transparency the fill and the stroke are one implicit group, ISO 32000-2
    /// §11.7.4.4).
    pub then_stroke: bool,
}

/// Transparency in the pattern resources, whether the cell uses them or not.
///
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellTransparency {
    /// Class A: none (empty, `op`, `/BM /Normal /ca 1`, a nested pattern).
    None,
    /// Class B: an ExtGState with `ca` or `CA` < 1 or `/SMask` (not `/None`), an image with
    /// `/SMask`, a form with `/Group`.
    Alpha,
    /// Class C: of transparency only `/BM` other than `/Normal`.
    Blend,
}

/// A tile: the initial CTM of the cell and the integer offset in device pixels (rule 3: for an
/// axis-aligned M the geometry of the cell is in the frame of the tile, the tile is an offset by a
/// whole number of pixels, `ifpdf_raster::Path::with_offset`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tile {
    pub ctm: Matrix,
    pub offset: (i32, i32),
    /// The `BBox` clip by the interpreter (a non-axis-aligned M); for an axis-aligned one the sink
    /// clips the tile.
    pub bbox_clip: bool,
    /// The initial `ca`, `CA` of the cell; `None` is 1 (ISO 32000-2 §11.6.7: the cell does not
    /// inherit the transparency parameters). Otherwise only by the gs mode rule.
    ///
    pub alpha: Option<(f64, f64)>,
}

/// The place of the tile in the list [`Sink::tiles`]: the number, the total, the offset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TileAt {
    pub index: usize,
    pub count: usize,
    pub offset: (i32, i32),
}

/// A sink that does nothing.
pub struct NoSink;

impl Sink for NoSink {
    fn omitted(&mut self, _: Omitted) {}
}

/// An executed operator: the operands, the span and the state after it.
#[derive(Debug)]
pub struct Operator<'r> {
    pub name: &'r [u8],
    pub operands: &'r [Object],
    pub span: Span,
    pub state: &'r GState<'r>,
    pub visible: bool,
    /// Inside `BX…EX`.
    pub compat: bool,
}

/// A resource search by name (§7.8.3) as the interpreter searches: the own resources of the frame,
/// for a bound frame the page, then the callers. It is sent on every outcome of the search,
/// including a refused one; there is none for names that the interpreter does not look up in
/// resources (families, `/I` and the array of `BI`, `BDC` without `/OC` unless
/// [`crate::Interpreter::set_marked_properties`] is on, `DP`). The interpreter has
/// no other accesses to resources by name: the resource memory is reachable only by a search with
/// an event.
#[derive(Debug)]
pub struct Lookup<'r> {
    pub category: Category,
    pub name: &'r [u8],
    /// The value found (a reference to an object, or a direct value at the holder) and the resource
    /// dictionary where it was found; `None` means not found.
    pub found: Option<(&'r Value, &'r Resources<'r>)>,
    /// The number of the frame of the find counted from the page (0 is the page frame): for the
    /// own-resources step, the top frame; for the callers step, the frame whose context gave the
    /// name; for the page step and for 'not found', 0. A search in one dictionary (`/DefaultRGB`,
    /// `/DefaultGray`, `/DefaultCMYK` of the stream at every substitution, at entry and in the gs
    /// chain, and the `/DA` font of a widget at the page) sends the frame of that dictionary also
    /// on a miss: the result does not depend on the callers.
    ///
    pub frame: usize,
}

/// Drawing.
#[derive(Debug)]
pub struct Paint<'r> {
    pub kind: PaintKind<'r>,
    pub state: &'r GState<'r>,
    pub visible: bool,
    /// The span of the operators: for a path, the construction, `W`/`W*` and the painting; for the
    /// rest, one.
    pub spans: &'r [Span],
    pub resources: &'r Resources<'r>,
    /// The layers in effect, under [`crate::Interpreter::set_census_layers`]; `None` without
    /// it.
    pub layers: Option<PaintLayers<'r>>,
}

/// The optional content in effect at a paint: the groups of every `BDC /OC` open on the run's
/// marked content stack whose property the run evaluated, of every form frame being run, of an
/// image XObject's own `/OC` for its paint, and of an annotation and its appearance stream;
/// pattern cells, Type 3 glyphs and soft mask groups add none.
#[derive(Clone, Copy, Debug)]
pub struct PaintLayers<'r> {
    /// The groups an OCG or an OCMD of those entries names (`ifpdf_model::Layers::members`),
    /// sorted by object, without repeats, possibly empty: one shared `Arc` per distinct set of the
    /// run, so a sink may cache its own mapping by the address.
    pub groups: &'r Arc<[ObjId]>,
    /// Not in a region whose paints are off: the paint is visible when it is drawn and no
    /// optional content hides it ([`Paint::visible`]).
    pub drawn: bool,
}

impl Paint<'_> {
    /// The record of this paint left out wholly, with the note (`code`,
    /// `text`) born with it: the kind by the paint, the bounds from `ctm.exact` only (a `sh`
    /// the box of its clip within `media`, the page's media box; a show the union of its font's
    /// `/FontBBox` through each placed glyph's exact `Trm`, else None), the painting
    /// operator's place, an image XObject's object.
    pub fn omitted(
        &self,
        media: Rect,
        reason: &'static str,
        code: &'static str,
        text: String,
    ) -> Omitted {
        use crate::run::{UNIT, apply, box_of, corners, path_points, widened};
        let ctm = &self.state.ctm.exact;
        let (kind, bounds, object) = match &self.kind {
            PaintKind::Path {
                path, fill, stroke, ..
            } => {
                let kind = match (fill.is_some(), *stroke) {
                    (true, true) => Painted::FillStroke,
                    (false, true) => Painted::Stroke,
                    _ => Painted::Fill,
                };
                let inner = box_of(path_points(path).map(|(x, y)| apply(ctm, x, y)));
                let bounds = match kind {
                    Painted::Fill => inner,
                    _ => inner.and_then(|inner| widened(inner, self.state.line.width, ctm)),
                };
                (kind, bounds, None)
            }
            PaintKind::Text { font, glyphs } => (Painted::Text, text_bounds(font, glyphs), None),
            PaintKind::Image(image) => {
                let bounds = box_of(corners(&UNIT).iter().map(|&(x, y)| apply(ctm, x, y)));
                match &image.dict {
                    crate::color::Src::Value(value) => (Painted::Image, bounds, value.id()),
                    crate::color::Src::Inline(_) => (Painted::InlineImage, bounds, None),
                }
            }
            PaintKind::Shading { shading, .. } => (
                Painted::Shading,
                self.state.clip_bounds.within(media),
                shading.id(),
            ),
        };
        let at = self.spans.last().map(|span| span.from);
        Omitted {
            kind,
            reason,
            clause: crate::run::clause_in(&text),
            code,
            text,
            bounds,
            object,
            stream: at.map(|at| at.stream.id()),
            offset: at.map(|at| at.offset as usize),
            whole: true,
        }
    }
}

/// The bounds of a show's glyphs: the font's `/FontBBox` (ISO 32000-2 9.8.1;
/// a Type 3 font's own, 9.6.4) through glyph space to text space (`/FontMatrix` of a Type 3
/// font, else 1/1000, 9.2.4) and each placed glyph's `Trm` of the exact chain (9.4.4); None
/// where the box has no area or no glyph was placed.
pub(crate) fn text_bounds(font: &Font, glyphs: &[Glyph]) -> Option<Rect> {
    use crate::run::{apply, box_of, corners};
    let holder = match font.kind {
        crate::font::FontKind::Type0 => font.value.key(b"DescendantFonts")?.item(0)?,
        _ => font.value.clone(),
    };
    let bbox = match font.type3 {
        Some(_) => holder.key(b"FontBBox")?,
        None => holder.key(b"FontDescriptor")?.key(b"FontBBox")?,
    };
    let number = |index: usize| match bbox.item(index)?.object()? {
        Object::Int(v) => Some(*v as f64),
        Object::Real(v) => Some(v.value()),
        _ => None,
    };
    let (x0, y0, x1, y1) = (number(0)?, number(1)?, number(2)?, number(3)?);
    let bbox = Rect {
        left: x0.min(x1),
        bottom: y0.min(y1),
        right: x0.max(x1),
        top: y0.max(y1),
    };
    if bbox.right <= bbox.left || bbox.top <= bbox.bottom {
        return None;
    }
    let to_text = Matrix {
        exact: font
            .type3
            .as_ref()
            .map_or([0.001, 0.0, 0.0, 0.001, 0.0, 0.0], |t| t.matrix),
        gs: [0.0; 6],
    };
    let points = glyphs
        .iter()
        .filter_map(|glyph| glyph.matrix)
        .flat_map(|trm| {
            let m = to_text.then(&trm).exact;
            corners(&bbox).map(|(x, y)| apply(&m, x, y))
        });
    box_of(points)
}

/// What is drawn.
#[derive(Debug)]
pub enum PaintKind<'r> {
    /// The path in user coordinates; `state.ctm` translates it at the moment of drawing.
    Path {
        path: &'r Path,
        fill: Option<FillRule>,
        stroke: bool,
        clip: Option<FillRule>,
    },
    /// A batch of the glyphs of one showing, at most 65 536.
    Text {
        font: &'r Arc<Font>,
        glyphs: &'r [Glyph],
    },
    Image(&'r Image),
    Shading {
        shading: &'r Value,
        space: &'r ColorSpace,
    },
}

/// The execution region.
#[derive(Debug)]
pub enum Scope<'r> {
    Page {
        group: Option<&'r Group>,
    },
    Form {
        form: &'r Value,
        matrix: Matrix,
        bbox: Rect,
        group: Option<&'r Group>,
        /// The state of the caller at the moment of `Do`: for a form with a transparency group
        /// inside, `ca`, `CA` are 1, `/BM` is Normal, there is no mask (§11.6.6), and the opacity,
        /// the mode and the mask of the group come from here.
        caller: &'r Caller,
    },
    /// A pattern cell, at every drawing (and for every tile, if the sink gave tiles: `tile`).
    Pattern {
        pattern: &'r Value,
        matrix: Matrix,
        tile: Option<TileAt>,
        /// The paint that runs the cell: a record born inside is this paint's ([`Outer`]).
        outer: &'r Outer,
        /// The cell runs once more for its records only, its paint having had no tile: the
        /// sink draws nothing and answers no tiles in it.
        records_only: bool,
    },
    /// A Type 3 glyph, at every showing of a glyph. `render` is the `Tr` mode of the showing: in
    /// mode 3 the renderer skips the glyph.
    Glyph {
        font: &'r Value,
        code: u32,
        render: u8,
        /// The show that shows the glyph: a record born inside is this show's ([`Outer`]).
        outer: &'r Outer,
    },
    /// A soft mask group, at `gs`.
    SoftMask {
        /// The mask of the state: the same `Arc` as [`GState::soft_mask`] of the drawings after
        /// `gs` (by it the painter finds the built mask and learns that no one holds it any
        /// more).
        mask: &'r Arc<SoftMask>,
        /// The matrix of the mask form × the CTM at the moment of `gs`, and the `/BBox` of the
        /// form: the frame of the mask.
        matrix: Matrix,
        bbox: Rect,
        /// The clip of the caller at the moment of `gs`: the frame of the mask is `BBox` ∩ it.
        ///
        clip: &'r Arc<Clip>,
        /// The `/Group` of the mask form; if absent, gs does not build the mask.
        ///
        group: Option<&'r Group>,
    },
    Annotation {
        annotation: &'r Annotation,
        matrix: Matrix,
    },
}

/// A form region of the run: the `Do` of a form or an annotation's `/AP` appearance stream, sent
/// right after its entry, or in place of `enter` and `leave` for a region the run skips as a
/// repeat.
#[non_exhaustive]
#[derive(Debug)]
pub struct FormRegion<'r> {
    /// The region: a [`Scope::Form`].
    pub scope: &'r Scope<'r>,
    /// The number of the region's entry within the run: for a skipped region, the number of the
    /// entry it repeats. A number holds within one run only.
    pub number: u64,
    /// The run skips the region as a repeat of the entry `number`.
    pub skipped: bool,
    /// Not hidden by the marked content in effect: equals [`Paint::visible`] of a paint at that
    /// place.
    pub visible: bool,
    /// The region's own optional content entries: the form's `/OC`; for an appearance stream, the
    /// annotation's `/OC`, then the stream's.
    pub oc: &'r [OcValue<'r>],
}

/// An `/OC` value the run evaluated, whatever its answer; an `/OC` that is not a dictionary
/// (drawn, not evaluated) gives none.
#[non_exhaustive]
#[derive(Clone, Copy, Debug)]
pub struct OcValue<'r> {
    /// The dictionary's object; `None` for a direct one.
    pub object: Option<ObjId>,
    /// The value as the run evaluated it (a reference or a direct dictionary).
    pub raw: &'r Object,
    /// `/Type /OCMD`, direct or by reference: a membership dictionary.
    pub membership: bool,
}

impl<'r> OcValue<'r> {
    /// The entry of the evaluated value `raw`, which resolves to `value` and which the model read
    /// as `kind` (ISO 32000-2 §8.11.2); `None`: no dictionary.
    pub(crate) fn of(
        raw: &'r Object,
        value: Option<&Value>,
        kind: Option<OcKind>,
    ) -> Option<OcValue<'r>> {
        let object = value.and_then(Value::id).or(match raw {
            Object::Ref(id) => Some(*id),
            _ => None,
        });
        Some(OcValue {
            object,
            raw,
            membership: kind? == OcKind::Membership,
        })
    }
}

/// The paint that runs a pattern cell or shows a Type 3 glyph, at the level of the page, a form,
/// a soft mask group or an annotation appearance; nested cells and glyphs keep the outermost. An
/// object left out inside is recorded as this paint, in part, once per `occurrence` and inner
/// place and reason: tiles and glyph repeats add nothing.
#[derive(Clone, Debug, PartialEq)]
pub struct Outer {
    pub kind: Painted,
    /// The paint's bounds in the page's default user space, as its own record would have them.
    pub bounds: Option<Rect>,
    /// The content stream of the paint's operator and its offset in the decoded data.
    pub stream: Option<ObjId>,
    pub offset: Option<usize>,
    /// The pattern or the font.
    pub object: Option<ObjId>,
    /// The number of the paint among the page's outer paints.
    pub occurrence: u64,
}

/// The state of the caller at the moment of `Do` of the form.
#[derive(Clone, Debug)]
pub struct Caller {
    /// `ca`, `CA`, `AIS`.
    pub alpha: Alpha,
    /// `/BM`: a name as in the file, an array reduced as in [`crate::GState::blend`].
    pub blend: Arc<Object>,
    pub soft_mask: Option<Arc<SoftMask>>,
    pub overprint: Overprint,
}

/// The owned form of an [`Operator`] that the render store keeps (a prepared page), without
/// its state: the page holds the state beside it ([`crate::GStateOwned`]) and binds it at
/// replay.
#[doc(hidden)]
#[derive(Clone, Debug)]
pub struct OperatorOwned {
    pub name: Vec<u8>,
    pub operands: Vec<Object>,
    pub span: Span,
    pub visible: bool,
    pub compat: bool,
}

impl Operator<'_> {
    /// The owned form of the operator, its state aside ([`OperatorOwned`]).
    #[doc(hidden)]
    pub fn owned(&self) -> OperatorOwned {
        OperatorOwned {
            name: self.name.to_vec(),
            operands: self.operands.to_vec(),
            span: self.span,
            visible: self.visible,
            compat: self.compat,
        }
    }
}

impl OperatorOwned {
    /// The operator in the state `state`.
    #[doc(hidden)]
    pub fn operator<'r>(&'r self, state: &'r GState<'r>) -> Operator<'r> {
        Operator {
            name: &self.name,
            operands: &self.operands,
            span: self.span,
            state,
            visible: self.visible,
            compat: self.compat,
        }
    }
}

/// The owned form of a [`PaintKind`] that the render store keeps (a prepared page).
///
#[doc(hidden)]
#[derive(Clone, Debug)]
pub enum PaintKindOwned {
    Path {
        path: Path,
        fill: Option<FillRule>,
        stroke: bool,
        clip: Option<FillRule>,
    },
    Text {
        font: Arc<Font>,
        glyphs: Vec<Glyph>,
    },
    Image(Box<Image>),
    Shading {
        shading: Value,
        space: Box<ColorSpace>,
    },
}

/// The owned form of a [`Paint`] that the render store keeps (a prepared page), without its
/// state and resources: the page holds the state beside it, and a replay binds the page's
/// resources (the render reads none).
///
#[doc(hidden)]
#[derive(Clone, Debug)]
pub struct PaintOwned {
    pub kind: PaintKindOwned,
    pub visible: bool,
    pub spans: Vec<Span>,
}

impl Paint<'_> {
    /// The owned form of the drawing, its state and resources aside
    /// ([`PaintOwned`]).
    #[doc(hidden)]
    pub fn owned(&self) -> PaintOwned {
        let kind = match &self.kind {
            PaintKind::Path {
                path,
                fill,
                stroke,
                clip,
            } => PaintKindOwned::Path {
                path: (*path).clone(),
                fill: *fill,
                stroke: *stroke,
                clip: *clip,
            },
            PaintKind::Text { font, glyphs } => PaintKindOwned::Text {
                font: Arc::clone(font),
                glyphs: glyphs.to_vec(),
            },
            PaintKind::Image(image) => PaintKindOwned::Image(Box::new((*image).clone())),
            PaintKind::Shading { shading, space } => PaintKindOwned::Shading {
                shading: (*shading).clone(),
                space: Box::new((*space).clone()),
            },
        };
        PaintOwned {
            kind,
            visible: self.visible,
            spans: self.spans.to_vec(),
        }
    }
}

impl PaintOwned {
    /// The drawing in the state `state` with the resources `resources`.
    #[doc(hidden)]
    pub fn paint<'r>(&'r self, state: &'r GState<'r>, resources: &'r Resources<'r>) -> Paint<'r> {
        let kind = match &self.kind {
            PaintKindOwned::Path {
                path,
                fill,
                stroke,
                clip,
            } => PaintKind::Path {
                path,
                fill: *fill,
                stroke: *stroke,
                clip: *clip,
            },
            PaintKindOwned::Text { font, glyphs } => PaintKind::Text { font, glyphs },
            PaintKindOwned::Image(image) => PaintKind::Image(image),
            PaintKindOwned::Shading { shading, space } => PaintKind::Shading { shading, space },
        };
        Paint {
            kind,
            state,
            visible: self.visible,
            spans: &self.spans,
            layers: None,
            resources,
        }
    }
}

/// The owned form of a [`Scope`] that the render store keeps (a prepared page).
///
#[doc(hidden)]
#[derive(Clone, Debug)]
pub enum ScopeOwned {
    Page {
        group: Option<Group>,
    },
    Form {
        form: Value,
        matrix: Matrix,
        bbox: Rect,
        group: Option<Group>,
        caller: Caller,
    },
    Pattern {
        pattern: Value,
        matrix: Matrix,
        tile: Option<TileAt>,
        outer: Outer,
        records_only: bool,
    },
    Glyph {
        font: Value,
        code: u32,
        render: u8,
        outer: Outer,
    },
    SoftMask {
        mask: Arc<SoftMask>,
        matrix: Matrix,
        bbox: Rect,
        clip: Arc<Clip>,
        group: Option<Group>,
    },
    Annotation {
        annotation: Annotation,
        matrix: Matrix,
    },
}

impl Scope<'_> {
    /// The owned form of the region ([`ScopeOwned`]).
    #[doc(hidden)]
    pub fn owned(&self) -> ScopeOwned {
        match self {
            Scope::Page { group } => ScopeOwned::Page {
                group: group.cloned(),
            },
            Scope::Form {
                form,
                matrix,
                bbox,
                group,
                caller,
            } => ScopeOwned::Form {
                form: (*form).clone(),
                matrix: *matrix,
                bbox: *bbox,
                group: group.cloned(),
                caller: (*caller).clone(),
            },
            Scope::Pattern {
                pattern,
                matrix,
                tile,
                outer,
                records_only,
            } => ScopeOwned::Pattern {
                pattern: (*pattern).clone(),
                matrix: *matrix,
                tile: *tile,
                outer: (*outer).clone(),
                records_only: *records_only,
            },
            Scope::Glyph {
                font,
                code,
                render,
                outer,
            } => ScopeOwned::Glyph {
                font: (*font).clone(),
                code: *code,
                render: *render,
                outer: (*outer).clone(),
            },
            Scope::SoftMask {
                mask,
                matrix,
                bbox,
                clip,
                group,
            } => ScopeOwned::SoftMask {
                mask: Arc::clone(mask),
                matrix: *matrix,
                bbox: *bbox,
                clip: Arc::clone(clip),
                group: group.cloned(),
            },
            Scope::Annotation { annotation, matrix } => ScopeOwned::Annotation {
                annotation: (*annotation).clone(),
                matrix: *matrix,
            },
        }
    }
}

impl ScopeOwned {
    /// The region as the sink takes it.
    #[doc(hidden)]
    pub fn scope(&self) -> Scope<'_> {
        match self {
            ScopeOwned::Page { group } => Scope::Page {
                group: group.as_ref(),
            },
            ScopeOwned::Form {
                form,
                matrix,
                bbox,
                group,
                caller,
            } => Scope::Form {
                form,
                matrix: *matrix,
                bbox: *bbox,
                group: group.as_ref(),
                caller,
            },
            ScopeOwned::Pattern {
                pattern,
                matrix,
                tile,
                outer,
                records_only,
            } => Scope::Pattern {
                pattern,
                matrix: *matrix,
                tile: *tile,
                outer,
                records_only: *records_only,
            },
            ScopeOwned::Glyph {
                font,
                code,
                render,
                outer,
            } => Scope::Glyph {
                font,
                code: *code,
                render: *render,
                outer,
            },
            ScopeOwned::SoftMask {
                mask,
                matrix,
                bbox,
                clip,
                group,
            } => Scope::SoftMask {
                mask,
                matrix: *matrix,
                bbox: *bbox,
                clip,
                group: group.as_ref(),
            },
            ScopeOwned::Annotation { annotation, matrix } => Scope::Annotation {
                annotation,
                matrix: *matrix,
            },
        }
    }
}

/// The owned form of a [`Tiling`] that the render store keeps (a prepared page).
///
#[doc(hidden)]
#[derive(Clone, Debug)]
pub struct TilingOwned {
    pub pattern: Value,
    pub matrix: Matrix,
    pub bbox: Rect,
    pub xstep: f64,
    pub ystep: f64,
    pub tiling_type: u8,
    pub uncolored: bool,
    pub stroke: bool,
    pub transparency: CellTransparency,
    pub then_stroke: bool,
}

impl Tiling<'_> {
    /// The owned form of the tiling ([`TilingOwned`]).
    #[doc(hidden)]
    pub fn owned(&self) -> TilingOwned {
        TilingOwned {
            pattern: self.pattern.clone(),
            matrix: self.matrix,
            bbox: self.bbox,
            xstep: self.xstep,
            ystep: self.ystep,
            tiling_type: self.tiling_type,
            uncolored: self.uncolored,
            stroke: self.stroke,
            transparency: self.transparency,
            then_stroke: self.then_stroke,
        }
    }
}

impl TilingOwned {
    /// The tiling as the sink takes it.
    #[doc(hidden)]
    pub fn tiling(&self) -> Tiling<'_> {
        Tiling {
            pattern: &self.pattern,
            matrix: self.matrix,
            bbox: self.bbox,
            xstep: self.xstep,
            ystep: self.ystep,
            tiling_type: self.tiling_type,
            uncolored: self.uncolored,
            stroke: self.stroke,
            transparency: self.transparency,
            then_stroke: self.then_stroke,
        }
    }
}
