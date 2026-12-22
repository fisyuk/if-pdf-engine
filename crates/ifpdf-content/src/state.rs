//! The graphics state (Tables 52, 53 of ISO 32000-1; ExtGState, Table 58), the path and the clip.
//! The values are as in the file; device parameters are not interpreted.
use std::sync::{Arc, OnceLock};

use ifpdf_model::{Name, Object, Resources, Value};

use crate::color::{Color, ColorSpace};
use crate::font::{Font, Glyph};
use crate::matrix::Matrix;

/// The fill and clip rule.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum FillRule {
    NonZero,
    EvenOdd,
}

/// A path segment in user coordinates (§8.5.2). `v` and `y` are expanded to `Curve` per Table 59;
/// `re` is a rectangle.
///
/// Numbers follow the Ghostscript parse (`docs/research/21_gs_fill_rules.md` §1.1; brief S1-14,
/// R15): a real is the `float32` value of the gs parse, an integer is exact; past the gs parse
/// limit it is exact, with `pdf.gs_limit`. These are numbers for the render reference. The exact
/// values are in the operands of the operator ([`crate::Operator::operands`]): edit and writing
/// take them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Segment {
    Move(f64, f64),
    Line(f64, f64),
    Curve(f64, f64, f64, f64, f64, f64),
    Rect(f64, f64, f64, f64),
    Close,
}

/// A path: the operand numbers as the gs parse reads them ([`Segment`]), without the CTM
/// conversion.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Path {
    pub segments: Vec<Segment>,
}

/// The clip is a chain of immutable nodes (brief S1-12, item 3). The area is not computed.
#[derive(Debug)]
pub enum Clip {
    Page,
    Path {
        parent: Arc<Clip>,
        path: Arc<Path>,
        ctm: Matrix,
        rule: FillRule,
        /// The flatness tolerance of the state at the moment the clip was set
        /// ([`GState::flatness`]): the clip curves are flattened with it (`research/21` §5.3; brief
        /// S1-14, intermediate review, item 5).
        flatness: f64,
    },
    /// The text clip up to `ET` at `Tr` 4–7. Without glyphs no node is set (ISO 32000-1 §9.3.6); it
    /// is empty only for the implicit `ET` at a change of `Tr` (as gs does: everything is clipped).
    Text {
        parent: Arc<Clip>,
        glyphs: Arc<[(Arc<Font>, Glyph)]>,
        /// The flatness tolerance of the state at `ET`, when the clip was set: the glyph paths are
        /// flattened with it, as the clip paths are (`research/25` §11.1; brief S1-18, R9).
        flatness: f64,
        /// The clip was set by an implicit `ET` at a change of `Tr` inside `BT`, a broken input
        /// (ISO 32000-1 §9.3.6): glyphs without an outline are all clipped away, as gs does (diff
        /// review of S1-18 step 4, N10); an explicit `ET` gives no clip from such glyphs.
        implicit: bool,
    },
}

/// The common node 'the whole page'.
pub(crate) fn page_clip() -> Arc<Clip> {
    static PAGE: OnceLock<Arc<Clip>> = OnceLock::new();
    PAGE.get_or_init(|| Arc::new(Clip::Page)).clone()
}

impl Clip {
    pub fn parent(&self) -> Option<&Arc<Clip>> {
        match self {
            Clip::Page => None,
            Clip::Path { parent, .. } | Clip::Text { parent, .. } => Some(parent),
        }
    }

    fn take_parent(&mut self) -> Option<Arc<Clip>> {
        match self {
            Clip::Page => None,
            Clip::Path { parent, .. } | Clip::Text { parent, .. } => {
                Some(std::mem::replace(parent, page_clip()))
            }
        }
    }
}

/// A long chain is released by a loop, not by recursion: a million `W n` do not overflow the stack.
impl Drop for Clip {
    fn drop(&mut self) {
        let mut next = self.take_parent();
        while let Some(node) = next {
            next = match Arc::try_unwrap(node) {
                Ok(mut node) => node.take_parent(),
                Err(_) => None,
            };
        }
    }
}

/// The dash of `d` or `/D`: the elements and the phase are numbers as the Ghostscript parse reads
/// them, like those of [`Segment`] (`research/22` §1, §10.1; brief S1-24, R10): the elements are
/// not less than 0 and not all zeros, an empty array is a solid line; the phase may have any sign.
/// These are numbers for the render reference; the exact ones are in the operands of the operator.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Dash {
    pub array: Vec<f64>,
    pub phase: f64,
}

/// The line parameters (Table 52; `research/22` §1; brief S1-24, R10). The numbers are as the
/// Ghostscript parse reads them, like those of [`Segment`]: the exact ones are in the operands of
/// the operator.
#[derive(Clone, Debug)]
pub struct Line {
    /// `w`, `/LW` by absolute value.
    pub width: f64,
    /// `J`, `/LC`: 0 butt, 1 round, 2 square, 3 triangular (a gs extension).
    pub cap: u8,
    /// `j`, `/LJ`: 0 miter, 1 round, 2 bevel, 3 'no join', 4 triangular (3 and 4 are gs
    /// extensions).
    pub join: u8,
    /// `M`, `/ML` as read: for `M` it may be less than 1 (the renderer takes 1), `/ML` less than 1
    /// is not accepted.
    pub miter: f64,
    /// Behind an `Arc`: `q` and entering a region copy the reference (decision 10).
    pub dash: Arc<Dash>,
}

impl Default for Line {
    fn default() -> Self {
        Line {
            width: 1.0,
            cap: 0,
            join: 0,
            miter: 10.0,
            dash: Arc::new(Dash::default()),
        }
    }
}

/// Overprint (Table 58): `/OP` without `/op` sets `op` too (measurement G1).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Overprint {
    pub fill: bool,
    pub stroke: bool,
    pub mode: u8,
}

/// Alpha (Table 58).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Alpha {
    pub fill: f64,
    pub stroke: f64,
    pub is_shape: bool,
}

impl Default for Alpha {
    fn default() -> Self {
        Alpha {
            fill: 1.0,
            stroke: 1.0,
            is_shape: false,
        }
    }
}

/// The device parameters of ExtGState as values, without interpretation.
#[derive(Clone, Debug, Default)]
pub struct DeviceParams {
    pub transfer: Option<Value>,
    pub transfer2: Option<Value>,
    pub black_generation: Option<Value>,
    pub black_generation2: Option<Value>,
    pub undercolor: Option<Value>,
    pub undercolor2: Option<Value>,
    pub halftone: Option<Value>,
}

impl DeviceParams {
    pub fn is_empty(&self) -> bool {
        self.transfer.is_none()
            && self.transfer2.is_none()
            && self.black_generation.is_none()
            && self.black_generation2.is_none()
            && self.undercolor.is_none()
            && self.undercolor2.is_none()
            && self.halftone.is_none()
    }
}

/// The soft mask (`/SMask` of ExtGState, Table 144): the group is run at `gs` with the CTM of that
/// moment (§11.6.5.2).
#[derive(Clone, Debug)]
pub struct SoftMask {
    /// `/S`: `Luminosity` or `Alpha`.
    pub subtype: Name,
    /// `/G` is the group form.
    pub group: Value,
    /// `/BC`.
    pub backdrop: Option<Value>,
    /// `/TR`.
    pub transfer: Option<Value>,
    pub ctm: Matrix,
}

/// The `/Group` dictionary of a form, a page or a mask group (§11.6.6). By the standard a
/// transparency group exists only with `/S /Transparency` (`transparency`); gs takes any `/Group`
/// dictionary as a group (the reviewer's measurement of S1-20): the painter applies this rule.
#[derive(Clone, Debug)]
pub struct Group {
    pub value: Value,
    /// `/S /Transparency`.
    pub transparency: bool,
    pub isolated: bool,
    pub knockout: bool,
    /// `/CS`.
    pub space: Option<Arc<ColorSpace>>,
    /// `/ColorSpace` is a key outside the standard; gs reads it (the reviewer's measurement of
    /// S1-20).
    pub color_space: Option<Arc<ColorSpace>>,
}

/// The numbers of the text state as the gs parse reads them (`research/21` §1.1; brief S1-18, R7):
/// gs keeps them in `float32` (`research/25` §10.1). The gs position chain takes them, not the
/// exact values of [`TextState`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextGs {
    pub size: f32,
    pub char_spacing: f32,
    pub word_spacing: f32,
    /// `Tz`, percent.
    pub scale: f32,
    pub leading: f32,
    pub rise: f32,
}

impl Default for TextGs {
    fn default() -> Self {
        TextGs {
            size: 0.0,
            char_spacing: 0.0,
            word_spacing: 0.0,
            scale: 100.0,
            leading: 0.0,
            rise: 0.0,
        }
    }
}

/// The text state (Table 104) and the text matrices. The numbers are exact, by the standard; `gs`
/// has the same numbers by the gs parse. `matrix` and `line` carry both chains ([`Matrix`]).
#[derive(Clone, Debug)]
pub struct TextState {
    pub font: Option<Arc<Font>>,
    pub size: f64,
    pub char_spacing: f64,
    pub word_spacing: f64,
    /// `Tz`, percent.
    pub scale: f64,
    pub leading: f64,
    pub rise: f64,
    pub render: u8,
    /// `Tm`.
    pub matrix: Matrix,
    /// `Tlm`.
    pub line: Matrix,
    /// Whether the positions are known: after a glyph without a width they are not, until `Td`,
    /// `TD`, `Tm`, `T*`, `BT` (brief S1-12, item 5).
    pub known: bool,
    pub gs: TextGs,
}

impl Default for TextState {
    fn default() -> Self {
        TextState {
            font: None,
            size: 0.0,
            char_spacing: 0.0,
            word_spacing: 0.0,
            scale: 100.0,
            leading: 0.0,
            rise: 0.0,
            render: 0,
            matrix: Matrix::IDENTITY,
            line: Matrix::IDENTITY,
            known: true,
            gs: TextGs::default(),
        }
    }
}

/// Black point compensation parameter `UseBlackPtComp` (ISO 32000-2 §8.6.5.9, Table 57):
/// `ON` and `OFF` of the file, or `Default` (no key, or an unknown value) — the processor
/// decides.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub enum BlackPoint {
    #[default]
    Default,
    On,
    Off,
}

/// The graphics state.
#[derive(Clone, Debug)]
pub struct GState<'d> {
    pub ctm: Matrix,
    /// The CTM at the start of the current stream (§8.7.2): the pattern of this stream is built
    /// from it.
    pub base: Matrix,
    pub clip: Arc<Clip>,
    /// The fill and stroke colour: the components are as the gs parse reads them, like the numbers
    /// of [`Segment`] (brief S1-14, R15); the exact ones are in the operands of the operator.
    pub fill: Color<'d>,
    pub stroke: Color<'d>,
    pub line: Line,
    /// The intent of `ri` or `/RI`; an unknown name is `RelativeColorimetric` (brief S1-14, R14).
    pub intent: Name,
    /// `/UseBlackPtComp` of `ExtGState` (ISO 32000-2 §8.6.5.9, Table 57).
    pub black_point: BlackPoint,
    /// The flatness tolerance as the gs parse reads it: `i` above 1 is 1, `/FL` as it is; the
    /// common clamp 0.2…100 belongs to the renderer (`research/21` §3.1; brief S1-14, R14).
    pub flatness: f64,
    /// `/SM` as the gs parse reads it, as it is; `None` means `/SM` was not set: the default
    /// belongs to the device (ISO 32000-1 §10.6.3; brief S1-19, R6: the renderer takes 0.02, as gs
    /// does).
    pub smoothness: Option<f64>,
    pub stroke_adjust: Option<bool>,
    pub overprint: Overprint,
    /// `/BM` as in the file: a name or an array; `/Normal` by default. One `Arc` per ExtGState:
    /// `q`, `gs`, `Do` and a Type 3 glyph do not copy the array (diff review of S1-12, item 1).
    pub blend: Arc<Object>,
    pub alpha: Alpha,
    pub soft_mask: Option<Arc<SoftMask>>,
    /// S1-295 item 10: `/SMask` missing `/G` (or non-stream `/G`) leaves no active soft mask and
    /// sets stroke alpha to `CA` by Table 57 (gs paints with `ca`).
    pub mask_no_g: bool,
    /// A soft mask occurrence the run does not apply: the first
    /// paint drawn under it births its record. `q`, `Q` and forms carry it with the rest of the
    /// state; a `gs` that sets the soft mask ends it.
    pub(crate) mask_omit: Option<Arc<crate::run::MaskOmit>>,
    /// The fill (0) and stroke (1) colour left without its pattern by a `scn`/`SCN` whose
    /// pattern is missing or unusable: a paint with that colour paints nothing, and births its
    /// record with that note. A colour set on that side ends it.
    pub(crate) pattern_gone: [Option<Arc<crate::run::PatternGone>>; 2],
    /// The fill (0) and stroke (1) colour space a `cs`/`CS` set with a fault that makes it paint
    /// nothing ([`crate::space::Reading::nothing`]): a paint whose colour is still in that space
    /// births its record with that note: a colour that paints nothing leaves its paint out.
    pub(crate) space_fault: [Option<Arc<crate::run::SpaceFault>>; 2],
    /// The parameters a repair left otherwise than the file asks ([`crate::repairs`]); None on a
    /// state without one. No drawing decision reads it.
    pub(crate) repairs: Option<Arc<crate::repairs::Marks>>,
    pub text_knockout: bool,
    pub device: Arc<DeviceParams>,
    pub text: TextState,
    /// The segments of the clip chain: the account against the segment limit.
    pub(crate) clip_segments: usize,
    /// The nodes of the clip chain: the memory estimate (`Spent::memory`).
    pub(crate) clip_nodes: usize,
    /// For a saved copy in the `q` stack: the dash numbers and the estimate of the bytes it holds
    /// beyond the previous copy (re-check of the diff review, N7).
    pub(crate) saved_dash: usize,
    pub(crate) saved_bytes: usize,
}

/// S1-215 P4 (C): the owned form of a [`GState`] that the render store keeps (a prepared
/// page), its patterns without their resources
/// ([`crate::PatternOwned`]): the render reads none of them, and a replay binds the page's
/// ([`GStateOwned::bind`]). Every `Arc` is the state's own, so a bound state shares its nodes,
/// masks, fonts and spaces with the recorded one.
#[doc(hidden)]
#[derive(Clone, Debug)]
pub struct GStateOwned {
    pub ctm: Matrix,
    pub base: Matrix,
    pub clip: Arc<Clip>,
    pub fill: crate::color::ColorOwned,
    pub stroke: crate::color::ColorOwned,
    pub line: Line,
    pub intent: Name,
    pub black_point: BlackPoint,
    pub flatness: f64,
    pub smoothness: Option<f64>,
    pub stroke_adjust: Option<bool>,
    pub overprint: Overprint,
    pub blend: Arc<Object>,
    pub alpha: Alpha,
    pub soft_mask: Option<Arc<SoftMask>>,
    pub mask_no_g: bool,
    pub text_knockout: bool,
    pub device: Arc<DeviceParams>,
    pub text: TextState,
    clip_segments: usize,
    clip_nodes: usize,
    saved_dash: usize,
    saved_bytes: usize,
}

impl GState<'_> {
    /// S1-215 P4 (C): the owned form of the state ([`GStateOwned`]).
    #[doc(hidden)]
    pub fn owned(&self) -> GStateOwned {
        GStateOwned {
            ctm: self.ctm,
            base: self.base,
            clip: Arc::clone(&self.clip),
            fill: self.fill.owned(),
            stroke: self.stroke.owned(),
            line: self.line.clone(),
            intent: self.intent.clone(),
            black_point: self.black_point,
            flatness: self.flatness,
            smoothness: self.smoothness,
            stroke_adjust: self.stroke_adjust,
            overprint: self.overprint,
            blend: Arc::clone(&self.blend),
            alpha: self.alpha,
            soft_mask: self.soft_mask.clone(),
            mask_no_g: self.mask_no_g,
            text_knockout: self.text_knockout,
            device: Arc::clone(&self.device),
            text: self.text.clone(),
            clip_segments: self.clip_segments,
            clip_nodes: self.clip_nodes,
            saved_dash: self.saved_dash,
            saved_bytes: self.saved_bytes,
        }
    }
}

impl GStateOwned {
    /// S1-215 P4 (C): the state with its patterns bound to `resources` (a replay binds the page's).
    #[doc(hidden)]
    pub fn bind<'d>(&self, resources: &Resources<'d>) -> GState<'d> {
        GState {
            ctm: self.ctm,
            base: self.base,
            clip: Arc::clone(&self.clip),
            fill: self.fill.bind(resources),
            stroke: self.stroke.bind(resources),
            line: self.line.clone(),
            intent: self.intent.clone(),
            black_point: self.black_point,
            flatness: self.flatness,
            smoothness: self.smoothness,
            stroke_adjust: self.stroke_adjust,
            overprint: self.overprint,
            blend: Arc::clone(&self.blend),
            alpha: self.alpha,
            soft_mask: self.soft_mask.clone(),
            mask_no_g: self.mask_no_g,
            mask_omit: None,
            pattern_gone: [None, None],
            space_fault: [None, None],
            repairs: None,
            text_knockout: self.text_knockout,
            device: Arc::clone(&self.device),
            text: self.text.clone(),
            clip_segments: self.clip_segments,
            clip_nodes: self.clip_nodes,
            saved_dash: self.saved_dash,
            saved_bytes: self.saved_bytes,
        }
    }
}

impl<'d> GState<'d> {
    pub(crate) fn new(ctm: Matrix) -> GState<'d> {
        GState {
            ctm,
            base: ctm,
            clip: page_clip(),
            fill: Color::initial(Arc::new(ColorSpace::DeviceGray)),
            stroke: Color::initial(Arc::new(ColorSpace::DeviceGray)),
            line: Line::default(),
            intent: Name::new(&b"RelativeColorimetric"[..]),
            black_point: BlackPoint::Default,
            flatness: 1.0,
            smoothness: None,
            stroke_adjust: None,
            overprint: Overprint::default(),
            blend: Arc::new(Object::Name(Name::new(&b"Normal"[..]))),
            alpha: Alpha::default(),
            soft_mask: None,
            mask_no_g: false,
            mask_omit: None,
            pattern_gone: [None, None],
            space_fault: [None, None],
            repairs: None,
            text_knockout: true,
            device: Arc::new(DeviceParams::default()),
            text: TextState::default(),
            clip_segments: 0,
            clip_nodes: 0,
            saved_dash: 0,
            saved_bytes: 0,
        }
    }

    /// The segments of the clip chain of this state.
    #[doc(hidden)]
    pub fn clip_segments(&self) -> usize {
        self.clip_segments
    }

    /// The parts of the state of its own beyond `previous` (the dash, the fill and stroke colour
    /// components: not the same `Arc`): the dash numbers and the estimate of bytes. The rest of the
    /// state is shared `Arc`s of the run memory (re-check of the diff review, N7 and N8).
    pub(crate) fn own(&self, previous: &GState<'_>) -> (usize, usize) {
        let mut dash = 0;
        let mut bytes = 0;
        if !Arc::ptr_eq(&self.line.dash, &previous.line.dash) {
            dash = self.line.dash.array.len();
            bytes += 8 * dash;
        }
        for (current, earlier) in [
            (&self.fill.components, &previous.fill.components),
            (&self.stroke.components, &previous.stroke.components),
        ] {
            if !Arc::ptr_eq(current, earlier) {
                bytes += 8 * current.len();
            }
        }
        if let Some(marks) = &self.repairs
            && !previous
                .repairs
                .as_ref()
                .is_some_and(|earlier| Arc::ptr_eq(earlier, marks))
        {
            bytes += crate::repairs::bytes(marks);
        }
        (dash, bytes)
    }
}
