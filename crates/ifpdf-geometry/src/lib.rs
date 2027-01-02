//! The painted geometry of a PDF page, without drawing: the paths painted in one ink, the edges of
//! what is painted in a region of the page, and the raw tree of the page's `/PieceInfo` (ISO
//! 32000-2, 14.5). Every point is in the page's default user space, in points (ISO 32000-2,
//! 8.3.2.3): the space of `/MediaBox`, before `/UserUnit` and `/Rotate`.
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

mod boolean;
mod clip;
mod cost;
mod cut;
mod edges;
mod extent;
mod flat;
#[doc(hidden)]
pub mod follow;
mod index;
mod ink;
mod marked;
mod markup;
mod merge;
mod oc;
#[doc(hidden)]
pub mod paints;
mod piece;
mod region;
#[doc(hidden)]
pub mod shown;
mod store;
mod walk;

use std::fmt;
use std::sync::Arc;

use ifpdf_content::{Feature, Interpreter, Outcome};
use ifpdf_model::{Document, LayerChoiceError, Page};

pub use ifpdf_model::{AnnotationChoice, LayerChoice, Warning};

#[doc(hidden)]
pub use extent::{Extent, ExtentQuery};
pub use markup::{MarkupArea, markup_on_screen};

use store::Stored;

/// What [`PageGeometry::new`] walks.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    /// Whose appearances are walked, as `ifpdf_render::Options::annotations`.
    /// [`AnnotationChoice::Print`].
    pub annotations: AnnotationChoice,
    /// The layers [`Object::visible`] follows. Every optional content is walked, whatever its state.
    pub layers: LayerChoice,
    pub limits: Limits,
    /// The cancel flag: once set, the call returns [`Error::Cancelled`].
    pub cancel: ifpdf_host::Cancel,
    /// The marked content in effect at each object ([`Object::marked`], [`PageGeometry::marked`]).
    /// `false`: nothing is kept and the walk does what it does without it.
    pub marked: bool,
    /// The paints of the page left out, by name ([`ifpdf_content::PaintName`]): empty by default. An
    /// explicit choice of the caller, the one it gives `ifpdf_render::Options::left_out`, so that an
    /// object hidden on the screen is no object here. The names are of the page walked; one that
    /// names no paint of it does nothing. A paint left out gives no [`Object`], a `Do` none of all
    /// it draws; the clip, the text position and the graphics state go on as they would.
    ///
    /// The indices are those of the objects that are left: with another set an index names another
    /// object. [`markup_on_screen`] does not read the set.
    pub left_out: ifpdf_content::PaintNames,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            annotations: AnnotationChoice::Print,
            layers: LayerChoice::default(),
            limits: Limits::default(),
            cancel: ifpdf_host::Cancel::new(),
            marked: false,
            left_out: ifpdf_content::PaintNames::default(),
        }
    }
}

/// The limits of the walk and of the queries, inclusive.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    /// The limits of the content interpreter, as `ifpdf_render::Options::content`. Its `items`
    /// bounds the elements of the optional content dictionaries the walk reads too, in a count of
    /// its own.
    pub content: ifpdf_content::Limits,
    /// The painted objects of a page, 2^22.
    pub objects: u32,
    /// The points a prepared page stores, 2^24: the control points of paths, clips and glyph
    /// outlines, and the entries of the interned ink and optional content lists. An ink of a list
    /// counts 1, and 1 more for each 16 bytes of its name. The name of an optional content group
    /// counts 1 for each 16 bytes, once for the group; a dash array of eight numbers or more that a
    /// stroke uses counts 1 for each eight, once for each time `d` sets it. In a count of its own, up
    /// to the same number: the inks and the links to other cells that are read to unite the inks of
    /// coloured pattern cells, and 1 for each cell read.
    pub points: u64,
    /// The points flattening makes for one [`PageGeometry::ink`] call or one hit of
    /// [`PageGeometry::edges`], 2^25, and the spans a clip cuts their lines into: each span of a
    /// segment past its first counts 1.
    pub flattened: u64,
    /// What a page keeps under [`Options::marked`].
    pub marked: MarkedLimits,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            content: ifpdf_content::Limits::default(),
            objects: 1 << 22,
            points: 1 << 24,
            flattened: 1 << 25,
            marked: MarkedLimits::default(),
        }
    }
}

/// What a page keeps under [`Options::marked`], inclusive. A tree that does not fit a bound is
/// [`Node::Cut`] where it is hit, with one `geometry.tree_cut` warning per bound and page.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MarkedLimits {
    /// Distinct levels of the page ([`PageGeometry::marked`]), 2^22; past it the page gives
    /// `geometry.limit`.
    pub levels: u32,
    /// Nodes of one property list's tree, 4 096.
    pub tree_nodes: usize,
    /// Nodes of all the page's trees, 2^20.
    pub nodes: usize,
    /// Bytes of the names and strings of all the page's trees, dictionary keys included, 2^24.
    pub bytes: usize,
    /// Levels of one tree, 64: a container or a followed reference is a level. At most 256 are
    /// walked: a larger value is taken as 256.
    pub depth: usize,
}

impl Default for MarkedLimits {
    fn default() -> MarkedLimits {
        MarkedLimits {
            levels: 1 << 22,
            tree_nodes: 4096,
            nodes: 1 << 20,
            bytes: 1 << 24,
            depth: 64,
        }
    }
}

/// An open `BMC` or `BDC` (ISO 32000-2 §14.6) some object is painted under
/// ([`PageGeometry::marked`]).
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Marked {
    /// The level this one is nested in, an index into [`PageGeometry::marked`]; `None`: the
    /// outermost.
    pub below: Option<u32>,
    /// The tag's bytes as written (`#xx` decoded); `None`: not a name (opened under the gs
    /// reading). Shared by bytes across the page's levels.
    pub tag: Option<Arc<[u8]>>,
    pub properties: Properties,
}

/// The property list of a [`Marked`] level (ISO 32000-2 §14.6.2), as a raw tree: keys in byte
/// order, a reference followed at its first occurrence in the tree and [`Node::Seen`] later, a
/// stream given by its dictionary only. One tree per property identity, shared by the levels.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum Properties {
    /// `BMC`.
    Absent,
    /// `BDC` with an inline operand, as written: a dictionary; under the gs reading also an
    /// array, a number or a string.
    Inline(Arc<Node>),
    /// `BDC` with a name: the entry the interpreter's search finds in `/Properties` of the
    /// resources of the content stream where the `BDC` stands: a form's own resources (the
    /// page's when the form has none, as the content run inherits them), the page's on the page,
    /// an annotation appearance's own. It is the search `BDC /OC` makes, so a name inside a form
    /// resolves as the run resolves it. The entry is as stored: a reference is [`Node::Object`].
    /// `None`: not found or not read (a `pdf.content` warning). `name` is shared by bytes across
    /// levels, as [`Marked::tag`] is.
    Named {
        name: Arc<[u8]>,
        entry: Option<Arc<Node>>,
    },
}

/// A painted object of a page ([`PageGeometry::objects`]).
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Object {
    /// The paint order: the position in [`PageGeometry::objects`].
    pub index: u32,
    pub kind: Kind,
    /// What the fill paints; `None`: not filled.
    pub fill: Option<Paint>,
    /// What the stroke paints; `None`: not stroked.
    pub stroke: Option<Paint>,
    /// The optional content memberships in effect, outermost first: one shared list per distinct
    /// list of the page.
    pub oc: Arc<[OcEntry]>,
    /// Shown under [`Options::layers`]: every entry of `oc` is visible.
    pub visible: bool,
    /// Painted by a glyph procedure of a Type 3 font.
    pub in_glyph: bool,
    /// The box of the object in default user space, `[x0, y0, x1, y1]`, the clip applied: what a
    /// region must meet to hold an edge of it. Empty (`x0 > x1`) when the clip leaves nothing.
    pub bounds: [f64; 4],
    /// The innermost marked-content level in effect where the object is painted, an index into
    /// [`PageGeometry::marked`]; `None`: no level is open, or [`Options::marked`] is off.
    pub marked: Option<u32>,
}

/// The kind of a painted object.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    /// A path filled, stroked or both.
    Path,
    /// The glyphs of one text show (`Tj`, `TJ`, `'`, `"`), filled, stroked or both.
    Text,
    Image,
    /// An image mask (`/ImageMask true`): the fill colour through the mask.
    ImageMask,
    /// `sh` (ISO 32000-2, 8.7.4.2).
    Shading,
    /// A form XObject at an executed `Do`: its `/BBox`; its content gives objects of its own.
    Form,
}

/// What a part (fill or stroke) of an object paints.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Paint {
    /// The inks, in the order of the colour space's components; one shared list per distinct list.
    pub inks: Arc<[Ink]>,
    /// The colour is converted to the process inks (RGB, Lab, ICC-based and others), not painted
    /// in inks of its own.
    pub converted: bool,
    /// A pattern paints the part.
    pub pattern: Option<PatternKind>,
}

/// An ink of a paint.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Ink {
    /// The colourant name, `#xx` decoded; process inks as `Cyan`, `Magenta`, `Yellow`, `Black`.
    pub name: Vec<u8>,
    /// The tint, 0 to 1; `None`: it varies (an image, a shading, a pattern).
    pub tint: Option<f32>,
}

/// The kind of a pattern that paints a part.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PatternKind {
    /// A tiling pattern of `/PaintType 2`: the colour is given with the pattern.
    Uncoloured,
    /// A tiling pattern of `/PaintType 1`: the cell's paints give the inks.
    Coloured,
    Shading,
}

/// An optional content membership of an object (ISO 32000-2, 8.11.2).
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum OcEntry {
    /// An optional content group: its object (`[0, 0]` for a direct dictionary) and `/Name`.
    Group { object: [u32; 2], name: Arc<str> },
    /// An optional content membership dictionary: its object (`None` for a direct one) and the
    /// groups of its visibility expression (8.11.2.2), without one those of its `/OCGs`, as
    /// [`ifpdf_model::Layers::members`] names them (`[0, 0]` and an empty name for a direct
    /// dictionary).
    Membership {
        object: Option<[u32; 2]>,
        groups: Vec<([u32; 2], Arc<str>)>,
    },
}

/// Why a call gives no answer.
#[non_exhaustive]
#[derive(Debug)]
pub enum Error {
    /// `geometry.cancelled`.
    Cancelled,
    /// `geometry.limit`: nothing of the answer is returned.
    Limit { what: String, need: u64, limit: u64 },
    /// `geometry.options`: an option out of its range, or a layer of [`LayerChoice::States`] or
    /// [`LayerChoice::Configuration`] not in the catalog `/OCGs`.
    Options(String),
    /// The code of the document model (`pdf.*`).
    Pdf(ifpdf_model::Error),
}

impl Error {
    pub fn code(&self) -> &'static str {
        match self {
            Error::Cancelled => "geometry.cancelled",
            Error::Limit { .. } => "geometry.limit",
            Error::Options(_) => "geometry.options",
            Error::Pdf(error) => error.kind.code(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Cancelled => f.write_str("the geometry call is cancelled"),
            Error::Limit { what, need, limit } => {
                write!(f, "{what}: {need} needed, the limit is {limit}")
            }
            Error::Options(text) => f.write_str(text),
            Error::Pdf(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for Error {}

impl From<ifpdf_model::Error> for Error {
    fn from(error: ifpdf_model::Error) -> Error {
        Error::Pdf(error)
    }
}

/// A polyline in default user space, in points.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Ring {
    pub points: Vec<[f64; 2]>,
    /// The last point joins the first (which is not repeated).
    pub closed: bool,
}

/// An area: an outer ring (counter-clockwise) and its holes (clockwise), every ring closed.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    pub outer: Ring,
    pub holes: Vec<Ring>,
}

/// The paths painted in one ink ([`PageGeometry::ink`]).
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct InkPaths {
    /// The paths whose fill or stroke reaches the ink, in paint order.
    pub paths: Vec<InkPath>,
    /// The other objects that reach the ink, in paint order: text, images, image masks, shadings,
    /// pattern fills, the paints of Type 3 glyphs; their kind, bounds and groups are on their
    /// [`Object`].
    pub apart: Vec<Apart>,
    /// The tolerance the curves were flattened to, in points: the one asked, or the page's floor.
    pub tolerance: f64,
    /// `geometry.tolerance`: the tolerance was raised, or a curve was flattened coarser.
    pub warnings: Vec<Warning>,
}

/// A path that paints the ink.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct InkPath {
    /// Its index in [`PageGeometry::objects`].
    pub object: u32,
    /// The fill area within the clip, when the fill reaches the ink.
    pub area: Vec<Shape>,
    /// The stroke's path within the clip, when the stroke reaches the ink: a closed subpath kept
    /// whole is a closed ring, the parts of a cut one are open.
    pub lines: Vec<Ring>,
}

/// An object other than a path that reaches the ink.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Apart {
    /// Its index in [`PageGeometry::objects`].
    pub object: u32,
}

/// The units of work of an [`PageGeometry::edges`] query per ms on the reference machine, release
/// build: one unit is about 10 ns of query work. A caller who needs an answer within `ms`
/// milliseconds of that machine sets [`Query::budget`] to `Some(ms * WORK_PER_MS)`.
///
/// Units are counts, never a clock: the same page and query give the same work on any machine.
/// Every kind of work is charged by its own size with its own weight: an index candidate, a path
/// point fed in, a flattening step and a point that costs no step, the input vertices of each
/// polygon operation (a normalisation, an intersection with the clip area, a union of glyphs or
/// stroke pieces), the pairs of edges its crossing count tests and its crossings, its output
/// vertices, the stroker's piece edges (a thin stroke's segments), the chords of the curves of a
/// dashed stroke as an outline, the points it makes to look for how finely the curves of an outline are split (past a free part of 65 536), the contour items of
/// its marks,
/// the edge test of a stroke as a path against a clip area, the sweep of a segment that a clip area
/// cuts into more than eight spans (past the free part of [`Query::budget`]), the numbers of a dash
/// array of eight or more, 1 for each eight at each use, the points compared to find a ring left
/// whole among the object's own subpaths, and a bounds hit.
///
/// Measured on 21 production pages (page 1 each) and on synthetic pages, by processor time, the
/// largest of three runs: units per ms over the pages, the largest over the smallest, rows of 1 ms
/// or more: the whole page 2.05x (stroked paths as paths 2.17x); 100 circles of radius 8.5 pt
/// 2.22x; strips of 48 x 14 px at 50 ppi 1.68x (turned 24°: 1.88x), at 150 ppi 1.81x (1.62x), at
/// 600 ppi 1.92x (1.84x); all of them pooled 2.57x, their median about 80 000 units per ms on a
/// loaded machine. Tiles of 1/64 of the page at a budget of `8 * WORK_PER_MS`: the slowest 18.9 ms.
/// Self-crossing stars and pages of meeting boxes run about 100 000 to 220 000 units per ms.
pub const WORK_PER_MS: u64 = 100_000;

/// The work of an [`PageGeometry::edges`] query after which it gives up ([`Query::budget`]), in
/// the units of [`WORK_PER_MS`]: 2^21, about 20 ms of reference-machine work. It is at least twice
/// the largest work of 1 000 small queries on a dense page, rounded up to a power of two (2^20),
/// and over the work of a whole page of 400 parallel stripes whose boxes meet (1 157 761), so that
/// query finishes.
pub const DEFAULT_BUDGET: u64 = 1 << 21;

/// What [`PageGeometry::edges`] asks.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Query {
    /// [`Region::Page`] by default.
    pub region: Region,
    /// The flattening tolerance in points; 0.1 by default.
    pub tolerance: f64,
    /// [`StrokeAs::Outline`] by default.
    pub strokes: StrokeAs,
    /// The parts asked for; all of them by default. A part left out is not computed: it gives no
    /// [`Hit`] and no work, and changes no hit of the others.
    pub parts: Parts,
    /// The objects asked for, by their numbers in [`PageGeometry::objects`] ([`Object::index`]);
    /// `None`, the default: every object. The hits come in paint order, each object's once, whatever
    /// the order and the repeats of the list. An object left out is not computed: it gives no
    /// [`Hit`] and no work, and changes no hit of the others. An object of the list outside the
    /// region gives no hit. A number the page does not have is [`Error::Options`], before any hit;
    /// an empty list asks nothing and takes no work. A clip is computed once a query, at the first
    /// object that needs it, so the work of the objects left can hold a clip that an object left out
    /// would have paid for; no hit depends on that.
    pub objects: Option<Vec<usize>>,
    /// The work, in the units of [`WORK_PER_MS`], within which the query runs or gives up
    /// ([`Answer::GaveUp`]). A charge is made before the work it pays for where its size is known
    /// (candidates, paths fed in, flattening steps, a polygon operation's input with its crossing
    /// count, bounds, edge tests); the stroker and the flattening of a hit stop at the budget left;
    /// outputs, stroke marks and the points compared to find unchanged subpaths are charged as they
    /// come, after. Stroke pieces that cross more often than they have edges are united in groups,
    /// each an operation charged before it runs. The dash array of a stroke is charged before it is
    /// read, by its length, and the chords of the curves of a dashed stroke as an outline before
    /// they are gone over. A segment that a clip area cuts into more than eight spans is swept: the
    /// sweep is charged before it runs, and the first 65 536 units of the sweeps of a query are
    /// free: they are not in its work. A charge that would pass the budget is not made:
    /// the query gives up there, so its work never passes the budget, and a budget the query does
    /// not reach changes no hit, no edge and no work. `None`: no bound but the limits.
    /// [`DEFAULT_BUDGET`] by default.
    pub budget: Option<u64>,
    /// The cancel flag, polled at the charges every 4 096 work units: once set,
    /// [`Error::Cancelled`]. An operation runs whole between two polls, so the latency is the
    /// longest single operation: under a budget, what its charge let run. With none it is the one
    /// union of a long stroke whose pieces cross less often than they have edges: about 10 s for
    /// 13 804 points of long curves at a tolerance of 0.005 pt. Pieces that cross more often are
    /// united in groups, and the wait grows with the outline that results: about 0.2 s for 13 804
    /// points of a stroke that overlaps itself, about 0.9 s for 3 000 long lines that all cross.
    pub cancel: ifpdf_host::Cancel,
}

impl Default for Query {
    fn default() -> Query {
        Query {
            region: Region::Page,
            tolerance: 0.1,
            strokes: StrokeAs::Outline,
            parts: Parts::default(),
            objects: None,
            budget: Some(DEFAULT_BUDGET),
            cancel: ifpdf_host::Cancel::new(),
        }
    }
}

/// The region of a query, in default user space.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Region {
    /// The closed disc of `radius` points around `center`.
    Circle { center: [f64; 2], radius: f64 },
    /// `[x0, y0, x1, y1]`, half-open: `x0 <= x < x1`, `y0 <= y < y1`, so an edge on the line two
    /// tiles share belongs to one of them.
    Rect([f64; 4]),
    /// The whole page: `/MediaBox` grown by its larger side on each side.
    Page,
}

/// How a stroke gives its edges.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum StrokeAs {
    /// The boundary of the painted stroke: width, joins, caps and dashes as the renderer paints
    /// them.
    #[default]
    Outline,
    /// The centre line: the path itself.
    Path,
}

/// The edges of one part of one object within the region ([`PageGeometry::edges`]).
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Hit<'a> {
    pub object: &'a Object,
    pub part: Part,
    pub edges: Vec<Edge>,
    /// The tolerance of the edges in points: the query's, or a coarser one of the stroke's own: of a
    /// large stroke, and of one whose ends on a curve go farther.
    pub tolerance: f64,
}

/// Which parts of the objects an [`PageGeometry::edges`] query gives ([`Query::parts`]); all of
/// them by default.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Parts {
    /// [`Part::Fill`]. Its area is a polygon operation over all contours of the fill, so a caller
    /// who needs only strokes saves most of the time on a page of large fills.
    pub fill: bool,
    /// [`Part::Stroke`].
    pub stroke: bool,
    /// [`Part::Bounds`].
    pub bounds: bool,
}

impl Default for Parts {
    fn default() -> Parts {
        Parts {
            fill: true,
            stroke: true,
            bounds: true,
        }
    }
}

/// The part of an object a [`Hit`] gives.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Part {
    /// The boundary of the fill area (text: of its glyphs' union).
    Fill,
    /// The stroke's outline or path ([`StrokeAs`]).
    Stroke,
    /// Images, shadings and forms: their clipped bounds.
    Bounds,
}

/// An edge in default user space, in points.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum Edge {
    /// A polyline; `closed`: a ring the region left whole.
    Line { points: Vec<[f64; 2]>, closed: bool },
    /// A subpath of the object's own, unchanged by the clip, the fill rule and the region: its
    /// cubics (a line as the cubic with control points at its thirds) from `start`.
    Curves {
        start: [f64; 2],
        segments: Vec<[[f64; 2]; 3]>,
        closed: bool,
    },
    /// The centre line of a stroke too thin to have an outline at the tolerance (width 0, or
    /// reaching at most half the tolerance from its path): the stroke lies within half the
    /// tolerance of it. Or a dash of length 0 with butt ends (ISO 32000-2, 8.5.3.2): the line
    /// across the path, as long as the stroke is wide, without area; two points.
    Hairline { points: Vec<[f64; 2]> },
}

/// How an [`PageGeometry::edges`] query ended, its work and its warnings (`geometry.tolerance`).
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    /// Every hit was given.
    Done { work: u64, warnings: Vec<Warning> },
    /// A charge would have passed [`Query::budget`]: it was not made and the query stopped there;
    /// `work` is at most the budget and the hits given are incomplete.
    GaveUp { work: u64, warnings: Vec<Warning> },
    /// The sink answered [`Flow::Stop`].
    Stopped { work: u64, warnings: Vec<Warning> },
}

impl Answer {
    /// The work of the query in the units of [`WORK_PER_MS`]: the sum of its charges, at most
    /// [`Query::budget`].
    pub fn work(&self) -> u64 {
        match self {
            Answer::Done { work, .. }
            | Answer::GaveUp { work, .. }
            | Answer::Stopped { work, .. } => *work,
        }
    }

    /// The warnings of the query.
    pub fn warnings(&self) -> &[Warning] {
        match self {
            Answer::Done { warnings, .. }
            | Answer::GaveUp { warnings, .. }
            | Answer::Stopped { warnings, .. } => warnings,
        }
    }
}

/// What the sink of [`PageGeometry::edges`] answers.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Flow {
    Continue,
    /// End the query: [`Answer::Stopped`].
    Stop,
}

/// What [`piece_info`] reads.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct TreeOptions {
    /// The tolerance the curves of forms are flattened to, in points; 0.1.
    pub tolerance: f64,
    pub limits: TreeLimits,
    /// The cancel flag: once set, the call returns [`Error::Cancelled`].
    pub cancel: ifpdf_host::Cancel,
}

impl Default for TreeOptions {
    fn default() -> TreeOptions {
        TreeOptions {
            tolerance: 0.1,
            limits: TreeLimits::default(),
            cancel: ifpdf_host::Cancel::new(),
        }
    }
}

/// The bounds of [`piece_info`], inclusive; the node where one is hit is [`Node::Cut`], with one
/// `geometry.tree_cut` warning naming it.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TreeLimits {
    /// Nodes of the tree, 65 536.
    pub nodes: usize,
    /// Bytes of the names and strings of the tree, 4 MiB.
    pub bytes: usize,
    /// Levels of the tree, 64: a container or a followed reference is a level. At most 256 are
    /// walked: a larger value is taken as 256.
    pub depth: usize,
    /// Bytes of one stream's decoded data, 16 MiB; over it the data is `None`, with a
    /// `geometry.stream` warning.
    pub stream: usize,
    /// Bytes of decoded data of the call, 64 MiB: the bytes that came out of each stream, and the
    /// work of a decode that gave less: a large middle of a filter chain, a failure, a stream over
    /// `stream`, one that ends in an image filter. The object that holds the `/XObject` dictionary of
    /// a form counts too, once, if it has more than 1 024 items or its names and strings take more
    /// than 64 KiB: 64 bytes for each item, and those of its names and strings. Past the bound the
    /// forms it names are left out.
    pub data: usize,
    /// Walks of forms of the call, 1 024: each form walked, a form invoked again included.
    pub forms: usize,
    /// Operators of forms walked by the call, 2^24, a form walked again included. The operators
    /// a form's walk keeps are charged to `data` by their size.
    pub operators: u64,
    /// Flattened points of the call, 2^24; each path of a form and each of its rings count one
    /// more.
    pub points: u64,
}

impl Default for TreeLimits {
    fn default() -> TreeLimits {
        TreeLimits {
            nodes: 65_536,
            bytes: 4 << 20,
            depth: 64,
            stream: 16 << 20,
            data: 64 << 20,
            forms: 1024,
            operators: 1 << 24,
            points: 1 << 24,
        }
    }
}

/// The raw tree of a page's `/PieceInfo` ([`piece_info`]).
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct PieceInfo {
    /// `None`: the page has no `/PieceInfo`.
    pub tree: Option<Node>,
    pub warnings: Vec<Warning>,
}

/// A node of a raw tree: an object as stored.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Null,
    Bool(bool),
    Int(i64),
    Real(f64),
    /// A name, `#xx` decoded.
    Name(Vec<u8>),
    String(Vec<u8>),
    Array(Vec<Node>),
    /// A dictionary, keys in byte order.
    Dict(Vec<(Vec<u8>, Node)>),
    /// A stream: its dictionary, its decoded data (`None`: not decodable, or over
    /// [`TreeLimits::stream`]), and for a Form XObject its paths.
    Stream {
        dict: Vec<(Vec<u8>, Node)>,
        data: Option<Vec<u8>>,
        form: Option<FormPaths>,
    },
    /// A reference followed, at its first occurrence: `[number, generation]` and the object.
    Object {
        id: [u32; 2],
        node: Box<Node>,
    },
    /// A later occurrence of a reference, a cycle included.
    Seen([u32; 2]),
    /// A bound was hit here, or the object could not be read.
    Cut,
}

/// The paths of a Form XObject as if it were painted with the identity CTM in default user space:
/// its space through its `/Matrix`, nested forms through theirs; no clip and no fill rule applied.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct FormPaths {
    /// The form's `/Matrix`.
    pub matrix: [f64; 6],
    /// The form's `/BBox`, normalised; given, not applied.
    pub bbox: Option<[f64; 4]>,
    /// The paths in the order they are painted, unpainted ones (`n`) included.
    pub paths: Vec<FormPath>,
}

/// A path of a form: how it is painted and its subpaths, curves flattened; a closed subpath is a
/// closed ring, a lone point is dropped.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct FormPath {
    pub op: PathOp,
    pub subpaths: Vec<Ring>,
}

/// How a path is painted (ISO 32000-2, 8.5.3 and 8.5.4).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PathOp {
    /// The painting operator as written: `n`, `f`, `F`, `f*`, `S`, `s`, `B`, `B*`, `b` or `b*`.
    pub operator: &'static [u8],
    /// `W` or `W*` before it; `None`: the path does not clip.
    pub clip: Option<&'static [u8]>,
}

/// Item 2: the raw tree of `page`'s own `/PieceInfo` (ISO 32000-2, 14.5) as stored, walked in a
/// fixed order (dictionary keys in byte order). A reference is followed at its first occurrence
/// ([`Node::Object`]); every later one, a cycle included, is [`Node::Seen`]; a missing object is
/// [`Node::Null`]. A stream gives its dictionary and its decoded data; a Form XObject also its
/// paths ([`FormPaths`]). The engine interprets no key of the tree: an application's private data
/// is the caller's to read.
///
/// Bounded by [`TreeLimits`]: a hit cuts the tree there ([`Node::Cut`], one `geometry.tree_cut`
/// warning per bound) and the call still returns. A tolerance that is not finite or not above 0
/// is [`Error::Options`]; the cancel flag gives [`Error::Cancelled`].
///
/// ```no_run
/// use ifpdf_geometry::{Node, TreeOptions, piece_info};
/// use ifpdf_model::{Bytes, Document, Limits};
///
/// fn main() -> Result<(), Box<dyn std::error::Error>> {
///     let bytes = std::fs::read("input.pdf")?;
///     let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
///     let page = doc.page(1).ok_or("no page 1")??;
///     let found = piece_info(&doc, &page, &TreeOptions::default())?;
///     // The applications' data dictionaries, by name.
///     if let Some(Node::Dict(entries)) = &found.tree {
///         for (name, _) in entries {
///             println!("{}", String::from_utf8_lossy(name));
///         }
///     }
///     for warning in &found.warnings {
///         eprintln!("Warning: {}: {}", warning.code, warning.text);
///     }
///     Ok(())
/// }
/// ```
pub fn piece_info(
    doc: &Document,
    page: &Page<'_>,
    options: &TreeOptions,
) -> Result<PieceInfo, Error> {
    piece::piece_info(doc, page, options)
}

/// The raw tree of the `/PieceInfo` of the Form XObject `form` (`[number, generation]`; ISO
/// 32000-2, 14.5: a form dictionary may hold one, as a page's), as [`piece_info`] gives a page's:
/// the same walk, the same [`TreeLimits`] per call, cancel and warnings. `tree` is `None` when the
/// stream dictionary has no `/PieceInfo`. An object that is missing or is not a stream, or a
/// generation above 65535, is [`Error::Options`]; `/Subtype` is not checked.
///
/// ```no_run
/// use ifpdf_geometry::{Node, TreeOptions, form_piece_info};
/// use ifpdf_model::{Bytes, Document, Limits};
///
/// fn main() -> Result<(), Box<dyn std::error::Error>> {
///     let bytes = std::fs::read("input.pdf")?;
///     let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
///     // A form `ifpdf_info::FormData` lists with `piece_info: true`.
///     let found = form_piece_info(&doc, [12, 0], &TreeOptions::default())?;
///     if let Some(Node::Dict(entries)) = &found.tree {
///         for (name, _) in entries {
///             println!("{}", String::from_utf8_lossy(name));
///         }
///     }
///     for warning in &found.warnings {
///         eprintln!("Warning: {}: {}", warning.code, warning.text);
///     }
///     Ok(())
/// }
/// ```
pub fn form_piece_info(
    doc: &Document,
    form: [u32; 2],
    options: &TreeOptions,
) -> Result<PieceInfo, Error> {
    piece::form_piece_info(doc, form, options)
}

/// The painted geometry of one page: one walk of its content ([`PageGeometry::new`]) that the
/// queries share. It owns its data: it may be kept, moved and queried from several threads.
#[derive(Debug)]
pub struct PageGeometry {
    objects: Vec<Object>,
    stored: Vec<Stored>,
    /// The clip nodes by id (D7).
    clips: Vec<clip::Node>,
    /// The glyph outlines, once per (font, code).
    outlines: Vec<store::GlyphOutline>,
    warnings: Vec<Warning>,
    /// `/MediaBox` as `[x0, y0, x1, y1]`.
    media: [f64; 4],
    limits: Limits,
    /// The objects by their bounds (D19).
    index: index::Grid,
    /// The distinct marked-content levels.
    marked: Vec<Marked>,
    /// The plain colours of the paints ([`PageGeometry::for_extent`]), by the index in `store::Stored`.
    colours: Vec<paints::Colour>,
}

impl PageGeometry {
    /// Walks `page` once: every object a print of the page paints, optional content that is off
    /// included (its [`Object::visible`] is `false`), the annotation appearances when
    /// `options.annotations`. Soft mask groups paint nothing; the paints of a tiling pattern cell
    /// give the inks of the pattern, not objects. Text in the rendering modes 3 and 7 is not
    /// rendered (ISO 32000-2, 9.3.6) and gives no object, in a Type 3 font no more than in another:
    /// its glyph procedures are not walked. Broken content for which a render refuses the page gives
    /// a `geometry.content` warning at its place, not an error.
    ///
    /// Runs on the calling thread; the cost is close to one pass over the page content and the
    /// glyph outlines of its text.
    ///
    /// ```no_run
    /// use ifpdf_geometry::{Answer, Flow, Hit, Options, PageGeometry, Query, Region};
    /// use ifpdf_host::Cancel;
    /// use ifpdf_model::{Bytes, Document, Limits};
    ///
    /// fn main() -> Result<(), Box<dyn std::error::Error>> {
    ///     let bytes = std::fs::read("input.pdf")?;
    ///     let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
    ///     let page = doc.page(1).ok_or("no page 1")??;
    ///     let geometry = PageGeometry::new(&doc, &page, &Options::default())?;
    ///
    ///     // The paths painted in the spot ink `X`, curves within 0.05 pt.
    ///     let found = geometry.ink(b"X", 0.05, &Cancel::new())?;
    ///     for path in &found.paths {
    ///         let object = &geometry.objects()[path.object as usize];
    ///         println!(
    ///             "object {}: {} areas, {} lines, shown: {}",
    ///             path.object,
    ///             path.area.len(),
    ///             path.lines.len(),
    ///             object.visible
    ///         );
    ///     }
    ///
    ///     // The edges within 3 mm of a point, given object by object.
    ///     let mut query = Query::default();
    ///     query.region = Region::Circle { center: [100.0, 200.0], radius: 8.5 };
    ///     let answer = geometry.edges(&query, &mut |hit: Hit<'_>| {
    ///         println!("object {} {:?}: {} edges", hit.object.index, hit.part, hit.edges.len());
    ///         Flow::Continue
    ///     })?;
    ///     if let Answer::GaveUp { .. } = answer {
    ///         println!("gave up after {} work", answer.work());
    ///     }
    ///     Ok(())
    /// }
    /// ```
    pub fn new(doc: &Document, page: &Page<'_>, options: &Options) -> Result<PageGeometry, Error> {
        PageGeometry::walked(doc, page, options, false)
    }

    /// [`PageGeometry::new`] with what [`PageGeometry::extent`] needs besides: the plain colours of
    /// the paints are kept.
    #[doc(hidden)]
    pub fn for_extent(
        doc: &Document,
        page: &Page<'_>,
        options: &Options,
    ) -> Result<PageGeometry, Error> {
        PageGeometry::walked(doc, page, options, true)
    }

    fn walked(
        doc: &Document,
        page: &Page<'_>,
        options: &Options,
        extent: bool,
    ) -> Result<PageGeometry, Error> {
        let found = prepare(doc, page, options, extent);
        if options.cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        found
    }

    /// Every painted object, in paint order (index = position).
    pub fn objects(&self) -> &[Object] {
        &self.objects
    }

    /// The warnings of the page content and of the walk.
    pub fn warnings(&self) -> &[Warning] {
        &self.warnings
    }

    /// The distinct marked-content levels some object is painted under in the walk, in the order
    /// the walk first paints under them; empty with [`Options::marked`] off. A level is its tag,
    /// its property list and the level below it: a form placed twice under one stack gives its
    /// objects the same levels. The stack is the content run's, one per page as gs keeps it: a
    /// form's `EMC` closes a level of its caller, and a level a stream leaves open stays open
    /// after it, except that of a tiling pattern cell or of a `d1` glyph: it ends with its stream
    /// (ISO 32000-2, 14.6.1). A level only the objects of a `Watermark` with `/FixedPrint` were painted under
    /// can stay with no object, as those objects are left out of [`objects`](Self::objects).
    pub fn marked(&self) -> &[Marked] {
        &self.marked
    }

    /// The levels of `level` and below it, innermost first; empty for `None`.
    ///
    /// ```no_run
    /// # fn run(doc: &ifpdf_model::Document, page: &ifpdf_model::Page<'_>)
    /// #     -> Result<(), ifpdf_geometry::Error> {
    /// use ifpdf_geometry::{Options, PageGeometry};
    ///
    /// // `Options` is `#[non_exhaustive]`: no struct expression outside the crate.
    /// let mut options = Options::default();
    /// options.marked = true;
    /// let geometry = PageGeometry::new(doc, page, &options)?;
    /// let cancel = ifpdf_host::Cancel::new();
    /// for path in geometry.ink(b"Cut", 0.05, &cancel)?.paths {
    ///     let object = &geometry.objects()[path.object as usize];
    ///     for level in geometry.marked_stack(object.marked) {
    ///         // `level.tag`, `level.properties`: the caller's own reading of its tags.
    ///         let _ = (&level.tag, &level.properties);
    ///     }
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn marked_stack(&self, level: Option<u32>) -> impl Iterator<Item = &Marked> + '_ {
        let mut next = level;
        std::iter::from_fn(move || {
            let level = self.marked.get(usize::try_from(next?).ok()?)?;
            next = level.below;
            Some(level)
        })
    }
}

fn prepare(
    doc: &Document,
    page: &Page<'_>,
    options: &Options,
    extent: bool,
) -> Result<PageGeometry, Error> {
    let (layers, mut warnings) = match doc.chosen_layers(&options.layers) {
        Ok(found) => found,
        Err(LayerChoiceError::Pdf(error)) => {
            // As `ifpdf-info`: a refused `/OCProperties` reads as absent, with its warning.
            let warning = Warning {
                code: error.kind.code(),
                text: format!(
                    "/OCProperties is refused ({}): read as absent, all optional content visible",
                    error.message
                ),
                object: None,
                offset: None,
            };
            (doc.layers_absent(), vec![warning])
        }
        Err(unknown) => return Err(Error::Options(unknown.to_string())),
    };
    let limits = ifpdf_font::Limits::default();
    let library = ifpdf_font::Library::new(&limits.freetype).map_err(|e| unready(&e))?;
    let fonts = ifpdf_font::Fonts::new(doc, &library, &limits).map_err(|e| unready(&e))?;
    // D1: every optional content executes; visibility is the walker's (D3).
    let mut interpreter = Interpreter::with_layers(
        doc,
        doc.layers_ignored(),
        ifpdf_content::Options {
            limits: options.limits.content,
            annotations: options.annotations,
            ..ifpdf_content::Options::default()
        },
    );
    interpreter.set_gs_reading(true);
    interpreter.set_viewer_appearances(true);
    interpreter.set_cancel(options.cancel.clone());
    interpreter.set_marked_properties(options.marked);
    interpreter.set_left_out(options.left_out.clone());
    let media = page.media_box();
    let media = [media.left, media.bottom, media.right, media.top];
    let mut walk = walk::Walk::new(doc, fonts, layers, options, media);
    walk.extent = extent;
    let outcome = interpreter.run(page, &mut walk);
    if let Some(error) = walk.error.take() {
        return Err(error);
    }
    let outcome = outcome?;
    content_warnings(&outcome, &mut warnings);
    let fixed = outcome.features.contains(&Feature::AnnotationFixedPrint);
    let mut walked = walk.finish(fixed)?;
    warnings.append(&mut walked.warnings);
    let index = index::Grid::new(media, walked.objects.iter().map(|object| object.bounds));
    Ok(PageGeometry {
        index,
        objects: walked.objects,
        stored: walked.stored,
        clips: walked.clips,
        outlines: walked.outlines,
        warnings,
        media,
        limits: options.limits,
        marked: walked.marked,
        colours: walked.colours,
    })
}

/// The fonts of a page cannot be read at all.
fn unready(error: &dyn fmt::Display) -> Error {
    Error::Pdf(ifpdf_model::Error::new(
        ifpdf_model::ErrorKind::Unsupported,
        format!("page fonts: {error}"),
    ))
}

/// The warnings of the page content. A repair for which a render refuses the page becomes
/// `geometry.content`, as `ifpdf-text` makes it `text.content`.
fn content_warnings(outcome: &Outcome, warnings: &mut Vec<Warning>) {
    let refuses = outcome.features.contains(&Feature::GsRepair);
    let drawn = |text: &str| {
        outcome.drawn.iter().any(|base| {
            text.strip_prefix(base.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(" (more such cases"))
        })
    };
    for repair in &outcome.repairs {
        let mut warning = repair.clone();
        if refuses && warning.code == "pdf.gs_repair" && !drawn(&warning.text) {
            warning.code = "geometry.content";
        }
        warnings.push(warning);
    }
    warnings.extend_from_slice(&outcome.warnings);
    for (feature, text) in [
        (
            Feature::AnnotationFixedPrint,
            "Watermark with /FixedPrint: its appearance is left out, its place depends on the sheet of a print (ISO 32000-2 12.5.6.22)",
        ),
        (
            Feature::AnnotationNoRotate,
            "annotation with the NoRotate flag on a page with /Rotate: its appearance is left out, the engine does not place it (ISO 32000-2 12.5.3)",
        ),
        (
            Feature::AnnotationSynth,
            "annotation whose appearance the engine does not draw: left out (ISO 32000-2 12.5.5)",
        ),
    ] {
        if outcome.features.contains(&feature) {
            warnings.push(Warning {
                code: "geometry.content",
                text: text.to_owned(),
                object: None,
                offset: None,
            });
        }
    }
}

/// `Send + Sync + 'static`: a prepared page moves to and is shared between threads.
const _: fn() = || {
    fn shared<T: Send + Sync + 'static>() {}
    shared::<PageGeometry>();
};
