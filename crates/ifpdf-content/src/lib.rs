//! An interpreter of PDF page content on the document model (`ifpdf-model`): the graphics state with
//! `OP`/`OPM`, the drawing events with the source colour, the regions (forms, pattern cells, Type 3
//! glyphs, soft masks, annotations), the operator spans and the page colourants, the plates of
//! Ghostscript 10.08.0 `tiffsep`.
//!
//! One pass over a page: the content, then the printable annotations. The events go to the sink
//! [`Sink`]; at the entry into a region it may answer 'skip'.
//!
//! The defect rule is 'four cases' and the reading of 'outside the structure': 1 is executed; 1≠
//! is as gs, `pdf.gs_reading`; 2 is as gs, `pdf.content`; A is as the standard, `pdf.content`; G
//! is `pdf.gs_repair` in [`Outcome::repairs`], the operator is skipped; P is `pdf.gs_limit`, by
//! the standard; C is a valid input where gs contradicts the standard: by the standard,
//! [`BY_STANDARD`] (`pdf.by_standard`). A gs repair kind measured on synthetics is drawn as gs
//! draws it: `pdf.gs_repair` in [`Outcome::repairs`], its text in [`Outcome::drawn`], the page
//! does not refuse; among them a name that is not in the form resources, taken from the calling
//! streams (decision 2026-11-28; [`caller_resources`]). A page refusal (`Err`) is only
//! object-reading errors, decompression errors and the [`Limits`] limits.
//!
//!
#![deny(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing,
        clippy::unreachable,
        clippy::todo,
        clippy::unimplemented
    )
)]

#[doc(hidden)]
pub mod agl;
mod census;
mod cie;
#[doc(hidden)]
pub mod cmap;
mod color;
pub mod colorants;
pub mod compositor;
mod content;
pub mod edit;
mod events;
mod font;
mod force;
mod image;
mod inks;
mod inline_end;
mod left_out;
mod matrix;
mod memo;
mod ops;
mod own_codes;
mod own_faces;
mod own_run;
mod own_text;
mod read;
mod repairs;
mod run;
mod space;
mod state;
pub mod substitute;
mod text;
mod visibility;

use std::collections::{BTreeMap, BTreeSet};

use ifpdf_model::{Annotation, Document, Error, Layers, Name, Page, Read, Value, Warning};

/// The code of class C 'by the standard, gs differs': on a valid input the engine does what ISO
/// 32000 says, and gs 10.08.0 does otherwise. The text is 'by the standard (ISO 32000-1 §…), gs
/// differs: …'. `pdf.gs_limit` is only for the limits and refusals of gs itself.
///
///
pub const BY_STANDARD: &str = "pdf.by_standard";

/// The start of the [`BY_STANDARD`] text of a `/BM` of an annotation; the mode follows. In gs mode
/// ([`Interpreter::set_gs_mode`]) the key is not applied.
#[doc(hidden)]
pub const ANNOT_BLEND_START: &str = "annotation /BM /";

/// The note of a `PolyLine` annotation without `/AP` and `/Path` and without usable `/Vertices`
/// (absent; null, a number, a name, a string or a dictionary; an odd count of numbers; an item
/// that is a name or a string; ISO 32000-2 Table 181: required unless `/Path` is present), with
/// or without `/IC`, code `pdf.gs_repair`: nothing is drawn, as gs 10.08 draws it, which stops on
/// it under `-dPDFSTOPONERROR` but when `pdfwrite` keeps the annotation. With the switch the note
/// refuses with [`ifpdf_model::GS_STOP`] after it.
///
pub const ANNOT_NO_VERTICES: &str =
    "PolyLine without /AP and without usable /Vertices: nothing drawn";

/// The note of a `Polygon` annotation without `/AP` and `/Path` whose `/Vertices` is null, a
/// number, a name, a string or a dictionary, an odd count of numbers or has an item that is a name
/// or a string (ISO 32000-2 Table 181), with or without `/IC`, code `pdf.gs_repair`: nothing is
/// drawn, as gs 10.08 draws it, which stops on it under `-dPDFSTOPONERROR`. With the switch the
/// note refuses with [`ifpdf_model::GS_STOP`] after it. A `Polygon` without `/Vertices`, with `[]`
/// or one point is empty, silently.
///
pub const ANNOT_NO_POLYGON_VERTICES: &str =
    "Polygon without /AP and without usable /Vertices: nothing drawn";

/// Whether the annotation stops, under `-dPDFSTOPONERROR`, a page whose content gs ended at a fault
/// ([`Outcome::cut`]): gs stops where it runs an annotation's appearance stream. An empty
/// appearance and every own appearance pass, whatever the subtype (gs exits 0 on 25 kinds); an
/// appearance stream stops, but a `Link` gs runs no appearance stream for (`s1179_p2b`,
/// `cut_k_cnull`): one whose `/Border` gs stops on ([`ifpdf_model::LinkApBorder::Stop`]) and one of
/// [`Annotation::gs_runs_no_stream`]. The reading mode and `/OC` are the caller's: the run of a
/// page and the `pdfwrite` check of the command line call it.
///
///
pub fn stops_after_cut(annotation: &Annotation) -> bool {
    matches!(annotation.appearance(), ifpdf_model::Appearance::Stream(_))
        && annotation.link_ap_border() != Some(ifpdf_model::LinkApBorder::Stop)
        && !annotation.gs_runs_no_stream()
}

pub use census::Feature;
pub use cie::{
    CalFault, CalPoints, ICC_LAB_RANGE_NOTE, ICC_RANGE_NOTE, ICC_RANGE_SHORT_NOTE, IccHeader,
    IccNumbers, LAB_RANGE, cal_check, icc_header,
};
pub use color::{
    Color, ColorOwned, ColorSpace, Derived, PROCESS_NAMES, PatternOwned, PatternRef, Src,
    cmyk_process_space, colorant_key, ink_name, no_ink, none_prefix, process, process_place, spot,
};
pub use events::{
    Caller, CellTransparency, Flow, FormRegion, Lookup, NoSink, OcValue, Operator, OperatorOwned,
    Outer, Paint, PaintKind, PaintKindOwned, PaintLayers, PaintOwned, Pos, Scope, ScopeOwned, Sink,
    Span, StreamRef, Tile, TileAt, Tiling, TilingOwned,
};
pub use font::{
    CMapKind, Font, FontKind, Glyph, GlyphGs, Type3, encoding_names, undrawn_font_filter,
};
pub use force::Force;
pub use ifpdf_model::AnnotationChoice;
/// The bytes of a copy of `dict` (an estimate, names and strings counted), for the crates of the engine:
/// what it costs to keep one.
#[doc(hidden)]
pub fn dict_bytes(dict: &ifpdf_model::Dict) -> usize {
    read::subtree(dict).1
}
/// The record of an object a page leaves out, handed to [`Sink::omitted`].
pub use ifpdf_model::Omitted;
/// The record of an object drawn with a repair, handed to [`Sink::repaired`].
pub use ifpdf_model::Repaired;

/// The clause of ISO 32000-2 a note's text names, for a record's `clause`.
#[doc(hidden)]
pub fn clause_of(text: &str) -> Option<&'static str> {
    run::clause_in(text)
}
pub use image::{Image, Masks};
#[doc(hidden)]
pub use inks::INLINE_STEPS;
pub use inks::{First, Further, colorant_entries};
pub use left_out::{PaintName, PaintNames};
pub use matrix::Matrix;
#[doc(hidden)]
pub use memo::decode_charge;
pub use ops::{
    BLACK_POINT_UNKNOWN, INTENT_UNKNOWN, black_point_read, blend_effective, intent_read,
};
pub use ops::{INVISIBLE_HIDES as ANNOT_INVISIBLE_HIDES, LINK_C_EMPTY as ANNOT_LINK_C_EMPTY};
pub use own_codes::OWN_UNMARKED as ANNOT_OWN_UNMARKED;
pub use own_run::{OWN_COMB as ANNOT_OWN_COMB, OWN_MK_R as ANNOT_OWN_MK_R};
pub use own_text::{MARK_PPI, MARK_SIZE, marking_glyphs, own_number};
pub use run::{DEFAULT_RGB_BY_STANDARD, ScopeKey};
pub use space::DefaultKey;
pub use state::{
    Alpha, BlackPoint, Clip, Dash, DeviceParams, FillRule, GState, GStateOwned, Group, Line,
    Overprint, Path, Segment, SoftMask, TextGs, TextState,
};
pub use substitute::Substitute;
pub use text::{CLIP_NO_GLYPHS, CMAP_CODE_TEXT, cid_gx, keeps_text};
pub use visibility::{Unread, Visibility};

/// The limits of a page run. All are inclusive: the limit value is `Ok`, one more is
/// `ErrorKind::Limit`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    /// Executed operators, including form repeats: 2^28.
    pub operators: u64,
    /// The items read: `Parsed::items` of each object that the run read in full, the subtree of a
    /// direct page value in a foreign holder (the dictionary of a direct page in `/Kids`, an
    /// inherited direct `/Resources`), the lengths of the `/OCGs` and `/VE` arrays read at
    /// `visible` memory misses, under the census layers, the lengths of the layer sets a new set is
    /// built from and, each time a DeviceN space held in objects of the file is read, the elements
    /// of its names array and of its `/Colorants` past 64 and of `/Components` of its `/Process`
    /// past 4. A list of more than 64 elements that several holders share (`/Widths`, `/W`, `/W2`,
    /// `/DW2` of fonts; `/D`, `/BM`, `/HT` of an ExtGState, and one a shading pattern names;
    /// `/Decode`, `/Mask` of images; the arrays of a colour space, those of its tint function among
    /// them) counts whole at each holder after the first; an array inside `/W` or `/W2` that is an
    /// object of its own counts so at any length. Of an image with both the long and the short name
    /// of a key, the value of the short one counts at each comparison after the first: its elements
    /// at all levels and 1/64 of the bytes it takes in memory, where that is more than 64: 4 000 000.
    ///
    pub items: usize,
    /// The bytes of decompressed streams, each once: 256 MiB. A stream whose filters before the last
    /// give more than its data counts what they gave; one that fails to decode counts what its
    /// filters did and is not decoded again.
    pub decoded: usize,
    /// The segments in open paths, clip chains and text clip glyphs of all regions of the run
    /// together: 2^20. A repeated `W`/`W*` in one path is a segment (item 6). It was 2^22: a clip
    /// node costs about 400 bytes, and 2^22 nodes are 1.6 GB; the corpus has up to 13 803, a margin
    /// of 76×. The nodes of the clip chains of all frames are in the same limit as a separate
    /// count: a text clip node without glyphs carries no segments.
    ///
    pub segments: usize,
    /// The nesting of regions: 1 024.
    pub depth: usize,
    /// The depth of `q` of all streams together: 100 000.
    pub saves: usize,
    /// The depth of `BMC`/`BDC`: 100 000.
    pub marks: usize,
    /// The limits of operand values: `items`, `value_items`, `depth` of `ifpdf-cos`.
    pub operands: ifpdf_model::Limits,
    /// The bytes that passed through the lexer, including the repeats of forms, cells, glyphs and
    /// annotations and the data of inline images: a region repeat costs in proportion to its
    /// size. 2^34: the corpus has up to 7.3 MB (`prod-1`), a margin of 2 300×, as for the
    /// operators.
    pub bytes: u64,
    /// The work of the interpreter, a unit being about the price of a number: 1 for a token and for
    /// each element inside an array or a dictionary, 1 more for a name or a string that is an
    /// operand, 3 more for an operator, 32 more for an inline image, 32 for a region (a form, a
    /// cell, a glyph procedure, an appearance, the group of a soft mask), entered or left out by the
    /// [`Sink`], half the bytes
    /// read for an operand that does not parse, an eighth of the elements for a `]` that closes an
    /// opening read as a mark, 4 for a note, 3 for each start of a nested pattern in the colours a
    /// region is asked for with, where repeats are looked for (the count of inks and the census),
    /// repeats included: 2^31. The cancel flag is polled by it ([`Interpreter::set_cancel`]). One
    /// content edit call has the same bound for the walks over what its pages share: 1 for an entry
    /// of a list passed, 1 for a name put into a set of a page, 2 for a name that a stream lends to
    /// a page, 1 and its items for an object read for them.
    pub work: u64,
    /// The glyphs shown, including hidden ones and those in repeats: 2^28; the corpus has up to 102
    /// 034, a margin of 2 600×.
    pub glyphs: u64,
    /// The distinct entries in [`Outcome::warnings`] and [`Outcome::repairs`] together; beyond
    /// that, only a count by code, one entry per code: 4 096; the corpus has up to 38.
    ///
    pub warnings: usize,
    /// The bytes (an estimate) that the run holds in its own structures by file data: the memory of
    /// the contexts and found resources, the caches of what was parsed (spaces, ExtGState, fonts,
    /// patterns, shadings, forms, images), the `visible` and repeat-skip keys, the registration of
    /// colourants. The plan of a content edit has the same bound for what one call keeps for its
    /// pages: the tails, the sets of names, the lists of reachable streams, the passes over them,
    /// the parts of the content with their users. An embedding of fonts has it for what it keeps of
    /// the fonts of the document, with 512 bytes more for each byte of the sources of the document,
    /// at most 2^31 more. The parsed objects (`items`), decompressed streams (`decoded`), segments
    /// and stacks are not included: they have their own limits. 256 MiB.
    ///
    ///
    pub held: usize,
    /// The executions of tiling pattern cells per page: 2^24. The number of fill tiles is
    /// counted before they are executed.
    pub tiles: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            operators: 1 << 28,
            items: 4_000_000,
            decoded: 256 * 1024 * 1024,
            segments: 1 << 20,
            depth: 1024,
            saves: 100_000,
            marks: 100_000,
            operands: ifpdf_model::Limits::default(),
            bytes: 1 << 34,
            work: 1 << 31,
            glyphs: 1 << 28,
            tiles: 1 << 24,
            warnings: 4096,
            held: 256 * 1024 * 1024,
        }
    }
}

/// The run parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options {
    pub limits: Limits,
    /// Which annotations are run ([`AnnotationChoice`]): by default the printed ones.
    pub annotations: AnnotationChoice,
    /// The initial device matrix of the gs chain: 72 ppi without a flip, the identity.
    pub device: [f64; 6],
}

impl Default for Options {
    fn default() -> Self {
        Options {
            limits: Limits::default(),
            annotations: AnnotationChoice::Print,
            device: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        }
    }
}

/// The target media of a print (ISO 32000-2 §12.5.6.22, Table 193): the output page of a render,
/// upright as printed. A `Watermark` with `/FixedPrint` is placed relative to it.
///
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TargetMedia {
    /// The sides (width, height), pt.
    pub size: [f64; 2],
    /// The matrix from the media space (pt, the origin at its lower left corner) to the device,
    /// before the page rotation, the shift to the box origin and `/UserUnit`.
    pub device: [f64; 6],
}

/// The work of a page run; it does not depend on the cache, the call order or the threads.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Spent {
    pub operators: u64,
    /// The items read, see [`Limits::items`]. A foreign holder, the nearest indirect object with
    /// the direct page value, a `/Pages` node or an indirect `/Kids` array, is not charged by the
    /// run unless it came to it by a reference: its parse is the work of the model, so the count is
    /// a function of one page, not of the layout of the tree.
    pub items: usize,
    pub decoded: usize,
    /// The largest number of segments per run.
    pub segments: usize,
    /// The bytes through the lexer, with repeats.
    pub bytes: u64,
    /// The work of the interpreter, with repeats, see [`Limits::work`].
    pub work: u64,
    /// The glyphs shown, with repeats.
    pub glyphs: u64,
    /// The bytes held (an estimate), see [`Limits::held`].
    pub held: usize,
    /// The largest estimate of the run memory per run, in bytes: the held (`held`), the objects
    /// read (for a direct page value in a foreign holder, an estimate of its subtree), the
    /// `/Contents` join and the live structures: the operand stack, deferred showings, saved
    /// states, frames, paths, clips, text clip glyphs. Without decompressed streams (`decoded`).
    /// It is compared with what was really allocated in the A6 bombs.
    ///
    pub memory: usize,
}

/// The page colourants: the `tiffsep` plates.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Inks {
    /// The spot colourants in order of the first registration.
    pub spots: Vec<Name>,
    /// Beyond the capacity N: gs loses them (class G).
    pub dropped: Vec<Name>,
    /// A Separation `/All` was set.
    pub all: bool,
    /// The capacity N; `None` means there were no registrations.
    pub capacity: Option<usize>,
    /// The first registration of each spot colourant of `spots`, in the same order: the space, the
    /// component, the intent. `None` is a `/Colorants` entry that did not parse as a Separation.
    ///
    pub first: Vec<Option<First>>,
    /// The further definitions of the spot colourants, with [`Interpreter::set_ink_definitions`]:
    /// for each space the page sets, at its first setting, its colourants that another space
    /// registered before, in the order of the settings. Empty without the switch.
    pub further: Vec<Further>,
    /// Recording ended at a bound of [`Interpreter::set_ink_definitions`] (the bytes, the spaces
    /// of inline images or the steps to compare them): `further` lists the spaces set before it.
    pub further_cut: bool,
}

/// The result of a run.
#[derive(Clone, Debug, Default)]
pub struct Outcome {
    /// `pdf.content`, `pdf.gs_reading`, `pdf.gs_limit`, `pdf.oc` and the warnings of the objects
    /// read, without repeats, in order of appearance.
    pub warnings: Vec<Warning>,
    /// Only `pdf.gs_repair`.
    pub repairs: Vec<Warning>,
    /// The base texts of the drawn gs repair kinds met on the page, without repeats:
    /// a kind measured equal to gs on synthetics is drawn as gs draws it,
    /// by default; its note stays in [`Outcome::repairs`] (with the summary `… (more such cases:
    /// N)` beyond the first ones), without the census flag `gs_repair`. A text that a refused
    /// shape of the same kind also wrote on the page is left out, so the refusal keeps its kind.
    /// A note of [`Outcome::repairs`] whose text is not one of these is a kind that fails the page
    /// without the draft option.
    pub drawn: Vec<String>,
    /// The base texts of the refused gs repair kinds met on the page (the census flag
    /// `gs_repair`), without repeats: the notes of [`Outcome::repairs`] that fail the page. A
    /// `pdf.gs_repair` warning of the model read is not one of them.
    pub refused: Vec<String>,
    /// Those of [`Outcome::refused`] that gs never stops on under `-dPDFSTOPONERROR` (a glued
    /// token of shape (c), the kinds that refuse in a soft mask group, whose texts end with
    /// `GS_STOP`); a text also written by another refused shape is left out. Only the checks of
    /// the gs devices under the switch read it.
    ///
    ///
    pub lenient: Vec<String>,
    pub features: BTreeSet<Feature>,
    /// Optional content hid something on the page (ISO 32000-2 §8.11.3): some `/OC` the run
    /// evaluated, of a `BDC`, an XObject, an annotation or its appearance, was hidden.
    ///
    pub hidden_oc: bool,
    pub spent: Spent,
    /// The base text of the first fault where gs ends the page content under `-dPDFSTOPONERROR`:
    /// inside a text object of the page, of a form XObject or of an annotation appearance (then
    /// the appearance ends there and no later annotation is drawn), or in a Type 3 glyph
    /// procedure; its drawn note ends with [`ifpdf_model::GS_CUT`]. `None` without the stop
    /// variant of the document.
    pub cut: Option<String>,
    /// The texts, each with [`ifpdf_model::GS_STOP`], of the shapes gs `pdfwrite` alone stops on
    /// under `-dPDFSTOPONERROR` (`BDC` or `DP` with a property list that is neither a name nor a
    /// dictionary, `BDC` with an array tag and a number property): at most one, the first of the
    /// run. Their notes are class 2; only the `pdfwrite` check reads this list.
    ///
    pub pdfwrite_stops: Vec<String>,
    /// The paint operations where the space by `/DefaultGray`, `/DefaultRGB`, `/DefaultCMYK` by the
    /// standard (the resources of the current stream, ISO 32000-2 §8.6.5.6; Gray and CMYK in a soft
    /// mask group do not replace) is not the same as in gs (the stream chain): their pixels may
    /// differ from the gs reference. For JPX without `/ColorSpace` it is an upper estimate. In gs
    /// mode ([`Interpreter::set_gs_mode`]) it is 0.
    ///
    pub default_gs_differs: u64,
    /// The executions of a pattern cell inside a cell of the same object (a pattern colour at the
    /// start of the cell, ISO 32000-2 §8.7.3.1 b): there is no cycle, the pattern is set above
    /// its cell, and by the standard the cell is painted; gs leaves it empty (measurement t6s).
    /// In gs mode ([`Interpreter::set_gs_mode`]) it is 0: the cell is empty, as in gs.
    ///
    pub pattern_nested: u64,
    /// `gs` operators executed inside the current stream's open text object whose `TK`
    /// differs from the current value: by ISO 32000-2 §9.3.8 that `TK` "shall be ignored
    /// between the BT and ET operators", so the value stays; gs applies it at once
    /// (measurement t5). Other keys of the same `ExtGState` apply. In gs mode
    /// ([`Interpreter::set_gs_mode`]) the value is applied at once and the count is 0.
    ///
    pub tk_in_text: u64,
    /// The searches of a resource by name in a form without its own `/Resources` or in a stream
    /// above it, where by the standard (a form without its own `/Resources` takes the page
    /// dictionary, ISO 32000-2 §7.8.3; decision 2026-12-05) something other is found than by the gs
    /// rule (the dictionary of the calling stream): the objects differ, only one search missed, or
    /// the search by the gs rule ends with a read error. With the gs rule
    /// ([`Interpreter::set_form_resources_gs`]) it is 0. A form whose `/Resources` is null or
    /// refers to an undefined object is not counted: its difference is its own `pdf.by_standard`.
    ///
    pub form_resources_differs: u64,
    /// The run read a value of [`Options::device`] that its outcome may depend on: the placement
    /// of a valid `/FixedPrint` of a `Watermark` (ISO 32000-2 §12.5.6.22). Without it the outcome
    /// of a census is the same at every resolution.
    #[doc(hidden)]
    pub device_read: bool,
    /// The replaced `/DefaultGray` and `/DefaultCMYK` with a profile (ICCBased, CalGray): the key
    /// and the default space, once per space, in order of the first replacement: the renderer
    /// writes the note `render.default_applied` by them, after comparing the CMYK profile with the
    /// output one. JPX without `/ColorSpace` is not included (`colr` is known to the renderer,
    /// `Image::default_cmyk`).
    pub default_applied: Vec<(DefaultKey, std::sync::Arc<ColorSpace>)>,
    /// The colour space of the page group (`/Group` with `/S /Transparency`): `/CS`, else the
    /// non-standard `/ColorSpace` gs reads, as read; `None` — no such group or key, or a space
    /// that does not parse. The render decides by it whether the page group acts without
    /// transparency in the resources (ISO 32000-2 §11.4.7, Table 145).
    pub page_cs: Option<std::sync::Arc<ColorSpace>>,
    pub inks: Inks,
}

/// Whether `warning` is one of the two notes of a name taken from the resources of the calling
/// stream (decision 2026-11-28; one warning code for every drawn gs repair): a nested stream
/// without `/Resources` that takes the caller's, and a name missing from a form's resources found
/// in a calling stream. A drawn `pdf.gs_repair`; the search that went below the frame of a cell,
/// glyph or mask is not one of them. The rule changes what no program accepts, so a converter that
/// refuses a repair inside a text object may let these pass.
pub fn caller_resources(warning: &Warning) -> bool {
    warning.code == "pdf.gs_repair" && warning.text.contains(ops::search::CALLER)
}

/// The work of one page shared by several runs of it, as if they were one run (the
/// page content, then each annotation alone): the objects read and measured, the decoded streams
/// and the work spent (`Spent`) go on from run to run, so the page limits ([`Limits`]) bound all
/// of them together, as they bound the one run of [`Interpreter::inks`] with its annotations. The
/// run caches and the repeat skip keys go on between the runs of the same kind: a kept
/// annotation's run refuses less than the others, so a region it ran is not skipped in them. A
/// new value starts each page.
#[derive(Default)]
pub struct PageWork<'d> {
    pub(crate) memo: Option<memo::Memo<'d>>,
    pub(crate) tiles: u64,
    /// The runs of the page content and of the flattened annotations.
    pub(crate) flattened: RunKind<'d>,
    /// The runs of the kept annotations ([`run::Run::kept`]).
    pub(crate) kept: RunKind<'d>,
}

impl<'d> PageWork<'d> {
    /// What the runs of the kind of `kept` share.
    pub(crate) fn kind(&mut self, kept: bool) -> &mut RunKind<'d> {
        if kept {
            &mut self.kept
        } else {
            &mut self.flattened
        }
    }
}

/// What runs of one kind share ([`PageWork`]).
#[derive(Default)]
pub(crate) struct RunKind<'d> {
    pub(crate) cache: ops::Caches<'d>,
    pub(crate) done: BTreeMap<ScopeKey, run::Done>,
    pub(crate) never: BTreeSet<ScopeKey>,
}

impl std::fmt::Debug for PageWork<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PageWork")
            .field("spent", &self.memo.as_ref().map(|memo| memo.spent))
            .finish_non_exhaustive()
    }
}

/// The detail of the census repeat key ([`Interpreter::set_census_detail`]).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CensusDetail {
    /// The keys of [`Interpreter::census`] as they are: a region repeated with an equal key is
    /// skipped. A pattern the region inherits as a colour is in the key by its object, one written
    /// in the resources without an object by its own identity.
    #[default]
    Base,
    /// The key also holds the identity of the halftone in effect at the region's entry (the
    /// object of an indirect `/HT`, the address of a direct one, or the default halftone for no
    /// `/HT` and `/Default`), and that at the start of the parent content stream of each pattern
    /// the region inherits as a colour, which a shading pattern without its own `/HT` is painted
    /// with (ISO 32000-2 Table 75): a region repeated under another one of them runs again.
    Halftone,
    /// No repeat is skipped: every form, glyph and pattern cell runs at each use, so each painting
    /// event reaches the sink with its own placement. The page's work grows up to the render's.
    Placement,
}

/// The document interpreter. Page runs are independent; `Send + Sync`.
#[derive(Debug)]
pub struct Interpreter<'d> {
    doc: &'d Document,
    layers: Layers<'d>,
    options: Options,
    /// The gs mode: `/DefaultGray`, `/DefaultRGB`, `/DefaultCMYK` by the gs chain.
    ///
    pub(crate) gs_mode: bool,
    /// The gs rule for a form without its own `/Resources`: the dictionary of the calling stream
    /// instead of the page.
    pub(crate) form_resources_gs: bool,
    /// The gs reading of what gs draws ([`Interpreter::set_gs_reading`]).
    pub(crate) gs_reading: bool,
    /// The stop variant of the document ([`Document::gs_stop`]): a content kind gs stops on under
    /// `-dPDFSTOPONERROR` refuses ([`crate::run::Run::stop_repair`]).
    pub(crate) gs_stop: bool,
    /// The appearances a viewer makes ([`Interpreter::set_viewer_appearances`]).
    pub(crate) viewer_appearances: bool,
    /// Of them only the border of a `Link` ([`Interpreter::set_link_border_only`]).
    pub(crate) link_border_only: bool,
    /// A refusing note in a pattern cell never stops ([`Interpreter::set_patterns_never_stop`]).
    pub(crate) patterns_never_stop: bool,
    /// Forced painting rules ([`Interpreter::set_force`]); the default changes nothing.
    pub(crate) force: Force,
    /// The paints left out by name ([`Interpreter::set_left_out`]); empty by default.
    pub(crate) left_out: PaintNames,
    /// The target media of the print ([`Interpreter::set_target_media`]).
    pub(crate) target_media: Option<TargetMedia>,
    /// The cancel flag polled by the runs ([`Interpreter::set_cancel`]), but for one that brings
    /// its own ([`Interpreter::inks_cancellable`]).
    pub(crate) cancel: ifpdf_host::Cancel,
    /// The tint check of the target ([`Interpreter::set_tint_check`]); `None`: never asked.
    pub(crate) tint_check: Option<TintCheck>,
    /// The census repeat keys ([`Interpreter::set_census_detail`]).
    pub(crate) census_detail: CensusDetail,
    /// The layer context of each census paint ([`Interpreter::set_census_layers`]).
    pub(crate) census_layers: bool,
    /// The form regions and marked content levels of each census ([`Interpreter::set_census_forms`]).
    pub(crate) census_forms: bool,
    /// The words of the inherited state in each census ([`Interpreter::set_census_values`]).
    pub(crate) census_values: bool,
    /// The bound in bytes of the further ink definitions ([`Interpreter::set_ink_definitions`]).
    pub(crate) ink_definitions: Option<usize>,
    /// Every named `BDC` property list searched ([`Interpreter::set_marked_properties`]).
    pub(crate) marked_properties: bool,
    /// The headers of the ICCBased profiles its runs read.
    pub(crate) profiles: std::sync::Arc<cie::ProfileHeaders>,
}

/// The tint check of a target: whether a Separation or DeviceN space of the document, at these
/// components, is painted through its tint function on the target and the function leaves fewer
/// results than outputs. The content run asks it only under `-dPDFSTOPONERROR`, at a path paint and
/// a text show that fills or strokes; a `true` is a kind gs stops on
/// ([`crate::run::Run::stop_repair`]). Built by the colour crate for a target; any cache lives
/// inside the closure. The document comes with each call, not captured: a function that borrows the
/// document would keep it borrowed until the interpreter is dropped. Not `Clone`: one check serves
/// the one document of its interpreter.
#[doc(hidden)]
pub struct TintCheck(std::sync::Arc<Fewer>, Option<std::sync::Arc<FaultOf>>);

/// What a [`TintCheck`] tells before it goes through an array of a tint function: the array, a value
/// of the file, and how many of its elements. The run counts it as every list that several holders
/// share ([`Limits::items`]); its error ends the question.
#[doc(hidden)]
pub type TintWalk<'w> = dyn FnMut(&Value, usize) -> Result<(), Error> + 'w;

/// The function of a [`TintCheck`]: the document, the space, the components, and whether the
/// paint lies inside a soft mask group.
type Fewer = dyn Fn(&Document, &ColorSpace, &[f64], bool, &mut TintWalk<'_>) -> Result<bool, Error>
    + Send
    + Sync;

/// The second question of a [`TintCheck`]: the fault of the tint function of a Separation or
/// DeviceN space of the document, `None` where it parses and its outputs cover the
/// alternate's components.
type FaultOf = dyn Fn(&Document, &ColorSpace, &mut TintWalk<'_>) -> Result<Option<String>, Error>
    + Send
    + Sync;

impl TintCheck {
    /// The check `fewer`.
    pub fn new(
        fewer: impl Fn(&Document, &ColorSpace, &[f64], bool) -> bool + Send + Sync + 'static,
    ) -> Self {
        Self::counted(move |doc, space, components, mask, _| {
            Ok(fewer(doc, space, components, mask))
        })
    }

    /// The check `fewer` that tells the arrays it goes through.
    pub fn counted(
        fewer: impl Fn(&Document, &ColorSpace, &[f64], bool, &mut TintWalk<'_>) -> Result<bool, Error>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        TintCheck(std::sync::Arc::new(fewer), None)
    }

    /// The check with the second question `fault`, asked at `cs` and `CS` in every reading
    /// ([`TintCheck::fault`]).
    #[must_use]
    pub fn with_fault(
        self,
        fault: impl Fn(&Document, &ColorSpace) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        self.with_counted_fault(move |doc, space, _| Ok(fault(doc, space)))
    }

    /// [`TintCheck::with_fault`] with a question that tells the arrays it goes through.
    #[must_use]
    pub fn with_counted_fault(
        self,
        fault: impl Fn(&Document, &ColorSpace, &mut TintWalk<'_>) -> Result<Option<String>, Error>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        TintCheck(self.0, Some(std::sync::Arc::new(fault)))
    }

    /// The fault of the tint function of the Separation or DeviceN `space` of `doc`: a function
    /// that does not parse, or has fewer outputs than the alternate space's components, the text
    /// naming its clause (ISO 32000-2 7.10, 8.6.6.4); `None` where it is sound or the check has
    /// no second question.
    pub fn fault(&self, doc: &Document, space: &ColorSpace) -> Option<String> {
        self.fault_telling(doc, space, &mut |_, _| Ok(()))
            .unwrap_or_default()
    }

    /// [`TintCheck::fault`] that tells `walk` the arrays it goes through.
    pub(crate) fn fault_telling(
        &self,
        doc: &Document,
        space: &ColorSpace,
        walk: &mut TintWalk<'_>,
    ) -> Result<Option<String>, Error> {
        match &self.1 {
            Some(fault) => fault(doc, space, walk),
            None => Ok(None),
        }
    }

    /// Whether the tint function of `space` of `doc` at `components` leaves fewer results than
    /// outputs where the target paints the space through it. `mask`: the paint lies inside a soft
    /// mask group, where every colour is converted into the group's colour space (ISO 32000-2
    /// §11.7.2), so the tint function paints every colourant whatever the target.
    ///
    pub fn fewer(
        &self,
        doc: &Document,
        space: &ColorSpace,
        components: &[f64],
        mask: bool,
    ) -> bool {
        self.fewer_telling(doc, space, components, mask, &mut |_, _| Ok(()))
            .unwrap_or_default()
    }

    /// [`TintCheck::fewer`] that tells `walk` the arrays it goes through.
    pub(crate) fn fewer_telling(
        &self,
        doc: &Document,
        space: &ColorSpace,
        components: &[f64],
        mask: bool,
        walk: &mut TintWalk<'_>,
    ) -> Result<bool, Error> {
        (self.0)(doc, space, components, mask, walk)
    }
}

impl std::fmt::Debug for TintCheck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TintCheck(..)")
    }
}

/// `Interpreter` is shared between threads: a compile-time check.
const _: fn() = || {
    fn shared<T: Send + Sync>() {}
    shared::<Interpreter<'_>>();
    shared::<Outcome>();
};

impl<'d> Interpreter<'d> {
    /// The layers for printing are read once ([`Document::layers`]): a refused `/OCProperties`
    /// refuses; the warnings of the reading come with the interpreter.
    pub fn new(doc: &'d Document, options: Options) -> Result<Read<Interpreter<'d>>, Error> {
        let layers = doc.layers()?;
        let warnings = layers.warnings().to_vec();
        Ok(Read {
            value: Interpreter::with_layers(doc, layers, options),
            warnings,
        })
    }

    /// An interpreter over layers of `doc` the caller has read: `doc.layers()`
    /// ([`Document::layers`]), or `doc.layers_absent()` ([`Document::layers_absent`]) for a reader
    /// that goes on past a refused `/OCProperties`. The layers must come from `doc`: they read their
    /// groups through their own document, so layers of another document give wrong visibility. The
    /// caller takes `layers.warnings()` itself; otherwise as [`Interpreter::new`].
    pub fn with_layers(doc: &'d Document, layers: Layers<'d>, options: Options) -> Interpreter<'d> {
        Interpreter {
            doc,
            layers,
            options,
            gs_mode: false,
            form_resources_gs: false,
            gs_reading: false,
            gs_stop: doc.gs_stop(),
            viewer_appearances: false,
            link_border_only: false,
            patterns_never_stop: false,
            force: Force::default(),
            left_out: PaintNames::default(),
            target_media: None,
            cancel: ifpdf_host::Cancel::new(),
            tint_check: None,
            census_detail: CensusDetail::Base,
            census_layers: false,
            census_forms: false,
            census_values: false,
            ink_definitions: None,
            marked_properties: false,
            profiles: std::sync::Arc::default(),
        }
    }

    /// The gs mode is only for comparison with the reference (the test stand, tests): where
    /// `/DefaultGray`, `/DefaultRGB`, `/DefaultCMYK` by the standard differ from gs
    /// ([`Outcome::default_gs_differs`]), the gs rule (the stream chain up to the page) applies,
    /// the count is 0. Form repeats are not skipped.
    #[doc(hidden)]
    pub fn set_gs_mode(&mut self, on: bool) {
        self.gs_mode = on;
    }

    /// The gs rule for a form without its own `/Resources` is only for comparison with the
    /// reference (the test stand, tests): the form takes the dictionary of the calling stream (as
    /// gs), a find at a caller with resources is a drawn `pdf.gs_repair` ([`caller_resources`]);
    /// the count [`Outcome::form_resources_differs`] is 0. A form whose `/Resources` is null or
    /// refers to an undefined object takes no resources under this rule, not the caller's: its
    /// names are undefined. By default the standard applies: the page dictionary (ISO 32000-2
    /// §7.8.3).
    #[doc(hidden)]
    pub fn set_form_resources_gs(&mut self, on: bool) {
        self.form_resources_gs = on;
    }

    /// The gs reading of the content kinds that gs draws and the standard does not define
    /// (a measured gs repair kind is drawn as gs), off by default: a number in exponent form in
    /// content is read as its value (K5), and a form XObject whose first filter is `/XXXDecode`,
    /// `/BCPDecode`, `/TBCPDecode`, `/ReusableStreamDecode`, `/PixelDifferenceDecode` or
    /// `/NullEncode` is skipped (K6), each with a `pdf.gs_repair` note in [`Outcome::repairs`]
    /// whose text is in [`Outcome::drawn`]. Off, the operand is not parsed (a refusing
    /// `pdf.gs_repair`) and the form fails the page (`pdf.unsupported`), as before. The renderer,
    /// `info` and the gs command-line devices that draw or read the page set it; editing,
    /// conversion and checks keep the default.
    pub fn set_gs_reading(&mut self, on: bool) {
        self.gs_reading = on;
    }

    /// The appearance a viewer makes for a print annotation without `/AP`, where ISO 32000-2
    /// defines it and gs 10.08 draws the same, off by default: the border of a `Link` (ISO
    /// 32000-2 §12.5.4, Tables 166 and 168). It is executed after the page content as operators
    /// whose spans point to the annotation dictionary, which is not a stream. So only a consumer
    /// that draws the page turns it on, never one that checks, converts or edits by span: off,
    /// such an annotation stays [`Feature::AnnotationSynth`] and no operator of it reaches the
    /// sink, as before.
    pub fn set_viewer_appearances(&mut self, on: bool) {
        self.viewer_appearances = on;
    }

    /// The target media of the print (ISO 32000-2 §12.5.6.22, Table 193), none by default: a
    /// printed `Watermark` with a valid `/FixedPrint` is placed on it by the standard, with a
    /// `pdf.by_standard` note (gs ignores the key), and without one it stays
    /// [`Feature::AnnotationFixedPrint`], as before. Only a render that prints one page per sheet
    /// sets it, after its page geometry; a media whose sides are not positive and finite, or whose
    /// matrix or the page device matrix [`Options::device`] is singular, places nothing.
    pub fn set_target_media(&mut self, media: Option<TargetMedia>) {
        self.target_media = media;
    }

    /// The cancel flag of the runs, a new unset one by default. A run polls it at every 4,096th
    /// unit of its work (the count of [`Limits::work`]) and stops with an error of kind
    /// [`ErrorKind::Limit`], `the run is cancelled`, once it is set; every recovery of the
    /// interpreter passes a `Limit` error through. The caller maps the error by the flag, not by
    /// the text. An unset flag changes nothing.
    pub fn set_cancel(&mut self, cancel: ifpdf_host::Cancel) {
        self.cancel = cancel;
    }

    /// What a census repeat key knows beyond the default. Only [`Interpreter::census`] and
    /// [`Interpreter::census_measured`] read it; the other runs keep their keys.
    ///
    pub fn set_census_detail(&mut self, detail: CensusDetail) {
        self.census_detail = detail;
    }

    /// The layers in effect at each paint of a census, off by default: on, every [`Paint`] carries
    /// [`Paint::layers`], the census repeat key holds the layer context at a region's entry, so a
    /// region repeated under another context runs again, and each new context set is charged to
    /// [`Limits::held`]. Only [`Interpreter::census`] and [`Interpreter::census_measured`] read
    /// it.
    pub fn set_census_layers(&mut self, on: bool) {
        self.census_layers = on;
    }

    /// The property list of every named `BDC` searched, off by default: on, a `BDC` whose tag is
    /// not `/OC` and whose property operand is a name (not one holding `#00`) searches
    /// `/Properties` as `BDC /OC` does and sends its [`Sink::lookup`] event, so a sink can read
    /// the property list of each level it mirrors. The search runs quiet: it hides nothing, sets
    /// no layer, and gives none of its own notes (gs never looks these names up); the level is
    /// read with one `pdf.content` note when the standard is violated (§14.6.2): the name found
    /// outside the stream's own `/Resources`, not found, not a dictionary, or not read. A limit or
    /// a cancel ends the run as anywhere. Every run kind reads it.
    pub fn set_marked_properties(&mut self, on: bool) {
        self.marked_properties = on;
    }

    /// The form regions of each census, off by default: on, the run sends [`Sink::form_region`] at
    /// the `Do` of a form and at an annotation's `/AP` appearance stream, and [`Sink::oc_mark`]
    /// and [`Sink::oc_unmark`] at each push and pop of its marked content stack. Repeat keys,
    /// skipped regions and outcomes stay as they are. Only [`Interpreter::census`] and
    /// [`Interpreter::census_measured`] read it.
    pub fn set_census_forms(&mut self, on: bool) {
        self.census_forms = on;
    }

    /// The words of the inherited state in each census, off by default: on, the run asks
    /// [`Sink::inherited`] before each repeatable region, and a repeat is skipped only when every
    /// bit of its words was in a run of the region under the same key. Off, no key and no skip
    /// changes. Only [`Interpreter::census`], [`Interpreter::census_measured`] and
    /// [`Interpreter::census_measured_with`] read it.
    ///
    pub fn set_census_values(&mut self, on: bool) {
        self.census_values = on;
    }

    /// The further ink definitions of every run, off (`None`) by default: on, the run records in
    /// [`Inks::further`] each space it sets whose colourants other spaces registered before, up to
    /// `bound` bytes per run (an estimate, apart from [`Limits::held`]), up to 256 different spaces
    /// written in inline images, and up to 2^24 steps to compare them (an object of a space, or 64
    /// bytes of a name, is one); past any of the three, [`Inks::further_cut`]. Nothing else of the
    /// outcome changes: no work, no note, no failure.
    pub fn set_ink_definitions(&mut self, bound: Option<usize>) {
        self.ink_definitions = bound;
    }

    /// The narrow view of the viewer appearances, off by default: with
    /// [`Interpreter::set_viewer_appearances`] on, only the border of a `Link`
    /// ([`ifpdf_model::Annotation::link_view`]) is drawn, and every other annotation without `/AP`
    /// answers as with the switch off: the own appearances of
    /// [`ifpdf_model::Annotation::own_appearance`] stay [`Feature::AnnotationSynth`]. The
    /// `pdfwrite` `-dPDFSTOPONERROR` check sets it for the annotations that stay annotations. The
    /// census of flattening does not: it writes every own appearance the render draws.
    pub fn set_link_border_only(&mut self, on: bool) {
        self.link_border_only = on;
    }

    /// Every refusing `pdf.gs_repair` note raised with a pattern cell in the stack gets the
    /// never-stops mark ([`Outcome::lenient`]), off by default: gs `nullpage` under
    /// `-dPDFSTOPONERROR` does not stop on a kind in a pattern cell where its other devices
    /// do. Only the `nullpage` check turns it on.
    pub fn set_patterns_never_stop(&mut self, on: bool) {
        self.patterns_never_stop = on;
    }

    /// Forced painting rules of every later run of this interpreter: explicit printer's
    /// options, off by default (see [`Force`]). `inks` and `census` ignore the `drop_*`
    /// fields.
    pub fn set_force(&mut self, force: Force) {
        self.force = force;
    }

    /// The paints every later run of this interpreter leaves out, by name ([`PaintName`]): the
    /// caller's explicit choice, empty by default. What is left out reaches the sink as no paint,
    /// and with it go the cells and the glyph procedures it would run and its records of omissions
    /// and repairs; a `Do` takes all it draws. What is not a paint goes on (ISO 32000-2 8.11.3.1
    /// gives the same rule for content that optional content hides): a path with `W` still clips
    /// and comes as a path that paints nothing, a text still moves the pen and in the modes 4 to 7
    /// still clips. A name that names no paint does nothing.
    ///
    /// `inks` and `census` ignore the set, as they do the `drop_*` fields of [`Force`]. The names
    /// are of one page: set others before the run of another one.
    pub fn set_left_out(&mut self, names: PaintNames) {
        self.left_out = names;
    }

    /// The tint check of the target of every later run of this interpreter: `census`, `inks` and
    /// `run` ask it, so they end the page content at the same place. Asked only with the stop
    /// variant of the document ([`Document::gs_stop`]); without a check nothing changes.
    ///
    #[doc(hidden)]
    pub fn set_tint_check(&mut self, check: TintCheck) {
        self.tint_check = Some(check);
    }

    pub fn options(&self) -> &Options {
        &self.options
    }

    /// A page run: the events go to `sink`.
    pub fn run(&self, page: &Page<'d>, sink: &mut dyn Sink) -> Result<Outcome, Error> {
        self.run_measured(page, sink).0
    }

    /// The page colourants: a run where the repeats of regions with the same input are skipped
    /// (decision 9). `inks` equal `run`; `warnings` and `features` too, except the repeats of soft
    /// mask groups (`inks` runs them once per input).
    pub fn inks(&self, page: &Page<'d>) -> Result<Outcome, Error> {
        self.inks_measured(page).0
    }

    /// The census of a page with a sink: the repeats of regions are skipped, as with
    /// [`Interpreter::inks`], but the repeat key also knows the signature of the fill and stroke
    /// space, the root of the region (a page or an annotation) and 'inside a Type 3 glyph shown in
    /// `Tr 3`/`Tr 7`'. The set of event facts (the context, the kind of painting, the visibility,
    /// the colours, the images, the fonts) equals that of [`Interpreter::run`]; the `inks` equal
    /// those of `inks`; `features`, `warnings` and `repairs` as sets lie between those of `inks`
    /// and `run`.
    pub fn census(&self, page: &Page<'d>, sink: &mut dyn Sink) -> Result<Outcome, Error> {
        self.census_measured(page, sink).0
    }

    /// As [`Interpreter::run`], and the run work, also on a refusal.
    pub fn run_measured(
        &self,
        page: &Page<'d>,
        sink: &mut dyn Sink,
    ) -> (Result<Outcome, Error>, Spent) {
        run::Run::new(self, page, sink, run::Repeats::Run).execute()
    }

    /// As [`Interpreter::inks`], the first run of a page that shares `work` with its later runs
    /// ([`Interpreter::annotation_inks`]).
    pub fn inks_shared(&self, page: &Page<'d>, work: &mut PageWork<'d>) -> Result<Outcome, Error> {
        let mut sink = NoSink;
        run::Run::new(self, page, &mut sink, run::Repeats::Inks)
            .with_work(work)
            .execute()
            .0
    }

    /// The annotation `index` of `list`, the annotations of `page` its caller read once for all of
    /// them, alone, as [`Interpreter::inks`] runs it after the page content, with no page content
    /// (the `pdfwrite` check of `-dPDFSTOPONERROR`). The notes of the list read are the caller's;
    /// the run holds the picked annotation alone. It is drawn if it is visible in the reading mode
    /// of the list ([`Annotation::shown`]). `kept`: the annotation stays an annotation in the
    /// output, and nothing of its appearance refuses as gs stops on it ([`ifpdf_model::GS_STOP`])
    /// but a name missing where the appearance's own `/Resources` holds its category null. The run
    /// goes on with `work`, the page's runs before it: one budget for the page ([`PageWork`]).
    ///
    pub fn annotation_inks(
        &self,
        page: &Page<'d>,
        list: &std::sync::Arc<Vec<Annotation>>,
        index: usize,
        kept: bool,
        work: &mut PageWork<'d>,
    ) -> Result<Outcome, Error> {
        let mut sink = NoSink;
        run::Run::new(self, page, &mut sink, run::Repeats::Inks)
            .with_pick(index, list.clone(), kept)
            .with_work(work)
            .execute()
            .0
    }

    /// The markup annotations of `page` that [`Options::annotations`] draws, run as
    /// [`Interpreter::run`] runs them after the page content, with no page content: what they paint
    /// and the colourants and features they bring. The work does not depend on the content.
    ///
    pub fn markup(&self, page: &Page<'d>, sink: &mut dyn Sink) -> Result<Outcome, Error> {
        run::Run::new(self, page, sink, run::Repeats::Run)
            .with_markup_alone()
            .execute()
            .0
    }

    /// As [`Interpreter::inks`], the run polling `cancel` where the others poll the flag of
    /// [`Interpreter::set_cancel`]: a caller that shares the interpreter stops this run
    /// alone. The error of a cancelled run is the one `set_cancel` names.
    #[doc(hidden)]
    pub fn inks_cancellable(
        &self,
        page: &Page<'d>,
        cancel: &ifpdf_host::Cancel,
    ) -> Result<Outcome, Error> {
        let mut sink = NoSink;
        run::Run::new(self, page, &mut sink, run::Repeats::Inks)
            .with_cancel(cancel)
            .execute()
            .0
    }

    /// As [`Interpreter::inks`], and the run work, also on a refusal.
    pub fn inks_measured(&self, page: &Page<'d>) -> (Result<Outcome, Error>, Spent) {
        let mut sink = NoSink;
        run::Run::new(self, page, &mut sink, run::Repeats::Inks).execute()
    }

    /// As [`Interpreter::inks_measured`], with the ICCBased check `icc` (ISO 32000-2 §8.6.5.5,
    /// Table 65): an ICCBased that registers no plates itself, whose `/Alternate` chain (≤ 8
    /// deep, the alternate with `/N` components, not Pattern) ends in a space with plates, asks
    /// `icc` at the capacity scan and once per space set; `true` — its profile is not
    /// processed, the alternate paints and its plates count and register. Without the check
    /// (the other runs) such an ICCBased registers none.
    pub fn inks_measured_icc(
        &self,
        page: &Page<'d>,
        icc: &mut dyn FnMut(&ColorSpace) -> bool,
    ) -> (Result<Outcome, Error>, Spent) {
        let mut sink = NoSink;
        run::Run::new(self, page, &mut sink, run::Repeats::Inks)
            .with_icc(icc)
            .execute()
    }

    /// As [`Interpreter::census`] over the annotations `list` the caller has read, keeping the
    /// run's answer to each it reaches: the flattening census, whose writer writes what the
    /// run drew. `ended` gets the notes on what the page content left open at its end.
    ///
    pub(crate) fn census_kept(
        &self,
        page: &Page<'d>,
        list: std::sync::Arc<Vec<ifpdf_model::Annotation>>,
        sink: &mut dyn Sink,
        kept: &mut Vec<own_run::Answer>,
        ended: &mut Vec<Warning>,
    ) -> Result<Outcome, Error> {
        run::Run::new(self, page, sink, run::Repeats::Census)
            .with_kept(list, kept, ended)
            .execute()
            .0
    }

    /// As [`Interpreter::census`], and the run work, also on a refusal.
    pub fn census_measured(
        &self,
        page: &Page<'d>,
        sink: &mut dyn Sink,
    ) -> (Result<Outcome, Error>, Spent) {
        run::Run::new(self, page, sink, run::Repeats::Census)
            .with_layers(self.census_layers)
            .with_forms(self.census_forms)
            .with_values(self.census_values)
            .execute()
    }

    /// As [`Interpreter::census_measured`] over the annotations `list` the caller has read instead of
    /// the interpreter's own reading of `/Annots`; the notes of that read are the caller's.
    pub fn census_measured_with(
        &self,
        page: &Page<'d>,
        list: std::sync::Arc<Vec<ifpdf_model::Annotation>>,
        sink: &mut dyn Sink,
    ) -> (Result<Outcome, Error>, Spent) {
        run::Run::new(self, page, sink, run::Repeats::Census)
            .with_layers(self.census_layers)
            .with_forms(self.census_forms)
            .with_values(self.census_values)
            .with_annotations(list)
            .execute()
    }
}

#[cfg(test)]
mod page_work {
    use super::*;
    use ifpdf_model::Bytes;

    /// One page with `n` annotations whose appearances are all the form 5 of `k` operators `n`.
    fn shared(n: usize, k: usize) -> Document {
        let annots: Vec<String> = (0..n).map(|i| format!("{} 0 R", 6 + i)).collect();
        let form = "n\n".repeat(k);
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << >> /Contents 4 0 R /Annots [{}] >>",
                annots.join(" ")
            ),
            "<< /Length 3 >>\nstream\n0 g\nendstream".to_owned(),
            format!(
                "<< /Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << >> /Length {} >>\nstream\n{form}\nendstream",
                form.len()
            ),
        ];
        objects.extend((0..n).map(|_| {
            "<< /Type /Annot /Subtype /Square /F 4 /Rect [0 0 10 10] /AP << /N 5 0 R >> >>"
                .to_owned()
        }));
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (index, object) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{object}\nendobj\n", index + 1).as_bytes());
        }
        let xref = out.len();
        let size = objects.len() + 1;
        out.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f\r\n").as_bytes());
        for offset in offsets {
            out.extend_from_slice(format!("{offset:010} 00000 n\r\n").as_bytes());
        }
        out.extend_from_slice(
            format!("trailer\n<</Size {size} /Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        Document::open(Bytes::from(out), &ifpdf_model::Limits::default()).expect("file")
    }

    /// The runs of a page that share one [`PageWork`] (its content, then each annotation alone)
    /// spend one page budget, and refuse with the error of the one run of the raster route
    /// ([`Interpreter::inks`] with the annotations), though each annotation's run alone stays
    /// within it.
    #[test]
    fn annotation_runs_share_the_page_budget() {
        let limits = Limits {
            operators: 100_000,
            ..Limits::default()
        };
        let doc = shared(2_000, 100);
        let page = doc.page(1).expect("page 1").expect("page 1");
        let options = |annotations| Options {
            annotations,
            limits,
            ..Options::default()
        };
        let raster = Interpreter::new(&doc, options(AnnotationChoice::Print))
            .expect("raster")
            .value;
        let raster = raster.inks(&page).expect_err("the raster run refuses");
        let check = Interpreter::new(&doc, options(AnnotationChoice::None))
            .expect("check")
            .value;
        let list = std::sync::Arc::new(page.annotations().expect("list").value);
        let mut work = PageWork::default();
        check.inks_shared(&page, &mut work).expect("page content");
        let refused = (0..list.len())
            .find_map(|index| {
                check
                    .annotation_inks(&page, &list, index, false, &mut work)
                    .err()
            })
            .expect("the page's runs refuse together");
        assert_eq!(
            (refused.kind, refused.message, refused.object),
            (raster.kind, raster.message, raster.object)
        );
        check
            .annotation_inks(&page, &list, 0, false, &mut PageWork::default())
            .expect("one annotation's run alone");
    }
}

/// A comment beside the other annotations of its page.
#[cfg(test)]
mod comments {
    use super::*;
    use ifpdf_model::Bytes;

    /// The visibility of every paint in order, and how many levels of marked content the two kinds
    /// of sinks saw closed.
    #[derive(Default)]
    struct Seen {
        paints: Vec<bool>,
        unmarks: usize,
        ends: usize,
    }

    impl Sink for Seen {
        fn operator(&mut self, operator: &Operator<'_>) -> Flow {
            self.ends += usize::from(operator.name == b"EMC");
            Flow::Continue
        }
        fn paint(&mut self, paint: &Paint<'_>) -> Flow {
            self.paints.push(paint.visible);
            Flow::Continue
        }
        fn oc_unmark(&mut self) {
            self.unmarks += 1;
        }
        fn omitted(&mut self, _: Omitted) {}
    }

    /// A page of `content` with a comment of `comment` whose appearance is `drawn`, then a widget
    /// with `widget` that fills one rectangle. `/Off` is a layer that is off, `/On` one that is on.
    fn page(content: &str, (comment, drawn): (&str, &str), widget: &str) -> Document {
        let stream = |dict: &str, data: &str| {
            format!(
                "<< {dict} /Length {} >>\nstream\n{data}\nendstream",
                data.len()
            )
        };
        let layers = "/Resources << /Properties << /Off 8 0 R /On 9 0 R >> >>";
        let form = format!("/Type /XObject /Subtype /Form /BBox [0 0 9 9] {layers}");
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [8 0 R 9 0 R] /D << /OFF [8 0 R] >> >> >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 99 99] {layers} /Contents 4 0 R /Annots [5 0 R 6 0 R] >>"),
            stream("", content),
            format!("<< /Type /Annot /Subtype /Square /F 4 {comment} /AP << /N 7 0 R >> >>"),
            format!("<< /Type /Annot /Subtype /Widget /FT /Btn /T (w) /F 4 /Rect [0 0 9 9] {widget} /AP << /N 10 0 R >> >>"),
            stream(&form, drawn),
            "<< /Type /OCG /Name (Off) >>".to_owned(),
            "<< /Type /OCG /Name (On) >>".to_owned(),
            stream(&form, "0 0 1 1 re f"),
        ]
        .map(String::into_bytes);
        let bytes = Bytes::from(ifpdf_cos::testing::document(&objects));
        Document::open(bytes, &ifpdf_model::Limits::default()).expect("the file opens")
    }

    fn seen(doc: &Document, annotations: AnnotationChoice) -> Seen {
        let options = Options {
            annotations,
            ..Options::default()
        };
        let mut run = Interpreter::new(doc, options).expect("layers").value;
        run.set_census_forms(true);
        let page = doc.page(1).expect("page 1").expect("page 1");
        let mut seen = Seen::default();
        run.census(&page, &mut seen).expect("the page runs");
        seen
    }

    /// A level a comment leaves open hides nothing after it, and the sinks see it closed once.
    #[test]
    fn open_level_ends_with_the_comment() {
        let comment = ("/Rect [0 0 9 9]", "/OC /Off BDC 0 0 1 1 re f");
        let doc = page("", comment, "");
        let shown = seen(&doc, AnnotationChoice::MarkupOnScreen);
        assert_eq!(shown.paints, [false, true], "the widget is drawn");
        assert_eq!((shown.unmarks, shown.ends), (1, 1));
        // gs keeps one stack per page.
        let gs = seen(&doc, AnnotationChoice::Screen);
        assert_eq!(gs.paints, [false, false]);
        assert_eq!((gs.unmarks, gs.ends), (0, 0));
    }

    /// An `EMC` too many in a comment closes no level of the page.
    #[test]
    fn comment_closes_no_level_of_the_page() {
        let comment = ("/Rect [0 0 9 9]", "EMC 0 0 1 1 re f");
        let doc = page("/OC /On BDC 0 0 1 1 re f", comment, "");
        let shown = seen(&doc, AnnotationChoice::MarkupOnScreen);
        assert_eq!(shown.paints, [true, true, true]);
        assert_eq!((shown.unmarks, shown.ends), (0, 0));
        let gs = seen(&doc, AnnotationChoice::Screen);
        assert_eq!((gs.unmarks, gs.ends), (1, 1));
    }

    /// The transparency walk reads the list with the choice: a broken comment that is not drawn
    /// hides no sign of the widget after it.
    #[test]
    fn walk_passes_a_broken_comment() {
        let doc = page("", ("/Rect 5", ""), "/CA 0.5");
        let page = doc.page(1).expect("page 1").expect("page 1");
        let found = |choice| {
            compositor::signs(&doc, &page, choice, false, &Limits::default())
                .expect("within the limits")
                .found
        };
        assert!(found(AnnotationChoice::WithoutMarkup));
        assert!(!found(AnnotationChoice::Print), "the list is refused");
    }
}
