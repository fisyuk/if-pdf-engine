//! Rendering of a PDF page into plates by the rules of Ghostscript 10.08.0: fill, stroke and
//! clipping by paths, colour of all PDF spaces (conversion in `ifpdf-color`), spot colourants,
//! overprint and OPM, 8- and 16-bit plates equal to `tiffsep` and `psdcmyk16` of the reference.
//!
//!
//!
//! The page steps: the census (`Interpreter::inks`) and the list of unfinished work, a refusal
//! [`Error::NotReady`] before the planes are allocated if there is no 'draft'; the geometry
//! ([`geometry`]); the planes by the colourants of the census (C, M, Y, K, spot colourants in
//! order of registration, the common buffer of free places) and the estimate of their memory; a
//! run of the interpreter with a device sink; the CMYK equivalents of the plates; the gs
//! complaints and the unfinished colour conversion kinds are a refusal after the pass; the plates.
//! A plane is allocated at the first painting that writes a colourant into it; a plane not painted
//! at the output is zeros.
//!
//!
//!
//!
//! Text: FreeType 2.15.0 glyphs by the FAPI rules of gs: a bitmap at an integer origin or an
//! outline with the 'centre' fill, modes `Tr` 0, 3, 4, 7, text clipping, Type 3; non-embedded fonts
//! go by the own Liberation map (a substitution warning); a font refusal goes into the list of
//! unfinished work after the pass.
//!
//! Everything that grows with the file data is counted before allocation and bounded by [`Limits`],
//! [`ColorLimits`] and [`FontLimits`]; the work is in [`Spent`]. One input and one [`Options`]
//! give the same plate bytes. The types of `ifpdf-color`, `ifpdf-font` and `ifpdf-freetype` do not
//! leave the crate.
//!
//! # Examples
//!
//! ```no_run
//! use ifpdf_model::{Bytes, Document, Limits};
//! use ifpdf_render::{Options, render};
//!
//! let bytes = std::fs::read("input.pdf")?;
//! let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
//! let page = doc.page(1).ok_or("no page 1")??;
//! let rendered = render(&doc, &page, &Options::new(300))?;
//! println!("{} x {} pixels", rendered.plates.width, rendered.plates.height);
//! for plane in &rendered.plates.planes {
//!     println!("plate {:?}", plane.name);
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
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

mod ahead;
mod band;
mod census;
mod composes;
mod device;
mod geometry;
mod gs_compositor;
mod image;
mod kept;
#[cfg(test)]
mod kept_identity;
mod kept_key;
mod kept_record;
mod keys;
mod limits;
mod list;
mod live;
mod prepared;
mod shading;
mod spots;
// The tiling pattern lattice: the gs axis model; tiles on the device — `device/tiles.rs`.
//
mod tiling;

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;

use ifpdf_content::compositor::content_composes;
use ifpdf_content::{Feature, Interpreter};
use ifpdf_model::{BoxKind, Document, Name, Page, Read, Warning};

pub use census::{DRAFT_HINT, Missing, missing, missing_of};
/// The printing of the census for the printers of other crates.
#[doc(hidden)]
pub use census::{Entry, entries, list as missing_list, words as task_words};
pub use composes::Composes;
pub use device::{Gauge, GaugeFonts};
pub use geometry::{Geometry, GsMedia, Media, geometry};
#[doc(hidden)]
pub use geometry::{page_box, page_box_note};
/// The type of the field [`Options::color_gs`] and of the count [`Spent::color_gs_differs`].
/// Tests and stands of crates that do not have `ifpdf-color` among their dependencies
/// (`ifpdf-preview` through the common test module) call them from here.
pub use ifpdf_color::{
    COLOR_KINDS, CmykSource, ColorGs, ColorKind, IccCmyk, KeepBlack, KeepCmyk, KeepGray, KeepRgb,
    OutputDependence,
};
/// The wide RGB of the 16-bit composite, for `ifpdf-preview`.
#[doc(hidden)]
pub use ifpdf_color::{SpotNodes, wide};
/// The records of the objects a drawn page leaves out, draws with a repair or notes.
pub use ifpdf_model::{
    NOTE_REASONS, Omissions, Omitted, Painted, REASONS, REPAIR_REASONS, Repaired, RepairedSet,
    is_loss,
};
pub use kept::{KeptDocument, KeptStats};
pub use kept_record::{ImageRecord, ImageRecords, RecordKey, Rejected, records_identity};
pub use keys::{DeviceLink, DeviceLinkError, Keys, device_link};
pub use shading::SHADE_DEPTH;
/// The colours of a page's spot inks, for `ifpdf-preview`.
#[doc(hidden)]
pub use spots::spot_nodes;

/// The plate bit depth (decision of 2026-11-27: 8 bits by default, 16 by the ticket).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub enum Bits {
    #[default]
    Eight,
    /// 16-bit plates with [`Process::Cmyk`]; with [`Options::screen`] the screen input of a 1-bit
    /// device instead: with [`Process::Gray`] (`pbmraw`, `pngmono`) or [`Process::Cmyk`] (the
    /// `tiffsep1` plates). With `Process::Gray` it is valid only under `screen`.
    Sixteen,
}

/// The process space of the device (ISO 32000-2 §8.6.4.1, §10.2): `Cmyk` is the C, M, Y, K plates
/// and spot colourant plates; `Rgb` and `Gray` are the page buffer in the device space, additive,
/// without spot colourants, with the compositor on every page; the output is the planes `Red`,
/// `Green`, `Blue` or `Gray` (255 is white). The model of the profile `profiles.output` is the
/// same.
///
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub enum Process {
    #[default]
    Cmyk,
    Rgb,
    /// The gray device; [`Bits::Sixteen`] only with [`Options::screen`], the screen input of
    /// `pbmraw` and `pngmono`, not a 16-bit gray image.
    Gray,
}

/// The render limits of a page, inclusive. On a hit, [`Error::Limit`] with the estimate
/// and the limit, except [`Limits::cut_page_bytes`], which refuses nothing.
///
/// How far production pages at 600 ppi stay below: `image_work` 2.7 times, `work` 4.7, `pixels`
/// 9.5, `shade_pieces` 3,134; of the limits beside these, `operators` of [`Options::content`] 226
/// times and its `work` 235, `function_ops` of [`ColorLimits`] 29,238. A sheet of about 1,000 ×
/// 1,500 mm with ten plates or more is 1.8 times below `pixels`: raise that for larger ones.
///
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    /// The estimate of the render memory, bytes: the planes, the clip cache and the working
    /// structures of the fill. 4 GiB. It bounds the live memory of the engine, not the process
    /// RSS: in [`render_rows`] at a limit of at least the phase A ceilings and two rows, the peak
    /// of live bytes of the call (the passes, the joined copy of a pass, the compositor and its
    /// group stack, the fills) is at most this; below that only the counted budgets hold it.
    ///
    ///
    /// A page in memory ([`render`], [`render_measured`]) is refused before anything is allocated
    /// when its buffers do not fit. The `need` of that refusal is these buffers and nothing else:
    /// the plates or the compositor's page buffer that holds them, the mask of
    /// [`Options::smooth_mask`], the plates of a window. A page composed in another space than the
    /// device's, that of its page group or of a proof profile, has the buffer of that space and the
    /// output planes of its conversion in it. Such a page may be refused under a `memory` below its
    /// `need` only when it is converted, after its content is drawn. Images, fonts, colours and
    /// the caches come on top and are not known before the page is walked: at most the sum of
    /// `clip_cache`, `image_cache`, `image_bytes`, `codec_memory`, the `cache` and `memory` of the
    /// fonts and the `cache` of the colours. For a page without transparency groups and soft masks
    /// inside it, who raises `memory` gives `need` and that room.
    ///
    /// The rows of the transparency groups open at one time and the soft masks count here too. They
    /// come on top of `need`, are not known before the page is walked, and none of those limits
    /// bounds them: one group as large as the page takes about one more page buffer, and a group
    /// inside it another one. For such a page give the `memory` of
    /// `ifpdf_host::Resources::for_machine`, or draw it with [`render_rows`], which draws a page
    /// that does not fit in passes.
    ///
    /// The marks of a tiling cell that is being recorded to be repeated count too; where they do not
    /// fit, on a page without transparency, they are dropped and the tiles are drawn one by one.
    pub memory: u64,
    /// The edges of one fill or clip area after flattening: 2^22.
    pub edges: usize,
    /// The line records of one fill or clip area: 2^25.
    pub records: u64,
    /// The samples written per page (a pixel is one sample for all plates; under the compositor one
    /// for each plane), a sample being about a nanosecond or less: 2^38. What is done once for a
    /// span or a row counts beside its samples: 8 for a span of a fill, a stroke or a glyph that the
    /// raster writes, 64 for a segment of a shading, for a mark of the compositor that is not an
    /// image's and for a row of a group or a mask; 1 for each level past 64 that a row begun in
    /// nested groups looks at for its backdrop; a pixel of a shading of types 1 and 4 to 7 counts
    /// 64 more and one under a mode of ISO 32000-2, 11.3.5.3 32 more; a row of a shading that meets
    /// nothing of a region that is no rectangle counts 64. The raster and the compositor
    /// are held to it apart as they go and together at the end of the page.
    pub pixels: u64,
    /// The page work, a unit being 13 to 190 ns of one core: 2^32. An edge and a record of a fill or
    /// a clip area, those of the pieces of a stroke included, and a painted span of an image count
    /// one. An image or a stencil mask counts 128, the mask of an image another 128, a shading
    /// operator 64 and a glyph shown 64, on the page or not; an image or a stencil under a clip
    /// that is no rectangle one more for each segment of the clip in its box beyond the first on a
    /// device row. What a skewed image examines and does not paint counts a sixteenth, one drawn by
    /// [`ImageFilter::Greatest`] a quarter for all it examines, a weight of the `/Interpolate`
    /// filter a quarter, a multiplication of it a 128th along the rows and an eighth down the
    /// columns, a pixel of a
    /// repeated tiling cell a sixteenth, a span of it 4: in every tile of the box of the area, in a
    /// window of less than half the page's rows, not a rough one, in the rows of the tiles it
    /// shows, with a sixteenth for each row of the cell. A clip built counts 4 beside its edges and
    /// records, or the steps of its path where it lies beside the clip around it, or the glyphs and
    /// the segments read of a text clip that is empty or changes nothing. Under a clip that is no
    /// rectangle a fill, a stroke, a clip and the first paint of a Type 3 glyph count an eighth of
    /// the segments they are cut into, and a rectangle filled with transparency, a blend mode or
    /// overprint one for each of its rows. In a window the edges of a path count again for each
    /// further round of the search for its pixels. The passes of a page that each interpret it again
    /// may together take four times this. The largest production page at 600 ppi takes about a fifth
    /// of it.
    pub work: u64,
    /// The data or codec output of one image, bytes: 1 GiB.
    pub image_bytes: u64,
    /// The image codec memory: OpenJPEG, the libjpeg coefficient buffer, the JBIG2 rasters with
    /// the budget of its symbol bitmaps (4 MiB, then ×8 while the data need more), the CCITT rows.
    /// 1 GiB. A JPX image is refused only when its decoded samples (4 bytes each),
    /// or what the decoder holds beside them if above 512 KiB, pass this limit and all its decode
    /// holds, the output too, passes this limit and `image_bytes` together.
    pub codec_memory: u64,
    /// The bytes decompressed by images per page, with repeats. 2^35. The chain before an image codec
    /// (`/JBIG2Globals` too) counts the output of every filter and at least half of its input, also
    /// where the image is then not drawn. JBIG2 counts one for each pixel of its page,
    /// regions and symbols, in each pass over the data: before a decode with symbols the bound its
    /// budget gives, then what it decodes.
    pub image_work: u64,
    /// The colour value cache of one image (in the `memory` estimate). 256 MiB.
    pub image_cache: u64,
    /// The stroke segments per page after flattening and dashing, with zero ones, and the dash
    /// array
    /// elements, once per stroke; an estimate before generation. 2^26.
    ///
    pub stroke_segments: u64,
    /// The edges of stroke pieces per page: polygons, arcs, 'under the join' outlines;
    /// an estimate of a piece before its fill. 2^30.
    pub stroke_edges: u64,
    /// The pixels of thin stroke segments per page inside the clip box: an estimate by
    /// length before enumeration. 2^32. The steps along a line are counted, not its pixels across:
    /// a step paints at most [`Options::output_pixel`] of them (16), a factor that is not charged.
    ///
    pub stroke_thin_pixels: u64,
    /// The decompressed bytes of shading mesh streams per page, with repeats. 256
    /// MiB.
    pub shade_bytes: u64,
    /// The shading pieces per page: quadrilaterals, triangles, edge strips,
    /// wedges, and for a patch of types 6 and 7 one for each 16 cells of its surface that come
    /// within 2 pixels of the drawn part, and one for each 16 steps of the search that a pixel far
    /// from its cells and its border needs. 2^28.
    pub shade_pieces: u64,
    /// The plate samples of a page: W × H × the number of planes, before the pass. 2^40 ≈ 1.1·10¹²,
    /// independent of ppi.
    pub plate_samples: u64,
    /// The clip area cache, bytes (in the memory estimate of phase A). 64 MiB.
    pub clip_cache: u64,
    /// The executions of tiling pattern cells per page: 2²⁴; the number of painting tiles is
    /// counted before their execution, beyond the remainder `render.limit`. Independent of ppi.
    /// The render passes it to the interpreter (`ifpdf_content::Limits::tiles`).
    ///
    pub tiles: u64,
    /// What a tiling pattern cell would take as a raster, bytes: above it the cell is not
    /// sampled and the path is 'per tile'. 8 MiB is the pattern raster threshold of gs
    /// (`-dMaxPatternBitmap`, gs documentation `Use.html`). The sample itself is kept as spans,
    /// once for all threads, usually far smaller.
    pub tile_raster: u64,
    /// The bytes of a page record whose render left an object out or cut a draw to its window,
    /// kept in [`Options::kept`]: a larger record is not kept, and
    /// [`KeptStats::cut_pages_dropped`] counts it; `0` keeps none, `u64::MAX` (the default) keeps
    /// all. The bound holds while the record grows too: once something was left out or cut and the
    /// record passes it, the render frees the record and collects no more of it. No refusal: the
    /// output, [`Spent`] and the warnings do not change, and the records of a render that left
    /// nothing out and cut nothing, those of a window that holds the whole page, which serve every
    /// repeat of that window, and the image records are not bounded by it. A cut record kept under
    /// a value below `u64::MAX` leaves the store before every other entry. It is not in the
    /// record's key: a record kept under one value serves renders under any. [`Limits::for_ppi`]
    /// keeps it.
    pub cut_page_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            memory: 4 << 30,
            edges: 1 << 22,
            records: 1 << 25,
            pixels: 1 << 38,
            work: 1 << 32,
            image_bytes: 1 << 30,
            codec_memory: 1 << 30,
            image_work: 1 << 35,
            image_cache: 256 << 20,
            stroke_segments: 1 << 26,
            stroke_edges: 1 << 30,
            stroke_thin_pixels: 1 << 32,
            shade_bytes: 256 << 20,
            shade_pieces: 1 << 28,
            plate_samples: 1 << 40,
            clip_cache: 64 << 20,
            tiles: 1 << 24,
            tile_raster: 8 << 20,
            cut_page_bytes: u64::MAX,
        }
    }
}

impl Limits {
    /// The limits at the resolution `ppi`: up to 600 ppi, [`Limits::default`]; above it the area
    /// limits (`pixels`) grow as (ppi / 600)², the line limits are counted by length (`work`,
    /// `records`, `shade_pieces`, `stroke_thin_pixels`) as ppi / 600 (the prices of objects in `work`
    /// do not grow with the resolution, so there is more room for them); the decompressed bytes
    /// (`image_work`), the limits of one fill (`edges`), memory and the rest stay as before. The
    /// resolution is in the ticket: the limits do not depend on the machine. The colour `function_ops`
    /// grows as `pixels` by [`ColorLimits::for_ppi`].
    ///
    pub fn for_ppi(ppi: u32) -> Limits {
        let base = Limits::default();
        if ppi <= 600 {
            return base;
        }
        let ppi = u128::from(ppi);
        let line = |v: u64| u64::try_from(u128::from(v) * ppi / 600).unwrap_or(u64::MAX);
        let area = |v: u64| u64::try_from(u128::from(v) * ppi * ppi / 360_000).unwrap_or(u64::MAX);
        Limits {
            pixels: area(base.pixels),
            work: line(base.work),
            records: line(base.records),
            shade_pieces: line(base.shade_pieces),
            stroke_thin_pixels: line(base.stroke_thin_pixels),
            ..base
        }
    }
}

/// Values that replace those of [`Limits`] wherever a caller above the render makes them itself, as
/// a separation does from its resolution. `None` leaves the value as made; [`Default`] sets
/// nothing. A value is taken as given: [`Limits::for_ppi`] does not raise it above 600 ppi.
///
/// # Examples
///
/// ```
/// use ifpdf_render::{Limits, SetLimits};
///
/// let mut limits = Limits::for_ppi(1200);
/// let set = SetLimits { pixels: Some(1 << 40), ..SetLimits::default() };
/// set.apply(&mut limits);
/// assert_eq!(limits, Limits { pixels: 1 << 40, ..Limits::for_ppi(1200) });
/// ```
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SetLimits {
    /// [`Limits::work`].
    pub work: Option<u64>,
    /// [`Limits::pixels`].
    pub pixels: Option<u64>,
    /// [`Limits::image_work`].
    pub image_work: Option<u64>,
    /// [`Limits::shade_pieces`].
    pub shade_pieces: Option<u64>,
}

impl SetLimits {
    /// The values set here go into `limits`; its other fields stay.
    pub fn apply(&self, limits: &mut Limits) {
        limits.work = self.work.unwrap_or(limits.work);
        limits.pixels = self.pixels.unwrap_or(limits.pixels);
        limits.image_work = self.image_work.unwrap_or(limits.image_work);
        limits.shade_pieces = self.shade_pieces.unwrap_or(limits.shade_pieces);
    }
}

/// The colour conversion limits of a page, inclusive. On a hit, [`Error::Limit`]
/// with `what` being the field name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ColorLimits {
    /// The spot colourant planes with their own buffer: the named ones and the common buffer of
    /// free places. 64.
    pub spots: usize,
    /// The profile bytes: the decompression budget of the stream (+1) and the limit before lcms. 64
    /// MiB.
    pub profile_bytes: usize,
    /// The lcms memory per object. 256 MiB.
    pub icc_memory: usize,
    /// The link builds per page, with repeats after eviction; default links are
    /// not counted. 128.
    pub links: u32,
    /// The function steps per page: an area limit, since a type 1 shading calls its function once per
    /// pixel, one of types 4 to 7 once per painted pixel of each triangle or patch, and an image in a
    /// DeviceN or Separation space its tint function for each sample at every draw. 2^39 leaves room
    /// for large images of this kind; above 600 ppi [`ColorLimits::for_ppi`] raises it as `pixels`.
    ///
    pub function_ops: u64,
    /// The decompressed bytes of one function or Indexed table. 64 MiB.
    pub function_bytes: usize,
    /// The nesting of type 3 subfunctions and type 4 procedures. 32.
    pub function_depth: usize,
    /// The bytes decompressed by colour conversion per page. 256 MiB.
    pub decoded: usize,
    /// The memory estimate of the colour caches. 256 MiB.
    pub cache: usize,
}

impl ColorLimits {
    /// The colour limits at the resolution `ppi`: up to 600 ppi, [`ColorLimits::default`];
    /// above it `function_ops` grows as (ppi / 600)², as `pixels` of [`Limits::for_ppi`], the
    /// rest stay.
    ///
    /// # Examples
    ///
    /// ```
    /// use ifpdf_render::ColorLimits;
    ///
    /// assert_eq!(ColorLimits::for_ppi(600), ColorLimits::default());
    /// assert_eq!(
    ///     ColorLimits::for_ppi(1200).function_ops,
    ///     4 * ColorLimits::default().function_ops
    /// );
    /// ```
    pub fn for_ppi(ppi: u32) -> ColorLimits {
        let base = ColorLimits::default();
        if ppi <= 600 {
            return base;
        }
        let ppi = u128::from(ppi);
        let area = |v: u64| u64::try_from(u128::from(v) * ppi * ppi / 360_000).unwrap_or(u64::MAX);
        ColorLimits {
            function_ops: area(base.function_ops),
            ..base
        }
    }
}

impl Default for ColorLimits {
    fn default() -> Self {
        let limits = ifpdf_color::Limits::default();
        ColorLimits {
            spots: limits.spots,
            profile_bytes: limits.profile_bytes,
            icc_memory: limits.icc_memory,
            links: limits.links,
            function_ops: 1 << 39,
            function_bytes: limits.function_bytes,
            function_depth: limits.function_depth,
            decoded: limits.decoded,
            cache: limits.cache,
        }
    }
}

impl ColorLimits {
    fn color(&self) -> ifpdf_color::Limits {
        ifpdf_color::Limits {
            spots: self.spots,
            profile_bytes: self.profile_bytes,
            icc_memory: self.icc_memory,
            links: self.links,
            function_ops: self.function_ops,
            function_bytes: self.function_bytes,
            function_depth: self.function_depth,
            decoded: self.decoded,
            cache: self.cache,
        }
    }
}

/// The font limits of a page, inclusive. On a hit, [`Error::Limit`] with `what` being
/// `font_` and the field name (`font_freetype` is memory, FreeType opcodes or outline work).
///
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FontLimits {
    /// The FreeType memory budget per page, bytes. 256 MiB.
    pub memory: usize,
    /// The largest font program, bytes. 64 MiB.
    pub program_bytes: usize,
    /// The face and glyph caches, bytes. 64 MiB.
    pub cache: usize,
    /// The bytecode opcodes per FreeType call. 10⁷.
    pub call_opcodes: u64,
    /// The bytecode opcodes per page. 10⁹.
    pub opcodes: u64,
    /// The outline work per FreeType call, see [`FontLimits::outline_work`]. 2^29.
    pub call_outline_work: u64,
    /// The outline work per page: the points and components of TrueType glyphs, and what bytecode
    /// costs beside the number of its opcodes (`ifpdf_freetype::Limits::outline_work`). 2^32.
    pub outline_work: u64,
    /// The glyph requests per page. 2^22.
    pub loads: u64,
    /// The changes of the character matrix of a font per page. 2^20.
    pub sizes: u64,
    /// The program bytes decompressed per page, with repeats. 2^30.
    pub programs: u64,
    /// The font information bytes outside the caches per page. 128 MiB.
    pub held: usize,
    /// The rollback 'width fitting removed' of the font substitution by flags: for tests only;
    /// off.
    #[doc(hidden)]
    pub no_fit: bool,
    /// The rollback 'the CID → Unicode table removed' (CID substitution: GID = CID): for tests
    /// and the test stand only; off.
    #[doc(hidden)]
    pub no_cid_table: bool,
}

impl Default for FontLimits {
    fn default() -> Self {
        let limits = ifpdf_font::Limits::default();
        FontLimits {
            memory: limits.freetype.memory,
            program_bytes: limits.freetype.program_bytes,
            cache: limits.cache,
            call_opcodes: limits.freetype.call_opcodes,
            opcodes: limits.freetype.opcodes,
            call_outline_work: limits.freetype.call_outline_work,
            outline_work: limits.freetype.outline_work,
            loads: limits.loads,
            sizes: limits.sizes,
            programs: limits.programs,
            held: limits.held,
            no_fit: false,
            no_cid_table: false,
        }
    }
}

impl FontLimits {
    pub(crate) fn limits(&self) -> ifpdf_font::Limits {
        let mut limits = ifpdf_font::Limits::default();
        limits.freetype.memory = self.memory;
        limits.freetype.program_bytes = self.program_bytes;
        limits.freetype.call_opcodes = self.call_opcodes;
        limits.freetype.opcodes = self.opcodes;
        limits.freetype.call_outline_work = self.call_outline_work;
        limits.freetype.outline_work = self.outline_work;
        limits.cache = self.cache;
        limits.loads = self.loads;
        limits.sizes = self.sizes;
        limits.programs = self.programs;
        limits.held = self.held;
        limits.no_fit = self.no_fit;
        limits.no_cid_table = self.no_cid_table;
        limits
    }
}

/// The colour conversion profiles: `gray`, `rgb`, `cmyk`, `output` as bytes. Opaque: the
/// default links are built inside once per set and shared between threads and pages. By default
/// the built-in ones (`crates/ifpdf-color/profiles/`: sGrey-v4, sRGB, ISOcoated v2 basICColor
/// as `cmyk` and `output`). Equality is the same set (not equal bytes).
///
#[derive(Clone)]
pub struct Profiles(
    Arc<ifpdf_color::Profiles>,
    Recipe,
    Option<Arc<[Arc<[u8]>; 4]>>,
);

/// The profile bytes of the set: the preview converts the composite by the link `output` → `rgb`
/// with the same bytes as the render.
///
#[derive(Clone, Copy, Debug)]
pub struct ProfileBytes<'a> {
    pub gray: &'a [u8],
    pub rgb: &'a [u8],
    pub cmyk: &'a [u8],
    pub output: &'a [u8],
}

/// The built-in set (`crates/ifpdf-color/profiles/`, as `ifpdf_color::Profiles::builtin`): `cmyk`
/// and `output` — one file.
const BUILTIN_GRAY: &[u8] = ifpdf_color::builtin_gray_profile();

//
//
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Recipe {
    /// RGB — the recipe `sRGB.icc`.
    pub(crate) rgb: bool,
}

impl Profiles {
    pub fn new(gray: Arc<[u8]>, rgb: Arc<[u8]>, cmyk: Arc<[u8]>, output: Arc<[u8]>) -> Profiles {
        let recipe = Recipe {
            rgb: *rgb == *ifpdf_color::builtin_rgb_profile(),
        };
        let bytes = Arc::new([
            Arc::clone(&gray),
            Arc::clone(&rgb),
            Arc::clone(&cmyk),
            Arc::clone(&output),
        ]);
        Profiles(
            Arc::new(ifpdf_color::Profiles::new(gray, rgb, cmyk, output)),
            recipe,
            Some(bytes),
        )
    }

    /// The bytes of the four profiles of the set.
    pub fn bytes(&self) -> ProfileBytes<'_> {
        match &self.2 {
            Some(bytes) => {
                let [gray, rgb, cmyk, output] = &**bytes;
                ProfileBytes {
                    gray,
                    rgb,
                    cmyk,
                    output,
                }
            }
            None => ProfileBytes {
                gray: BUILTIN_GRAY,
                rgb: ifpdf_color::builtin_rgb_profile(),
                cmyk: ifpdf_color::builtin_cmyk_profile(),
                output: ifpdf_color::builtin_cmyk_profile(),
            },
        }
    }

    pub(crate) fn recipe(&self) -> Recipe {
        self.1
    }
}

impl Default for Profiles {
    fn default() -> Self {
        Profiles(ifpdf_color::Profiles::builtin(), Recipe { rgb: true }, None)
    }
}

impl PartialEq for Profiles {
    fn eq(&self, other: &Profiles) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl fmt::Debug for Profiles {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// A window of a page: a rectangle of the page raster at the chosen options, rows from the top.
/// Columns `x … x + width − 1` and rows `y … y + height − 1` of the raster the same options
/// give for the whole page ([`geometry`] gives its size, so a viewer plans its tiles from it).
///
///
/// The grid rule: window pixel (i, j) is page raster pixel (x + i, y + j), and every sample of
/// every plane equals the sample of the whole-page render with the same options at that pixel, but
/// for the two cases of `docs/guide/embedding.md`, "Windows of a page".
/// A window pixel outside the page raster is unpainted: plates 0; on RGB and gray devices the
/// value an unpainted pixel has in a whole-page render; alpha 0. So windows that partition a
/// raster give that raster, with no seam and no overlap. The window never changes the geometry
/// (the device matrix, the default clip, every rounding): it only clips the painting and sizes
/// the buffers. The plate list, names and equivalents are those of the page; warnings, repairs
/// and records are those of what the window processes; band counters and [`Spent`] are the
/// window's. A refusal by a limit that counts painted work, or by a limit reached only by an
/// object the window leaves out (building its clip, decoding its image), can differ: a window may
/// pass where the page refuses.
///
/// `width` and `height` are in 1 … `MAX_SIDE`, `x` and `y` in −`MAX_SIDE` … `MAX_SIDE`
/// (`ifpdf_raster::MAX_SIDE`); a window is refused with `page_space`, [`Media::Fixed`],
/// [`Media::Fit`], `smooth_mask` and `screen` (`render.options`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Window {
    /// The first column, from the left edge of the page raster.
    pub x: i32,
    /// The first row, from the top edge of the page raster.
    pub y: i32,
    /// The columns.
    pub width: u32,
    /// The rows.
    pub height: u32,
}

/// The page raster cut by a window: the page columns and rows inside the window, empty where
/// it misses the page.
#[derive(Clone, Debug)]
pub(crate) struct Cut {
    pub(crate) window: Window,
    pub(crate) cols: std::ops::Range<u32>,
    pub(crate) rows: std::ops::Range<u32>,
}

impl Cut {
    pub(crate) fn new(window: Window, geometry: &Geometry) -> Cut {
        let axis = |origin: i32, side: u32, page: u32| {
            let start = i64::from(origin).clamp(0, i64::from(page));
            let end = (i64::from(origin) + i64::from(side)).clamp(start, i64::from(page));
            start as u32..end as u32
        };
        Cut {
            window,
            cols: axis(window.x, window.width, geometry.width),
            rows: axis(window.y, window.height, geometry.height),
        }
    }

    /// The page rows the render holds: the cut, or one stand-in page row where the window misses
    /// the page rows; it is painted with the page's clip and dropped at the output.
    pub(crate) fn held_rows(&self, height: u32) -> std::ops::Range<u32> {
        held(&self.rows, height)
    }

    /// The page columns the buffers hold: the window's inside the page, one edge column when it
    /// has none.
    pub(crate) fn held_cols(&self, width: u32) -> std::ops::Range<u32> {
        held(&self.cols, width)
    }

    /// The held area in page device pixels: the held columns and rows.
    pub(crate) fn held_area(&self, geometry: &Geometry) -> ifpdf_raster::PixelRect {
        let (cols, rows) = (
            self.held_cols(geometry.width),
            self.held_rows(geometry.height),
        );
        let at = |v: u32| i32::try_from(v).unwrap_or(i32::MAX);
        ifpdf_raster::PixelRect {
            x0: at(cols.start),
            y0: at(rows.start),
            x1: at(cols.end),
            y1: at(rows.end),
        }
    }

    /// The window misses the page: what it holds is the stand-in alone, dropped at the output.
    ///
    pub(crate) fn off_page(&self) -> bool {
        self.cols.is_empty() || self.rows.is_empty()
    }

    /// The area a page record of the window is kept and looked up by: [`Cut::held_area`], an empty
    /// one at its corner where the window misses the page. Such a render does not ask what the page
    /// painted first ([`device::ImageCut::hold`]), so its record serves no window on that pixel.
    pub(crate) fn key_area(&self, geometry: &Geometry) -> ifpdf_raster::PixelRect {
        let mut area = self.held_area(geometry);
        if self.off_page() {
            (area.x1, area.y1) = (area.x0, area.y0);
        }
        area
    }

    /// The window rows (from its top) of page rows `rows`, inside the page.
    fn window_rows(&self, rows: &std::ops::Range<u32>) -> std::ops::Range<u32> {
        let y = i64::from(self.window.y);
        let start = u64::from(rows.start.max(self.rows.start));
        let end = u64::from(rows.end.min(self.rows.end));
        if start >= end {
            return 0..0;
        }
        let at = |v: u64| u32::try_from(v as i64 - y).unwrap_or(0);
        at(start)..at(end)
    }
}

/// A cut range, or one stand-in index of `0 … page − 1` when it is empty.
fn held(range: &std::ops::Range<u32>, page: u32) -> std::ops::Range<u32> {
    if range.is_empty() {
        let at = range.start.min(page.saturating_sub(1));
        at..at + 1
    } else {
        range.clone()
    }
}

/// The window rows `out` (from its top) of `plates`, which hold page columns `cols` and page rows
/// `rows`: a window pixel the plates do not hold is `unpainted` of its plate (the shared buffer
/// 0). A plane that holds exactly the window's columns and its `out` rows is moved, not copied.
///
fn window_plates(
    plates: Plates,
    cols: std::ops::Range<u32>,
    rows: std::ops::Range<u32>,
    window: &Window,
    out: std::ops::Range<u32>,
    unpainted: &[u16],
) -> Plates {
    let (wx, wy) = (i64::from(window.x), i64::from(window.y));
    let exact = i64::from(cols.start) == wx
        && i64::from(cols.end) == wx + i64::from(window.width)
        && i64::from(rows.start) == wy + i64::from(out.start)
        && i64::from(rows.end) == wy + i64::from(out.end);
    let area = window.width as usize * out.len();
    let cut = |samples: Samples, fill: u16| -> Samples {
        if exact && samples.len() == area {
            return samples;
        }
        let held = cols.len();
        let width = window.width as usize;
        let x = i64::from(window.x);
        let x0 = x.max(i64::from(cols.start));
        let x1 = (x + i64::from(window.width)).min(i64::from(cols.end));
        let place = |j: u32| -> Option<(usize, usize, usize)> {
            let py = i64::from(window.y) + i64::from(j);
            if x0 >= x1 || py < i64::from(rows.start) || py >= i64::from(rows.end) {
                return None;
            }
            let from = (py - i64::from(rows.start)) as usize * held
                + (x0 - i64::from(cols.start)) as usize;
            Some((from, (x0 - x) as usize, (x1 - x0) as usize))
        };
        fn fill_rows<T: Copy>(
            src: &[T],
            fill: T,
            width: usize,
            out: std::ops::Range<u32>,
            place: &dyn Fn(u32) -> Option<(usize, usize, usize)>,
        ) -> Vec<T> {
            let mut dst = vec![fill; width * out.len()];
            for (k, j) in out.enumerate() {
                let Some((from, to, n)) = place(j) else {
                    continue;
                };
                if let (Some(src), Some(dst)) = (
                    src.get(from..from + n),
                    dst.get_mut(k * width + to..k * width + to + n),
                ) {
                    dst.copy_from_slice(src);
                }
            }
            dst
        }
        match &samples {
            Samples::U8(src) => Samples::U8(fill_rows(src, fill as u8, width, out.clone(), &place)),
            Samples::U16(src) => Samples::U16(fill_rows(src, fill, width, out.clone(), &place)),
        }
    };
    Plates {
        width: window.width,
        height: out.end - out.start,
        bits: plates.bits,
        planes: plates
            .planes
            .into_iter()
            .enumerate()
            .map(|(k, plane)| Plane {
                name: plane.name,
                samples: cut(plane.samples, unpainted.get(k).copied().unwrap_or(0)),
                equivalent: plane.equivalent,
            })
            .collect(),
        capacity: plates.capacity,
        free: plates.free,
        shared: plates.shared.map(|samples| cut(samples, 0)),
    }
}

/// The render parameters of a page.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    /// The resolution for both axes, an integer (as the `gsref` recipe): 72. The render takes the
    /// resolution
    /// only from [`Options::axes`]: with `resolution` this field has no effect.
    pub ppi: u32,
    /// The resolution per axis (rx, ry) in ppi, fractional as `-rXxY` of gs: none by default, then
    /// `ppi` for both axes. Each axis is finite and not less than 1, otherwise `render.options`;
    /// with `page_space` it is also `render.options`. `Some([n, n])` with an integer n gives the
    /// same bytes as `ppi = n`. The render does not touch the limits: whoever sets `Some` also sets
    /// `limits`, [`Limits::for_ppi`] of ⌈max(rx, ry)⌉, and `color`, [`ColorLimits::for_ppi`] of the
    /// same.
    ///
    ///
    ///
    pub resolution: Option<[f64; 2]>,
    /// The canvas: [`Media::Page`] by default, the raster equals the page box, as before.
    /// Anything else is not allowed with `page_space` (`render.options`).
    ///
    pub media: Media,
    /// The page drawn turned by this angle: degrees clockwise as seen, from -45 to 45, 0.0 by
    /// default, which draws the page as without the option. For a viewer that lays a page over
    /// another: the content is drawn at the angle itself, no finished raster is turned.
    ///
    /// The turn stands between the page as seen (its box after `/Rotate` and `/UserUnit`, w × h pt)
    /// and the resolution (rx, ry). With s = sin `turn`, c = cos `turn`, the box about the turned
    /// page has its least x and y at left = min(0, h·s), bottom = min(0, −w·s) and the sides
    ///
    /// W′ = w·c + h·|s|, H′ = w·|s| + h·c pt.
    ///
    /// The raster is that box by the rule of an upright page: ⌊W′·rx/72 + ½⌋ × ⌊H′·ry/72 + ½⌋
    /// pixels, or with [`Options::output_pixel`] k the same of rx/k and ry/k, times k. The lower
    /// left corner of the box is that of the raster, so what the rounding of the height H adds or
    /// takes lies at the top, as on an upright page. [`Geometry::default`] is then
    ///
    /// [c·rx/72, s·ry/72, s·rx/72, −c·ry/72, −left·rx/72, H + bottom·ry/72]
    ///
    /// and [`Geometry::device`] that matrix after `/Rotate`, the shift to the box origin and
    /// `/UserUnit`: at another resolution its first five numbers, and the sixth less H, go in
    /// proportion. A [`Window`] is a part of this raster. w × h is the `size` of
    /// [`Geometry::media`].
    ///
    /// The page box, and the CropBox where it clips ([`Options::crop_clip`]), clip as paths: a pixel
    /// the turned box touches is painted (ISO 32000-2, 10.7.4), a pixel past it is zero on every
    /// plate, the alpha too. With [`Options::output_pixel`] these slanted edges are clipped on the
    /// pixels of the raster, and the averaging smooths them.
    ///
    /// Annotations turn with the page: `NoRotate` speaks of `/Rotate` alone (12.5.3), and a
    /// `/FixedPrint` watermark keeps its place on the sheet. The page is drawn by the rules for
    /// slanted objects, as under a slanted `cm`. So an image with `/Interpolate true` goes without
    /// its filter, which has no slanted form: a caller that compares an upright page with a turned
    /// one sets [`ImageFilter::Off`] for both. An image that stands upright on the page takes more
    /// time at any angle but 0.
    ///
    /// Not finite, past 45 degrees either way, or, when not 0, with `page_space`, `translate` or a
    /// `media` other than [`Media::Page`]: `render.options`.
    pub turn: f64,
    /// The page box, as `-dUse<Box>Box` of gs; MediaBox by default. The corners of the box are any
    /// two diagonally opposite ones (ISO 32000-2 7.9.5), so an inverted box is the box with its
    /// corners in order, within the MediaBox. gs takes them in the order of the file: where that
    /// makes another box, [`geometry`] and the render warn with `pdf.by_standard`. Where the raster
    /// is the MediaBox, by this choice or because the page lacks the named box or gives it no area,
    /// the CropBox clips it ([`Options::crop_clip`]).
    pub page_box: BoxKind,
    /// Whether the CropBox clips a raster of the MediaBox: `true` by default, for the contents
    /// "shall be clipped (cropped) to this rectangle" (ISO 32000-2, Table 31, `CropBox`). `false`
    /// draws the whole MediaBox, with the rotation, the unit, a window, a canvas and `translate`
    /// as before.
    ///
    /// The size, the matrices and the target media of [`Geometry`] are the same with both values.
    /// With `false` and any `page_box` but [`BoxKind::Crop`], the plates, the warnings and
    /// [`Geometry::beyond_gs`] are those of the page without its `/CropBox`, which is then not
    /// read: a number of it past the reading limit of gs gives no `pdf.gs_limit`.
    ///
    /// No effect where no such clip is: with `page_space`, and where `page_box` names a box other
    /// than the MediaBox and the raster is that box. A CropBox larger than the MediaBox gives the
    /// same picture with both values; with one wholly outside it the default draws nothing. On a
    /// canvas ([`Media::Fixed`],
    /// [`Media::Fit`]) and with `translate` the page box stays the clip: what lies past the
    /// MediaBox stays hidden.
    pub crop_clip: bool,
    /// The 'page space' geometry (the flattening raster): the box is MediaBox (`page_box` has no
    /// effect), without the `/Rotate` rotation, without the CropBox clip; the raster origin is the
    /// lower left corner of MediaBox, the size grows upwards: W = ⌈w·ppi/72⌉, H = ⌈h·ppi/72⌉ (w, h
    /// are the MediaBox sides in pt with `/UserUnit`), the default clip is the whole raster. None
    /// by default: the plates stay byte for byte the same.
    ///
    pub page_space: bool,
    /// The plate bit depth: 8 bits.
    pub bits: Bits,
    /// The samples are the input of the default screen of a 1-bit device: `false` by default.
    /// Valid only with [`Bits::Sixteen`] and [`Process::Gray`] (`pbmraw`, `pngmono`) or
    /// [`Process::Cmyk`] (the `tiffsep1` plates); with [`Bits::Eight`] or [`Process::Rgb`] it is
    /// `render.options`. Per pixel the value `w` the screen takes (on a gray device 65535 is
    /// white, on a plate 0 is no ink): an image of 8 bits per component (DCT, JPX delivered at 8
    /// bits) by its 8-bit sample `s` as `257·s`, every other paint (fills, strokes, glyphs,
    /// stencil masks, shadings, tiling patterns, images of 1, 2, 4 and 16 bits) by the level of
    /// its 16-bit colour. A page the render composes for gs (transparency in the resources, a
    /// painted `/BM` array, a page group colour space other than the output) renders at 8 bits
    /// and comes back as `U8` samples.
    pub screen: bool,
    /// The image samples of a composite contone device (rules A and B of its design): `false` by
    /// default. Valid only with [`Bits::Eight`]; with [`Bits::Sixteen`] it is `render.options`.
    /// Rule A: a 16-bit image with the identity `/Decode` whose space is the device's own Device
    /// space with the output profile (no ICC transform) reads each sample v as the 8-bit sample
    /// round(v/257). Rule B: an RGB or CMYK image (DeviceRGB, DeviceCMYK, ICCBased of 3 or 4
    /// components) of 1, 2, 4 or 8 bits with an arbitrary `/Decode` reads each decoded number f
    /// as the 8-bit sample ⌊f·255⌋ (also under [`Options::screen`] with [`Process::Gray`]). The
    /// CLI sets it on the gray, RGB and CMYK composite devices, never on the plates, `tiff64nc`,
    /// the default screen or the print proof. With [`Process::Cmyk`] it also makes the 8-bit
    /// sample of a 16-bit colour the nearest of the 256 levels
    /// ([`ifpdf_color::quant::device_eight`], as gs `tiff32nc`) in the bands and in the
    /// compositor's device and group buffers, where the plates keep cv >> 8; a soft mask and the
    /// shadings of a page without the compositor keep cv >> 8.
    pub contone_samples: bool,
    /// Which annotations are drawn. [`AnnotationChoice::Print`] (the recipe
    /// `annots=print`).
    pub annotations: AnnotationChoice,
    /// The 'draft': unfinished work is skipped instead of a refusal; the gs colour conversion
    /// complaints go as
    /// gs does.
    pub draft: bool,
    /// The appearances a viewer makes for a print annotation without `/AP`
    /// (`ifpdf_content::Interpreter::set_viewer_appearances`): the border of a `Link` is drawn.
    /// `true` by default, the drawing a render gives. `false` only where the caller cannot draw
    /// that border as gs does and the 'draft' skips it instead: the page run keeps
    /// `annotation_synth` (the black step of the gs command line under `-difPDFDraft`), and the
    /// page draws none of the appearances a reader draws by its own means and records none (a gs
    /// raster draft draws none).
    pub viewer_appearances: bool,
    pub limits: Limits,
    /// The cancel flag of the run, a new unset one by default: the caller keeps a clone and sets
    /// it from any thread; the render then stops within a fraction of a second with
    /// [`Error::Cancelled`]. Any two flags compare equal, so the equality of `Options` compares
    /// the settings. An unset flag changes no byte, warning or limit.
    pub cancel: ifpdf_host::Cancel,
    /// The store of decoded page parts kept between renders: used only when the rendered document
    /// is [`KeptDocument::document`]; `None` by default. Any two stores compare equal, as
    /// [`Options::cancel`]. The output is that of a render without it.
    pub kept: Option<KeptDocument>,
    /// The paint and write threads: 1. The output does not depend on the number of threads; the
    /// default of the operations (CLI, MCP) is all cores. The render of part 2 does not use
    /// threads: they are taken by the plate writer (`ifpdf-plates`). Phase A's walks of image rows
    /// over their device pixels run ahead on `threads − 1` workers, made at the call's first such
    /// draw and joined before it returns: on the one-band target and, for `Skew` draws, on the fill
    /// list and under a window, beside phase B's workers there (up to 2 × `threads` − 1 threads).
    /// The same workers convert the colours of the rows of a large upright or quarter-turned image
    /// draw, on the fill list and under a window ([`Options::rough_window`] included), where its
    /// decoded rows are in memory. Under the compositor they also make the rows of a large `Skew`
    /// draw whose decoded rows are in memory, in blocks of up to 512, in place of its walks. They
    /// compute the pixels of a large mesh shading on every target, and there too the pass along the
    /// rows of a large image or stencil mask with `/Interpolate`. The commands and the paints by
    /// span stay on the calling thread in content order.
    ///
    ///
    ///
    pub threads: usize,
    /// The rows in a paint band: 0 means by the width, the number of plates and the bit depth
    /// (the band buffers are about 4 MiB), not by `threads`. The output does not depend on the
    /// band height (A2); another number is for tests and measurements.
    ///
    pub band_rows: u32,
    /// The rows in a pass of the streaming render [`render_rows`]: 0 means by the plan from
    /// `limits.memory` (below the phase A ceilings and two rows the rows that `memory` holds). The
    /// output does not depend on the number of passes (A2, A3); another number is for tests and
    /// measurements, and its passes keep the live budgets of the plan's (a pass over them is retried
    /// with R / 2). [`render`] (a page in memory) goes in one pass.
    ///
    ///
    ///
    pub pass_rows: u32,
    /// The budget of a pass of the streaming render in bytes: 0 (the default) keeps the memory
    /// plan alone, and nothing else changes. Read only by [`render_rows`] and its variants, with
    /// `pass_rows` 0 and no `window`; [`render`] ignores it. A row costs what the memory plan
    /// counts (the plates twice, the compositor page buffer, the mask); its live part counts the
    /// plates once. Two plans serve passes from one phase A:
    ///
    /// - the budget plan, when ⌊`pass_bytes` / row⌋ is below the memory plan's rows: the page
    ///   split evenly into passes of at most that many rows (at least 2);
    /// - the served memory plan, when the memory plan needs passes and the budget plan does not
    ///   apply: its passes made smaller by a share, so that the record fits beside them
    ///   (`u64::MAX` gives this plan alone).
    ///
    /// The first pass runs phase A and keeps its fill list in a page record local to the render,
    /// within the live bytes its smaller passes save; later passes replay that record through
    /// their own bands (no census, interpreter or image decoding), skipping what misses their
    /// rows. The record's bytes are held memory in every check, and the work of the passes is
    /// phase A once and the bands of every pass, as one pass spends it. A record past its bound,
    /// or one whose replay by the later passes would walk more than `content.operators` commands
    /// and runs, stops the first pass; the render then starts again by the memory plan, and the
    /// stopped attempt's work is charged, unless [`Options::free_restart`]: the limit checks and
    /// the returned work include it. So a page within one attempt of a work limit may be refused
    /// where 0 draws it (the command line's preview then falls back to a smaller k, as at any
    /// work refusal). The rows, warnings and other refusals do not depend on this value;
    /// `Rendered::spent.memory` does,
    /// as it depends on the passes. Its served passes neither read nor fill [`Options::kept`]; a
    /// render started again by the memory plan uses it as with 0.
    pub pass_bytes: u64,
    /// The stopped attempt of a render started again ([`Options::pass_bytes`]) is not charged:
    /// its work is left out of the sums the work limits see and of the returned work, so no page
    /// that `pass_bytes` 0 draws is refused. The attempt is at most one interpretation of the
    /// page, itself under the limits of a pass. `false` (the default) charges it.
    ///
    pub free_restart: bool,
    /// Band chunks: with it, [`render_rows`] and [`render_rows_measured`] hand a pass painted
    /// in bands to `sink` band by band, in row order; the rows, their order and the result are
    /// as without it. Without it (the default) a pass is one call. [`render`] and
    /// [`render_rows_masked`] do not read it.
    pub stream_bands: bool,
    /// The interpreter limits.
    pub content: ifpdf_content::Limits,
    /// The colour conversion profiles: the built-in ones.
    pub profiles: Profiles,
    /// The colour conversion limits.
    pub color: ColorLimits,
    /// Black point compensation of ICC conversions where the graphics state has no
    /// `/UseBlackPtComp` `ON` or `OFF` (ISO 32000-2 §8.6.5.9: left to the processor):
    /// `false` (the default) — none; `true` — ISO 18619 (with kind C12 in the colour set,
    /// the lcms flag, as gs). Passed to the colour conversion as is.
    pub bpc: bool,
    /// 'Keep black': the lcms modes of the CMYK → CMYK links of an object colour; off by
    /// default. Passed to colour conversion unchanged, as `bpc`.
    ///
    pub keep_black: KeepBlack,
    /// How an ICCBased CMYK source is read ([`ifpdf_color::Options::icc_cmyk`]): through its
    /// profile by default, or as DeviceCMYK, every one of them or those of a list. Holds for
    /// the page alone: a soft mask reads its sources through their profiles.
    pub icc_cmyk: IccCmyk,
    /// Keep the 'smooth colour' mask ([`Rendered::smooth`]): no.
    pub smooth_mask: bool,
    /// The font limits.
    pub fonts: FontLimits,
    /// The transparency rule rollbacks for A3 tests: all off.
    #[doc(hidden)]
    pub rollback: Rollback,
    /// The gs mode is only for checking against the reference (the test stand, tests): where a
    /// stroke by ISO 32000-1 differs from gs ([`Spent::stroke_gs_differs`]) it is the gs rule,
    /// the count is 0; likewise `/DefaultGray`, `/DefaultRGB`, `/DefaultCMYK` along the gs chain
    /// ([`Spent::default_gs_differs`]). Not for work: no.
    ///
    ///
    #[doc(hidden)]
    pub gs_mode: bool,
    /// Only for checking against the reference; [`Options::gs_mode`] does not turn them on. Empty
    /// means the rules of the standard. Works together with the rollback kinds
    /// ([`Rollback::color_gs`]).
    ///
    #[doc(hidden)]
    pub color_gs: ifpdf_color::ColorGs,
    /// The colourants that are not on the device, the reference of replacing a spot colourant by a
    /// process: there is no plate, Separation and DeviceN are drawn through the alternate, NChannel
    /// by components with blending (ISO 32000-1 §8.6.6.4–§8.6.6.5). Empty (the default) means the
    /// plates stay byte for byte the same. Not read with `Rgb` and `Gray`.
    ///
    pub unavailable: Vec<Vec<u8>>,
    /// The process space of the device: CMYK.
    pub process: Process,
    /// Alpha as a separate plane `Alpha`: no; only with `Rgb`. The colour is unassociated,
    /// white for an empty pixel.
    pub alpha: bool,
    /// The glyph raster under the transparency compositor: `true` keeps a FreeType glyph on a page
    /// with the compositor on the same bitmap as without it, the gs CMYK composite class
    /// (`tiff32nc`, `pamcmyk32`, `tiffscaled32`, `jpegcmyk`, …); `false` (the default) is the
    /// glyph-path fill of compositor rule T1, the separation class (`tiffsep`, `tiffsep1`,
    /// `psdcmyk`, `psdcmyk16`). On a page that only the engine composes, where gs turns no
    /// compositor on, every class keeps the bitmap. Read only with [`Process::Cmyk`]: on `Rgb` and
    /// `Gray` a glyph is always the bitmap.
    ///
    /// The option names the class for images too: which of two image samples takes a pixel whose
    /// centre lies on the edge between them, and whether an image that `/Interpolate` enlarges is
    /// converted before the filter or after it. `Rgb` and `Gray` are always of the composite class;
    /// a caller that shows a [`Process::Cmyk`] page as a composite gets the pixels of the gs
    /// composite devices with `true` and those of the plates with `false`.
    pub glyph_bitmap_in_compositor: bool,
    /// Printer's keys: all off — the plates are the bytes of a render without them.
    ///
    pub keys: Keys,
    /// A window of the page raster ([`Window`]): `None` (the default) renders the whole page. An
    /// object whose box misses the window is in most cases left out with the records it would
    /// give; a paint with a pattern is processed with its records, but for a fill of a path by an
    /// axial or radial shading that is proved to give none. The proof leaves one warning aside:
    /// `pdf.by_standard` of a stitching function met exactly on a value of `/Bounds`
    /// (`docs/guide/omitted.md`).
    pub window: Option<Window>,
    /// A rough first picture of a window: `false` by default, and without a [`Options::window`] it
    /// does nothing. For a viewer that shows something at once after a zoom and replaces it with
    /// the exact render of the same window: the render leaves out whatever its box puts outside the
    /// window (forms, groups, paths, shows, images, shading patterns) and builds clips, groups and
    /// masks over the window only. Pixels, notes and counters may differ from the exact render's:
    /// read no colour from it, and never let it be the last picture. Every limit holds as in the
    /// exact render, but on the smaller work. A rough render puts no page record into
    /// [`Options::kept`] and takes none.
    pub rough_window: bool,
    /// The page moved on the medium by (tx, ty) pt after `/Rotate`, x to the right and y up, as
    /// gs `PageOffset`: the device matrix is translated before the `/Rotate` turn, the raster keeps
    /// the size of [`Options::media`], and the medium does not move ([`Geometry::media`] keeps its
    /// matrix). The translated page box clips outward (every pixel a moved side ends inside), and
    /// on [`Media::Page`] and [`Media::Paper`] the raster's own clip of the untranslated page stays
    /// as well, so `[0, 0]` draws as `None` (the default).
    ///
    /// Both numbers are finite and at most `MAX_SIDE` pixels at the resolution
    /// (`ifpdf_raster::MAX_SIDE`); `translate` is refused with `page_space`, [`Media::Fit`] and a
    /// [`Window`] (`render.options`).
    pub translate: Option<[f64; 2]>,
    /// The reading of optional content the page is drawn by ([`LayerChoice`]): the file's own by
    /// default. The page census runs on the page interpreter, so whatever of it depends on
    /// visibility (the inks, the compositor signs) follows this choice, as it would on a copy of
    /// the file with those states. The equality of `Options` compares it, so a kept page record
    /// ([`KeptDocument`]) is kept per choice. The render applies neither `/RBGroups` nor `/Locked`:
    /// those are rules of a viewer's user interface (ISO 32000-2 §8.11.4.3, Table 99).
    pub layers: LayerChoice,
    /// Which filter the images go through ([`ImageFilter`]): as the file asks by default. Under
    /// [`ImageFilter::Off`] every image and stencil mask, an `/SMask` and an inline image included,
    /// is drawn as in a file without `/Interpolate`, with the warnings, refusals and [`Spent`] of
    /// that file, and a reduction in a tiling pattern cell is not filtered either. No warning tells
    /// of the option: the key is a hint a processor may ignore (ISO 32000-2 §8.9.5.3). A key that
    /// is not a boolean is refused as without the option.
    ///
    /// A preview averages k × k raster pixels per output pixel, so above k = 1 an output pixel on
    /// a sample edge mixes two samples under `Off` too: sample values come from `max_k` 1.
    pub image_filter: ImageFilter,
    /// The side of one pixel of the finished picture in pixels of this raster, for a caller that
    /// draws at k times the resolution and averages blocks of k × k pixels afterwards: k, 1 to 16,
    /// otherwise `render.options`. 1 by default: the raster is the picture.
    ///
    /// The raster is the finished picture times k, so its sides are those of [`geometry`] with the
    /// same options, this one included: k times the sides at 1/k of the resolution, which can be
    /// more or less than the page alone takes at the whole resolution. The page, its canvas and the
    /// CropBox clip on whole pixels of the finished picture: a pixel at such a side is painted as
    /// in a raster of k = 1, whole or not at all, and the content does not move in the picture.
    ///
    ///
    /// Of the content it reaches only strokes: a line of width 0 is this many pixels wide (one
    /// device pixel, ISO 32000-2 8.4.3.2), and so is a line under one pixel of the finished picture
    /// with `/SA true` (10.7.5); every other width stays as it is.
    ///
    /// The straight horizontal and vertical lines of such strokes, and with `/SA true` those of any
    /// width, stand on whole pixels of the finished picture, a whole number of them thick (10.7.5):
    /// the nearest place, on a tie the one to the right and down. The blocks start at column 0 and
    /// row 0 of the whole page's raster; a caller whose blocks start elsewhere sees a line spread
    /// over two pixels. Above 1 a path with a slant, a curve or an edge of its clip along one of
    /// its lines stays where it is, and so do Type 3 glyphs, stroked text and pattern cells. At 1
    /// every horizontal and vertical line with `/SA true` is that thick, in those too, and one on
    /// an edge of its clip or of the page stands on the pixel inside; slanted and curved pieces
    /// mark every pixel they touch. With [`Options::gs_mode`] strokes do not read it; the raster
    /// and the clips do.
    pub output_pixel: u8,
    /// The paints of the page left out, by name ([`ifpdf_content::PaintName`]): empty by default. An
    /// explicit choice of the caller, such as an object hidden to show what lies under it. The names
    /// are of the page rendered; one that names no paint of it does nothing. A paint left out puts
    /// down nothing on any plate, a `Do` nothing of all it draws, and a group is composed without
    /// it. The clip, the text position and the graphics state go on as they would: a path with `W`
    /// still clips, a text still moves the pen and in the modes 4 to 7 still clips.
    ///
    /// The census reads no set, so what is chosen for the whole page stays: a plate whose objects
    /// are all left out stays, at zero, a page composed for one transparent object is composed
    /// without it too, and a page refused for one object is refused without it too.
    /// [`Rendered::omitted`] and [`Rendered::repaired`] hold no record of a paint left out, but for
    /// an inline image that took in the content after it: that record speaks of the content and
    /// stays. [`Rendered::warnings`] may still name a paint left out.
    pub left_out: ifpdf_content::PaintNames,
}

/// Which filter the images of a render go through ([`Options::image_filter`]).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ImageFilter {
    /// As the file asks: `/Interpolate true`; with [`Options::gs_mode`] also the reduction of an
    /// image in a tiling pattern cell without the key, as gs does. A stencil mask is not filtered
    /// but drawn as under [`ImageFilter::OffMasksSmoothed`] where gs does so: in a tiling pattern
    /// cell, painted with a tiling pattern, and in a Type 3 glyph with `d1` of a size the gs glyph
    /// cache takes (none under [`Keys::no_glyph_cache`]). Own drawing: gs does filter a mask with
    /// the key in a cell whose raster is over 10,000,000 bytes or whose resources name a blend
    /// mode, on some devices.
    #[default]
    Document,
    /// No filter: each painted pixel of an image or stencil mask takes one sample.
    Off,
    /// `Off`, but a stencil mask with `/Interpolate true` at more than 2 pixels per sample is first
    /// smoothed into 4 × 4 samples per sample, as gs `-dNOINTERPOLATE` leaves it.
    OffMasksSmoothed,
    /// An image is reduced by its greatest tint, for a search of a plate for lone dots: a pixel of
    /// the raster takes for each ink the greatest value of all samples it meets, after their
    /// conversion to the plates; on a gray or RGB device, and in a group of such a space, the least
    /// of each additive component; in a luminosity mask the other way round, towards the light. It
    /// is for every image, stencil mask, `/Mask`, `/SMask` and inline image.
    ///
    /// This departs from ISO 32000-2, 10.7.4, by which a pixel takes the one sample at its centre:
    /// of a plate of 2400 ppi drawn at 240 that is one sample of a hundred, and a lone dot is lost.
    /// The caller chose it, so no warning tells of it. `/Interpolate` has no effect. With
    /// [`Options::gs_mode`] it is refused (`render.options`): gs has no such picture.
    ///
    /// Along an axis where a sample is a pixel or more the rule of the centre stays. Along a finer
    /// one an image grows by up to a pixel a side, and tints are overstated where a mask or a colour
    /// key ends within a pixel, and under an `/SMask`.
    ///
    /// It does not give back a dot that another object covers, also one of tint 0; one that the
    /// blend mode makes of the lesser tint (Difference, Exclusion) or of several channels at once
    /// (Hue, Saturation, Color, Luminosity); one under a pixel painted in part inside a transparency
    /// group, a pattern cell or a glyph.
    ///
    /// An image turned by another angle than 90 degrees takes a buffer of 2 bytes for each channel it
    /// paints and 1 more for every pixel of its visible area, and 1 more a channel where its samples
    /// differ in the channels they paint; one with a `/Matte` takes 2n + 4 bytes a sample of the
    /// whole image, n its components: raise [`Limits::memory`] by it.
    Greatest,
}

/// Which states of optional content a render draws by ([`Options::layers`]).
pub use ifpdf_model::{AnnotationChoice, LayerChoice};

/// Rollbacks of the transparency rules: each flag changes one rule to the 'naive' one; a render
/// with a rollback must give a different hash.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rollback {
    /// Enabling by what was drawn, not by the resources (V2).
    pub by_drawn: bool,
    /// `/BM` as an array in the resources — a flag (V8).
    pub array_sign: bool,
    /// The `/CS` of a non-isolated group takes effect (G2).
    pub nonisolated_space: bool,
    /// Under a mask — the alpha of the object, not of the group (MK12).
    pub mask_object_alpha: bool,
    /// An object of an 'any process' space with `op` — without overprint, as gs (OP).
    pub process_no_overprint: bool,
    /// Text without a `TK` group (§10; ISO 32000-1 §9.3.8): each glyph is an object of the parent.
    pub no_text_group: bool,
    /// A `B` stroke with a shading pattern fill without an implicit group — a single `S` (the
    /// 'transparent painting' flag by `OP`), not part of `B`.
    pub pattern_b_stroke_alone: bool,
    /// An image with `op` and its own `/SMask` outside the gs overprint space: in the gs mode
    /// `op` is kept (the gs rule — drop `op`).
    pub image_smask_op_space_kept: bool,
    /// An image with `op` and its own `/SMask` in a mode other than Normal: in the gs mode the
    /// mode is kept (the gs rule — Normal).
    pub image_smask_op_mode_kept: bool,
    /// An image or stencil mask with `op` under a state mask: in the gs mode `op` is kept (the gs
    /// rule — drop `op`).
    pub image_state_mask_op_kept: bool,
    /// The gs mode: a fill with a shading pattern in a shading group keeps `op`, as by the standard
    /// (outside the gs mode the flag has no effect).
    pub gs_pattern_keeps_op: bool,
    /// The gs mode: the shading group frame does not clip a fill with a shading pattern, as by the
    /// standard (outside the gs mode the flag has no effect).
    pub gs_pattern_uncut: bool,
    /// The gs mode: a pixel touched by k segments of a fill row is painted once, as by the standard
    /// (outside the gs mode the flag has no effect).
    pub gs_single_paint: bool,
    /// SoftLight at 16 bits — the gs formula in the work too, not ISO 32000-1 §11.3.5 (the gs error
    /// O13 is then not counted).
    pub softlight16_iso: bool,
    /// TT 1/3 tiling patterns outside the constant spacing mode — by ⌊k·s⌋, as gs, not by the
    /// constant step of Table 75 of ISO 32000-1. On a turned or skewed lattice, by the exact
    /// step rounded for each tile and a cell cut to a whole size.
    ///
    pub tiling_tt1_spacing: bool,
    /// Tiling patterns under the compositor, the pattern resources without `ca`, `CA`, `/SMask` —
    /// the gs rule (a group per tile, also when the blend mode of the painting is not Normal; with
    /// `/BM` in the resources — a cell with the `ca` of the first drawing without a group), not one
    /// group of ISO 32000-2 §11.6.7.
    pub tiling_overlap_alpha: bool,
    /// Tiling patterns under the compositor, with transparency in the pattern resources — a cell
    /// with the `ca`, `CA` of the first drawing, and the tile group, when the painting mode is not
    /// Normal, in the Normal mode, as gs, not with 1 and the painting mode.
    ///
    pub tiling_inherit_alpha: bool,
    /// A group per tile instead of one per region.
    pub tiling_group_per_tile: bool,
    /// Every tile of a tiling pattern runs the cell: without the sample of the cell, on a turned
    /// lattice and under the compositor (D7) too.
    ///
    pub tiling_raster_off: bool,
    /// The colour kinds that take the gs rule, by the rollback name of the stand: they are put into
    /// the set of every render ([`Options::color_gs`]).
    pub color_gs: ifpdf_color::ColorGs,
}

//
//
type StandFlag = fn(&mut Rollback) -> &mut bool;
const STAND_ROLLBACKS: &[(&str, StandFlag)] = &[
    ("pattern_b_stroke_alone", |r| &mut r.pattern_b_stroke_alone),
    ("image_smask_op_space_kept", |r| {
        &mut r.image_smask_op_space_kept
    }),
    ("image_smask_op_mode_kept", |r| {
        &mut r.image_smask_op_mode_kept
    }),
    ("image_state_mask_op_kept", |r| {
        &mut r.image_state_mask_op_kept
    }),
    ("gs_pattern_keeps_op", |r| &mut r.gs_pattern_keeps_op),
    ("gs_pattern_uncut", |r| &mut r.gs_pattern_uncut),
    ("gs_single_paint", |r| &mut r.gs_single_paint),
    ("softlight16_iso", |r| &mut r.softlight16_iso),
    ("tiling_tt1_spacing", |r| &mut r.tiling_tt1_spacing),
    ("tiling_overlap_alpha", |r| &mut r.tiling_overlap_alpha),
    ("tiling_inherit_alpha", |r| &mut r.tiling_inherit_alpha),
    ("tiling_group_per_tile", |r| &mut r.tiling_group_per_tile),
    ("tiling_raster_off", |r| &mut r.tiling_raster_off),
];

impl Rollback {
    /// A stand rollback: the names of this task's flags separated by commas, as
    /// `PDFE_STAND_ROLLBACK`; empty names are skipped, an unknown one — an error with it.
    #[doc(hidden)]
    pub fn from_stand(names: &str) -> Result<Rollback, String> {
        let mut rollback = Rollback::default();
        for name in names.split(',').map(str::trim).filter(|n| !n.is_empty()) {
            //
            if let Some(kind) = ifpdf_color::ColorKind::from_name(name)
                && kind.has_gs_code()
            {
                rollback.color_gs = rollback.color_gs.with(kind);
                continue;
            }
            let Some((_, flag)) = STAND_ROLLBACKS.iter().find(|(known, _)| *known == name) else {
                let kinds = ifpdf_color::ColorKind::ALL
                    .into_iter()
                    .filter(|kind| kind.has_gs_code())
                    .map(ifpdf_color::ColorKind::name);
                let known: Vec<&str> = STAND_ROLLBACKS
                    .iter()
                    .map(|(n, _)| *n)
                    .chain(kinds)
                    .collect();
                return Err(format!(
                    "unknown rollback '{name}'; available: {}",
                    if known.is_empty() {
                        "none".to_string()
                    } else {
                        known.join(", ")
                    }
                ));
            };
            *flag(&mut rollback) = true;
        }
        Ok(rollback)
    }

    /// The names of the stand rollback flags in effect ([`Rollback::from_stand`]).
    #[doc(hidden)]
    pub fn stand_names(&self) -> Vec<&'static str> {
        let mut rollback = *self;
        STAND_ROLLBACKS
            .iter()
            .filter(|(_, flag)| *flag(&mut rollback))
            .map(|(name, _)| *name)
            .chain(self.color_gs.kinds().map(ifpdf_color::ColorKind::name))
            .collect()
    }
}

/// The label of the not-ready items of a proof profile ([`ifpdf_color::Overrides::proof`]):
/// [`PROOF_WITH_TRANSPARENCY`] and [`PROOF_ON_DEVICE`].
pub const PROOF_TASK: &str = "Soft proof";

/// The not-ready item of a page that goes to the transparency compositor in a run with a proof
/// profile and an output profile of an object kind ([`ifpdf_color::KindColor::output`]) other than
/// the output profile: a composed pixel has no kind, so its last conversion has no profile to go
/// to. Such a page without the output profile of the kind renders. A `draft` render leaves that
/// profile out and names the item in [`Rendered::skipped`].
pub const PROOF_WITH_TRANSPARENCY: &str =
    "proof profile with transparency and an output profile of an object kind";

/// The not-ready item of a proof profile on an RGB or gray device ([`Process::Rgb`],
/// [`Process::Gray`]): only the plates of a CMYK device take one. A `draft` render names it in
/// [`Rendered::skipped`].
pub const PROOF_ON_DEVICE: &str = "proof profile on an RGB or gray device";

/// What the page asks of its proof profile and the engine does not render: refused, and in a
/// `draft` named as skipped.
fn proof_missing(options: &Options, composing: bool) -> Option<Missing> {
    let color = options.keys.color.as_ref().filter(|_| composing)?;
    let proof = color.proof.as_ref()?;
    let output = options.profiles.bytes().output;
    let kind = ifpdf_color::Kind::ALL.iter().any(|&kind| {
        (color.kind(kind).output.as_ref()).is_some_and(|profile| profile[..] != *output)
    });
    let text = if options.process != Process::Cmyk {
        PROOF_ON_DEVICE
    } else if kind && proof[..] != *output {
        PROOF_WITH_TRANSPARENCY
    } else {
        return None;
    };
    Some(Missing {
        task: PROOF_TASK,
        features: Vec::new(),
        kinds: vec![text.to_owned()],
    })
}

/// A substitution of a non-embedded simple font outside the map in a font note (class 2): by
/// the descriptor flags. The stand counts such notes as the line 'text by substitution'.
///
#[doc(hidden)]
pub const SUBSTITUTE_FLAGS: &str = " by flags";
/// The same — a gs alias (`Helv` → `Helvetica`).
#[doc(hidden)]
pub const SUBSTITUTE_ALIAS: &str = " by an alias";
/// A non-embedded CID font: the font note ends with this text; the stand puts the class 'by
/// decision' by it (the twin — gs with the same TTF).
#[doc(hidden)]
pub const SUBSTITUTE_CJK: &str = "substituted with PDFE CJK Sans (by decision)";

/// The code of a gs repair (`docs/guide/codes.md`).
pub(crate) const GS_REPAIR: &str = "pdf.gs_repair";
/// The count of substituted CID characters drawn empty (no glyph in the set) — as a separate
/// record.
#[doc(hidden)]
pub const SUBSTITUTE_CJK_BLANK: &str =
    "glyphs drawn blank: no glyph in PDFE CJK Sans (by decision)";

/// The kind of a `pdf.by_standard` record that has a gs mode rule ([`Options::gs_mode`]).
///
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GsModeRecord {
    /// A short kind code for the stand report.
    pub code: &'static str,
    /// The text of a `pdf.by_standard` record (`Warning::text`), byte for byte; of the kind
    /// `annotation_blend`, whose record names the mode, its start.
    pub text: &'static str,
}

/// The kinds of `pdf.by_standard` records with a gs mode rule: only they and the stroke count
/// [`Spent::stroke_gs_differs`] open the comparison gate for the stand in the gs mode. A record of
/// a kind without a gs mode rule does not open the gate: otherwise an error of the standard branch
/// would hide behind another record on the same page. A kind enters here at the step where its rule
/// is ready. An image and stencil mask with `op` under a mask. A fill with a shading pattern in a
/// shading group (R2, R3), a cut under a mask (R3), a pixel of k row segments — k paintings (R4).
///
#[doc(hidden)]
pub const GS_MODE_RECORDS: &[GsModeRecord] = &[
    GsModeRecord {
        code: "image_smask_op_space",
        text: device::compose::IMAGE_SMASK_OP_SPACE,
    },
    GsModeRecord {
        code: "image_smask_op_mode",
        text: device::compose::IMAGE_SMASK_OP_MODE,
    },
    GsModeRecord {
        code: "image_state_mask_op",
        text: device::compose::IMAGE_STATE_MASK_OP,
    },
    GsModeRecord {
        code: "image_mask_fit",
        text: device::compose::IMAGE_MASK_FIT,
    },
    GsModeRecord {
        code: "pattern_group",
        text: device::compose::SHADING_PATTERN_GROUP,
    },
    GsModeRecord {
        code: "pattern_mask_cut",
        text: device::compose::PATTERN_MASK_CUT,
    },
    GsModeRecord {
        code: "double_paint",
        text: device::compose::DOUBLE_PAINT,
    },
    GsModeRecord {
        code: "glyph_d0_group",
        text: device::compose::GLYPH_D0_GROUP,
    },
    GsModeRecord {
        code: "tiling_tt1_spacing",
        text: device::TILING_TT1_SPACING,
    },
    GsModeRecord {
        code: "tiling_overlap_alpha",
        text: device::TILING_OVERLAP_ALPHA,
    },
    GsModeRecord {
        code: "tiling_inherit_alpha",
        text: device::TILING_INHERIT_ALPHA,
    },
    GsModeRecord {
        code: "image_cell_fit",
        text: image::CELL_FIT,
    },
    GsModeRecord {
        code: "image_centres",
        text: image::CENTRES,
    },
    GsModeRecord {
        code: "mask_no_g_stroke_ca",
        text: device::compose::MASK_NO_G_STROKE_CA,
    },
    GsModeRecord {
        code: "ko_iso_zero",
        text: device::compose::KO_ISO_ZERO,
    },
    GsModeRecord {
        code: "mask_after_q",
        text: device::compose::MASK_AFTER_Q,
    },
    //
    GsModeRecord {
        code: "own_unmarked",
        text: ifpdf_content::ANNOT_OWN_UNMARKED,
    },
    GsModeRecord {
        code: "own_comb",
        text: ifpdf_content::ANNOT_OWN_COMB,
    },
    GsModeRecord {
        code: "own_mk_r",
        text: ifpdf_content::ANNOT_OWN_MK_R,
    },
    GsModeRecord {
        code: "link_c_empty",
        text: ifpdf_content::ANNOT_LINK_C_EMPTY,
    },
    GsModeRecord {
        code: "invisible",
        text: ifpdf_content::ANNOT_INVISIBLE_HIDES,
    },
    // The two `Link` frames gs draws solid and square.
    GsModeRecord {
        code: "link_underline",
        text: ifpdf_model::ANNOT_LINK_UNDERLINE,
    },
    GsModeRecord {
        code: "link_rounded",
        text: ifpdf_model::ANNOT_LINK_ROUNDED,
    },
    // What gs neither applies nor composes the page for.
    GsModeRecord {
        code: "annotation_blend",
        text: ifpdf_content::ANNOT_BLEND_START,
    },
    GsModeRecord {
        code: "annotation_composes",
        text: ANNOTATION_COMPOSES_BY_STANDARD,
    },
    GsModeRecord {
        code: "content_composes",
        text: CONTENT_COMPOSES_BY_STANDARD,
    },
    GsModeRecord {
        code: "blend_array",
        text: BLEND_ARRAY_BY_STANDARD,
    },
    GsModeRecord {
        code: "far_chain",
        text: FAR_CHAIN_BY_STANDARD,
    },
];

/// A `pdf.by_standard` record of the exact sub-count of kind Ts1: the start of the text; after it
/// — the number of events.
#[doc(hidden)]
pub const GRAY_BY_STANDARD: &str = "by the standard (ISO 32000-2 §10.3.2 → §10.4.2.3: DeviceGray → K = 1 − g; §11.7.2): DeviceGray converted to K = 1 − g; colour events: ";
/// The record of an ICCBased gray among the exact sub-count of kind Ts1: the start of the text;
/// after it — the number of events.
#[doc(hidden)]
pub const GRAY_PROFILE_BY_STANDARD: &str = "by the standard (ISO 32000-2 §8.6.5.5): an ICCBased gray is converted through its profile, not to K = 1 − g; colour events: ";
/// A `pdf.by_standard` record of the 'first event' sub-count of Ts1 — an upper estimate: a set
/// row 'matched' with it is legitimate.
#[doc(hidden)]
pub const GRAY_FIRST_BY_STANDARD: &str = "by the standard (ISO 32000-2 §10.3.2 → §10.4.2.3: DeviceGray → K = 1 − g), from the first gray event of the page under an intent other than Relative (an upper estimate); colour events: ";

/// A `pdf.by_standard` record of kind Ts2: the start of the text; after it — the number of events.
///
#[doc(hidden)]
pub const LAB_BY_STANDARD: &str = "by the standard (ISO 32000-2 §8.6.5.4; ICC.1:2022 §6.2.1: Lab relative to /WhitePoint, linear Bradford to D50); colour events: ";
/// A `pdf.by_standard` record of kind Ts3: the start of the text; after it — the number of events.
///
#[doc(hidden)]
pub const CAL_BY_STANDARD: &str = "by the standard (ISO 32000-2 §8.6.5.2–§8.6.5.3; ICC.1:2022 §6.2.1: CalRGB and CalGray use the exact gamma, linear Bradford to D50); colour events: ";
/// A `pdf.by_standard` record of kind Ts4: the start of the text; after it — the number of events.
///
#[doc(hidden)]
pub const INTENT_DO_BY_STANDARD: &str = "by the standard (ISO 32000-2 §11.6.6: the group buffer is converted to the parent by the intent of the state at Do, an image group with /Matte uses its /Intent); buffer conversions: ";

/// A `pdf.by_standard` record of kind T6: the start of the text; after it — the number of
/// executions of a pattern cell inside a cell of the same object with a different origin
/// ([`Spent::pattern_nested`]). The gs mode gate is opened by the count, not by the text of the
/// record.
#[doc(hidden)]
pub const PATTERN_NESTED_BY_STANDARD: &str = "by the standard (ISO 32000-2 §8.7.3.1, step b: a pattern cell starts from the state at the start of its parent stream, a pattern colour in it paints also inside the cell of the same pattern); cells: ";

/// A `pdf.by_standard` record of kind Ts5: the start of the text; after it — the number of
/// events.
#[doc(hidden)]
pub const NAMES_BY_STANDARD: &str = "by the standard (ISO 32000-2 §8.6.6.4: the special colourant names are only All and None; an empty name, N, No, Non are colourants with their own plate); colour events: ";

/// Record `pdf.by_standard` of T4: the start of the text, followed by the number of `gs`
/// operators whose `TK` inside a text object was ignored ([`Spent::tk_in_text`]). The
/// gs-mode gate opens by the count, not by the text.
#[doc(hidden)]
pub const TK_IN_TEXT_BY_STANDARD: &str = "by the standard (ISO 32000-2 §9.3.8: TK set by operator gs between \
     BT and ET is ignored); uses of operator gs: ";

/// A `pdf.by_standard` record of kind Ts6: the start of the text; after it — the number of
/// resource lookups.
#[doc(hidden)]
pub const FORM_RESOURCES_BY_STANDARD: &str = "by the standard (ISO 32000-2 §7.8.3: a form without /Resources takes the resources of the page, wherever it is called from); resource lookups where the resources of the calling stream give another result: ";

/// Record `pdf.by_standard` of kind C7: the start of the text; the count of spaces
/// follows.
#[doc(hidden)]
pub const ICC_ALTERNATE_BY_STANDARD: &str = "by the standard (ISO 32000-2 §8.6.5.5, Table 65: \
     a profile the engine does not process gives way to /Alternate of any valid space but \
     Pattern); spaces: ";

/// Record `pdf.by_standard` of kind C8: the start of the text; the count of points
/// follows.
#[doc(hidden)]
pub const LUMINOSITY_BY_STANDARD: &str = "by the standard (ISO 32000-2 §11.3.5.3, Table 135: \
     Hue, Saturation, Color and Luminosity by Lum, SetLum, ClipColor, Sat and SetSat in real \
     numbers, rounded once); points where intermediate rounding would give another result: ";

/// Record `pdf.by_standard` of kind C9: the start of the text; the count of pages (1)
/// follows.
#[doc(hidden)]
pub const PAGE_CS_BY_STANDARD: &str = "by the standard (ISO 32000-2 §11.4.7, Table 145: the \
     page group colour space is honoured, the page is composed in it and converted to the \
     output relative colorimetric); pages: ";

/// A transfer function of an ExtGState (a page's `gs` or a shading pattern's) is not applied,
/// once per page.
pub(crate) const TRANSFER_BY_STANDARD: &str = "by the standard (ISO 32000-2 3.15, 10.5: /TR and /TR2 are deprecated and ignored): the default transfer stays";

/// Record `pdf.by_standard` of kind C11: the start of the text; the count of colour events
/// follows.
#[doc(hidden)]
pub const BPC_KEY_BY_STANDARD: &str = "by the standard (ISO 32000-2 §8.6.5.9: \
     /UseBlackPtComp ON and OFF decide black point compensation over the processor default); \
     colour events whose link mode the key changed: ";

/// Record `pdf.by_standard` of kind C12: the start of the text; the count of colour events
/// follows.
#[doc(hidden)]
pub const BPC_ISO_BY_STANDARD: &str = "by the standard (ISO 32000-2 §8.6.5.9: black point \
     compensation follows ISO 18619; at Perceptual and Saturation its black points and mapping); \
     colour events through such a link: ";

/// Record `pdf.by_standard` of kind C10: the start of the text; the count of events
/// follows.
#[doc(hidden)]
pub const GROUP_CIE_BY_STANDARD: &str = "by the standard (ISO 32000-2 §11.7.2: in a group \
     whose blending space is CIE-based, a Device object or a Device group space with the \
     same number of components is in the nearest CIE-based space of the group and its \
     ancestors, DeviceCMYK keeps overprinting and Cyan, Magenta, Yellow, Black are the \
     components of an ICCBased CMYK group); events: ";

/// The gs error codes O1–O13 by place in [`Spent::compose_gs_differs`].
///
const GS_ERROR_CODES: [&str; ifpdf_blend::GS_ERRORS] = [
    "O1", "O2", "O3", "O4", "O5", "O6", "O7", "O8", "O9", "O10", "O11", "O12", "O13",
];

/// The note code: DeviceGray or DeviceCMYK replaced by `/DefaultGray` or `/DefaultCMYK` of a file
/// with
/// a profile that is not equal to the output one.
///
pub const DEFAULT_APPLIED: &str = "render.default_applied";

/// The text of the note [`DEFAULT_APPLIED`] by key.
pub fn default_applied_text(key: ifpdf_content::DefaultKey) -> &'static str {
    match key {
        ifpdf_content::DefaultKey::Gray => {
            "the file's /DefaultGray is applied: DeviceGray is converted through its profile, a pure K may have become composite"
        }
        _ => {
            "the file's /DefaultCMYK is applied: DeviceCMYK is converted through its profile, a pure K may have become composite"
        }
    }
}

/// The [`DEFAULT_APPLIED`] notes of the page, once per key (Gray, then CMYK): `/DefaultGray`
/// ICCBased or CalGray — always, `/DefaultCMYK` ICCBased — if the profile bytes are not equal to
/// the bytes of the output one (as `Profiles::cmyk_identity`; the comparison — by the same path as
/// the `/CS` of a group). The interpreter's list (`Outcome::default_applied`), `/DefaultCMYK` of
/// JPX `colr` 12 and `/DefaultGray` of a 1-channel JPX without a supported `colr` box (image
/// render). In both modes; it does not open the gs mode gate.
fn default_applied(
    device: &mut device::Device<'_>,
    applied: &[(ifpdf_content::DefaultKey, Arc<ifpdf_content::ColorSpace>)],
) -> Result<Vec<ifpdf_model::Warning>, Error> {
    use ifpdf_content::{ColorSpace, DefaultKey};
    let cmyk = std::mem::take(&mut device.images.default_cmyk);
    let gray = std::mem::take(&mut device.images.gray_default_spaces);
    let jpx = cmyk
        .iter()
        .filter(|space| matches!(***space, ColorSpace::IccBased { .. }))
        .map(|space| (DefaultKey::Cmyk, space))
        .chain(
            gray.iter()
                .filter(|space| {
                    matches!(
                        ***space,
                        ColorSpace::IccBased { .. } | ColorSpace::CalGray(_)
                    )
                })
                .map(|space| (DefaultKey::Gray, space)),
        );
    let mut keys = std::collections::BTreeSet::new();
    for (key, space) in applied.iter().map(|(key, space)| (*key, space)).chain(jpx) {
        if keys.contains(&key) {
            continue;
        }
        // A default read as DeviceCMYK ([`Options::icc_cmyk`]) is not applied.
        if key == DefaultKey::Cmyk
            && let Some(converter) = device.converter.as_mut()
            && converter.cmyk_replaced(space)?
        {
            continue;
        }
        let output = key == DefaultKey::Cmyk
            && match device.converter.as_mut() {
                Some(converter) => {
                    matches!(converter.group_space(space)?, Ok(group) if group.is_output())
                }
                None => false,
            };
        if !output {
            keys.insert(key);
        }
    }
    Ok(keys
        .into_iter()
        .map(|key| warning(DEFAULT_APPLIED, default_applied_text(key).into()))
        .collect())
}

/// The comparison gate in the gs mode: the 'by the standard' count of the page and the kinds that
/// gave it, in order — strokes by the standard ([`Spent::stroke_gs_differs`], kind `stroke`), the
/// page's clip and shapes without an area ([`Spent::fill_gs_differs`], kind `fill`), gs errors
/// O1–O12 ([`Spent::compose_gs_differs`], the kind — the error code), `/DefaultGray`,
/// `/DefaultRGB`, `/DefaultCMYK` by the standard ([`Spent::default_gs_differs`]), a pattern colour
/// at the start of a cell of the same object ([`Spent::pattern_nested`], kind `pattern_nested`) and
/// `pdf.by_standard` records of the kinds [`GS_MODE_RECORDS`] (the text byte for byte, the kind —
/// its code). Records of other kinds do not open the gate. `TK` set by `gs` inside a text object
/// opens the gate by its count [`Spent::tk_in_text`], kind `tk_in_text`, right after
/// `pattern_nested`; its record [`TK_IN_TEXT_BY_STANDARD`] is not in [`GS_MODE_RECORDS`].
///
///
///
#[doc(hidden)]
pub fn gs_mode_gate(rendered: &Rendered) -> (u64, Vec<&'static str>) {
    let mut count = 0u64;
    let mut kinds = Vec::new();
    if rendered.spent.stroke_gs_differs > 0 {
        count = rendered.spent.stroke_gs_differs;
        kinds.push("stroke");
    }
    // The page's clip and shapes without an area by the standard.
    if rendered.spent.fill_gs_differs > 0 {
        count = count.saturating_add(rendered.spent.fill_gs_differs);
        kinds.push("fill");
    }
    let errors: &[u64; GS_ERROR_CODES.len()] = &rendered.spent.compose_gs_differs;
    for (&n, code) in errors.iter().zip(GS_ERROR_CODES) {
        if n > 0 {
            count = count.saturating_add(n);
            kinds.push(code);
        }
    }
    // `/DefaultGray`, `/DefaultRGB`, `/DefaultCMYK` by the standard: the kind `default_rgb`.
    //
    if rendered.spent.default_gs_differs > 0 {
        count = count.saturating_add(rendered.spent.default_gs_differs);
        kinds.push("default_rgb");
    }
    // A pattern colour at the start of a cell of the same object: the kind `pattern_nested` by
    // the count, as `default_rgb`; a record with a number is not in [`GS_MODE_RECORDS`].
    //
    if rendered.spent.pattern_nested > 0 {
        count = count.saturating_add(rendered.spent.pattern_nested);
        kinds.push("pattern_nested");
    }
    // `TK` set by `gs` inside a text object: kind `tk_in_text` by the count, like
    // `pattern_nested`.
    if rendered.spent.tk_in_text > 0 {
        count = count.saturating_add(rendered.spent.tk_in_text);
        kinds.push("tk_in_text");
    }
    // Kinds without a gs code do not open the gate.
    //
    for (kind, &n) in ifpdf_color::ColorKind::ALL
        .into_iter()
        .zip(&rendered.spent.color_gs_differs)
    {
        if kind.has_gs_code() && n > 0 {
            count = count.saturating_add(n);
            kinds.push(kind.name());
        }
    }
    for record in GS_MODE_RECORDS {
        let n = rendered
            .warnings
            .iter()
            .filter(|w| {
                w.code == ifpdf_content::BY_STANDARD
                    && (w.text == record.text
                        || record.text == ifpdf_content::ANNOT_BLEND_START
                            && w.text.starts_with(record.text))
            })
            .count() as u64;
        if n > 0 {
            count = count.saturating_add(n);
            kinds.push(record.code);
        }
    }
    (count, kinds)
}

//
fn kinds_with(
    a: &[u64; ifpdf_color::COLOR_KINDS],
    b: &[u64; ifpdf_color::COLOR_KINDS],
    f: fn(u64, u64) -> u64,
) -> [u64; ifpdf_color::COLOR_KINDS] {
    let mut out = *a;
    for (value, other) in out.iter_mut().zip(b) {
        *value = f(*value, *other);
    }
    out
}

impl Default for Options {
    fn default() -> Self {
        Options {
            ppi: 72,
            resolution: None,
            media: Media::Page,
            turn: 0.0,
            page_box: BoxKind::Media,
            crop_clip: true,
            page_space: false,
            bits: Bits::Eight,
            screen: false,
            contone_samples: false,
            annotations: AnnotationChoice::Print,
            draft: false,
            viewer_appearances: true,
            limits: Limits::default(),
            threads: 1,
            band_rows: 0,
            pass_rows: 0,
            pass_bytes: 0,
            free_restart: false,
            stream_bands: false,
            content: ifpdf_content::Limits::default(),
            profiles: Profiles::default(),
            color: ColorLimits::default(),
            bpc: false,
            keep_black: KeepBlack::OFF,
            icc_cmyk: IccCmyk::Convert,
            smooth_mask: false,
            fonts: FontLimits::default(),
            rollback: Rollback::default(),
            gs_mode: false,
            color_gs: ifpdf_color::ColorGs::NONE,
            unavailable: Vec::new(),
            process: Process::Cmyk,
            alpha: false,
            glyph_bitmap_in_compositor: false,
            keys: Keys::default(),
            cancel: ifpdf_host::Cancel::new(),
            window: None,
            rough_window: false,
            kept: None,
            translate: None,
            layers: LayerChoice::Document,
            image_filter: ImageFilter::Document,
            output_pixel: 1,
            left_out: ifpdf_content::PaintNames::default(),
        }
    }
}

impl Options {
    /// The parameters with the resolution `ppi`, the limits [`Limits::for_ppi`] and the colour
    /// limits [`ColorLimits::for_ppi`], the rest by default.
    ///
    /// # Examples
    ///
    /// ```
    /// use ifpdf_render::{Limits, Options};
    ///
    /// let options = Options::new(600);
    /// assert_eq!(options.ppi, 600);
    /// assert_eq!(options.limits, Limits::for_ppi(600));
    /// ```
    pub fn new(ppi: u32) -> Options {
        Options {
            ppi,
            limits: Limits::for_ppi(ppi),
            color: ColorLimits::for_ppi(ppi),
            ..Options::default()
        }
    }

    /// The resolution per axis (rx, ry) in ppi: `resolution` or `ppi` for both axes. The render
    /// takes the resolution only from here.
    pub fn axes(&self) -> [f64; 2] {
        match self.resolution {
            Some(pair) => pair,
            None => [f64::from(self.ppi); 2],
        }
    }
}

/// The samples of one plate by rows from top to bottom: colourant, 0 is none, 255 or 65535 is
/// 100 % (as `gsref::Samples`). With [`Process::Rgb`] and [`Process::Gray`] the values are
/// additive: 255 is white (for `Alpha`, opaque).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Samples {
    U8(Vec<u8>),
    U16(Vec<u16>),
}

impl Samples {
    pub fn len(&self) -> usize {
        match self {
            Samples::U8(values) => values.len(),
            Samples::U16(values) => values.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// A plate: the colourant name, the samples and the CMYK equivalent.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Plane {
    pub name: Name,
    pub samples: Samples,
    /// The CMYK equivalent of a colourant in frac 0…32760, as `%%SeparationColor` of `tiffsep`
    /// (its measurements Z1, Z2): a process one is 32760 on its own channel; a spot colourant is
    /// by its first registration (the space, the `/Colorants` entry, the intent at the moment of
    /// `cs`). The `tiffsep` composite is computed from it (Z3). With [`Process::Rgb`] and
    /// [`Process::Gray`] `None` is the additive output of the device, not a draft.
    ///
    ///
    ///
    ///
    ///
    ///
    pub equivalent: Option<[u16; 4]>,
}

/// The plates of a page: Cyan, Magenta, Yellow, Black, spot colourants in order of registration;
/// the capacity S and the free places.
///
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Plates {
    pub width: u32,
    pub height: u32,
    pub bits: Bits,
    /// The named plates: the process ones, then the spot colourants.
    pub planes: Vec<Plane>,
    /// The capacity S: the spot colourants and free places of `psdcmyk16`.
    pub capacity: usize,
    /// The free places: min(S, 60) − the number of spot colourants, not less than 0 (§1.4).
    pub free: usize,
    /// The common buffer of the free places (they are always equal): present if there are free
    /// places
    /// and `All` was set, or (16 bits) the page went through the compositor, where it is the plane
    /// of its free places; otherwise they are zeros. The set 'as `psdcmyk16`' is `free` copies if
    /// the buffer holds a colourant.
    ///
    pub shared: Option<Samples>,
}

impl Plates {
    /// The same plates without samples (`empty` — an empty buffer of the same bit depth).
    fn clone_head(&self, empty: &dyn Fn(&Samples) -> Samples) -> Plates {
        Plates {
            width: self.width,
            height: self.height,
            bits: self.bits,
            planes: self
                .planes
                .iter()
                .map(|plane| Plane {
                    name: plane.name.clone(),
                    samples: empty(&plane.samples),
                    equivalent: plane.equivalent,
                })
                .collect(),
            capacity: self.capacity,
            free: self.free,
            shared: self.shared.as_ref().map(empty),
        }
    }
}

/// The work of rendering a page; it does not depend on the order of calls and threads.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Spent {
    /// The samples written per page and the prices beside them ([`Limits::pixels`]): the raster's
    /// and the compositor's together.
    pub pixels: u64,
    /// The largest number of edges of one fill or clip area.
    pub edges: usize,
    /// The largest number of line records of one fill or clip area, with what a cut by a clip that
    /// is no rectangle counts as such ([`Limits::work`]).
    pub records: u64,
    /// The page work: edges, records, spans of images and the prices of objects ([`Limits::work`]).
    pub work: u64,
    /// The largest render memory estimate, bytes: the planes, the clip cache, the working
    /// structures of the fill and the colour caches.
    pub memory: u64,
    /// The colour conversion work.
    pub color: ColorSpent,
    /// The bytes decompressed by images per page ([`Limits::image_work`]).
    pub image_work: u64,
    /// The largest data or codec output of one image, bytes.
    pub image_bytes: u64,
    /// The strokes that reached the stroker.
    pub strokes: u64,
    /// The stroke segments of the page ([`Limits::stroke_segments`]).
    pub stroke_segments: u64,
    /// The edges of stroke pieces of the page ([`Limits::stroke_edges`]).
    pub stroke_edges: u64,
    /// The pixels of thin stroke segments of the page ([`Limits::stroke_thin_pixels`]).
    pub stroke_thin_pixels: u64,
    /// The hits of the 'gradient from strokes' recognizer by the memory written before a fill,
    /// an image or text: on a page with transparency in the resources the gs compositor would
    /// have erased this memory.
    ///
    pub gradient_after: u64,
    /// The strokes drawn by the standard where gs does otherwise
    /// (`ifpdf_raster::StrokeWork::gs_differs`): their pixels may differ from the reference.
    ///
    pub stroke_gs_differs: u64,
    /// The kinds of the rules counted in [`Spent::stroke_gs_differs`]: the page note names
    /// each with its clause and what gs does.
    pub stroke_kinds: ifpdf_raster::StrokeKinds,
    /// Of them, the glyph path strokes (`Tr` 1, 2, 5, 6) where the ISO 32000-1 §9.3.6 rule
    /// replaced the gs rule: the pen and the dash in user space, fill and stroke
    /// by glyph. An upper estimate: the order of fill and stroke is counted by the intersection
    /// of boxes, not of pixels.
    pub text_stroke_gs_differs: u64,
    /// The page whose clip holds the row that it covers by half at its top, and the fills and clips
    /// with a part without an area on a whole pixel coordinate, which paints the pixels it touches
    /// ([`ifpdf_raster::Coverage::Touched`]; ISO 32000-2 10.7.4): gs leaves both out. Not 0 where the
    /// pixels may differ from the reference; the number itself promises nothing, and may depend on the
    /// window. The gate kind `fill` ([`gs_mode_gate`]). In the gs mode ([`Options::gs_mode`]) 0.
    pub fill_gs_differs: u64,
    /// The font work.
    pub fonts: FontSpent,
    /// The soft masks built.
    pub masks: u64,
    /// The touched area of groups at composition, pixels.
    pub touched: u64,
    /// The compositor: the points where a gs error would have given another value, by kind: index i
    /// is kind O(i+1): gray buffer, a mask outside the box, `/Matte`, overprint, the parent shape,
    /// the alpha of a knockout group after a mask, a skip under a mask (O1–O7 are 16 bits only); a
    /// `TK` group with `op`, a nested group of a Type 3 glyph, the text stroke overprint by `op`,
    /// the alpha of the temporary stroke group (O9–O11 are by the object area, an upper estimate);
    /// an image group with `op` under its own `/SMask`; SoftLight 16 bits by the formula §16.4.
    /// Counted in the work (by the standard); in the gs mode ([`Options::gs_mode`]) zeros.
    ///
    ///
    ///
    ///
    ///
    ///
    pub compose_gs_differs: [u64; ifpdf_blend::GS_ERRORS],
    /// The compositor points of shape 1 and opacity 0 of an isolated group closed into a knockout
    /// group at an alpha other than 1: by ISO 32000-2 §11.4.6 they knock out to the initial backdrop,
    /// gs leaves them as they were (gate kind `ko_iso_zero`, [`gs_mode_gate`]). In the gs mode
    /// ([`Options::gs_mode`]) 0.
    pub ko_iso_zero: u64,
    /// The closes of an image or stencil mask group with `op` under a mask by a set of drawn
    /// channels that is not
    /// equal to all channels of the layer: the undrawn channels are kept.
    ///
    pub image_drawn_close: u64,
    /// The paintings where the space by `/DefaultGray`, `/DefaultRGB`, `/DefaultCMYK` by the
    /// standard (the resources of the current stream, ISO 32000-2 §8.6.5.6; Gray and CMYK in a soft
    /// mask group do not replace) is not what gs has (the chain of streams to the page):
    /// `ifpdf_content::Outcome::default_gs_differs`. In the gs mode ([`Options::gs_mode`]) 0.
    ///
    ///
    pub default_gs_differs: u64,
    /// The executions of a pattern cell inside a cell of the same object with another start (a
    /// pattern colour at the
    /// start of the cell, ISO 32000-2 §8.7.3.1 b): by the standard the cell is drawn, gs leaves
    /// it empty. `ifpdf_content::Outcome::pattern_nested`; the gate kind `pattern_nested`
    /// ([`gs_mode_gate`]). In the gs mode ([`Options::gs_mode`]) 0.
    pub pattern_nested: u64,
    /// `gs` operators inside a text object whose `TK` was ignored (ISO 32000-2 §9.3.8): gs
    /// applies it at once. `ifpdf_content::Outcome::tk_in_text`; gate kind `tk_in_text`
    /// ([`gs_mode_gate`]). In gs mode ([`Options::gs_mode`]) 0.
    pub tk_in_text: u64,
    /// The paintings where the standard rule of a colour kind differs from the gs rule, counted by
    /// the colour event; the place is the kind Ts1…Ts11
    /// ([`ifpdf_color::ColorKind::index`]). A kind in [`Options::color_gs`] is the gs rule, 0.
    pub color_gs_differs: [u64; ifpdf_color::COLOR_KINDS],
    /// The decompressed bytes of shading mesh streams ([`Limits::shade_bytes`]).
    pub shade_bytes: u64,
    /// The shading pieces and the cells of patches ([`Limits::shade_pieces`]).
    pub shade_pieces: u64,
    /// The executions of tiling pattern cells ([`Limits::tiles`]).
    pub tiles: u64,
}

/// The work of the page fonts: the count is logical and does not depend on cache hits.
///
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FontSpent {
    /// The glyph requests.
    pub loads: u64,
    /// The changes of the character matrix of a font.
    pub sizes: u64,
    /// The program bytes with repeats.
    pub programs: u64,
    /// The bytecode opcodes.
    pub opcodes: u64,
    /// The outline work of FreeType ([`FontLimits::outline_work`]).
    pub outline_work: u64,
    /// The bytecode runs.
    pub runs: u64,
    /// The bytes of the caches, FreeType and font information.
    pub memory: u64,
    /// The bytes of the face and glyph caches.
    pub cache: u64,
}

impl FontSpent {
    pub(crate) fn of(spent: &ifpdf_font::Spent) -> FontSpent {
        FontSpent {
            loads: spent.loads,
            sizes: spent.sizes,
            programs: spent.programs,
            opcodes: spent.opcodes,
            outline_work: spent.outline_work,
            runs: spent.runs,
            // The peak of program decompression — the temporary memory of fonts (a Flate bomb, A8).
            memory: spent.memory.saturating_add(spent.decode) as u64,
            cache: spent.cache as u64,
        }
    }
}

/// The work of colour conversion of a page.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ColorSpent {
    /// The function steps.
    pub function_ops: u64,
    /// The link builds (without the default links).
    pub links: u32,
    /// The decompressed bytes.
    pub decoded: u64,
    /// The largest memory estimate of the colour caches, bytes.
    pub memory: u64,
    /// The kind Ts1: the colour events where a gray by the standard differs from the gs rule at
    /// the render depth, an exact sub-count: those of `gray_device` and `gray_profile`, an event
    /// of both once.
    pub gray_exact: u64,
    /// The events of `gray_exact` of DeviceGray, K = 1 − g.
    pub gray_device: u64,
    /// The events of `gray_exact` of an ICCBased gray, through its profile.
    pub gray_profile: u64,
    /// The kind Ts1: the sub-count of the 'first event' is an upper estimate.
    pub gray_first: u64,
    /// The kind Ts2: the colour events where Lab relative to `/WhitePoint` differs from the Lab
    /// D50 of gs at the render depth.
    pub lab_white: u64,
    /// The kind Ts3: the colour events where CalRGB or CalGray by the profile of the standard
    /// differs from the gs profile at the render depth.
    ///
    pub cal: u64,
    /// The kind Ts4: the group buffer conversions by a link at an intent other than Relative:
    /// at `Do` of a group and at an image with `/Matte` (gs always uses Relative).
    ///
    pub intent_do: u64,
}

/// The source of the 'smooth colour' of a pixel: this source gave the last value of the pixel.
/// `render_stand` converts it to `gsref::smooth::Source`.
///
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Smooth {
    /// The `/Interpolate` filter.
    Interpolate,
    /// A shading of types 1–5 (types 2).
    Shade,
    /// Shading patches of types 6, 7.
    Patch,
}

/// The 'smooth colour' mask of a side: the source per pixel, by rows from top to bottom.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SmoothMask {
    pub width: u32,
    pub height: u32,
    /// `width × height`; `None` means a pixel outside the mask.
    pub sources: Vec<Option<Smooth>>,
}

/// The result of rendering a page.
#[derive(Clone, Debug)]
pub struct Rendered {
    pub plates: Plates,
    /// The warnings of the model, the interpreter, colour conversion and the render
    /// (`pdf.gs_reading`,
    /// `pdf.content`, `pdf.gs_limit`, `pdf.by_standard`, `render.draft`).
    pub warnings: Vec<Warning>,
    /// `pdf.gs_repair` of the interpreter, colour conversion and images. Without the 'draft' only
    /// the kinds drawn as gs draws them (the
    /// content kinds of [`ifpdf_content::Outcome::drawn`], the images of
    /// `ifpdf_image::Error::Drawn` and `ifpdf_image::Notes::drawn` with the prefix `image: `, the
    /// colour kinds of `ifpdf_color::Notes::drawn`); any other kind is a refusal naming it. In the
    /// 'draft' every kind.
    pub repairs: Vec<Warning>,
    /// What was skipped in the 'draft', by task; without the 'draft' it is empty.
    pub skipped: Vec<Missing>,
    pub spent: Spent,
    pub content: ifpdf_content::Spent,
    /// The 'smooth colour' mask ([`Options::smooth_mask`]); without it `None`.
    pub smooth: Option<SmoothMask>,
    /// The objects the page leaves out, wholly or in part, on a page it draws: one record per
    /// occurrence up to [`Omissions::MAX`] in birth order, then a count by reason
    /// (`docs/guide/omitted.md`). Inside a tiling pattern cell or a Type 3 glyph the record is
    /// the outer paint's, once per inner place and reason, whatever the tiles and glyph repeats.
    ///
    /// For one document and page the set (`list` and `more`, bounds included) is the same along
    /// these axes only: resolution, k of the preview, the window, threads, bands, passes and
    /// pass bytes (the memory plan and a served plan), and the kept store (put at one window
    /// and served at another, `replay_whole`). Four exceptions: (1) `matrix` is decided on the
    /// device chain, the one reason whose presence follows the resolution; (2) `draft` records
    /// of a pattern cell without device tiles and of the unmodelled kinds inside a Type 3 glyph
    /// may follow the resolution; (3) the bounds of records inside a `/FixedPrint` watermark
    /// appearance follow the target media; (4) a cell the device runs for no tile converts no
    /// colour, so a colour refusal inside it gives a record only where the resolution or the
    /// window give the cell a tile. Every other input may change the set: the
    /// document, the page, the layers, the image filter, the annotations, the draft, the
    /// reading mode, the limits, the keys, the paints left out by name ([`Options::left_out`]),
    /// the device kind (a device without a compositor drops soft masks, `ca` and `BM` without
    /// records) and the target, about which nothing is claimed.
    pub omitted: Omissions,
    /// The objects the page draws while something the file gives for them was skipped or replaced
    /// against the standard: one record per object and cause, at most [`RepairedSet::PER_DEFECT`]
    /// of a defect and [`RepairedSet::MAX`] in all, then a count by reason
    /// (`docs/guide/repaired.md`). The same along the axes of [`Rendered::omitted`], with its
    /// exceptions.
    pub repaired: RepairedSet,
    /// The objects a warning concerns that itself skipped, replaced or reread nothing: what it
    /// names takes effect as written ([`ifpdf_model::Repaired::is_note`]). The set speaks of the
    /// warning: one object may stand here and in [`Rendered::repaired`], whose limits and contract
    /// it has (`docs/guide/noted.md`).
    pub noted: RepairedSet,
    /// What of the plates and of their equivalents depends on the output profile, and the CMYK
    /// profiles of the page, of what the render processed: for a window, of the objects it does not
    /// skip. [`ifpdf_color::OutputDependence`] says what "yes" and "no" mean.
    pub output_dependence: OutputDependence,
}

/// A render refusal.
#[non_exhaustive]
#[derive(Clone, Debug)]
pub enum Error {
    /// The page has unfinished work (decision of 2026-11-27), and there is no 'draft'.
    NotReady(Vec<Missing>),
    /// The render limit `what`: `memory`, `edges`, `records`, `pixels`, `work`, `size`;
    /// stroke: `stroke_segments`, `stroke_edges`, `stroke_thin_pixels`,
    /// `stroke_width` (a half-width or a miter extension above 2⁴⁰ px); the colour limits
    /// [`ColorLimits`] by field name; the font limits [`FontLimits`] by `font_` and the
    /// field name.
    Limit {
        what: &'static str,
        need: u64,
        limit: u64,
    },
    /// A model or interpreter error, as it is.
    Pdf(ifpdf_model::Error),
    /// The render options are incompatible: the model of the output profile is not equal to
    /// [`Options::process`], `alpha` without `Rgb`, 16 bits with `Rgb` or `Gray`.
    ///
    Options(String),
    /// The caller set the cancel flag [`Options::cancel`]: the run stopped, and its outputs are
    /// incomplete. A render function returns it whenever the flag is set when it returns, whether
    /// the work inside finished, failed or stopped at a poll.
    Cancelled,
}

impl Error {
    /// The machine code: `render.not_ready`, `render.limit` or a model error code.
    pub fn code(&self) -> &'static str {
        match self {
            Error::NotReady(_) => "render.not_ready",
            Error::Limit { .. } => "render.limit",
            Error::Pdf(error) => error.kind.code(),
            Error::Options(_) => "render.options",
            Error::Cancelled => "render.cancelled",
        }
    }

    /// The rule "cancel wins": [`Error::Cancelled`] when `cancel` is set, else `result` as it
    /// is. Every entry function of a cancellable run maps its result by it.
    #[doc(hidden)]
    pub fn cancel_wins<T>(
        cancel: &ifpdf_host::Cancel,
        result: Result<T, Error>,
    ) -> Result<T, Error> {
        if cancel.is_cancelled() {
            Err(Error::Cancelled)
        } else {
            result
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotReady(missing) => {
                write!(f, "render.not_ready: {}{DRAFT_HINT}", census::list(missing))
            }
            Error::Limit { what, need, limit } => {
                write!(f, "render.limit: {what}: need {need}, limit {limit}")
            }
            Error::Pdf(error) => write!(f, "{}: {}", error.kind.code(), error.message),
            Error::Options(text) => write!(f, "render.options: {text}"),
            Error::Cancelled => write!(f, "render.cancelled: the run is cancelled"),
        }
    }
}

impl std::error::Error for Error {}

impl From<ifpdf_model::Error> for Error {
    fn from(error: ifpdf_model::Error) -> Self {
        Error::Pdf(error)
    }
}

impl From<ifpdf_color::Error> for Error {
    fn from(error: ifpdf_color::Error) -> Self {
        match error {
            ifpdf_color::Error::Limit { what, need, limit } => Error::Limit { what, need, limit },
            ifpdf_color::Error::Pdf(error) => Error::Pdf(error),
            // The profile of the engine (the caller), not of the file: the error codes are the same
            // (Contract item 3) — `pdf.unsupported` with a text about the profile.
            ifpdf_color::Error::Profile(text) => Error::Pdf(ifpdf_model::Error::new(
                ifpdf_model::ErrorKind::Unsupported,
                format!("engine profile: {text}"),
            )),
        }
    }
}

/// The `pdf.by_standard` text of a stroke: once per page, with the number of strokes drawn by ISO
/// 32000-2 where gs differs ([`Spent::stroke_gs_differs`]). It names, in a fixed order, the kinds
/// of rules that occurred on the page (`kinds`, and the glyph path strokes `text`), each with its
/// clause and what gs does; without such strokes — `None`.
///
fn stroke_by_standard(count: u64, kinds: ifpdf_raster::StrokeKinds, text: u64) -> Option<String> {
    // Every count has a kind: text strokes enter it together with `text`
    // (`Device::count_text_differs` and the pen of a glyph path stroke).
    debug_assert!(count == 0 || !kinds.is_empty() || text > 0);
    if count == 0 {
        return None;
    }
    let noun = if count == 1 { "stroke" } else { "strokes" };
    let mut items: Vec<String> = Vec::new();
    if kinds.adjust {
        items.push("table 51 and 10.7.5, no stroke adjustment unless /SA is set".into());
    }
    if kinds.thin {
        items.push("10.7.4, a stroke thinner than a pixel marks every pixel it touches".into());
    }
    if kinds.dash {
        items.push("8.4.3.6, dashes at any length and the array in order".into());
    }
    if kinds.width {
        items.push(
            "10.7.5, a line under /SA true is as thick as whole pixels allow, at least one".into(),
        );
    }
    // A stroke of a glyph path: an upper estimate
    // (`Spent::text_stroke_gs_differs`), 'up to N'.
    if text > 0 {
        items.push(format!(
            "9.3.6, glyphs stroked one at a time with the user-space line width and dash, up to \
             {text}"
        ));
    }
    Some(format!(
        "by the standard (ISO 32000-2: {}): {count} {noun}",
        items.join("; ")
    ))
}

/// The `pdf.by_standard` texts of the compositor: one record per gs error kind O1–O13 with a
/// count > 0 ([`Spent::compose_gs_differs`]), once per page.
fn compose_by_standard(
    differs: &[u64; ifpdf_blend::GS_ERRORS],
) -> impl Iterator<Item = String> + '_ {
    const KINDS: [&str; ifpdf_blend::GS_ERRORS] = [
        "§11.3.6, blending at backdrop alpha 1",
        "§11.6.5.2, a mask outside the group box: /BC through /TR",
        "§11.6.5.3, signed /Matte",
        "§11.7.4.2–3, the undrawn overprint channels are scaled by the alpha",
        "§11.3.7.3, group shape is Union",
        "§11.4.6, §11.4.8, in a knockout group the group alpha is from the top object",
        "§11.4.6 NOTE 5, outside the group shape the result does not change",
        "§9.3.8, a TK group is composed with Normal at alpha 1",
        "§11.7.4.3–4, a Type 3 glyph path is an elementary object with overprint",
        "Table 58, the stroke overprint is OP",
        "Table 58, §11.6.4.4, the stroke opacity is CA",
        "§11.3.6, §11.7.4.2: the undrawn channels of an image with op under a mask are 'colourant × alpha'",
        "§11.3.5, Table 136: SoftLight by the formula",
    ];
    differs
        .iter()
        .zip(KINDS)
        .filter(|(count, _)| **count > 0)
        .map(|(count, iso)| format!("by the standard (ISO 32000-1 {iso}); points {count}"))
}

/// A render warning: without file lines — flags and numbers.
/// The page note of a stroke beyond the gs working range; the text of a `matrix` record.
pub(crate) const STROKE_BEYOND_GS: &str = "a stroke with a path point or a piece corner beyond ±2^23 device pixels, or a CTM with ∞ or NaN: the path is cut by the page frame, the piece is computed exactly; with a non-finite CTM the stroke is not drawn";

pub(crate) fn warning(code: &'static str, text: String) -> Warning {
    Warning {
        code,
        text,
        object: None,
        offset: None,
    }
}

/// `Document` and `Options` are shared between threads: pages are rendered independently.
const _: fn() = || {
    fn shared<T: Send + Sync>() {}
    shared::<Options>();
    shared::<Rendered>();
    shared::<Document>();
};

/// The `pdf.by_standard` records of a page composed for what gs does not find, a text per cause.
///
const BLEND_ARRAY_BY_STANDARD: &str =
    "by the standard (ISO 32000-1 §11.3.5, §11.6.3): /BM as an array blends";
const ANNOTATION_COMPOSES_BY_STANDARD: &str = "by the standard (ISO 32000-2 §12.5.5, §11.6): the transparency of an annotation composes the page";
const CONTENT_COMPOSES_BY_STANDARD: &str = "by the standard (ISO 32000-2 §11.6, §7.3.10): the content paints transparency that the page resources do not show, as behind an entry that refers to a missing object: it composes the page";

/// The record of a page whose every sign lies past a reference chain longer than gs follows.
const FAR_CHAIN_BY_STANDARD: &str = "by the standard (ISO 32000-2 §7.3.10): a transparency value at the end of a chain of three or more references composes";

/// Whether the compositor is on for a page: a transparency sign in the resources by the gs rule,
/// or by the standard a `/BM` array in what is painted (`features`, the page's census signs), or
/// by the standard a page group colour space not equal to the output (the page group is read by
/// an `Interpreter::inks` run of the page when the other signs are absent). `features` hold too
/// the transparency of an appearance and of the rest of the content, which gs may not find
/// ([`ifpdf_content::compositor::content_composes`]). For the corpus census; the render decides
/// the same way.
///
pub fn compositor_enabled(
    doc: &Document,
    page: &Page<'_>,
    annotations: AnnotationChoice,
    features: &BTreeSet<Feature>,
) -> Result<bool, Error> {
    compositor_enabled_with(
        doc,
        page,
        annotations,
        features,
        None,
        &ifpdf_host::Cancel::new(),
    )
}

/// [`compositor_enabled`] with the page group colour space already read
/// (`ifpdf_content::Outcome::page_cs` of the caller's run, [`Composes::page`]); `None` — read
/// it here when the other signs are absent and the page `/Group` has a colour space key. The run
/// of that interpreter polls `cancel`.
pub(crate) fn compositor_enabled_with(
    doc: &Document,
    page: &Page<'_>,
    annotations: AnnotationChoice,
    features: &BTreeSet<Feature>,
    page_cs: Option<Option<&ifpdf_content::ColorSpace>>,
    cancel: &ifpdf_host::Cancel,
) -> Result<bool, Error> {
    let walked = gs_compositor::enabled(
        doc,
        page,
        annotations,
        false,
        false,
        &ifpdf_content::Limits::default(),
    )?;
    if walked.found || content_composes(features) {
        return Ok(true);
    }
    let color = color_options(&Options::default());
    match page_cs {
        Some(space) => page_cs_composes(doc, page, space, &color),
        None if page_group_channels(page).is_none() => Ok(false),
        None => {
            let mut interpreter = Interpreter::new(
                doc,
                ifpdf_content::Options {
                    annotations,
                    ..Default::default()
                },
            )?
            .value;
            // The page is drawn: the gs reading of what gs draws.
            interpreter.set_gs_reading(true);
            // The page the render draws, whatever the render's `Options::viewer_appearances`:
            // the border of a `Link`, and the nothing of its D4 shapes, changes neither the page
            // colour space nor the compositor signs, so the answer is the same with the switch
            // on or off.
            //
            //
            //
            //
            //
            interpreter.set_viewer_appearances(true);
            interpreter.set_cancel(cancel.clone());
            let outcome = interpreter.inks(page)?;
            page_cs_composes(doc, page, outcome.page_cs.as_deref(), &color)
        }
    }
}

/// The tint check of the target of `options`: an RGB or gray process paints every colourant
/// through the tint function of its space; a CMYK process the colourants of
/// [`Options::unavailable`], and every colourant inside a soft mask group on every CMYK device,
/// the plate devices with `unavailable` empty included. Outside a soft mask group a CMYK
/// process with its plates (`unavailable` empty) checks nothing. The render and the census of
/// `ifpdf-separate` take it from here.
///
///
#[doc(hidden)]
pub fn tint_check(options: &Options) -> Option<ifpdf_content::TintCheck> {
    Some(tint_check_from(options, None).0)
}

/// [`tint_check`] that starts from the state a census record keeps, with the handle of its own
/// state.
fn tint_check_from(
    options: &Options,
    state: Option<ifpdf_color::function::TintState>,
) -> (ifpdf_content::TintCheck, ifpdf_color::function::TintHandle) {
    use ifpdf_color::function::TintTarget;
    let target = match options.process {
        Process::Rgb | Process::Gray => TintTarget::Every,
        Process::Cmyk => TintTarget::These(
            options
                .unavailable
                .iter()
                .map(|name| ifpdf_model::Name::new(name.clone()))
                .collect(),
        ),
    };
    // The second question: the fault of the tint function at `cs` and `CS`, asked in every
    // reading.
    ifpdf_color::function::tint_check_from(options.color.color(), target, state)
}

/// The page group colour space `space` ([`ifpdf_content::Outcome::page_cs`]) turns the
/// compositor on by itself when it is not the output; the one decision is
/// [`ifpdf_color::page_group_composes`], shared with the `Blend::Keep` keep-black correction
/// of `ifpdf-transform`.
fn page_cs_composes(
    doc: &Document,
    page: &Page<'_>,
    space: Option<&ifpdf_content::ColorSpace>,
    color: &ifpdf_color::Options,
) -> Result<bool, Error> {
    Ok(ifpdf_color::page_group_composes(doc, page, space, color)?)
}

/// Options of the colour conversion of a render with `options`.
fn color_options(options: &Options) -> ifpdf_color::Options {
    ifpdf_color::Options {
        profiles: Arc::clone(&options.profiles.0),
        limits: options.color.color(),
        draft: options.draft,
        reading: ifpdf_color::Reading::Gs,
        bpc: options.bpc,
        keep_black: options.keep_black,
        icc_cmyk: options.icc_cmyk.clone(),
        overrides: options.keys.color.clone(),
        color_gs: color_gs(options),
    }
}

/// The colour kinds the render takes by gs.
fn color_gs(options: &Options) -> ifpdf_color::ColorGs {
    options.color_gs.union(options.rollback.color_gs)
}

/// The planes of an RGB or gray device: `Red`, `Green`, `Blue` and with `alpha` `Alpha`, or
/// `Gray`; `None` — CMYK plates.
fn device_planes(options: &Options) -> Option<usize> {
    match options.process {
        Process::Cmyk => None,
        Process::Rgb => Some(3 + usize::from(options.alpha)),
        Process::Gray => Some(1),
    }
}

/// The geometry of the options: the resolution axes are finite and at least 1; the page space —
/// only with an integer `ppi` and without a canvas; the canvas sides are finite and greater than
/// 0, for `Fixed` and `Fit` a side in pixels — no more than `MAX_SIDE`. Then [`check_turn`] and
/// [`check_translate`]. Otherwise `render.options`.
pub(crate) fn check_geometry(options: &Options) -> Result<(), Error> {
    check_canvas(options)?;
    check_turn(options)?;
    check_translate(options)
}

/// The turn: finite, from -45 to 45 degrees; other than 0 none with `page_space`,
/// `translate` or a medium of its own. Otherwise `render.options`.
fn check_turn(options: &Options) -> Result<(), Error> {
    let turn = options.turn;
    if !(turn.is_finite() && turn.abs() <= 45.0) {
        return Err(Error::Options(format!(
            "turn {turn}: a finite number of degrees from -45 to 45"
        )));
    }
    if turn == 0.0 {
        return Ok(());
    }
    let with = if options.page_space {
        "page_space".to_string()
    } else if options.translate.is_some() {
        "translate".to_string()
    } else if options.media != Media::Page {
        format!("the media {:?}", options.media)
    } else {
        return Ok(());
    };
    Err(Error::Options(format!("turn {turn}: not with {with}")))
}

fn check_canvas(options: &Options) -> Result<(), Error> {
    if let Some(pair) = options.resolution {
        if !pair.iter().all(|r| r.is_finite() && *r >= 1.0) {
            return Err(Error::Options(format!(
                "resolution per axis {pair:?}: each axis is a finite number not less than 1"
            )));
        }
        if options.page_space {
            return Err(Error::Options(
                "page_space only with an integer ppi and no resolution".into(),
            ));
        }
    }
    let Some([width, height]) = options.media.size() else {
        return Ok(());
    };
    if options.page_space {
        return Err(Error::Options(format!(
            "page_space only without a canvas, got {:?}",
            options.media
        )));
    }
    if !(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0) {
        return Err(Error::Options(format!(
            "canvas {:?}: the sides are finite numbers above 0",
            options.media
        )));
    }
    if let Some(pixels) = options.media.pixels(options.axes()) {
        let max = f64::from(ifpdf_raster::MAX_SIDE);
        if !pixels.iter().all(|v| *v <= max) {
            return Err(Error::Options(format!(
                "canvas {:?}: {} × {} pixels, a side is above {max}",
                options.media, pixels[0], pixels[1]
            )));
        }
    }
    Ok(())
}

/// The translation: both numbers finite, each at most `MAX_SIDE` pixels at its axis's
/// resolution; none with `page_space`, a fitted canvas or a window. Otherwise
/// `render.options`.
fn check_translate(options: &Options) -> Result<(), Error> {
    let Some([tx, ty]) = options.translate else {
        return Ok(());
    };
    let max = f64::from(ifpdf_raster::MAX_SIDE);
    let [rx, ry] = options.axes();
    let within = |v: f64, ppi: f64| v.is_finite() && (v * ppi / 72.0).abs() <= max;
    if !(within(tx, rx) && within(ty, ry)) {
        return Err(Error::Options(format!(
            "translate [{tx}, {ty}] pt: each number is finite and at most {max} pixels"
        )));
    }
    let with = if options.page_space {
        Some("page_space")
    } else if matches!(options.media, Media::Fit { .. }) {
        Some("a fitted canvas")
    } else if options.window.is_some() {
        Some("a window")
    } else {
        None
    };
    match with {
        Some(what) => Err(Error::Options(format!(
            "translate [{tx}, {ty}] pt: not with {what}"
        ))),
        None => Ok(()),
    }
}

/// The window: sides in 1 … `MAX_SIDE`, the origin in −`MAX_SIDE` … `MAX_SIDE`; none with
/// `page_space`, a fixed or fitted canvas, `smooth_mask` or `screen`. Otherwise
/// `render.options`.
fn check_window(options: &Options) -> Result<(), Error> {
    let Some(window) = options.window else {
        return Ok(());
    };
    let max = ifpdf_raster::MAX_SIDE;
    let side = |v: u32| (1..=max).contains(&v);
    let origin = |v: i32| i64::from(v).unsigned_abs() <= u64::from(max);
    if !(side(window.width) && side(window.height) && origin(window.x) && origin(window.y)) {
        return Err(Error::Options(format!(
            "window {window:?}: the sides are in 1 … {max}, the origin in −{max} … {max}"
        )));
    }
    let with = if options.page_space {
        Some("page_space")
    } else if matches!(options.media, Media::Fixed { .. }) {
        Some("a fixed canvas")
    } else if matches!(options.media, Media::Fit { .. }) {
        Some("a fitted canvas")
    } else if options.smooth_mask {
        Some("smooth_mask")
    } else if options.screen {
        Some("the screen input")
    } else {
        None
    };
    match with {
        Some(what) => Err(Error::Options(format!(
            "window {window:?}: not with {what}"
        ))),
        None => Ok(()),
    }
}

/// The options are compatible: the model of the output profile — [`Options::process`] (a profile
/// that cannot be read refuses by the former path), `alpha` — only with `Rgb`, 16 bit — only with
/// `Cmyk`, or with `Gray` under [`Options::screen`]; `screen` — only with 16 bits and `Gray` or
/// `Cmyk`. With `Cmyk` a non-CMYK output — the former refusal `pdf.unsupported` (test `rules.rs`
/// `engine_profiles_are_checked`), with `Rgb` and `Gray` — `render.options`.
///
fn check_options(options: &Options) -> Result<(), Error> {
    use ifpdf_color::link::Model;
    check_geometry(options)?;
    check_window(options)?;
    if !(1..=16).contains(&options.output_pixel) {
        return Err(Error::Options(format!(
            "output_pixel from 1 to 16, got {}",
            options.output_pixel
        )));
    }
    if options.alpha && options.process != Process::Rgb {
        return Err(Error::Options(format!(
            "alpha only with process Rgb, got {:?}",
            options.process
        )));
    }
    // 16 bits with `Gray` are only the screen input of `pbmraw` and `pngmono`.
    if options.bits == Bits::Sixteen
        && (options.process == Process::Rgb
            || (options.process == Process::Gray && !options.screen))
    {
        return Err(Error::Options(format!(
            "16 bits only with process Cmyk, or Gray with the screen input, got {:?}",
            options.process
        )));
    }
    if options.gs_mode && options.image_filter == ImageFilter::Greatest {
        return Err(Error::Options(
            "image_filter Greatest only without gs_mode".into(),
        ));
    }
    if options.screen && (options.bits != Bits::Sixteen || options.process == Process::Rgb) {
        return Err(Error::Options(format!(
            "the screen input only with 16 bits and process Gray or Cmyk, got {:?} with {:?}",
            options.bits, options.process
        )));
    }
    // The samples of a composite contone device are 8-bit samples.
    if options.contone_samples && options.bits != Bits::Eight {
        return Err(Error::Options(format!(
            "the composite contone samples only with 8 bits, got {:?}",
            options.bits
        )));
    }
    if let Ok(model) = options.profiles.0.output_model() {
        let want = match options.process {
            Process::Cmyk => Model::Cmyk,
            Process::Rgb => Model::Rgb,
            Process::Gray => Model::Gray,
        };
        if model != want && options.process == Process::Cmyk {
            return Err(Error::Pdf(ifpdf_model::Error::new(
                ifpdf_model::ErrorKind::Unsupported,
                format!("engine profile: output is {model:?}, not CMYK"),
            )));
        }
        if model != want {
            return Err(Error::Options(format!(
                "output profile model {model:?} is not equal to process {:?}",
                options.process
            )));
        }
    }
    Ok(())
}

/// Rendering of a page.
pub fn render(doc: &Document, page: &Page<'_>, options: &Options) -> Result<Rendered, Error> {
    render_measured(doc, page, options).0
}

/// The band work (additive counters of phase B, R4): `pixels` and `touched` of the compositor, the
/// 'gs differently' counters of the compositor.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct BandWork {
    pub(crate) pixels: u64,
    pub(crate) touched: u64,
    pub(crate) gs_differs: [u64; ifpdf_blend::GS_ERRORS],
    /// `ifpdf_blend::Work::luminosity_differs` of the bands.
    pub(crate) luminosity_differs: u64,
    /// `ifpdf_blend::Work::ko_iso_zero` of the bands.
    pub(crate) ko_iso_zero: u64,
}

impl BandWork {
    fn plus(mut self, other: &BandWork) -> BandWork {
        self.pixels = self.pixels.saturating_add(other.pixels);
        self.touched = self.touched.saturating_add(other.touched);
        for (x, y) in self.gs_differs.iter_mut().zip(other.gs_differs) {
            *x = x.saturating_add(y);
        }
        self.luminosity_differs = self
            .luminosity_differs
            .saturating_add(other.luminosity_differs);
        self.ko_iso_zero = self.ko_iso_zero.saturating_add(other.ko_iso_zero);
        self
    }
}

/// A render pass: the rows of the page and the band work of the past passes; the result of a pass
/// — its plan and the work of its bands.
#[derive(Clone, Debug, Default)]
pub(crate) struct Pass {
    /// The rows of a pass; `None` — for [`render`] the whole page, for [`render_rows`] — the first
    /// pass by the plan.
    pub(crate) rows: Option<std::ops::Range<u32>>,
    /// The page columns the buffers hold: a window's; `None` — all.
    pub(crate) cols: Option<std::ops::Range<u32>>,
    /// A streaming render: passes by the memory plan.
    pub(crate) streaming: bool,
    /// The render is a served call rendered again ([`KeptStats::redone`]): no page record is looked
    /// up (the first attempt found none) and no shading draw or image reading is answered from its
    /// record.
    pub(crate) redo: bool,
    /// The render rendered again walks the content: the replay of the prepared page departed
    /// from its record.
    pub(crate) walk: bool,
    /// The band work of the past passes.
    pub(crate) carry: BandWork,
    /// The result: the first and the end page row of the render and the rows in a pass by the
    /// plan (the page, or the rows of its window).
    plan: Option<(u32, u32, u32)>,
    /// The result: the samples of an unpainted pixel per plate (the padding of a window).
    unpainted: Vec<u16>,
    /// The result: the band work of this pass.
    bands: BandWork,
    /// The image decompression cache between the passes of a page.
    pub(crate) cache: image::Cache,
    /// The facts of tall clips found by the passes before.
    walks: device::walks::Walks,
    /// What the render noted of its store at the first lookup.
    turn: Option<Arc<kept::Turn>>,
    /// A served plan of a streaming render: set by its first pass.
    pub(crate) budget: Option<Budget>,
    /// The served plans are off for this render: it starts again after an overflow (D3).
    pub(crate) memory_plan: bool,
    /// A pass painted in bands goes to the sink band by band ([`Options::stream_bands`]).
    pub(crate) stream_bands: bool,
    /// The result with `stream_bands`: the window rows of the pass's bands in row order; empty —
    /// the pass is one call.
    chunks: Vec<Plates>,
}

/// α of the budget plan's capture limit: the share of the live bytes that the memory plan's
/// larger passes would hold, as numerator and denominator. 1: a record of M1's pages at 256 MiB
/// reaches 0.51 of C at α = 1, above ½.
const CAPTURE_SHARE: (u64, u64) = (1, 1);

/// α_m of the served memory plan: the share of the memory plan's rows a pass gives up so that
/// its record fits, as numerator and denominator. ¼: grid G2 passes at ¼ and ½, ¼ with the
/// smaller mean wall.
const MEMORY_SHARE: (u64, u64) = (1, 4);

/// The plan of a streaming render's passes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PlanKind {
    /// Today's memory plan: phase A in every pass.
    Today,
    /// The budget plan: passes of the even split below the memory plan's rows, served.
    Budget,
    /// The served memory plan: the memory plan's passes made smaller so that pass 1's record
    /// fits beside them, served.
    Memory,
}

/// A plan of passes ([`pass_plan`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PassPlan {
    pub(crate) kind: PlanKind,
    /// The passes n.
    pub(crate) passes: u32,
    /// The rows of a pass.
    pub(crate) rows: u32,
    /// The capture limit C of a served plan's record, bytes; 0 for today's plan.
    pub(crate) limit: u64,
}

/// The plan of a streaming render's passes: `pass_bytes` B, the page `height` H, the memory
/// plan's rows R_m with whether they come from [`plan_rows`]' main rule (M ≥ a + R_m·`row`),
/// the bytes of a row and of its live part ([`row_cost`]), α and α_m as numerator and
/// denominator.
///
/// - The budget plan when ⌊B / `row`⌋ < R_m: n = ⌈H / max(⌊B / `row`⌋, 2)⌉ passes of the even
///   split R_b = ⌈H / n⌉ rows, C = α·(R_m − R_b)·`live`; it needs R_b < R_m.
/// - Else the served memory plan when R_m < H by the main rule: n = ⌈H / ⌊(1 − α_m)·R_m⌋⌉,
///   R_s = ⌈H / n⌉, C = (R_m − R_s)·`live`; it needs R_s ≥ 2 and C > 0.
/// - Else today's plan: ⌈H / R_m⌉ passes of R_m rows. B = 0 always gives it.
pub(crate) fn pass_plan(
    pass_bytes: u64,
    height: u32,
    (planned, main): (u32, bool),
    (row, live): (u64, u64),
    alpha: (u64, u64),
    alpha_m: (u64, u64),
) -> PassPlan {
    let ceil = |a: u64, b: u64| a.div_ceil(b.max(1));
    let h = u64::from(height);
    let r_m = u64::from(planned.max(1));
    let today = PassPlan {
        kind: PlanKind::Today,
        passes: u32::try_from(ceil(h, r_m)).unwrap_or(u32::MAX),
        rows: planned,
        limit: 0,
    };
    if pass_bytes == 0 || height == 0 {
        return today;
    }
    let share = |bytes: u64, (num, den): (u64, u64)| {
        u64::try_from(u128::from(bytes) * u128::from(num) / u128::from(den.max(1)))
            .unwrap_or(u64::MAX)
    };
    let fits = pass_bytes / row.max(1);
    if fits < r_m {
        let n = ceil(h, fits.max(2));
        let rows = ceil(h, n);
        let limit = share(r_m.saturating_sub(rows).saturating_mul(live), alpha);
        if rows < r_m && limit > 0 {
            return PassPlan {
                kind: PlanKind::Budget,
                passes: u32::try_from(n).unwrap_or(u32::MAX),
                rows: u32::try_from(rows).unwrap_or(u32::MAX),
                limit,
            };
        }
        return today;
    }
    if !main || r_m >= h {
        return today;
    }
    let (num, den) = alpha_m;
    let kept = u64::try_from(
        u128::from(r_m) * u128::from(den.saturating_sub(num)) / u128::from(den.max(1)),
    )
    .unwrap_or(u64::MAX);
    if kept == 0 {
        return today;
    }
    let n = ceil(h, kept);
    let rows = ceil(h, n);
    let limit = r_m.saturating_sub(rows).saturating_mul(live);
    if rows < 2 || limit == 0 {
        return today;
    }
    PassPlan {
        kind: PlanKind::Memory,
        passes: u32::try_from(n).unwrap_or(u32::MAX),
        rows: u32::try_from(rows).unwrap_or(u32::MAX),
        limit,
    }
}

/// A served plan's render between its passes.
#[derive(Clone, Default)]
pub(crate) struct Budget {
    /// The capture limit C.
    limit: u64,
    /// The walk limit of the capture: ⌊`content.operators` / (n − 1)⌋ commands and runs (D4).
    walk: u64,
    /// The first pass's capture while it runs.
    capture: Option<Arc<std::sync::Mutex<list::Capture>>>,
    /// The pass-local page record, after the first pass.
    record: Option<Arc<PageRecord>>,
}

impl Budget {
    /// The first pass's capture passed its limit: the attempt stopped.
    fn over(&self) -> bool {
        self.capture
            .as_ref()
            .is_some_and(|capture| capture.lock().unwrap_or_else(|e| e.into_inner()).over())
    }
}

impl fmt::Debug for Budget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Budget")
            .field("limit", &self.limit)
            .field("record", &self.record.is_some())
            .finish_non_exhaustive()
    }
}

/// A served plan may apply to this pass: the first pass of a streaming render with
/// `pass_bytes`, without `pass_rows` or a window, not started again.
fn budget_applies(options: &Options, pass: &Pass) -> bool {
    pass.streaming
        && !pass.memory_plan
        && pass.budget.is_none()
        && pass.rows.is_none()
        && served_options(options)
}

/// The options let a plan serve passes from one phase A ([`Options::pass_bytes`]): the condition
/// of the render ([`budget_applies`]) and of its estimate ([`passes`]).
fn served_options(options: &Options) -> bool {
    options.pass_bytes > 0 && options.pass_rows == 0 && options.window.is_none()
}

/// The phase A reserve of the main rule: the ceilings of the phase A parts the live checks do not
/// see — the glyph cache, FreeType, the colour caches — and `limits.image_bytes`, the room of
/// image data (a draw's data and the decompression cache, which persists over passes). The clip
/// cache, the image colour cache and codec memory are counted live and checked before each
/// allocation, so a refusal is a memory refusal the R / 2 retry takes; they are not reserved. The
/// working memory of a fill is not in it either: its limit is live.
///
fn a_memory(options: &Options) -> u64 {
    [
        options.fonts.cache as u64,
        options.fonts.memory as u64,
        options.color.cache as u64,
        options.limits.image_bytes,
    ]
    .iter()
    .fold(0u64, |a, b| a.saturating_add(*b))
}

/// The phase A ceilings C: the ceilings of the caches and buffers by the limits — the clip,
/// glyphs, FreeType, the image colour cache, the colour cache, the image data and codec. The main
/// rule of [`plan_rows`] applies from C and two rows.
///
fn ceilings(options: &Options) -> u64 {
    let l = &options.limits;
    [
        l.clip_cache,
        options.fonts.cache as u64,
        options.fonts.memory as u64,
        l.image_cache,
        options.color.cache as u64,
        l.image_bytes,
        l.codec_memory,
    ]
    .iter()
    .fold(0u64, |a, b| a.saturating_add(*b))
}

/// What the process holds for a pass row beyond the row's counted bytes: the row's bytes divided
/// by this, a third (`limits.memory` binds the process's peak footprint). The main rule of
/// [`plan_rows`] divides by a row and this share of it; one pass and the fallbacks below C and two
/// rows do not.
const RESIDENT_SHARE: u64 = 3;

/// Rows per pass by the plan. One cost model: a row is the plates twice (the bands of the pass and
/// their joined copy at the output) and a row of the compositor page buffer by
/// [`device::compose::pixel_bytes`] (`compose` — its channels, [`compose_channels`]; `None` — no
/// compositor), with [`Options::smooth_mask`] the mask's byte per pixel too (the mask goes by
/// passes); `a` is the phase A reserve ([`a_memory`]). One pass when `a` and the rows of the page
/// fit `memory`; else, from the phase A ceilings and two rows (`memory` ≥ C + 2 · row bytes, C
/// [`ceilings`]), R = ⌊(memory − a) / (row bytes + ⌊row bytes / [`RESIDENT_SHARE`]⌋)⌋ rows: a pass
/// row also costs what the process holds beyond its counted bytes. Below C and two rows (phase A is
/// a sum of ceilings, not what the page holds; the live checks of the device and the R / 2 retry
/// hold the limit): R′ = ⌊memory / row bytes⌋ rows when R′ ≥ 2 (one pass when the rows of the page
/// fit); R′ < 2 — one pass when the page buffers (plates, compositor and mask) fit `memory`, else a
/// refusal before the pass, `need` — two rows or the page buffers, whichever is less.
///
///
fn plan_rows(
    options: &Options,
    geometry: &Geometry,
    planes: usize,
    compose: Option<usize>,
) -> Result<u32, Error> {
    plan_rows_main(options, geometry, planes, compose).map(|(rows, _)| rows)
}

/// [`plan_rows`], and whether its rows come from the main rule (one pass, or M ≥ C + 2 · row,
/// C [`ceilings`]), not from the fallbacks below C and two rows.
///
fn plan_rows_main(
    options: &Options,
    geometry: &Geometry,
    planes: usize,
    compose: Option<usize>,
) -> Result<(u32, bool), Error> {
    let height = geometry.height;
    if options.pass_rows > 0 {
        return Ok((options.pass_rows.min(height).max(1), false));
    }
    let area = u64::from(geometry.width).saturating_mul(u64::from(height));
    let a = a_memory(options);
    let (compose_pixel, mask_pixel) = pixel_costs(options, compose);
    let (row, _) = row_cost(options, geometry.width, planes, compose);
    let memory = options.limits.memory;
    let rows_of = |rows: u64| u32::try_from(rows).unwrap_or(u32::MAX).min(height);
    if a.saturating_add(u64::from(height).saturating_mul(row)) <= memory {
        return Ok((height, true));
    }
    // The main rule from C and two rows; a pass row with its resident share.
    //
    if memory >= ceilings(options).saturating_add(row.saturating_mul(2)) {
        let resident = row.saturating_add(row / RESIDENT_SHARE);
        return Ok((rows_of(memory.saturating_sub(a) / resident), true));
    }
    // Below C and two rows: phase A's ceilings left out (they are ceilings, not what the
    // page holds); the live checks and the R / 2 retry hold the limit.
    let rows = memory / row;
    if rows >= 2 {
        return Ok((rows_of(rows), false));
    }
    // Not even two rows: one pass when the page buffers fit (pages of at most 3 rows).
    let buffers = device::planes_memory(geometry, options.bits, planes)
        .saturating_add(area.saturating_mul(compose_pixel))
        .saturating_add(area.saturating_mul(mask_pixel));
    if buffers <= memory {
        return Ok((height, false));
    }
    Err(Error::Limit {
        what: "memory",
        need: row.saturating_mul(2).min(buffers),
        limit: memory,
    })
}

/// The bytes of a pixel of the compositor page buffer (`compose` — its channels, `None` — no
/// compositor) and of the mask of "smooth colour".
fn pixel_costs(options: &Options, compose: Option<usize>) -> (u64, u64) {
    let sixteen = options.bits == Bits::Sixteen;
    let compose_pixel = compose.map_or(0, |channels| {
        device::compose::pixel_bytes(channels, sixteen)
    });
    // The mask of "smooth colour": a byte per pixel of the pass.
    (compose_pixel, u64::from(options.smooth_mask))
}

/// The bytes of a pass row by the plan ([`plan_rows`]) and its live part: a row is the plates
/// twice — the bands and their joined copy — and the compositor buffer once, with the mask; the
/// live part counts the plates once (the joined copy is transient plane by plane).
///
fn row_cost(options: &Options, width: u32, planes: usize, compose: Option<usize>) -> (u64, u64) {
    let (compose_pixel, mask_pixel) = pixel_costs(options, compose);
    let sample = match options.bits {
        Bits::Eight => 1u64,
        Bits::Sixteen => 2,
    };
    let plates = (planes as u64).saturating_mul(sample);
    let row = u64::from(width)
        .saturating_mul(
            plates
                .saturating_mul(2)
                .saturating_add(compose_pixel)
                .saturating_add(mask_pixel),
        )
        .max(1);
    let live = u64::from(width).saturating_mul(
        plates
            .saturating_add(compose_pixel)
            .saturating_add(mask_pixel),
    );
    (row, live)
}

/// The plan of a streaming render's passes by the options and the page ([`pass_plan`], with
/// [`CAPTURE_SHARE`] and [`MEMORY_SHARE`]).
fn plan_of(
    options: &Options,
    geometry: &Geometry,
    planes: usize,
    compose: Option<usize>,
) -> Result<PassPlan, Error> {
    let planned = plan_rows_main(options, geometry, planes, compose)?;
    let costs = row_cost(options, geometry.width, planes, compose);
    Ok(pass_plan(
        options.pass_bytes,
        geometry.height,
        planned,
        costs,
        CAPTURE_SHARE,
        MEMORY_SHARE,
    ))
}

/// The streaming render of a page: the plate rows go to `sink` by passes in row order, `sink(y0,
/// rows)`, where the rows have `height` rows of the pass. A page that does not fit in
/// `limits.memory` takes several passes, and phase A is repeated in each; a `memory` refusal of
/// a pass at R > 1 is a retry with R / 2. The output (rows, counters, warnings, errors) does not
/// depend on the number of passes; the result is as for [`render`], without the plate samples
/// (the names and equivalents are the same). With [`Options::smooth_mask`] the mask is dropped
/// and [`Rendered::smooth`] is `None`: [`render_rows_masked`] hands it out.
///
pub fn render_rows(
    doc: &Document,
    page: &Page<'_>,
    options: &Options,
    sink: &mut dyn FnMut(u32, Plates) -> Result<(), Error>,
) -> Result<Rendered, Error> {
    render_rows_measured(doc, page, options, sink).0
}

/// As [`render_rows`], and the work of the render and the interpreter, also on a refusal.
///
/// The work (the second and third values) is the sum over all passes, including those repeated
/// with R / 2: phase A is repeated in each pass and spends the page work limits from one
/// budget. Before each pass after the first, the sum with the work of the pass is checked
/// against the work limits: an excess is a refusal `render.limit` before the pass; after the
/// pass the same by the fact. The result `Rendered::spent` and `Rendered::content` is the work
/// of the page, independent of the number of passes (A2).
///
///
/// The decompression cache: with several passes, image streams without a codec are decompressed
/// once per page. The work of a pass and the limits are counted as without the cache (a read from
/// the cache charges the saved `image_work` count); in the second value `image_work` is only the
/// actual decompression. A `memory` refusal with a busy cache resets the cache until the end of
/// the page and retries the pass with the same R; R / 2 is only without the cache.
///
///
pub fn render_rows_measured(
    doc: &Document,
    page: &Page<'_>,
    options: &Options,
    sink: &mut dyn FnMut(u32, Plates) -> Result<(), Error>,
) -> (Result<Rendered, Error>, Spent, ifpdf_content::Spent) {
    let (result, spent, content) = rows_masked_measured(
        doc,
        page,
        options,
        &mut |y0, rows, _mask| sink(y0, rows),
        options.stream_bands,
    );
    (Error::cancel_wins(&options.cancel, result), spent, content)
}

/// [`render_rows`] with the mask of "smooth colour" by passes: `sink(y0, rows, mask)`, the
/// mask covering the rows of its pass (`mask.height` is `rows.height`), `None` without
/// [`Options::smooth_mask`]. The masks of the passes, joined in the order of the calls, are
/// the mask of [`render`]. The returned [`Rendered::smooth`] is `None`.
///
pub fn render_rows_masked(
    doc: &Document,
    page: &Page<'_>,
    options: &Options,
    sink: &mut dyn FnMut(u32, Plates, Option<SmoothMask>) -> Result<(), Error>,
) -> Result<Rendered, Error> {
    render_rows_masked_measured(doc, page, options, sink).0
}

/// [`render_rows_masked`] with the work of the render and of the interpreter, as
/// [`render_rows_measured`] gives them: also on a refusal.
pub fn render_rows_masked_measured(
    doc: &Document,
    page: &Page<'_>,
    options: &Options,
    sink: &mut dyn FnMut(u32, Plates, Option<SmoothMask>) -> Result<(), Error>,
) -> (Result<Rendered, Error>, Spent, ifpdf_content::Spent) {
    let (result, spent, content) = rows_masked_measured(doc, page, options, sink, false);
    (Error::cancel_wins(&options.cancel, result), spent, content)
}

/// The body of [`render_rows_masked_measured`], without the rule "cancel wins"; `bands`: a pass
/// painted in bands goes to `sink` band by band, without a mask ([`Options::stream_bands`]).
fn rows_masked_measured(
    doc: &Document,
    page: &Page<'_>,
    options: &Options,
    sink: &mut dyn FnMut(u32, Plates, Option<SmoothMask>) -> Result<(), Error>,
    bands: bool,
) -> (Result<Rendered, Error>, Spent, ifpdf_content::Spent) {
    let mut total = Spent::default();
    let mut total_content = ifpdf_content::Spent::default();
    // The largest work of one pass per quantity — for the check before a pass.
    let mut each: Option<(Spent, ifpdf_content::Spent)> = None;
    let mut pass = Pass {
        streaming: true,
        stream_bands: bands,
        ..Pass::default()
    };
    // The first and the end page row and the rows in a pass — after the first pass (the plan).
    let mut plan: Option<(u32, u32, u32)> = None;
    // The page row of the next pass and the row of the receiver (from the window's top).
    let mut y0 = 0u32;
    let mut out = 0u32;
    // A window: its rows past the page raster go to the receiver as unpainted rows, above
    // the page before the first pass, below it after the last.
    let window = options.window;
    let mut top = window.is_some();
    let mut memory = 0u64;
    let mut dependence = OutputDependence::default();
    // The `image_work` count read from the cache: in the sum over passes — only the actual
    // decompression.
    let mut replayed = 0u64;
    let actual = |total: &Spent, replayed: u64| Spent {
        image_work: total.image_work.saturating_sub(replayed),
        ..*total
    };
    loop {
        // A poll per pass.
        if options.cancel.is_cancelled() {
            return (
                Err(Error::Cancelled),
                actual(&total, replayed),
                total_content,
            );
        }
        // A served pass repeats no phase A: the check before it is the sum so far.
        //
        let served = pass
            .budget
            .as_ref()
            .is_some_and(|budget| budget.record.is_some());
        let before = match (&each, served) {
            (Some((spent, content)), false) => pass_work_over(
                options,
                &pass_sum(&total, spent),
                &content_sum(&total_content, content),
            ),
            (_, true) => pass_work_over(options, &total, &total_content),
            (None, false) => None,
        };
        if let Some((what, need, limit)) = before {
            return (
                Err(Error::Limit { what, need, limit }),
                actual(&total, replayed),
                total_content,
            );
        }
        pass.rows = plan.map(|(_, end, rows)| y0..y0.saturating_add(rows).min(end));
        let mut spent = Spent::default();
        let mut content = ifpdf_content::Spent::default();
        let result = run(doc, page, options, &mut spent, &mut content, &mut pass);
        let chunks = std::mem::take(&mut pass.chunks);
        let read = std::mem::take(&mut pass.cache.replayed);
        // The first pass of a served plan stopped by its capture: the attempt is charged, unless
        // `free_restart`, and the render starts again by the memory plan from its totals, which
        // every later check sees. Its work stands for the restarted pass's in the check before
        // it: the attempt is phase A cut short, at most a whole one. No row of it went to the
        // sink.
        if pass.budget.as_ref().is_some_and(Budget::over) {
            if !options.free_restart {
                replayed = replayed.saturating_add(read);
                total = pass_sum(&total, &spent);
                total_content = content_sum(&total_content, &content);
            }
            each = Some((spent, content));
            plan = None;
            y0 = 0;
            pass = Pass {
                streaming: true,
                memory_plan: true,
                stream_bands: bands,
                turn: pass.turn,
                ..Pass::default()
            };
            continue;
        }
        if served {
            // Phase A's work is the first pass's, in the sums already; the pass adds its bands.
            total = served_sum(&total, &spent);
        } else {
            replayed = replayed.saturating_add(read);
            total = pass_sum(&total, &spent);
            total_content = content_sum(&total_content, &content);
            each = Some(match each {
                None => (spent, content),
                Some((s, c)) => (pass_max(&s, &spent), max_content(c, content)),
            });
        }
        if plan.is_none() {
            plan = pass.plan;
            y0 = plan.map_or(0, |(start, _, _)| start);
        }
        let rendered = match result {
            Ok(rendered) => rendered,
            // The cache held memory: a reset until the end of the page, the same R.
            Err(Error::Limit { what: "memory", .. }) if pass.cache.used() => {
                pass.cache.close();
                continue;
            }
            Err(Error::Limit { what: "memory", .. })
                if plan.is_some_and(|(_, _, rows)| rows > 1) =>
            {
                plan = plan.map(|(start, end, rows)| (start, end, rows / 2));
                continue;
            }
            Err(error) => {
                total.memory = total.memory.max(memory);
                return (Err(error), actual(&total, replayed), total_content);
            }
        };
        memory = memory.max(rendered.spent.memory);
        total.memory = total.memory.max(memory);
        let mut rendered = rendered;
        // The last pass's answer is that of all of them. Today every pass marks all that the page
        // or the window holds, so the sum adds nothing: it guards a future pass that does not.
        rendered.output_dependence.join(&dependence);
        dependence.clone_from(&rendered.output_dependence);
        let rows = rendered.plates.height;
        let empty = |samples: &Samples| match samples {
            Samples::U8(_) => Samples::U8(Vec::new()),
            Samples::U16(_) => Samples::U16(Vec::new()),
        };
        // The page rows of this pass (the first pass takes them from the plan).
        let held = pass.rows.clone().unwrap_or(y0..y0.saturating_add(rows));
        if let (Some(window), true) = (window, top) {
            top = false;
            let above = (-i64::from(window.y)).clamp(0, i64::from(window.height)) as u32;
            if above > 0 {
                let piece = plan.map_or(1, |(_, _, rows)| rows);
                let head = &rendered.plates;
                if let Err(error) =
                    pad_pieces(sink, head, &window, 0..above, piece, &pass.unpainted)
                {
                    return (Err(error), actual(&total, replayed), total_content);
                }
                out = above;
            }
        }
        // The rows — to the receiver; in the result — names and equivalents without samples.
        let mut head = rendered.plates.clone_head(&empty);
        std::mem::swap(&mut head, &mut rendered.plates);
        // The mask of the pass goes with its rows; the outcome keeps none.
        if options.cancel.is_cancelled() {
            return (
                Err(Error::Cancelled),
                actual(&total, replayed),
                total_content,
            );
        }
        if chunks.is_empty() {
            if (window.is_none() || rows > 0)
                && let Err(error) = sink(
                    if window.is_some() { out } else { y0 },
                    head,
                    rendered.smooth.take(),
                )
            {
                return (Err(error), actual(&total, replayed), total_content);
            }
        } else {
            // The pass's bands, in row order, as passes are: a poll before each, a sink error
            // ends the render. The mask goes nowhere, as in `render_rows`.
            //
            rendered.smooth = None;
            let mut at = if window.is_some() { out } else { y0 };
            for chunk in chunks {
                if options.cancel.is_cancelled() {
                    return (
                        Err(Error::Cancelled),
                        actual(&total, replayed),
                        total_content,
                    );
                }
                let n = chunk.height;
                if n == 0 {
                    continue;
                }
                if let Err(error) = sink(at, chunk, None) {
                    return (Err(error), actual(&total, replayed), total_content);
                }
                at = at.saturating_add(n);
            }
        }
        out = out.saturating_add(rows);
        y0 = held.end;
        pass.carry = pass.carry.plus(&pass.bands);
        let end = plan.map_or(y0, |(_, end, _)| end);
        if y0 >= end || held.is_empty() {
            // A render started again (D3): the check before its first pass took the attempt for
            // that pass, so its last pass is checked on the sum, a charged attempt's work
            // included: one set of work limits bounds the whole render.
            if pass.memory_plan
                && let Some((what, need, limit)) = pass_work_over(options, &total, &total_content)
            {
                return (
                    Err(Error::Limit { what, need, limit }),
                    actual(&total, replayed),
                    total_content,
                );
            }
            rendered.spent.memory = memory;
            rendered.plates.height = end;
            if let Some(window) = window {
                let below = window.height.saturating_sub(out);
                if below > 0 {
                    let piece = plan.map_or(1, |(_, _, rows)| rows);
                    let head = &rendered.plates;
                    let rows = out..out.saturating_add(below);
                    if let Err(error) =
                        pad_pieces(sink, head, &window, rows, piece, &pass.unpainted)
                    {
                        return (Err(error), actual(&total, replayed), total_content);
                    }
                }
                rendered.plates.width = window.width;
                rendered.plates.height = window.height;
            }
            return (Ok(rendered), actual(&total, replayed), total_content);
        }
        if let Some((what, need, limit)) = pass_work_over(options, &total, &total_content) {
            return (
                Err(Error::Limit { what, need, limit }),
                actual(&total, replayed),
                total_content,
            );
        }
    }
}

/// The unpainted window rows `rows` (from the window's top) to `sink` in pieces of at most `piece`
/// rows, a pass's rows: the padding past the page is never held whole.
fn pad_pieces(
    sink: &mut dyn FnMut(u32, Plates, Option<SmoothMask>) -> Result<(), Error>,
    head: &Plates,
    window: &Window,
    rows: std::ops::Range<u32>,
    piece: u32,
    unpainted: &[u16],
) -> Result<(), Error> {
    let piece = piece.max(1);
    let mut at = rows.start;
    while at < rows.end {
        let n = piece.min(rows.end - at);
        sink(at, pad_rows(head, window, n, unpainted), None)?;
        at += n;
    }
    Ok(())
}

/// `rows` unpainted rows of a window: the plates of `head` (names, equivalents, bit
/// depth), every sample `unpainted` of its plate, the shared buffer 0.
fn pad_rows(head: &Plates, window: &Window, rows: u32, unpainted: &[u16]) -> Plates {
    window_plates(
        Plates {
            width: 0,
            height: 0,
            ..head.clone_head(&|samples: &Samples| match samples {
                Samples::U8(_) => Samples::U8(Vec::new()),
                Samples::U16(_) => Samples::U16(Vec::new()),
            })
        },
        0..0,
        0..0,
        window,
        0..rows,
        unpainted,
    )
}

/// The process channels of the device.
fn output_channels(options: &Options) -> usize {
    match options.process {
        Process::Cmyk => 4,
        Process::Rgb => 3,
        Process::Gray => 1,
    }
}

/// Channels of the compositor page buffer for the pass plan:
/// [`device::compose::page_channels`] of the page group bound by [`page_group_channels`]
/// (not below the output: a group space without a model falls back to the output) and of
/// [`device::compose::spot_channels`] — the buffers the compositor allocates.
fn compose_channels(options: &Options, page: &Page<'_>, planes: &ifpdf_color::Planes) -> usize {
    let output = output_channels(options);
    let spots = device::compose::spot_channels(
        planes.spots().len(),
        planes.free(),
        options.bits == Bits::Sixteen,
    );
    let group = page_group_channels(page).map(|group| group.max(output));
    device::compose::page_channels(group, output, spots)
}

/// The bytes of the compositor's page buffer for the refusal of a page in memory, never more than
/// the compositor takes: [`compose_channels`] with the space of the page group from below, as a
/// space without a model gives way to that of the output. `space`: the space the census read.
fn compositor_memory(
    options: &Options,
    page: &Page<'_>,
    planes: &ifpdf_color::Planes,
    space: Option<&ifpdf_content::ColorSpace>,
    held: &Geometry,
) -> u64 {
    use ifpdf_content::ColorSpace;
    let output = output_channels(options);
    let group = page_group_channels(page).map(|_| {
        let own = match space {
            Some(ColorSpace::DeviceCMYK | ColorSpace::CalCMYK(_)) => 4,
            Some(ColorSpace::DeviceRGB | ColorSpace::CalRGB(_) | ColorSpace::Lab(_)) => 3,
            Some(ColorSpace::IccBased { n, p, .. }) => usize::from(p.unwrap_or(*n).min(*n)),
            _ => 1,
        };
        own.min(output)
    });
    let sixteen = options.bits == Bits::Sixteen;
    let spots = device::compose::spot_channels(planes.spots().len(), planes.free(), sixteen);
    let channels = device::compose::page_channels(group, output, spots);
    u64::from(held.width)
        .saturating_mul(u64::from(held.height))
        .saturating_mul(device::compose::pixel_bytes(channels, sixteen))
}

/// The bytes the compositor of a page in memory holds at its peak, for the `need` of a refusal: its
/// page buffer or, where the page is composed in another space than the device's (that of the page
/// group or of a proof profile), what the conversion of the finished page holds with the output
/// planes. The space and the conversion are those the device takes ([`device::compose`], the page
/// group). `None`: the colour engine refuses the space or the profiles.
fn compositor_peak(
    doc: &Document,
    page: &Page<'_>,
    options: &Options,
    color: &ifpdf_color::Options,
    planes: &ifpdf_color::Planes,
    space: Option<&ifpdf_content::ColorSpace>,
    held: &Geometry,
) -> Option<u64> {
    use ifpdf_content::ColorSpace;
    let output = output_channels(options);
    let mut converter = ifpdf_color::Converter::new(doc, planes, color).ok()?;
    let mut converts = converter.compose_under_proof().ok()?.is_some();
    let mut own = converter.output_space().channels();
    // The census leaves out the space of a group that is not a transparency group; the device
    // takes it.
    let named = page_group_channels(page).map(|channels| match channels {
        1 => ColorSpace::DeviceGray,
        3 => ColorSpace::DeviceRGB,
        _ => ColorSpace::DeviceCMYK,
    });
    if let Some(space) = space.or(named.as_ref())
        && !converter.cal_broken(space).ok()?
    {
        let mut from = 0;
        while let Some(taken) = converter.group_walk(space, from).ok()?.taken {
            if converter.is_page_space(&taken.group) {
                break;
            }
            if converter.page_convert(&taken.group).ok()?.is_ok() {
                own = taken.group.channels();
                converts = true;
                break;
            }
            from = taken.at + 1;
        }
    }
    let sixteen = options.bits == Bits::Sixteen;
    let spots = device::compose::spot_channels(planes.spots().len(), planes.free(), sixteen);
    let buffer = device::compose::page_channels(Some(own), output, spots);
    let channels = match options.process {
        // A CMYK buffer is converted in place.
        _ if !converts => buffer,
        Process::Cmyk if own == output => buffer,
        // The plates come when the alpha of the buffer is gone.
        Process::Cmyk => buffer + output - 1,
        // The alpha stays to the end.
        Process::Rgb | Process::Gray => buffer + output,
    };
    Some(
        u64::from(held.width)
            .saturating_mul(u64::from(held.height))
            .saturating_mul(device::compose::pixel_bytes(channels, sixteen)),
    )
}

/// Process channels of the page group for the plan: `/CS` (else `/ColorSpace`) of the page
/// `/Group` dictionary — `DeviceGray` 1, `DeviceRGB` 3, `DeviceCMYK` 4; any other value — 4,
/// the bound (a group space resolves to Gray, RGB, CMYK or the output, none above 4
/// channels); no dictionary or no key — `None` (the output); a `/Group` that cannot be read
/// — the bound (the render reports it).
fn page_group_channels(page: &Page<'_>) -> Option<usize> {
    const BOUND: usize = 4;
    let group = match page.group() {
        Ok(read) => read.value?,
        Err(_) => return Some(BOUND),
    };
    let space = group.key(b"CS").or_else(|| group.key(b"ColorSpace"))?;
    Some(
        match space.object().and_then(ifpdf_model::Object::as_name) {
            Some(b"DeviceGray") => 1,
            Some(b"DeviceRGB") => 3,
            Some(b"DeviceCMYK") => 4,
            _ => BOUND,
        },
    )
}

/// How many passes of the streaming render interpret the page, for the estimate of the work before
/// rendering ([`render_rows`]): 1 when a plan of [`Options::pass_bytes`] serves the later passes
/// from the first one's record, else every pass of the memory plan (phase A in each). The page
/// census is the caller's (`Interpreter::inks` with the same limits and the device matrix); the
/// number excludes the R / 2 retries after a memory refusal and a render started again because its
/// record passed its bound, which then interprets the page in every pass. The plan is the render's;
/// a plan refusal is the same as the render's.
///
///
///
pub fn passes(
    doc: &Document,
    page: &Page<'_>,
    options: &Options,
    census: &ifpdf_content::Outcome,
) -> Result<u32, Error> {
    check_options(options)?;
    let layout = geometry::layout(page, options)?.value;
    // The planes of the render ([`fresh_head`]): a colourant of `unavailable` has none. An RGB or
    // gray device: no spot colourant planes.
    let planes = match device_planes(options) {
        Some(_) => ifpdf_color::Planes::default(),
        None => {
            ifpdf_color::planes_status(&census.inks, &options.color.color(), &options.unavailable)?
        }
    };
    let count = device_planes(options).unwrap_or_else(|| planes.count());
    let geometry = plan_geometry(options, &layout.geometry);
    let height = geometry.height;
    // A page in memory and with a compositor buffer — one pass without a resource walk (otherwise
    // the compositor decides whether it is one pass). One pass only when the plan without the
    // compositor is one pass too: in the fallback below two rows the plan with the compositor can
    // be one pass (fewer than two rows of `memory`, the page buffers fit) while the plan without
    // it has two rows or more. By both answers to what the page is composed for, as its options
    // depend on it.
    //
    let one_pass = |gs_composing: bool| {
        let options: &Options = &drawn_options(options, gs_composing);
        let channels = compose_channels(options, page, &planes);
        [Some(channels), None].into_iter().all(|compose| {
            plan_rows(options, &geometry, count, compose).is_ok_and(|rows| rows >= height)
        })
    };
    if one_pass(true) && one_pass(false) {
        return Ok(1);
    }
    let (walked, by_gs) = gs_compositor::enabled_and_gs(
        doc,
        page,
        options.annotations,
        options.rollback.array_sign,
        options.keys.force.opaque,
        &options.content,
    )?;
    let (found, by_standard) = composed_by(options, &census.features, walked.found, by_gs);
    // As the render ([`run`]) decides.
    let page_cs = !found
        && !by_standard
        && !options
            .color_gs
            .union(options.rollback.color_gs)
            .has(ifpdf_color::ColorKind::PageCs)
        && page_cs_composes(
            doc,
            page,
            census.page_cs.as_deref(),
            &color_options(options),
        )?;
    let gs_composing = found || by_standard || page_cs;
    let options = drawn_options(options, gs_composing);
    let options: &Options = &options;
    let composing = gs_composing || device_planes(options).is_some();
    let compose = composing.then(|| compose_channels(options, page, &planes));
    if served_options(options)
        && plan_of(options, &geometry, count, compose)?.kind != PlanKind::Today
    {
        return Ok(1);
    }
    let rows = plan_rows(options, &geometry, count, compose)?;
    Ok(height.div_ceil(rows.max(1)).max(1))
}

/// The options a page is drawn with. The screen input ([`Options::screen`], gray or CMYK) on a
/// page the render composes for gs (`gs_composing`) is its 8-bit composite: the page renders at 8
/// bits and comes back `U8`. One function for the render ([`run_attempt`]) and its estimate
/// ([`passes`]).
fn drawn_options(options: &Options, gs_composing: bool) -> Cow<'_, Options> {
    if gs_composing && options.screen {
        Cow::Owned(Options {
            bits: Bits::Eight,
            screen: false,
            ..options.clone()
        })
    } else {
        Cow::Borrowed(options)
    }
}

/// Whether the page is composed for a sign of its resources, and whether by the standard alone, for
/// what the content run finds beside it (`features`). `found` and `by_gs`: the two answers of
/// [`gs_compositor::enabled_and_gs`]. The gs mode composes what gs finds, nothing else.
fn composed_by(
    options: &Options,
    features: &BTreeSet<Feature>,
    found: bool,
    by_gs: bool,
) -> (bool, bool) {
    let found = if options.rollback.by_drawn {
        features.iter().any(|feature| drawn_transparency(*feature))
    } else if options.gs_mode {
        by_gs
    } else {
        found
    };
    let by_standard = !found && !options.gs_mode && content_composes(features);
    (found, by_standard)
}

/// The raster the pass plan sizes: the page, or the page rows a window holds
/// ([`Cut::held_rows`]).
fn plan_geometry(options: &Options, geometry: &Geometry) -> Geometry {
    match options.window {
        Some(window) => {
            let cut = Cut::new(window, geometry);
            let rows = cut.held_rows(geometry.height);
            let cols = cut.held_cols(geometry.width);
            Geometry {
                width: cols.end - cols.start,
                height: rows.end - rows.start,
                ..*geometry
            }
        }
        None => *geometry,
    }
}

/// The work after one more pass: the phase A and interpreter quantities — by sum, the largest — by
/// maximum, the band work (`pixels`, `touched`, the compositor 'gs differently') — the result of
/// the pass: it is already accumulated by the rows of past passes (`Pass::carry`).
fn pass_sum(a: &Spent, b: &Spent) -> Spent {
    Spent {
        pixels: b.pixels,
        edges: a.edges.max(b.edges),
        records: a.records.max(b.records),
        work: a.work.saturating_add(b.work),
        memory: a.memory.max(b.memory),
        color: ColorSpent {
            function_ops: a.color.function_ops.saturating_add(b.color.function_ops),
            links: a.color.links.saturating_add(b.color.links),
            decoded: a.color.decoded.saturating_add(b.color.decoded),
            memory: a.color.memory.max(b.color.memory),
            gray_exact: a.color.gray_exact.saturating_add(b.color.gray_exact),
            gray_device: a.color.gray_device.saturating_add(b.color.gray_device),
            gray_profile: (a.color.gray_profile).saturating_add(b.color.gray_profile),
            gray_first: a.color.gray_first.saturating_add(b.color.gray_first),
            lab_white: a.color.lab_white.saturating_add(b.color.lab_white),
            cal: a.color.cal.saturating_add(b.color.cal),
            intent_do: a.color.intent_do.saturating_add(b.color.intent_do),
        },
        image_work: a.image_work.saturating_add(b.image_work),
        image_bytes: a.image_bytes.max(b.image_bytes),
        strokes: a.strokes.saturating_add(b.strokes),
        stroke_segments: a.stroke_segments.saturating_add(b.stroke_segments),
        stroke_edges: a.stroke_edges.saturating_add(b.stroke_edges),
        stroke_thin_pixels: a.stroke_thin_pixels.saturating_add(b.stroke_thin_pixels),
        gradient_after: a.gradient_after.saturating_add(b.gradient_after),
        stroke_gs_differs: a.stroke_gs_differs.saturating_add(b.stroke_gs_differs),
        // For consistency only: the note is built per pass in `run`.
        stroke_kinds: a.stroke_kinds.union(b.stroke_kinds),
        text_stroke_gs_differs: a
            .text_stroke_gs_differs
            .saturating_add(b.text_stroke_gs_differs),
        fill_gs_differs: a.fill_gs_differs.saturating_add(b.fill_gs_differs),
        fonts: FontSpent {
            loads: a.fonts.loads.saturating_add(b.fonts.loads),
            sizes: a.fonts.sizes.saturating_add(b.fonts.sizes),
            programs: a.fonts.programs.saturating_add(b.fonts.programs),
            opcodes: a.fonts.opcodes.saturating_add(b.fonts.opcodes),
            outline_work: a.fonts.outline_work.saturating_add(b.fonts.outline_work),
            runs: a.fonts.runs.saturating_add(b.fonts.runs),
            memory: a.fonts.memory.max(b.fonts.memory),
            cache: a.fonts.cache.max(b.fonts.cache),
        },
        masks: a.masks.saturating_add(b.masks),
        touched: b.touched,
        compose_gs_differs: b.compose_gs_differs,
        ko_iso_zero: b.ko_iso_zero,
        image_drawn_close: a.image_drawn_close.saturating_add(b.image_drawn_close),
        default_gs_differs: a.default_gs_differs.saturating_add(b.default_gs_differs),
        pattern_nested: a.pattern_nested.saturating_add(b.pattern_nested),
        tk_in_text: a.tk_in_text.saturating_add(b.tk_in_text),
        color_gs_differs: kinds_with(
            &a.color_gs_differs,
            &b.color_gs_differs,
            u64::saturating_add,
        ),
        shade_bytes: a.shade_bytes.saturating_add(b.shade_bytes),
        shade_pieces: a.shade_pieces.saturating_add(b.shade_pieces),
        tiles: a.tiles.saturating_add(b.tiles),
    }
}

/// The work after a served pass of a budget render: its phase A is the first pass's, already in
/// `a`; the pass adds what its bands carry — `pixels`, `touched` and the compositor's differences,
/// which hold the bands of the past passes — and its memory peak.
fn served_sum(a: &Spent, b: &Spent) -> Spent {
    Spent {
        pixels: b.pixels,
        touched: b.touched,
        compose_gs_differs: b.compose_gs_differs,
        ko_iso_zero: b.ko_iso_zero,
        memory: a.memory.max(b.memory),
        ..*a
    }
}

/// The largest per quantity of two passes (the work of one pass).
fn pass_max(a: &Spent, b: &Spent) -> Spent {
    let max = |x: u64, y: u64| x.max(y);
    Spent {
        pixels: b.pixels,
        edges: a.edges.max(b.edges),
        records: max(a.records, b.records),
        work: max(a.work, b.work),
        memory: max(a.memory, b.memory),
        color: ColorSpent {
            function_ops: max(a.color.function_ops, b.color.function_ops),
            links: a.color.links.max(b.color.links),
            decoded: max(a.color.decoded, b.color.decoded),
            memory: max(a.color.memory, b.color.memory),
            gray_exact: max(a.color.gray_exact, b.color.gray_exact),
            gray_device: max(a.color.gray_device, b.color.gray_device),
            gray_profile: max(a.color.gray_profile, b.color.gray_profile),
            gray_first: max(a.color.gray_first, b.color.gray_first),
            lab_white: max(a.color.lab_white, b.color.lab_white),
            cal: max(a.color.cal, b.color.cal),
            intent_do: max(a.color.intent_do, b.color.intent_do),
        },
        image_work: max(a.image_work, b.image_work),
        image_bytes: max(a.image_bytes, b.image_bytes),
        strokes: max(a.strokes, b.strokes),
        stroke_segments: max(a.stroke_segments, b.stroke_segments),
        stroke_edges: max(a.stroke_edges, b.stroke_edges),
        stroke_thin_pixels: max(a.stroke_thin_pixels, b.stroke_thin_pixels),
        gradient_after: max(a.gradient_after, b.gradient_after),
        stroke_gs_differs: max(a.stroke_gs_differs, b.stroke_gs_differs),
        stroke_kinds: a.stroke_kinds.union(b.stroke_kinds),
        text_stroke_gs_differs: max(a.text_stroke_gs_differs, b.text_stroke_gs_differs),
        fill_gs_differs: max(a.fill_gs_differs, b.fill_gs_differs),
        fonts: FontSpent {
            loads: max(a.fonts.loads, b.fonts.loads),
            sizes: max(a.fonts.sizes, b.fonts.sizes),
            programs: max(a.fonts.programs, b.fonts.programs),
            opcodes: max(a.fonts.opcodes, b.fonts.opcodes),
            outline_work: max(a.fonts.outline_work, b.fonts.outline_work),
            runs: max(a.fonts.runs, b.fonts.runs),
            memory: max(a.fonts.memory, b.fonts.memory),
            cache: max(a.fonts.cache, b.fonts.cache),
        },
        masks: max(a.masks, b.masks),
        touched: b.touched,
        compose_gs_differs: b.compose_gs_differs,
        ko_iso_zero: b.ko_iso_zero,
        image_drawn_close: max(a.image_drawn_close, b.image_drawn_close),
        default_gs_differs: max(a.default_gs_differs, b.default_gs_differs),
        pattern_nested: max(a.pattern_nested, b.pattern_nested),
        tk_in_text: max(a.tk_in_text, b.tk_in_text),
        color_gs_differs: kinds_with(&a.color_gs_differs, &b.color_gs_differs, max),
        shade_bytes: max(a.shade_bytes, b.shade_bytes),
        shade_pieces: max(a.shade_pieces, b.shade_pieces),
        tiles: max(a.tiles, b.tiles),
    }
}

/// The interpreter work after one more pass: the work counters — by sum, the largest — by maximum.
fn content_sum(a: &ifpdf_content::Spent, b: &ifpdf_content::Spent) -> ifpdf_content::Spent {
    ifpdf_content::Spent {
        operators: a.operators.saturating_add(b.operators),
        items: a.items.max(b.items),
        decoded: a.decoded.saturating_add(b.decoded),
        segments: a.segments.max(b.segments),
        bytes: a.bytes.saturating_add(b.bytes),
        work: a.work.saturating_add(b.work),
        glyphs: a.glyphs.saturating_add(b.glyphs),
        held: a.held.max(b.held),
        memory: a.memory.max(b.memory),
    }
}

/// How many times [`Limits::work`] the passes of a page may take together: a pass that interprets
/// the page again counts all of its work again, and a production sheet in seven passes takes over
/// one limit.
const PASSES_WORK: u64 = 4;

/// The first quantity of the work of all passes beyond the page limit: name, sum, limit.
fn pass_work_over(
    options: &Options,
    spent: &Spent,
    content: &ifpdf_content::Spent,
) -> Option<(&'static str, u64, u64)> {
    let l = &options.limits;
    let c = &options.content;
    let color = &options.color;
    let fonts = &options.fonts;
    [
        ("operators", content.operators, c.operators),
        // `work` is the count of the render itself.
        ("content_work", content.work, c.work),
        ("bytes", content.bytes, c.bytes),
        ("glyphs", content.glyphs, c.glyphs),
        ("decoded", content.decoded as u64, c.decoded as u64),
        ("work", spent.work, l.work.saturating_mul(PASSES_WORK)),
        ("image_work", spent.image_work, l.image_work),
        ("stroke_segments", spent.stroke_segments, l.stroke_segments),
        ("stroke_edges", spent.stroke_edges, l.stroke_edges),
        (
            "stroke_thin_pixels",
            spent.stroke_thin_pixels,
            l.stroke_thin_pixels,
        ),
        ("shade_bytes", spent.shade_bytes, l.shade_bytes),
        ("shade_pieces", spent.shade_pieces, l.shade_pieces),
        ("function_ops", spent.color.function_ops, color.function_ops),
        (
            "links",
            u64::from(spent.color.links),
            u64::from(color.links),
        ),
        ("decoded", spent.color.decoded, color.decoded as u64),
        ("opcodes", spent.fonts.opcodes, fonts.opcodes),
        ("outline_work", spent.fonts.outline_work, fonts.outline_work),
        ("loads", spent.fonts.loads, fonts.loads),
        ("sizes", spent.fonts.sizes, fonts.sizes),
        ("programs", spent.fonts.programs, fonts.programs),
    ]
    .into_iter()
    .find(|(_, need, limit)| need > limit)
}

/// As [`render`], and the work of the render and the interpreter, also on a refusal.
pub fn render_measured(
    doc: &Document,
    page: &Page<'_>,
    options: &Options,
) -> (Result<Rendered, Error>, Spent, ifpdf_content::Spent) {
    let mut spent = Spent::default();
    let mut content = ifpdf_content::Spent::default();
    let result = run(
        doc,
        page,
        options,
        &mut spent,
        &mut content,
        &mut Pass::default(),
    );
    if let Ok(rendered) = &result {
        spent = rendered.spent;
        content = rendered.content;
    }
    (Error::cancel_wins(&options.cancel, result), spent, content)
}

/// What a fresh render derives before the window: the interpreter, the census, the compositor walk,
/// the geometry and the planes.
struct Fresh<'d> {
    head: Head,
    interpreter: Interpreter<'d>,
    warnings: Vec<Warning>,
    features: Features,
    census_spent: ifpdf_content::Spent,
    page_cs: bool,
    /// The census found text: the page render creates its FreeType library.
    text: bool,
    /// What the census and the `/CS` of the page mark ([`Rendered::output_dependence`]).
    dependence: OutputDependence,
}

/// The part of a page record that the window checks read: the geometry, the planes, the
/// compositor decision; with the content counters a refusal among those checks returns.
#[derive(Clone)]
struct Head {
    layout: geometry::Layout,
    planes: ifpdf_color::Planes,
    composing: bool,
    /// The space of the page group as the census read it ([`compositor_memory`]).
    space: Option<Arc<ifpdf_content::ColorSpace>>,
    gs_composing: bool,
    /// gs itself turns its compositor on for the page ([`gs_compositor::enabled_and_gs`], the
    /// second value): the raster rules that act only under it. False also where only the engine
    /// composes: a page group space alone, a sign the gs walk does not find, one behind three or
    /// more references.
    gs_raster: bool,
    /// The content `Spent` that [`fresh_head`] leaves: the census with the walk's items and
    /// held.
    content: ifpdf_content::Spent,
}

/// What `run` derives from phase A and the steps after it that read no window, pass or band
/// layout, assembled with phase B's outputs by [`assemble`].
struct Tail {
    /// The warnings before those counted from the page's `Spent`.
    warnings: Vec<Warning>,
    shade_warnings: Vec<Warning>,
    repairs: Vec<Warning>,
    skipped: Vec<Missing>,
    default_gs_differs: u64,
    pattern_nested: u64,
    tk_in_text: u64,
    form_resources_differs: u64,
    page_cs: bool,
    /// The samples of an unpainted pixel per plate (a window past the page raster).
    unpainted: Vec<u16>,
    /// The records of the objects the page leaves out ([`Rendered::omitted`]).
    omitted: Omissions,
    /// The records of the objects it draws with a repair ([`Rendered::repaired`]).
    repaired: RepairedSet,
    /// The records of the objects its warnings note ([`Rendered::noted`]).
    noted: RepairedSet,
    /// [`Rendered::output_dependence`].
    output_dependence: OutputDependence,
}

/// The allocator's blocks of a render's CMYK profiles.
fn dependence_bytes(set: &OutputDependence) -> u64 {
    let texts = (set.cmyk_sources.iter())
        .filter_map(|source| source.description.as_ref())
        .map(|text| kept::block(text.capacity() as u64))
        .sum::<u64>();
    kept::vec_block(&set.cmyk_sources).saturating_add(texts)
}

/// The allocator's blocks of a page's records: the list at its capacity, each text and one
/// block per counted reason; 0 for an empty set.
fn omitted_bytes(set: &Omissions) -> u64 {
    let texts = (set.list.iter())
        .map(|record| kept::block(record.text.capacity() as u64))
        .sum::<u64>();
    kept::vec_block(&set.list)
        .saturating_add(texts)
        .saturating_add(kept::block_of::<(&str, u64)>(set.more.len()))
}

/// The same of the objects drawn with a repair, from above.
fn repaired_bytes(set: &RepairedSet) -> u64 {
    kept::block(set.bytes() as u64)
}

/// What [`fresh_head`] keeps of a page's census for a render at another resolution: the answers
/// it reads of the census and of the compositor walk, and the two states the census hands to the
/// page run (D1).
pub(crate) struct CensusRecord {
    /// Of the census only `inks`, `features`, `page_cs`, `repairs` and `drawn`.
    census: ifpdf_content::Outcome,
    spent: ifpdf_content::Spent,
    walked: gs_compositor::Walked,
    by_gs: bool,
    tint: ifpdf_color::function::TintState,
    intents: ifpdf_model::IntentMemo,
    /// The marks of the converter the census asked, without its CMYK profiles: the census asks of
    /// spaces no render paints.
    marks: OutputDependence,
}

impl CensusRecord {
    /// The allocator's blocks of the record: its `Arc`, the names, the notes and the states.
    fn bytes(&self) -> u64 {
        let census = &self.census;
        let names = |names: &Vec<ifpdf_model::Name>| {
            kept::vec_block(names)
                + (names.iter())
                    .map(|name| kept::arc_slice_block::<u8>(name.as_bytes().len()))
                    .sum::<u64>()
        };
        let text = |text: &String| kept::block(text.capacity() as u64);
        let first = census.inks.first.iter().flatten().count() as u64;
        let spaces = first + u64::from(census.page_cs.is_some());
        kept::arc_block::<CensusRecord>()
            + names(&census.inks.spots)
            + names(&census.inks.dropped)
            + kept::vec_block(&census.inks.first)
            + spaces * kept::arc_block::<ifpdf_content::ColorSpace>()
            + kept::block_of::<Feature>(census.features.len())
            + kept::vec_block(&census.repairs)
            + census.repairs.iter().map(|w| text(&w.text)).sum::<u64>()
            + kept::vec_block(&census.drawn)
            + census.drawn.iter().map(text).sum::<u64>()
            + kept::block(self.tint.bytes())
            + kept::block(self.intents.bytes())
    }
}

/// A prepared page: what a fresh render of a window derives before its walk ([`Fresh`] without
/// its interpreter), the walk's outcome and every call it made to the device, for the page key
/// of one level. A window of that level that no page record serves replays the calls instead of
/// walking the content.
pub(crate) struct PreparedPage {
    head: Head,
    warnings: Vec<Warning>,
    features: Features,
    census_spent: ifpdf_content::Spent,
    page_cs: bool,
    text: bool,
    dependence: OutputDependence,
    ran: (
        Result<ifpdf_content::Outcome, ifpdf_model::Error>,
        ifpdf_content::Spent,
    ),
    calls: prepared::Calls,
}

impl PreparedPage {
    /// The size of the page in a store: its calls, its warnings, the parts of a fixed size and its
    /// clip areas.
    fn size(&self) -> kept::Size {
        let warnings = (self.warnings.iter())
            .map(|w| (std::mem::size_of::<Warning>() + w.code.len() + w.text.len()) as u64)
            .sum::<u64>();
        // The page's `Arc` and its warning list as the allocator's blocks.
        let bytes = (kept::arc_block::<PreparedPage>())
            .saturating_add(kept::vec_block(&self.warnings))
            .saturating_add(warnings)
            .saturating_add(dependence_bytes(&self.dependence))
            .saturating_add(self.calls.bytes);
        kept::Size::new(bytes, self.calls.areas())
    }
}

/// A page record: what a render derives from phase A alone, for one page and key; with the fill
/// list's commands when it captured them for a store.
pub(crate) struct PageRecord {
    head: Head,
    tail: Tail,
    a: device::StateA,
    content: ifpdf_content::Spent,
    cmds: Option<list::Capture>,
    /// The bounding box of the areas the eligible image draws of phase A sampled uncut and of the
    /// uncut drawing rectangles of its eligible shading draws; `None` when there were none.
    ///
    extent: Option<ifpdf_raster::PixelRect>,
    /// What the eligible paths phase A did not cut ask of a window ([`device::PathExtent`]).
    paths: device::PathExtent,
    /// Whether phase A's counters hold the boxes of unbuilt clips, where an eligible path met one
    /// ([`device::ImageCut::unbuilt`]): whether its eligible paths took the window's rows. Such
    /// counters serve only a render that does the same.
    ///
    unbuilt: Option<bool>,
    /// The held area of the window render that put it; `None` for a render without a window. A
    /// put's records are those of what its render processed.
    window: Option<ifpdf_raster::PixelRect>,
}

impl PageRecord {
    /// The allocator's blocks of the record beyond its captured commands: its `Arc`, the tail's
    /// tables and phase A's.
    fn tables(&self) -> u64 {
        let tail = &self.tail;
        kept::arc_block::<PageRecord>()
            + kept::vec_block(&tail.warnings)
            + kept::vec_block(&tail.shade_warnings)
            + kept::vec_block(&tail.repairs)
            + kept::vec_block(&tail.skipped)
            + kept::vec_block(&tail.unpainted)
            + omitted_bytes(&tail.omitted)
            + repaired_bytes(&tail.repaired)
            + repaired_bytes(&tail.noted)
            + dependence_bytes(&tail.output_dependence)
            + self.a.tables()
    }

    /// A record serves a render with the held area `held` (`None`: the whole page) when its
    /// eligible image draws sampled inside it, its eligible shading draws' uncut drawing
    /// rectangles lie inside it, and its eligible paths' range rows lie inside its rows and
    /// every piece of its strokes meets it: a fresh render there cuts none of them. A held area
    /// of at least half the page's rows cuts no path ([`device::half`], variant (B)). Its phase
    /// A took its paths to the window's rows exactly where the render's does where the boxes of
    /// unbuilt clips went into its counters. It serves only a render of `threads` whose counters
    /// its own give ([`PageRecord::serves_threads`]).
    ///
    ///
    ///
    /// A window render reports only what it processes, so a put without a window serves no
    /// window, and a window's put (one that culled and cut nothing: a cut one lies under the cut
    /// key) serves only windows whose held area contains its own, where nothing is culled or cut
    /// either.
    pub(crate) fn serves(&self, held: Option<ifpdf_raster::PixelRect>, threads: usize) -> bool {
        if !self.serves_threads(threads) {
            return false;
        }
        let Some(held) = held else {
            return self.unbuilt != Some(true);
        };
        if !self.window.is_some_and(|own| device::inside(&own, &held)) {
            return false;
        }
        let images = self
            .extent
            .is_none_or(|extent| device::inside(&extent, &held));
        let half = self.paths.half(&held);
        images && self.paths.inside(&held) && self.unbuilt.is_none_or(|cut| cut == !half)
    }

    /// Whether the record gives the counters of phase A of a render of [`Options::threads`]
    /// `threads`: at any count, a record cut for a held area included
    /// ([`kept::KeptDocument::page`]), but only at the one it was put at where the page has a JPEG
    /// that decodes in bands and one of these: it is damaged and was decoded on one thread; it was
    /// decoded on several, and `codec_memory` is below their number times one decoder's working
    /// set; the `image_work` limit leaves less than one more decode above the page's work. No other
    /// record serves a count of several at which `codec_memory` is below that product.
    ///
    pub(crate) fn serves_threads(&self, threads: usize) -> bool {
        self.a.serves_threads(threads)
    }
}

/// The layers of [`Options::layers`] and their warnings: an id of the caller's states that is not
/// an OCG of the catalog `/OCGs` is `render.options`.
fn page_layers<'d>(
    doc: &'d Document,
    choice: &LayerChoice,
) -> Result<(ifpdf_model::Layers<'d>, Vec<Warning>), Error> {
    doc.chosen_layers(choice).map_err(|error| match error {
        ifpdf_model::LayerChoiceError::Pdf(error) => Error::Pdf(error),
        unknown => Error::Options(unknown.to_string()),
    })
}

/// The head of a fresh render. `kept`: the store whose census record of the page serves the census
/// and the compositor walk, and which keeps theirs; the rest is computed per call, so refusals and
/// warnings keep their order.
fn fresh_head<'d>(
    doc: &'d Document,
    page: &Page<'d>,
    options: &Options,
    device_planes: Option<usize>,
    color: &ifpdf_color::Options,
    content: &mut ifpdf_content::Spent,
    kept: Option<&KeptDocument>,
) -> Result<Fresh<'d>, Error> {
    let layout = geometry::layout(page, options);
    let device = match &layout {
        Ok(read) => read.value.geometry.device,
        Err(_) => [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
    };
    // The reading of optional content the caller chose.
    let (layers, mut warnings) = page_layers(doc, &options.layers)?;
    let intents = layers.intents_handle();
    // The census of the page at another resolution. None for a document whose data may lie in
    // external files (a changed file is never served), nor for the stop variant, whose tint check
    // also spends function steps, which a record does not hold.
    let census_store = kept
        .filter(|_| doc.external_files_off() && !doc.gs_stop())
        .map(|kept| (kept, kept::CensusKey::of(page, options)));
    let record = census_store
        .as_ref()
        .and_then(|(kept, key)| kept.census(key));
    let mut interpreter = Interpreter::with_layers(
        doc,
        layers,
        ifpdf_content::Options {
            limits: ifpdf_content::Limits {
                tiles: options.limits.tiles,
                ..options.content
            },
            annotations: options.annotations,
            device,
        },
    );
    // The target media of the print: a `Watermark` with `/FixedPrint` is placed on it; none when
    // the layout failed.
    interpreter.set_target_media(
        layout
            .as_ref()
            .ok()
            .and_then(|read| read.value.geometry.media),
    );
    // The gs mode: `/DefaultGray`, `/DefaultRGB`, `/DefaultCMYK` by the gs chain.
    //
    interpreter.set_gs_mode(options.gs_mode);
    // What gs draws is read as gs (a measured gs repair kind is drawn as gs): a number in
    // exponent form in content, a form with a filter gs does not draw.
    interpreter.set_gs_reading(true);
    // The appearance a viewer makes is drawn here: the border of a print `Link` without `/AP`.
    //
    interpreter.set_viewer_appearances(options.viewer_appearances);
    // The cancel flag: the census and the page run poll it.
    interpreter.set_cancel(options.cancel.clone());
    // Ts6: a form without its own `/Resources` takes the page dictionary by the standard (ISO
    // 32000-2 §7.8.3); the kind in the set (and in the rollback) — the caller's dictionary, as gs.
    //
    interpreter.set_form_resources_gs(
        options
            .color_gs
            .union(options.rollback.color_gs)
            .has(ifpdf_color::ColorKind::FormResources),
    );
    // Printer's keys: the census below takes `opaque` and `overprint_off` by itself and drops
    // nothing.
    interpreter.set_force(options.keys.force);
    // The paints the caller leaves out: the census takes none.
    interpreter.set_left_out(options.left_out.clone());
    // The tint check of the target: the census and the page run ask it under `-dPDFSTOPONERROR`
    // only; its second question at `cs` and `CS` in every reading. The page run goes on from
    // the state the census leaves, a kept census's too.
    let (check, tint) = tint_check_from(options, record.as_ref().map(|kept| kept.tint.clone()));
    interpreter.set_tint_check(check);
    // 1. The census: not-ready — a refusal before allocation. An ICCBased whose `/Alternate` has
    //    plates asks the converter whether its profile is processed: one check with the painting;
    //    a converter only if asked.
    let mut checker: Option<ifpdf_color::Converter<'_>> = None;
    let no_planes = ifpdf_color::Planes::default();
    let mut icc = |space: &ifpdf_content::ColorSpace| {
        if checker.is_none() {
            checker = ifpdf_color::Converter::new(doc, &no_planes, color).ok();
        }
        checker
            .as_mut()
            .is_some_and(|checker| checker.icc_alternate_plates(space).unwrap_or(false))
    };
    let mut dependence = OutputDependence::default();
    let (mut census, census_spent, walked, by_gs) = match &record {
        Some(record) => {
            dependence.join_marks(&record.marks);
            *content = record.spent;
            intents.replace(record.intents.clone());
            let census = record.census.clone();
            (census, record.spent, record.walked, record.by_gs)
        }
        None => {
            let (census, census_spent) = interpreter.inks_measured_icc(page, &mut icc);
            *content = census_spent;
            let census = census?;
            if let Some(checker) = &checker {
                dependence.join_marks(checker.output_dependence());
            }
            // The compositor: by the page resources, as gs.
            let (walked, by_gs) = gs_compositor::enabled_and_gs(
                doc,
                page,
                options.annotations,
                options.rollback.array_sign,
                options.keys.force.opaque,
                &options.content,
            )?;
            if let Some((kept, key)) = census_store
                && !census.device_read
                && let Some(tint) = tint.state()
            {
                let record = CensusRecord {
                    census: ifpdf_content::Outcome {
                        inks: census.inks.clone(),
                        features: census.features.clone(),
                        page_cs: census.page_cs.clone(),
                        repairs: census.repairs.clone(),
                        drawn: census.drawn.clone(),
                        ..Default::default()
                    },
                    spent: census_spent,
                    walked,
                    by_gs,
                    tint,
                    intents: intents.copy(),
                    marks: dependence.clone(),
                };
                kept.put_census(key, record);
            }
            (census, census_spent, walked, by_gs)
        }
    };
    // Each sign of the page lies past a reference chain longer than gs follows.
    let by_chain = walked.found && !by_gs && !options.gs_mode;
    content.items = content.items.max(walked.items);
    content.held = content.held.max(walked.held);
    // By the standard: what the content run finds and the walk does not, as `/BM` as an array (ISO
    // 32000-1 §11.3.5, §11.6.3; gs does not enable the compositor for it; measurement R2), the
    // transparency of an appearance or of what stands behind a missing entry. Without any of it
    // there is no other transparency on the page: `/AIS`, `/TK`, `/I` and `/K` of groups without
    // alpha and mode change nothing by the standard (V1, V11, P6).
    //
    let (found, by_standard) = composed_by(options, &census.features, walked.found, by_gs);
    // The page group colour space acts by itself ([`page_cs_composes`]); kind `page_cs` in
    // the set — the gs rule, only with transparency in the resources. With another reason
    // to compose the device marks the space as it opens the page group.
    //
    let page_cs = if !found && !by_standard {
        let space = census.page_cs.as_deref();
        let (composes, marks) = ifpdf_color::page_group_dependence(doc, page, space, color)?;
        dependence.join(&marks);
        composes && !color.color_gs.has(ifpdf_color::ColorKind::PageCs)
    } else {
        false
    };
    let composing = found || by_standard || page_cs;
    if composing {
        census.features.insert(Feature::GsCompositor);
    }
    // An RGB or gray device: the compositor on every page; the census flag is not set (the
    // compositor has no not-ready of its own).
    let gs_composing = composing;
    let composing = composing || device_planes.is_some();
    let mut missing = census::missing_of(&census);
    missing.extend(proof_missing(options, composing));
    if !missing.is_empty() && !options.draft {
        return Err(Error::NotReady(missing));
    }
    if by_standard && composing {
        // The array is named only where a walk that takes it as a sign finds it.
        let array = census.features.contains(&Feature::BlendMode)
            && gs_compositor::enabled(
                doc,
                page,
                options.annotations,
                true,
                options.keys.force.opaque,
                &options.content,
            )?
            .found;
        let annotation = census.features.contains(&Feature::AnnotationComposes);
        let content = census.features.contains(&Feature::ContentComposes);
        for (on, text) in [
            (array, BLEND_ARRAY_BY_STANDARD),
            (!array && annotation, ANNOTATION_COMPOSES_BY_STANDARD),
            (
                !array && (content || !annotation),
                CONTENT_COMPOSES_BY_STANDARD,
            ),
        ] {
            if on {
                warnings.push(warning(ifpdf_content::BY_STANDARD, text.into()));
            }
        }
    }
    if by_chain && composing {
        warnings.push(warning(
            ifpdf_content::BY_STANDARD,
            FAR_CHAIN_BY_STANDARD.into(),
        ));
    }
    // A transfer function of an ExtGState (`/TR`, `/TR2`, alone or in an array) is deprecated in
    // PDF 2.0 and ignored (ISO 32000-2 Table 57, 10.5, 3.15): the default transfer stays, one
    // record per page.
    if census.features.contains(&Feature::Transfer) {
        warnings.push(warning(
            ifpdf_content::BY_STANDARD,
            TRANSFER_BY_STANDARD.into(),
        ));
    }
    // 2. Geometry.
    let Read {
        value: layout,
        warnings: geometry_warnings,
    } = layout?;
    warnings.extend(geometry_warnings);
    // 3. Planes by the colourants of the census: the `spots` limit and the memory estimate of the
    //    planes — before the run. An RGB or gray device: no spot colourant planes, `unavailable` is
    //    not read.
    //
    let color_limits = options.color.color();
    let planes = match device_planes {
        Some(_) => ifpdf_color::Planes::default(),
        None => ifpdf_color::planes_status(&census.inks, &color_limits, &options.unavailable)?,
    };
    Ok(Fresh {
        head: Head {
            layout,
            planes,
            composing,
            space: census.page_cs,
            gs_composing,
            gs_raster: by_gs,
            content: *content,
        },
        interpreter,
        warnings,
        text: census.features.iter().any(|f| is_text(*f)),
        features: census.features,
        census_spent,
        page_cs,
        dependence,
    })
}

fn run(
    doc: &Document,
    page: &Page<'_>,
    options: &Options,
    spent: &mut Spent,
    content: &mut ifpdf_content::Spent,
    pass: &mut Pass,
) -> Result<Rendered, Error> {
    let result = run_attempt(doc, page, options, spent, content, pass);
    if !pass.redo {
        return result;
    }
    // A served call that took a shading or image record and refused is rendered again without them,
    // and that outcome is returned. One whose replay departed from the prepared page is rendered
    // again from the content, be it the second render of a refusal.
    let walk = pass.walk;
    let mut result = run_attempt(doc, page, options, spent, content, pass);
    if pass.walk && !walk {
        result = run_attempt(doc, page, options, spent, content, pass);
    }
    pass.redo = false;
    pass.walk = false;
    result
}

/// The kind of the run's `render.unmodelled` record of an annotation a reader draws by its own
/// means (`ifpdf-content` `ops.rs` `ANNOT_SYNTH`, the same words).
const ANNOT_SYNTH: &str = "an annotation appearance a reader draws by its own means";

/// Whether a note or record (`code`, `text`) is the run's [`ANNOT_SYNTH`] one, which a render with
/// [`Options::viewer_appearances`] off drops.
pub(crate) fn own_appearance_out(code: &str, text: &str) -> bool {
    code == device::UNMODELLED && text == device::unmodelled_text(ANNOT_SYNTH)
}

/// One attempt of [`run`].
fn run_attempt(
    doc: &Document,
    page: &Page<'_>,
    options: &Options,
    spent: &mut Spent,
    content: &mut ifpdf_content::Spent,
    pass: &mut Pass,
) -> Result<Rendered, Error> {
    check_options(options)?;
    // An RGB or gray device: the device planes.
    let device_planes = device_planes(options);
    // The store of kept page parts: only for its own document; the page record of this page and
    // key (P2, D10), looked up before the census it replaces. A budget render neither reads nor
    // fills the store: its later passes are served from the pass-local record, and its first pass
    // looks the store up only once the plan below shows the memory plan. A render started again
    // has no budget: it uses the store as with 0.
    //
    let budget_first = budget_applies(options, pass);
    let budget_record = pass
        .budget
        .as_ref()
        .and_then(|budget| budget.record.clone());
    let mut kept = kept::of(doc, options)
        .map(|kept| kept.in_turn(&mut pass.turn))
        .filter(|_| pass.budget.is_none());
    // A rough window render has no page key: it is served by no page record or prepared page
    // and puts none; the store's decoded images and links are used as in any render.
    let rough = options.rough_window && options.window.is_some();
    let mut key = kept
        .as_ref()
        .filter(|_| !rough)
        .map(|_| kept::PageKey::of(page, options, pass.streaming));
    // The window's held area: the lookup key of a record cut for it.
    let held_area = match (&kept, options.window) {
        (Some(_), Some(window)) => geometry::layout(page, options)
            .ok()
            .map(|read| Cut::new(window, &read.value.geometry).key_area(&read.value.geometry)),
        _ => None,
    };
    let mut found = match (&kept, &key, &budget_record) {
        (_, _, Some(record)) => Some(Arc::clone(record)),
        (Some(kept), Some(key), None) if !budget_first && !pass.redo => {
            kept.page(key, held_area, options.threads)
        }
        _ => None,
    };
    let color = color_options(options);
    // The prepared page of this level: a window render that no page record serves replays its
    // calls instead of the walk; never a budget render.
    let prepared = match (&kept, &key, options.window) {
        (Some(kept), Some(key), Some(_))
            if !budget_first && pass.budget.is_none() && !pass.walk =>
        {
            kept.prepared(key)
        }
        _ => None,
    };
    let (head, mut fresh) = match (&found, &prepared) {
        (Some(record), _) => {
            // A refusal of the window checks below returns the content counters as fresh.
            *content = record.head.content;
            (record.head.clone(), None)
        }
        (None, Some(prepared)) => {
            *content = prepared.head.content;
            (prepared.head.clone(), None)
        }
        (None, None) => {
            let fresh = fresh_head(
                doc,
                page,
                options,
                device_planes,
                &color,
                content,
                kept.as_ref().filter(|_| !budget_first),
            )?;
            (fresh.head.clone(), Some(fresh))
        }
    };
    let Head {
        layout,
        planes,
        composing,
        space,
        gs_composing,
        gs_raster,
        ..
    } = &head;
    let (composing, gs_composing, gs_raster) = (*composing, *gs_composing, *gs_raster);
    // The spot ceiling is in no key of the store: a head from a page record or a prepared page is
    // checked here as `fresh_head` checks its planes.
    let own = planes.count().saturating_sub(4);
    if fresh.is_none() && own > options.color.spots {
        return Err(Error::Limit {
            what: "spots",
            need: own as u64,
            limit: options.color.spots as u64,
        });
    }
    let first = options;
    let options = drawn_options(options, gs_composing);
    let options: &Options = &options;
    let count = device_planes.unwrap_or_else(|| planes.count());
    // A window: the rows it holds, its output size.
    let cut = options
        .window
        .map(|window| Cut::new(window, &layout.geometry));
    let held_rows = cut.as_ref().map_or(0..layout.geometry.height, |cut| {
        cut.held_rows(layout.geometry.height)
    });
    let held_cols = cut.as_ref().map_or(0..layout.geometry.width, |cut| {
        cut.held_cols(layout.geometry.width)
    });
    pass.cols = cut.as_ref().map(|_| held_cols.clone());
    let (out_width, out_height) = options
        .window
        .map_or((layout.geometry.width, layout.geometry.height), |window| {
            (window.width, window.height)
        });
    let plate_samples = u64::from(out_width)
        .saturating_mul(u64::from(out_height))
        .saturating_mul(count as u64);
    if plate_samples > options.limits.plate_samples {
        return Err(Error::Limit {
            what: "plate_samples",
            need: plate_samples,
            limit: options.limits.plate_samples,
        });
    }
    // Passes (R2, R3): a streaming render — the rows of a pass by the memory plan.
    if pass.streaming && pass.rows.is_none() {
        let compose = composing.then(|| compose_channels(options, page, planes));
        let geometry = plan_geometry(options, &layout.geometry);
        let mut rows = plan_rows(options, &geometry, count, compose)?;
        if budget_first {
            let planned = plan_of(options, &geometry, count, compose)?;
            match planned.kind {
                // Today's plan: the store as without a budget.
                PlanKind::Today => {
                    found = match (&kept, &key) {
                        (Some(kept), Some(key)) => kept.page(key, held_area, options.threads),
                        _ => None,
                    };
                }
                // A served plan: the walk bound lets the served passes walk at most one
                // operators limit.
                PlanKind::Budget | PlanKind::Memory => {
                    rows = planned.rows;
                    let served = u64::from(planned.passes.saturating_sub(1)).max(1);
                    pass.budget = Some(Budget {
                        limit: planned.limit,
                        walk: options.content.operators / served,
                        ..Budget::default()
                    });
                    kept = None;
                    key = None;
                }
            }
        }
        pass.plan = Some((held_rows.start, held_rows.end, rows));
        pass.rows = Some(held_rows.start..held_rows.start.saturating_add(rows).min(held_rows.end));
    }
    // A page in memory with a window: one pass of its rows.
    if !pass.streaming && pass.rows.is_none() && cut.is_some() {
        pass.rows = Some(held_rows.clone());
    }
    // The decompression cache: filled only if the pass plan has more than one pass, and not on the
    // last.
    let filling = pass.streaming
        && pass.budget.is_none()
        && pass
            .rows
            .as_ref()
            .is_some_and(|rows| rows.end < held_rows.end);
    pass.cache.begin(filling);
    let rows_geometry = match &pass.rows {
        Some(rows) => Geometry {
            width: held_cols.end - held_cols.start,
            height: rows.end.min(layout.geometry.height) - rows.start.min(rows.end),
            ..layout.geometry
        },
        None => Geometry {
            width: held_cols.end - held_cols.start,
            ..layout.geometry
        },
    };
    // A page in memory with a window also holds the window's plates beside the held area: its
    // padding past the page is checked here, before it is allocated.
    let window_memory = match (options.window, pass.streaming) {
        (Some(window), false) => device::planes_memory(
            &Geometry {
                width: window.width,
                height: window.height,
                ..layout.geometry
            },
            options.bits,
            count,
        ),
        _ => 0,
    };
    let planes_memory =
        device::planes_memory(&rows_geometry, options.bits, count).saturating_add(window_memory);
    spent.memory = planes_memory;
    // A page in memory: every buffer the page takes, in one refusal. The parts are held to the
    // limit as the device and the compositor hold them, so that no page they draw is refused here;
    // `need` is their sum: the plates or the page buffer that holds them, with the output planes of
    // its conversion, the mask, the window's plates.
    let shape = device::shape(&layout.geometry, options, planes, composing, pass);
    let compositor = match composing && !pass.streaming {
        true => compositor_memory(options, page, planes, space.as_deref(), &rows_geometry),
        false => 0,
    };
    let held = match pass.streaming {
        true => planes_memory,
        false => planes_memory.max(shape.memory.saturating_add(compositor)),
    };
    if held > options.limits.memory {
        let need = if pass.streaming {
            planes_memory
        } else {
            let peak = match composing {
                true => {
                    let space = space.as_deref();
                    compositor_peak(doc, page, options, &color, planes, space, &rows_geometry)
                        .unwrap_or(compositor)
                }
                false => 0,
            };
            planes_memory.max(
                (shape.memory)
                    .saturating_add(peak.max(compositor))
                    .saturating_add(window_memory),
            )
        };
        return Err(Error::Limit {
            what: "memory",
            need,
            limit: options.limits.memory,
        });
    }
    // A page record serves only a render whose fresh path is the fill list in one pass, and whose
    // planes' memory with the record's phase A need is within the limit, under a limit that
    // passes phase A's checks.
    let one_pass = pass.rows.as_ref().is_none_or(|rows| *rows == held_rows);
    // A later pass of a served plan is served from its pass-local record: its planes, phase A's
    // need and the record within the limit, else a refusal the caller retries with R / 2.
    //
    let budget_served = budget_record.is_some();
    if let (true, Some(record)) = (budget_served, &found) {
        let need = shape
            .memory
            .saturating_add(record.a.need_held(options.threads));
        if need > options.limits.memory {
            return Err(Error::Limit {
                what: "memory",
                need,
                limit: options.limits.memory,
            });
        }
    }
    let served = found.filter(|record| {
        shape.list
            && record.cmds.is_some()
            && (budget_served
                || one_pass
                    && shape.memory.saturating_add(record.a.need(options.threads))
                        <= options.limits.memory
                    && record.a.within(shape.memory, options.limits.memory))
    });
    // A prepared page serves a render in one pass that no page record serves.
    let prepared = prepared.filter(|_| served.is_none() && one_pass && fresh.is_none());
    if served.is_none() && fresh.is_none() && prepared.is_none() {
        fresh = Some(fresh_head(
            doc,
            page,
            first,
            device_planes,
            &color,
            content,
            kept.as_ref().filter(|_| !budget_first),
        )?);
    }
    // 4. The run with the device receiver (`color` — before the census).
    // Fonts: the FreeType library is created by the page render if the census gave text; it does
    // not live between pages.
    let text = (fresh.as_ref().map(|fresh| fresh.text))
        .or(prepared.as_ref().map(|prepared| prepared.text));
    let library = match text.unwrap_or(false) {
        true => Some(
            ifpdf_font::Library::new(&options.fonts.limits().freetype).map_err(|e| {
                Error::Pdf(ifpdf_model::Error::new(
                    ifpdf_model::ErrorKind::Unsupported,
                    format!("page fonts: {e}"),
                ))
            })?,
        ),
        false => None,
    };
    let mut device = device::Device::new(
        doc,
        layout,
        options,
        planes,
        &color,
        library.as_ref(),
        composing,
        gs_raster,
        pass,
        kept.clone(),
    )?;
    device.media = page.media_box();
    // The device's own depth, not the 8 bits of a composed page.
    device.samples.one_bit = first.screen;
    device.resources = Some(page.resources().clone());
    device.images.cache = Some(&mut pass.cache);
    device.walks = std::mem::take(&mut pass.walks).pass(!one_pass);
    if let Some(cut) = &cut {
        device
            .image_cut
            .hold(cut.held_area(&layout.geometry), rough, cut.off_page());
        // By the gs gray rule the first gray event of an intent and the first registration of a
        // spot colourant decide the gray link of the page, wherever they are.
        if !rough && color_gs(options).has(ifpdf_color::ColorKind::Gray) {
            device.image_cut.hold_all();
        }
    }
    // The bytes of a cut page record the store keeps: a window that holds the whole page has no
    // bound, its record serves every repeat of it.
    let cut_bound = match device.image_cut.holds_page() {
        true => u64::MAX,
        false => options.limits.cut_page_bytes,
    };
    // The capture of the fill list for the store: one pass, not served. The first pass of a
    // served plan captures into its pass-local record, stopping at either limit.
    //
    let budget_limit = pass
        .budget
        .as_ref()
        .filter(|budget| budget.record.is_none())
        .map(|budget| (budget.limit, budget.walk));
    let capture = match (&kept, &served, budget_limit) {
        (_, _, Some((limit, walk))) => device.capture_local(limit, walk),
        (Some(kept), None, None) if one_pass && !rough => device.capture(kept.limit(), cut_bound),
        _ => None,
    };
    if let (Some(budget), Some(capture), Some(_)) = (pass.budget.as_mut(), &capture, budget_limit) {
        budget.capture = Some(Arc::clone(capture));
    }
    // The fill list: phase A — this thread, phase B — `threads − 1` threads and this one after
    // A; the bands — in row order. A served render replays its record's commands through its own
    // sinks instead of phase A.
    let mut ran = None;
    let mut replayed = true;
    // The recording of a prepared page: by a fresh window render that captures its fill list for
    // the store, charged to the store as it grows. The walk makes every call of the page whatever
    // the window culls (the cull is the device's, after the call), so the recording holds every
    // object; a replay culls again for its own window. A recording keeps the answers of the skip
    // by box of the objects its window did not cull (`prepared::Recorder::new`). One recording of
    // a level at a time; the calls beside it only render.
    //
    let mut charge = match (&kept, &capture, options.window, &fresh, &key) {
        (Some(kept), Some(_), Some(_), Some(_), Some(key)) if pass.budget.is_none() => {
            kept.claim(key, &options.cancel)
        }
        _ => None,
    };
    let mut calls = None;
    let mut ended = prepared::Replayed::Done;
    let resources = page.resources();
    // The test switch that replays every call.
    let whole = kept.as_ref().is_some_and(KeptDocument::whole);
    // A served call answers the shading draws and the image readings that miss its window from
    // their records; its redo runs each.
    if prepared.is_some() && !pass.redo && fresh.is_none() && served.is_none() {
        device.serve_records();
    }
    let list_error = match device.pipe() {
        None => {
            if let Some(fresh) = fresh.as_mut() {
                ran = Some(walk(fresh, page, &mut device, charge.take(), &mut calls));
            } else if let Some(prepared) = &prepared {
                ended = prepared::replay(
                    &prepared.calls,
                    &mut device,
                    resources,
                    &options.cancel,
                    whole,
                );
                ran = Some(prepared.ran.clone());
            }
            None
        }
        Some(pipe) => {
            // The workers take the calling thread's priority class.
            let class = ifpdf_host::ThreadClass::current();
            replayed = std::thread::scope(|scope| {
                let close = list::Close(&pipe);
                for _ in 1..options.threads.max(1) {
                    scope.spawn(|| {
                        class.apply();
                        pipe.work();
                    });
                }
                let replayed = match (&served, fresh.as_mut()) {
                    (Some(record), _) => {
                        let done = (record.cmds.as_ref())
                            .is_none_or(|cmds| device.replay(cmds, budget_served));
                        device.seal_kept(record.a.pixels());
                        done
                    }
                    (None, Some(fresh)) => {
                        ran = Some(walk(fresh, page, &mut device, charge.take(), &mut calls));
                        device.seal();
                        true
                    }
                    (None, None) => {
                        if let Some(prepared) = &prepared {
                            ended = prepared::replay(
                                &prepared.calls,
                                &mut device,
                                resources,
                                &options.cancel,
                                whole,
                            );
                            ran = Some(prepared.ran.clone());
                            device.seal();
                        }
                        true
                    }
                };
                drop(close);
                pipe.work();
                replayed
            });
            device.collect(&pipe)
        }
    };
    pass.walks = std::mem::take(&mut device.walks);
    // A served call that refused and answered a shading draw or an image reading from its record
    // is rendered again: it refuses in another order. A cancel is not a refusal. So is one whose
    // replay departed from the prepared page, from the content.
    let cancelled = ended == prepared::Replayed::Cancelled;
    let departed = ended == prepared::Replayed::Departed;
    if departed
        || (device.shades_taken() > 0 || device.images_taken() > 0)
            && !cancelled
            && (list_error.is_some() || device.has_error())
    {
        if let Some(kept) = &kept {
            kept.redone();
        }
        pass.redo = true;
        pass.walk = departed;
        return Err(Error::Cancelled);
    }
    // The replay's sites served by the shortcut, a refused call's included.
    if let Some(kept) = &kept {
        kept.shortcuts_taken(device.take_shortcuts());
        kept.clip_areas_taken(device.take_areas_served());
        kept.records_taken(device.shades_taken(), device.images_taken());
    }
    // A pass-local capture past a limit stopped phase A: the attempt ends here with its work,
    // and the caller starts the render again by the memory plan.
    if pass.budget.as_ref().is_some_and(Budget::over) {
        *spent = device.spent();
        if let (Some(fresh), Some((_, run_spent))) = (&fresh, &ran) {
            *content = max_content(fresh.census_spent, *run_spent);
        }
        return Err(Error::Cancelled);
    }
    // A replay stopped by the cancel flag: as a cancelled walk, nothing kept.
    if cancelled {
        *spent = device.spent();
        return Err(Error::Cancelled);
    }
    let rows_held = pass.rows.clone().unwrap_or(0..layout.geometry.height);
    let window = (cut.as_ref(), held_cols.clone());
    let out = (
        &mut pass.bands,
        &mut pass.unpainted,
        pass.stream_bands.then_some(&mut pass.chunks),
    );
    if let Some(record) = served {
        // A served render: phase A's counters and memory from the record, nothing decoded.
        //
        if let Some(kept) = &kept {
            kept.served();
        }
        device.put_a(&record.a, false);
        if let Some(cache) = device.images.cache.as_deref_mut() {
            let work = record.a.image_work(options.threads);
            cache.replayed = cache.replayed.saturating_add(work);
        }
        *content = record.content;
        *spent = device.spent();
        if let Some(error) = list_error {
            return Err(error);
        }
        if !replayed {
            return Err(Error::Cancelled);
        }
        device.put_a(&record.a, true);
        return assemble(
            &record,
            device,
            window,
            rows_held,
            pass.streaming,
            out,
            spent,
        );
    }
    if let (Some(kept), Some(_)) = (&kept, &prepared) {
        kept.prepared_served();
    }
    let parts = match (fresh, &prepared) {
        (
            Some(Fresh {
                warnings,
                features,
                census_spent,
                page_cs,
                text,
                dependence,
                ..
            }),
            _,
        ) => Some((warnings, features, census_spent, page_cs, text, dependence)),
        (None, Some(prepared)) => {
            // The records of what is left out and of the repairs are told by the calls and by the
            // device, for the call's own window.
            Some((
                prepared.warnings.clone(),
                prepared.features.clone(),
                prepared.census_spent,
                prepared.page_cs,
                prepared.text,
                prepared.dependence.clone(),
            ))
        }
        (None, None) => None,
    };
    let (
        Some((warnings, features, census_spent, page_cs, text, mut dependence)),
        Some((outcome, run_spent)),
    ) = (parts, ran)
    else {
        return Err(Error::Pdf(ifpdf_model::Error::new(
            ifpdf_model::ErrorKind::Unsupported,
            "page record: phase A did not run".to_string(),
        )));
    };
    // What a prepared page keeps beside its calls, before the steps below consume it.
    let calls = calls.map(|(calls, charge)| {
        let page = PreparedPage {
            head: head.clone(),
            warnings: warnings.clone(),
            features: features.clone(),
            census_spent,
            page_cs,
            text,
            dependence: dependence.clone(),
            ran: (outcome.clone(), run_spent),
            calls,
        };
        (page, charge)
    });
    let mut warnings = warnings;
    *content = max_content(census_spent, run_spent);
    *spent = device.spent();
    let early = device.color_snap();
    if let Some(error) = list_error {
        return Err(error);
    }
    let outcome = outcome?;
    if let Some(error) = device.take_error() {
        return Err(error);
    }
    if device.far() {
        warnings.push(warning(
            "pdf.gs_limit",
            "a path point beyond ±2^23 device pixels: the path is clipped by the guard frame with exact geometry"
                .into(),
        ));
    }
    if device.stroke_beyond_gs() {
        warnings.push(warning("pdf.gs_limit", STROKE_BEYOND_GS.into()));
    }
    // 5. CMYK equivalents of the plates — before taking off the colour conversion records:
    //    their refusal, and the note of an alternate of a not-ready kind, go into the same
    //    records. An RGB or gray device: no equivalents.
    //
    let equivalents = match device_planes {
        Some(_) => Ok(()),
        None => device.equivalents(planes),
    };
    *spent = device.spent();
    equivalents?;
    if let Some(converter) = &device.converter {
        dependence.join(converter.output_dependence());
    }
    // The `/Default*` note of the file — before taking off the converter: the CMYK profile is
    // compared with the output one.
    let applied = default_applied(&mut device, &outcome.default_applied)?;
    // 6. The gs complaints and not-ready kinds of the colour conversion — a refusal after the pass,
    //    the planes are discarded ('draft' — as gs).
    let color_notes = device.take_notes();
    let unready = device.unready();
    let unexpected = device.unexpected();
    let refused = device.refused();
    // The embedded programs read as not embedded, as gs does: drawn kinds, never a refusal;
    // into `repairs` below.
    let text_notes = device.take_text_warnings();
    let (text_repairs, text_warnings): (Vec<Warning>, Vec<Warning>) =
        (text_notes.into_iter()).partition(|w| w.code == GS_REPAIR);
    let unready_kinds = kinds(&color_notes.skipped);
    let mut repair_kinds = kinds(&color_notes.repairs);
    // The image kinds along the way: G — to the gs complaints with the prefix 'image: ' (the
    // census of the corpus kinds tells them from the complaints of content and colour), R7+ —
    // its own group.
    let mut images = device.images.take_notes();
    for text in &mut images.repairs {
        text.insert_str(0, "image: ");
    }
    // An image 'gs-repair' kind leaves its image out with the note drawn; only the stop variant keeps
    // the page refusal (gs stops on its errors there).
    if doc.gs_stop() {
        repair_kinds.extend(images.repairs.iter().cloned());
    }
    // The compositor: gs complaints — 'gs-repair'; a kind without a model leaves its object out with a
    // record, the page's note naming it. Its 'gs-repair' kind (the soft mask group without `/Group`)
    // is drawn as the draft draws, a drawn kind; only the stop variant keeps the page refusal.
    //
    if let Some(compose) = &device.compose {
        if doc.gs_stop() {
            repair_kinds.extend(compose.repairs.iter().cloned());
        }
        for kind in &compose.unmodeled {
            device
                .shading
                .warn(device::UNMODELLED, device::unmodelled_text(kind));
        }
    }
    // The gs complaints of shadings — to the gs complaints.
    let shade_repairs = std::mem::take(&mut device.shading.repairs);
    // A shading 'gs-repair' kind leaves its paint out with the note drawn; only the stop variant keeps
    // the page refusal.
    if doc.gs_stop() {
        repair_kinds.extend(shade_repairs.iter().cloned());
    }
    let shade_warnings = device.shading.take_warnings();
    // The refusing gs repair kinds of the content — in both lists below.
    let content_kinds = census::refusing_kinds(&outcome);
    if !options.draft {
        // `R5+` and `R7+` leave their object out: no page refusal; the draft's list below keeps
        // them all.
        let missing = census::after_pass(
            &unexpected,
            &BTreeSet::new(),
            &[],
            &repair_kinds,
            &[],
            &refused,
            &content_kinds,
        );
        if !missing.is_empty() {
            return Err(Error::NotReady(missing));
        }
    }
    // The gs complaints of the compositor (R13): in a 'draft' drawing goes as in gs, the complaint
    // — into `repairs`.
    let compose_repairs: Vec<String> = device
        .compose
        .as_ref()
        .map(|compose| compose.repairs.clone())
        .unwrap_or_default();
    let mut compose_standard: Vec<String> = device
        .compose
        .as_ref()
        .map(|compose| compose.standard.clone())
        .unwrap_or_default();
    // Tiling patterns: 'by the standard, gs differently' records.
    compose_standard.extend(device.tiling_standard.iter().cloned());
    // A group the standard forbids: ignored or its form not drawn.
    let compose_content: Vec<String> = device
        .compose
        .as_ref()
        .map(|compose| compose.content.clone())
        .unwrap_or_default();
    // A group the standard forbids, drawn as gs repairs it: never a refusal.
    //
    let compose_repaired: Vec<String> = device
        .compose
        .as_ref()
        .map(|compose| compose.repaired.clone())
        .unwrap_or_default();
    // With the viewer appearances off the page leaves out the appearances a reader draws by its
    // own means, as a gs raster draft draws none: nothing of them is drawn, and the run's note
    // of each goes (its record: `Device`'s `Sink::omitted`).
    warnings.extend(
        (outcome.warnings.into_iter())
            .filter(|w| options.viewer_appearances || !own_appearance_out(w.code, &w.text)),
    );
    warnings.extend(applied);
    warnings.extend(color_notes.warnings);
    warnings.extend(images.warnings.into_iter().map(|t| warning("pdf.image", t)));
    // An `R7+` image kind of an allowed shape, the image left out.
    warnings.extend(
        std::mem::take(&mut images.unmodelled)
            .into_iter()
            .map(|t| warning(device::UNMODELLED, t)),
    );
    // An image left out for an external file without data: its own over the image work, its
    // mask's for any reason.
    warnings.extend(
        images
            .external
            .into_iter()
            .map(|t| warning("pdf.external_file", t)),
    );
    // An image key the standard forbids: the image not drawn or drawn as its twin, the note
    // naming the clause.
    warnings.extend(
        images
            .content
            .into_iter()
            .map(|t| warning("pdf.content", t)),
    );
    warnings.extend(
        compose_content
            .into_iter()
            .map(|t| warning("pdf.content", t)),
    );
    warnings.extend(
        images
            .standard
            .into_iter()
            .map(|t| warning(ifpdf_content::BY_STANDARD, t)),
    );
    warnings.extend(
        compose_standard
            .into_iter()
            .map(|t| warning(ifpdf_content::BY_STANDARD, t)),
    );
    warnings.extend(text_warnings);
    let mut repairs = outcome.repairs;
    repairs.extend(
        shade_repairs
            .into_iter()
            .map(|t| warning("pdf.gs_repair", t)),
    );
    repairs.extend(color_notes.repairs);
    // The colour kinds drawn as gs draws them: never a refusal.
    repairs.extend(color_notes.drawn);
    repairs.extend(
        compose_repairs
            .into_iter()
            .map(|t| warning("pdf.gs_repair", format!("compositor: {t}"))),
    );
    repairs.extend(
        compose_repaired
            .into_iter()
            .map(|t| warning("pdf.gs_repair", t)),
    );
    repairs.extend(
        images
            .repairs
            .into_iter()
            .map(|t| warning("pdf.gs_repair", t)),
    );
    // The drawn image kinds (a measured gs repair kind is drawn as gs): never a refusal.
    repairs.extend(
        images
            .drawn
            .into_iter()
            .map(|t| warning("pdf.gs_repair", format!("image: {t}"))),
    );
    repairs.extend(text_repairs);
    let mut skipped = Vec::new();
    if options.draft {
        let mut all = features.clone();
        all.extend(outcome.features.iter().copied());
        all.extend(unexpected.iter().copied());
        skipped = census::after_pass(
            &all,
            &unready,
            &unready_kinds,
            &[],
            &images.not_ready,
            &refused,
            &content_kinds,
        );
        // The list above is built from features, and this item has none.
        skipped.extend(proof_missing(options, composing));
    }
    // The page record: the render assembles its `Rendered` from it as a served render does.
    //
    let tail = Tail {
        warnings,
        shade_warnings: shade_warnings
            .into_iter()
            .map(|(code, text)| warning(code, text))
            .collect(),
        repairs,
        skipped,
        default_gs_differs: outcome.default_gs_differs,
        pattern_nested: outcome.pattern_nested,
        tk_in_text: outcome.tk_in_text,
        form_resources_differs: outcome.form_resources_differs,
        // Not where the page group's `/CS` took its fallback or has no model.
        page_cs: page_cs && !device.page_cs_dropped(),
        unpainted: device.unpainted(device_planes.unwrap_or_else(|| planes.count()) + 1),
        omitted: std::mem::take(&mut device.omitted),
        repaired: std::mem::take(&mut device.repaired),
        noted: std::mem::take(&mut device.noted),
        output_dependence: dependence,
    };
    let image_cut = device.image_cut.clone();
    let a = device.take_a(early);
    let cmds = capture.map(|capture| {
        let mut cmds = std::mem::take(&mut *capture.lock().unwrap_or_else(|e| e.into_inner()));
        // Its lists shrunk to their length.
        cmds.shrink();
        cmds
    });
    let mut record = PageRecord {
        head,
        tail,
        a,
        content: *content,
        cmds,
        extent: image_cut.extent(),
        paths: image_cut.paths(),
        unbuilt: image_cut.unbuilt(),
        window: held_area,
    };
    device.put_a(&record.a, true);
    let result = assemble(
        &record,
        device,
        window,
        rows_held,
        pass.streaming,
        out,
        spent,
    );
    // The first pass of a served plan keeps its record for the later passes; never in the
    // store.
    if let (Some(budget), Some(_)) = (pass.budget.as_mut(), budget_limit) {
        budget.capture = None;
        if result.is_ok() {
            budget.record = Some(Arc::new(record));
        }
        return result;
    }
    // The put: an `Ok` render in one pass on the list path, not cancelled, whose capture stayed
    // within the store limit; under the held area when phase A cut an image draw or a shading
    // draw. A capture that dropped itself past the bound of a cut record leaves its prepared page
    // and a count.
    let bytes = record.cmds.as_ref().and_then(list::Capture::bytes);
    let past_bound = (record.cmds.as_ref()).is_some_and(list::Capture::past_bound);
    if let (Ok(_), Some(kept), Some(key)) = (&result, &kept, key)
        && (bytes.is_some() || past_bound)
        && !options.cancel.is_cancelled()
        && !kept.read_external()
    {
        // The prepared page of the level beside the record, under the key without the cut.
        //
        if let Some((prepared, charge)) = calls {
            let size = prepared.size();
            kept.put_prepared(key.clone(), Arc::new(prepared), size, charge);
        }
        let key = match held_area.filter(|_| image_cut.cut()) {
            Some(held) => key.cut(held),
            None => key,
        };
        match bytes {
            Some(bytes) => {
                let bytes = bytes.saturating_add(record.tables());
                let areas = (record.cmds.as_mut()).map_or_else(Vec::new, list::Capture::take_areas);
                let size = kept::Size::new(bytes, areas);
                kept.put_page(key, Arc::new(record), size, cut_bound);
            }
            None => kept.cut_page_dropped(),
        }
    }
    result
}

/// The walk of a fresh render: with a `charge`, through a recorder that keeps the calls for a
/// prepared page in `calls`.
fn walk<'d>(
    fresh: &mut Fresh<'d>,
    page: &Page<'d>,
    device: &mut device::Device<'_>,
    charge: Option<kept::Charge>,
    calls: &mut Option<(prepared::Calls, kept::Charge)>,
) -> (
    Result<ifpdf_content::Outcome, ifpdf_model::Error>,
    ifpdf_content::Spent,
) {
    match charge {
        Some(charge) => {
            let mut recorder = prepared::Recorder::new(device, page.resources(), charge);
            let ran = fresh.interpreter.run_measured(page, &mut recorder);
            *calls = recorder.finish();
            ran
        }
        None => fresh.interpreter.run_measured(page, device),
    }
}

/// The `Rendered` of a page from its page record and phase B's outputs: one function for a fresh
/// and a served render. Everything that reads the window, the pass or the band layout is phase
/// B's: the bands, the plates, the window cut and padding.
fn assemble(
    record: &PageRecord,
    mut device: device::Device<'_>,
    (cut, held_cols): (Option<&Cut>, std::ops::Range<u32>),
    rows_held: std::ops::Range<u32>,
    streaming: bool,
    (bands, unpainted_out, chunks): (&mut BandWork, &mut Vec<u16>, Option<&mut Vec<Plates>>),
    spent: &mut Spent,
) -> Result<Rendered, Error> {
    let tail = &record.tail;
    let smooth = device.take_smooth();
    // 7. Plates.
    *bands = device.bands();
    let unpainted = tail.unpainted.clone();
    let stream = streaming && chunks.is_some();
    let (head, done, list) = device.finish(stream)?;
    let mut plates = (head, done);
    if !list.is_empty() {
        // A pass by bands to the sink band by band: each band cut to its window rows; the
        // plates keep the planes without samples.
        let mut cut_list = Vec::with_capacity(list.len());
        for (rows, band) in list {
            cut_list.push(match cut {
                Some(cut) => {
                    let out = cut.window_rows(&rows);
                    window_plates(band, held_cols.clone(), rows, &cut.window, out, &unpainted)
                }
                None => band,
            });
        }
        if let Some(cut) = cut {
            let out = cut.window_rows(&rows_held);
            plates.0.width = cut.window.width;
            plates.0.height = out.end - out.start;
        }
        if let Some(chunks) = chunks {
            *chunks = cut_list;
        }
    } else if let Some(cut) = cut {
        // A window: its columns and rows, unpainted past the page raster; a page in memory gets
        // all its rows, a pass the rows it holds (the stream pads the others).
        let out = if streaming {
            cut.window_rows(&rows_held)
        } else {
            0..cut.window.height
        };
        plates.0 = window_plates(plates.0, held_cols, rows_held, &cut.window, out, &unpainted);
    }
    *unpainted_out = unpainted;
    *spent = plates.1;
    spent.default_gs_differs = tail.default_gs_differs;
    spent.pattern_nested = tail.pattern_nested;
    spent.tk_in_text = tail.tk_in_text;
    if let Some(slot) = spent
        .color_gs_differs
        .get_mut(ifpdf_color::ColorKind::FormResources.index())
    {
        *slot = tail.form_resources_differs;
    }
    // One per page where the page group colour space alone turned the compositor on (a rule
    // for the whole page: no colour event to compare, D, "count by the rule").
    if let Some(slot) = spent
        .color_gs_differs
        .get_mut(ifpdf_color::ColorKind::PageCs.index())
    {
        *slot = u64::from(tail.page_cs);
    }
    let mut warnings = tail.warnings.clone();
    if let Some(text) = stroke_by_standard(
        spent.stroke_gs_differs,
        spent.stroke_kinds,
        spent.text_stroke_gs_differs,
    ) {
        warnings.push(warning(ifpdf_content::BY_STANDARD, text));
    }
    // The kinds Ts1, Ts2, Ts3 (part 2), Ts4 (part 3), Ts5 (Ts5a), Ts6 (part Ts6), T6: a record
    // for each sub-count > 0, with the number.
    for (text, n) in [
        (GRAY_BY_STANDARD, spent.color.gray_device),
        (GRAY_PROFILE_BY_STANDARD, spent.color.gray_profile),
        (GRAY_FIRST_BY_STANDARD, spent.color.gray_first),
        (LAB_BY_STANDARD, spent.color.lab_white),
        (CAL_BY_STANDARD, spent.color.cal),
        (INTENT_DO_BY_STANDARD, spent.color.intent_do),
        (PATTERN_NESTED_BY_STANDARD, spent.pattern_nested),
        (TK_IN_TEXT_BY_STANDARD, spent.tk_in_text),
        (
            NAMES_BY_STANDARD,
            spent
                .color_gs_differs
                .get(ifpdf_color::ColorKind::Names.index())
                .copied()
                .unwrap_or(0),
        ),
        (
            FORM_RESOURCES_BY_STANDARD,
            spent
                .color_gs_differs
                .get(ifpdf_color::ColorKind::FormResources.index())
                .copied()
                .unwrap_or(0),
        ),
        (
            ICC_ALTERNATE_BY_STANDARD,
            spent
                .color_gs_differs
                .get(ifpdf_color::ColorKind::IccAlternate.index())
                .copied()
                .unwrap_or(0),
        ),
        (
            LUMINOSITY_BY_STANDARD,
            spent
                .color_gs_differs
                .get(ifpdf_color::ColorKind::Luminosity.index())
                .copied()
                .unwrap_or(0),
        ),
        (
            PAGE_CS_BY_STANDARD,
            spent
                .color_gs_differs
                .get(ifpdf_color::ColorKind::PageCs.index())
                .copied()
                .unwrap_or(0),
        ),
        (
            GROUP_CIE_BY_STANDARD,
            spent
                .color_gs_differs
                .get(ifpdf_color::ColorKind::GroupCie.index())
                .copied()
                .unwrap_or(0),
        ),
        (
            BPC_KEY_BY_STANDARD,
            spent
                .color_gs_differs
                .get(ifpdf_color::ColorKind::Bpc.index())
                .copied()
                .unwrap_or(0),
        ),
        (
            BPC_ISO_BY_STANDARD,
            spent
                .color_gs_differs
                .get(ifpdf_color::ColorKind::BpcIso.index())
                .copied()
                .unwrap_or(0),
        ),
    ] {
        if n > 0 {
            warnings.push(warning(ifpdf_content::BY_STANDARD, format!("{text}{n}")));
        }
    }
    warnings.extend(
        compose_by_standard(&spent.compose_gs_differs)
            .map(|text| warning(ifpdf_content::BY_STANDARD, text)),
    );
    if spent.ko_iso_zero > 0 {
        let text = device::compose::KO_ISO_ZERO.into();
        warnings.push(warning(ifpdf_content::BY_STANDARD, text));
    }
    warnings.extend(tail.shade_warnings.iter().cloned());
    // `pdf.by_standard` — once per page for each text: reading and render can say the same (a clip
    // without glyphs and from glyphs without an outline).
    let mut said = std::collections::BTreeSet::new();
    warnings.retain(|w| w.code != ifpdf_content::BY_STANDARD || said.insert(w.text.clone()));
    let skipped = tail.skipped.clone();
    if !skipped.is_empty() {
        warnings.push(warning(
            "render.draft",
            format!(
                "'draft': skipped what is not ready: {}",
                census::list(&skipped)
            ),
        ));
    }
    let mut repairs = tail.repairs.clone();
    dedup(&mut warnings);
    dedup(&mut repairs);
    Ok(Rendered {
        plates: plates.0,
        warnings,
        repairs,
        skipped,
        spent: *spent,
        content: record.content,
        smooth,
        omitted: tail.omitted.clone(),
        repaired: tail.repaired.clone(),
        noted: tail.noted.clone(),
        output_dependence: tail.output_dependence.clone(),
    })
}

/// The drawn transparency — for the rollback A3 (V2) 'enabling by what was drawn': alpha, mode,
/// soft mask, form group, image mask.
fn drawn_transparency(feature: Feature) -> bool {
    matches!(
        feature,
        Feature::ConstantAlpha
            | Feature::BlendMode
            | Feature::SoftMaskAlpha
            | Feature::SoftMaskLuminosity
            | Feature::FormGroup
            | Feature::ImageSoftMask
    )
}

/// The text flag: the page needs fonts.
pub(crate) fn is_text(feature: Feature) -> bool {
    matches!(
        feature,
        Feature::TextType1
            | Feature::TextMMType1
            | Feature::TextTrueType
            | Feature::TextType0Identity
            | Feature::TextType0Vertical
            | Feature::TextType0Predefined
            | Feature::TextType0Stream
            | Feature::TextType3
            | Feature::FontProgramMetrics
            | Feature::TextClip
            | Feature::TextClipEmpty
            | Feature::TextStroke
            | Feature::TextUnembedded
    )
}

/// The kinds of colour conversion records: the text without a code.
fn kinds(notes: &[Warning]) -> Vec<String> {
    notes.iter().map(|note| note.text.clone()).collect()
}

/// The largest per field: the census and the run.
fn max_content(a: ifpdf_content::Spent, b: ifpdf_content::Spent) -> ifpdf_content::Spent {
    ifpdf_content::Spent {
        operators: a.operators.max(b.operators),
        items: a.items.max(b.items),
        decoded: a.decoded.max(b.decoded),
        segments: a.segments.max(b.segments),
        bytes: a.bytes.max(b.bytes),
        work: a.work.max(b.work),
        glyphs: a.glyphs.max(b.glyphs),
        held: a.held.max(b.held),
        memory: a.memory.max(b.memory),
    }
}

/// Without repeats, in order of appearance.
fn dedup(warnings: &mut Vec<Warning>) {
    let mut seen = BTreeSet::new();
    warnings.retain(|w| seen.insert((w.code, w.text.clone(), w.object, w.offset)));
}

/// The flags that the device met without a census (guard: the census did not give them).
pub(crate) type Features = BTreeSet<Feature>;

/// The main rule's reserve and its threshold, at a geometry no limit below takes in one pass
/// (a + H · `row` > M).
#[cfg(test)]
mod plan_reserve {
    use super::*;

    const RAISE: u64 = 64 << 20;
    const PLANES: usize = 10;

    fn geometry() -> Geometry {
        let unit = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
        Geometry {
            width: 25_000,
            height: 8000,
            default: unit,
            device: unit,
            beyond_gs: false,
            gs_media: None,
            media: None,
        }
    }

    fn plan(options: &Options) -> (u32, bool) {
        plan_rows_main(options, &geometry(), PLANES, None).unwrap()
    }

    fn row(options: &Options) -> (u64, u64) {
        let geometry = geometry();
        let (row, _) = row_cost(options, geometry.width, PLANES, None);
        (row, u64::from(geometry.height))
    }

    type Raise = fn(&mut Options);

    /// T1 (a): at M = C + 64 MiB + 2 · `row`, a ceiling raised by 64 MiB lowers the rows when its
    /// part stays in the reserve (the audit: the glyph cache, FreeType, the colour caches, image
    /// data) and leaves them when its part is counted live (the clip cache, the image colour cache,
    /// codec memory); the main rule's flag holds at every raise.
    #[test]
    fn reserve_holds_the_parts_the_checks_do_not_see() {
        let base = Options::default();
        let (row, height) = row(&base);
        assert!(row >= 500_000 && height >= 3000, "row {row}, H {height}");
        let memory = ceilings(&base) + RAISE + 2 * row;
        let at = |raise: Raise| {
            let mut options = base.clone();
            raise(&mut options);
            options.limits.memory = memory;
            assert!(a_memory(&options) + height * row > memory);
            plan(&options)
        };
        let before = at(|_| {});
        assert!(before.1);
        let kept: [(&str, Raise); 4] = [
            ("glyph cache", |o| o.fonts.cache += RAISE as usize),
            ("FreeType", |o| o.fonts.memory += RAISE as usize),
            ("colour caches", |o| o.color.cache += RAISE as usize),
            ("image data", |o| o.limits.image_bytes += RAISE),
        ];
        for (name, raise) in kept {
            let after = at(raise);
            assert!(
                after.1 && after.0 < before.0,
                "{name}: {after:?}, before {before:?}"
            );
        }
        let counted: [(&str, Raise); 3] = [
            ("clip cache", |o| o.limits.clip_cache += RAISE),
            ("image colour cache", |o| o.limits.image_cache += RAISE),
            ("codec memory", |o| o.limits.codec_memory += RAISE),
        ];
        for (name, raise) in counted {
            assert_eq!(at(raise), before, "{name}");
        }
    }

    /// T1 (b): below C + 2 · `row` (at a + 2 · `row` too) today's fallback, ⌊M / `row`⌋ rows;
    /// from C + 2 · `row` the main rule, ⌊(M − a) / (`row` + ⌊`row` / 3⌋)⌋ rows (the resident
    /// share).
    #[test]
    fn main_rule_starts_at_the_ceilings() {
        let mut options = Options::default();
        let (row, height) = row(&options);
        let (a, c) = (a_memory(&options), ceilings(&options));
        assert!(a < c && a + height * row > c + 2 * row);
        for memory in [c + 2 * row - 1, a + 2 * row] {
            options.limits.memory = memory;
            let rows = u32::try_from((memory / row).min(height)).unwrap();
            assert_eq!(plan(&options), (rows, false), "M {memory}");
        }
        options.limits.memory = c + 2 * row;
        let rows = u32::try_from((c + 2 * row - a) / (row + row / 3)).unwrap();
        assert_eq!(plan(&options), (rows, true));
    }
}

/// The plans of a streaming render's passes and an overflow at its first paint.
///
#[cfg(test)]
mod pass_plans {
    use super::*;

    /// T7: [`pass_plan`] on hand-computed inputs, as (plan, n, rows per pass, C).
    #[test]
    fn pass_plans() {
        let plan = |kind, passes, rows, limit| PassPlan {
            kind,
            passes,
            rows,
            limit,
        };
        let costs = (100, 50);
        let (one, half, quarter) = ((1, 1), (1, 2), (1, 4));
        // The budget plan: ⌊30000 / 100⌋ = 300 < 1000; n = ⌈1000 / 300⌉ = 4, R_b = 250,
        // C = α·(1000 − 250)·50.
        let budget = pass_plan(30_000, 1000, (1000, true), costs, one, half);
        assert_eq!(budget, plan(PlanKind::Budget, 4, 250, 37_500));
        let budget = pass_plan(30_000, 1000, (1000, true), costs, quarter, half);
        assert_eq!(budget, plan(PlanKind::Budget, 4, 250, 9_375));
        // The served memory plan: R_m = 300 < 1000; α_m = ½: ⌊150⌋, n = ⌈1000 / 150⌉ = 7,
        // R_s = ⌈1000 / 7⌉ = 143, C = (300 − 143)·50; α_m = ¼: ⌊225⌋, n = 5, R_s = 200.
        let memory = pass_plan(u64::MAX, 1000, (300, true), costs, one, half);
        assert_eq!(memory, plan(PlanKind::Memory, 7, 143, 7_850));
        let memory = pass_plan(u64::MAX, 1000, (300, true), costs, one, quarter);
        assert_eq!(memory, plan(PlanKind::Memory, 5, 200, 5_000));
        // Today's plan: R_s = ⌈1000 / 1000⌉ = 1 < 2; R_m by the fallback below phase A; B = 0;
        // one pass by the memory plan with B above a whole page.
        let today = pass_plan(u64::MAX, 1000, (3, true), costs, one, half);
        assert_eq!(today, plan(PlanKind::Today, 334, 3, 0));
        let today = pass_plan(u64::MAX, 1000, (300, false), costs, one, half);
        assert_eq!(today, plan(PlanKind::Today, 4, 300, 0));
        let today = pass_plan(0, 1000, (300, true), costs, one, half);
        assert_eq!(today, plan(PlanKind::Today, 4, 300, 0));
        let today = pass_plan(0, 1000, (1000, true), costs, one, half);
        assert_eq!(today, plan(PlanKind::Today, 1, 1000, 0));
        let today = pass_plan(100_000, 1000, (1000, true), costs, one, half);
        assert_eq!(today, plan(PlanKind::Today, 1, 1000, 0));
    }

    /// A one-page PDF of `media` with `content`, the image XObject `/Im` of `image` (its
    /// dictionary and data) in the resources.
    fn image_pdf(media: &str, content: &[u8], image: (&str, &[u8])) -> Vec<u8> {
        let objects: Vec<Vec<u8>> = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [{media}] /Resources << /XObject << \
                 /Im 5 0 R >> >> /Contents 4 0 R >>"
            )
            .into_bytes(),
            [
                format!("<< /Length {} >>\nstream\n", content.len()).as_bytes(),
                content,
                b"\nendstream",
            ]
            .concat(),
            [
                format!("<< {} /Length {} >>\nstream\n", image.0, image.1.len()).as_bytes(),
                image.1,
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
        pdf.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
        );
        for offset in offsets {
            pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .as_bytes(),
        );
        pdf
    }

    /// The sink calls of a streaming render, the work and the interpreter's work.
    fn rows_of(
        doc: &Document,
        page: &Page<'_>,
        options: &Options,
    ) -> (Vec<(u32, Plates)>, Spent, ifpdf_content::Spent) {
        let mut calls = Vec::new();
        let mut sink = |y0: u32, rows: Plates| {
            calls.push((y0, rows));
            Ok(())
        };
        let (result, spent, content) = render_rows_measured(doc, page, options, &mut sink);
        result.expect("rows");
        (calls, spent, content)
    }

    /// T3 (f): the first painted object, a full-page image of random samples, passes the budget
    /// plan's capture limit before pass 1's first window hand-over: the attempt stops with no
    /// window handed to the bands, and the render starts again by the memory plan. The rows and
    /// the sink calls are B = 0's, the attempt's operators are charged.
    #[test]
    fn budget_overflow_at_first_paint() {
        let (w, h) = (100usize, 150usize);
        let mut state = 0x2545_f491_u32;
        let samples: Vec<u8> = (0..w * h * 3)
            .map(|_| {
                state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                (state >> 16) as u8
            })
            .collect();
        let dict = format!(
            "/Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB \
             /BitsPerComponent 8"
        );
        let content = b"q 200 0 0 300 0 0 cm /Im Do Q 0 0 1 0 k 10 10 50 50 re f \
                        1 0 0 0 k 100 100 50 50 re f 0 1 0 0 k 20 200 100 50 re f";
        let bytes = image_pdf("0 0 200 300", content, (&dict, &samples));
        let doc = Document::open(
            ifpdf_model::Bytes::from(bytes),
            &ifpdf_model::Limits::default(),
        )
        .expect("open");
        let page = doc.page(1).expect("page 1").expect("page");
        let mut options = Options::new(72);
        options.threads = 2;
        let mut budget = options.clone();
        // A row is the 4 plates twice (1600 bytes): 62 rows, n = 5 passes of 60 rows, C =
        // α·240·800 bytes, below the image's run.
        budget.pass_bytes = 100_000;
        // The attempt: pass 1 alone.
        let mut pass = Pass {
            streaming: true,
            ..Pass::default()
        };
        let (mut spent, mut content) = (Spent::default(), ifpdf_content::Spent::default());
        let attempt = run(&doc, &page, &budget, &mut spent, &mut content, &mut pass);
        assert!(matches!(attempt, Err(Error::Cancelled)), "{attempt:?}");
        let capture = (pass.budget.as_ref())
            .and_then(|budget| budget.capture.clone())
            .expect("the attempt's capture");
        let capture = capture.lock().unwrap_or_else(|e| e.into_inner());
        assert!(capture.over(), "the capture passed its limit");
        assert_eq!(
            capture.handed(),
            0,
            "a window was handed over before the overflow"
        );
        assert!(content.operators > 0, "the attempt's work is counted");
        drop(capture);
        // The render: restarted, B = 0's rows and calls, the attempt charged.
        let (with, _, with_content) = rows_of(&doc, &page, &budget);
        let (without, _, without_content) = rows_of(&doc, &page, &options);
        assert_eq!(with.len(), without.len(), "sink calls");
        assert!(with == without, "rows ≠ B = 0's");
        assert!(
            with_content.operators > without_content.operators,
            "{} ≤ {}",
            with_content.operators,
            without_content.operators
        );
    }

    /// A render started again into a one-pass plan stays within one set of work limits. The
    /// image is drawn twice, the page fits one pass; `image_work` at B = 0's count draws the
    /// page at B = 0, and refuses it at B > 0, where the attempt's image work is charged on top.
    ///
    #[test]
    fn budget_restart_keeps_the_work_limit() {
        let (w, h) = (100usize, 150usize);
        let mut state = 0x2545_f491_u32;
        let samples: Vec<u8> = (0..w * h * 3)
            .map(|_| {
                state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                (state >> 16) as u8
            })
            .collect();
        let dict = format!(
            "/Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB \
             /BitsPerComponent 8"
        );
        let content = b"q 200 0 0 300 0 0 cm /Im Do Q q 100 0 0 150 0 0 cm /Im Do Q";
        let bytes = image_pdf("0 0 200 300", content, (&dict, &samples));
        let doc = Document::open(
            ifpdf_model::Bytes::from(bytes),
            &ifpdf_model::Limits::default(),
        )
        .expect("open");
        let page = doc.page(1).expect("page 1").expect("page");
        let mut options = Options::new(72);
        options.threads = 2;
        let (_, one, _) = rows_of(&doc, &page, &options);
        assert!(one.image_work > 0, "the image is counted");
        options.limits.image_work = one.image_work;
        rows_of(&doc, &page, &options);
        let mut budget = options.clone();
        budget.pass_bytes = 100_000;
        let mut sink = |_: u32, _: Plates| Ok(());
        let (result, spent, _) = render_rows_measured(&doc, &page, &budget, &mut sink);
        assert!(
            matches!(
                result,
                Err(Error::Limit {
                    what: "image_work",
                    ..
                })
            ),
            "{result:?}, image work {} at the limit {}",
            spent.image_work,
            one.image_work
        );
    }

    /// The passes after the first take the facts of the tall clips from it, and give the rows
    /// and the work of passes that walk them again. A page of 1152 rows, a window of 64 in four
    /// passes; the clips lean, so each is known by rows: two of the same rows but other columns,
    /// one inside each, and one more under a `Q` that a pass sees twice.
    #[test]
    fn passes_hand_the_walks_on() {
        let content = b"q 10 20 m 14 560 l 30 560 l 26 20 l h W n 1 0 0 0 k 0 0 72 576 re f \
                        q 12 30 m 16 550 l 24 550 l 20 30 l h W n 0 1 0 0 k 0 0 72 576 re f Q Q \
                        q 40 20 m 44 560 l 60 560 l 56 20 l h W n 0 0 1 0 k 0 0 72 576 re f \
                        q 42 30 m 46 550 l 54 550 l 50 30 l h W* n 0 0 0 1 k 0 0 72 576 re f Q Q \
                        q 10 20 m 14 560 l 30 560 l 26 20 l h W n 0 1 1 0 k 0 300 72 9 re f Q";
        let dict = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
                    /BitsPerComponent 8";
        let bytes = image_pdf("0 0 72 576", content, (dict, &[0]));
        let doc = Document::open(
            ifpdf_model::Bytes::from(bytes),
            &ifpdf_model::Limits::default(),
        )
        .expect("open");
        let page = doc.page(1).expect("page 1").expect("page");
        let mut options = Options::new(144);
        options.threads = 2;
        options.window = Some(Window {
            x: 0,
            y: 500,
            width: 144,
            height: 64,
        });
        options.pass_rows = 16;
        let render = |off: bool| {
            device::walks::OFF.with(|flag| flag.set(off));
            device::walks::FOUND.with(|found| found.set(0));
            let out = rows_of(&doc, &page, &options);
            device::walks::OFF.with(|flag| flag.set(false));
            (out, device::walks::FOUND.with(std::cell::Cell::get))
        };
        let ((rows, spent, work), found) = render(false);
        let ((other_rows, other_spent, other_work), none) = render(true);
        assert_eq!(rows.len(), 4, "passes");
        // The fifth clip is the first one again: the first pass finds it too.
        assert_eq!((found, none), (3 * 5 + 1, 0), "walks found");
        assert!(rows == other_rows, "the rows differ");
        assert_eq!(spent, other_spent);
        assert_eq!(work, other_work);
    }
}

/// The engine's workers run at the calling thread's priority class. The worker bodies
/// (`list::Pipeline::work`, the copy of `band::gather`) note their thread and class here while
/// the test's child process arms the record; other tests leave it unarmed.
#[cfg(test)]
mod worker_class {
    use std::sync::{Mutex, PoisonError};
    use std::thread::ThreadId;

    use ifpdf_host::ThreadClass;

    pub(crate) type Seen = Vec<(&'static str, ThreadId, ThreadClass)>;

    /// `Some` — armed: (site, thread, class) of each entry into a worker body.
    static SEEN: Mutex<Option<Seen>> = Mutex::new(None);

    /// Arms the record (the workers of phase A; that test runs on macOS).
    #[cfg(target_os = "macos")]
    pub(crate) fn arm() {
        *SEEN.lock().unwrap_or_else(PoisonError::into_inner) = Some(Vec::new());
    }

    /// The record's entries, the record disarmed.
    #[cfg(target_os = "macos")]
    pub(crate) fn take() -> Seen {
        let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
        seen.take().unwrap_or_default()
    }

    /// The entry of the current thread into the worker body `site`, when the record is armed.
    pub(crate) fn seen(site: &'static str) {
        let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(seen) = seen.as_mut() {
            seen.push((site, std::thread::current().id(), ThreadClass::current()));
        }
    }

    /// A render with `threads` 4 (bands of 100 rows, so that the page is not one band) from a
    /// thread set to `QOS_CLASS_UTILITY`: the fill-list workers and the band-copy workers run,
    /// each at the caller's class (a `std::thread` worker starts at
    /// `QOS_CLASS_DEFAULT` otherwise). Run in a child process of its own, so that no other test's
    /// render adds its workers to the record. Rollback: drop `class.apply()` at one site — the
    /// test fails.
    #[cfg(target_os = "macos")]
    #[test]
    fn workers_take_the_caller_class() {
        const CHILD: &str = "IFPDF_RENDER_WORKER_CLASS_CHILD";
        const DONE: &str = "worker classes checked";
        if std::env::var_os(CHILD).is_none() {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "worker_class::workers_take_the_caller_class",
                    "--nocapture",
                    "--test-threads",
                    "1",
                ])
                .env(CHILD, "1")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "{stdout}\n{stderr}");
            assert!(stdout.contains(DONE), "the child checked nothing: {stdout}");
            return;
        }
        *SEEN.lock().unwrap() = Some(Vec::new());
        let utility = ThreadClass::utility();
        let caller = std::thread::spawn(move || {
            utility.apply();
            assert_eq!(ThreadClass::current(), utility, "the caller's class");
            let doc = ifpdf_model::Document::open(
                ifpdf_model::Bytes::from(page_pdf(
                    2000,
                    b"0 0 0 1 k 0 0 2000 2000 re f 0.5 0.2 0 0 k 100 300 1800 1500 re f",
                )),
                &ifpdf_model::Limits::default(),
            )
            .unwrap();
            let page = doc.page(1).unwrap().unwrap();
            let mut options = crate::Options::new(72);
            (options.threads, options.band_rows) = (4, 100);
            crate::render(&doc, &page, &options).unwrap();
            std::thread::current().id()
        })
        .join()
        .unwrap();
        let seen = SEEN.lock().unwrap().take().unwrap();
        for site in ["fill", "gather"] {
            assert!(
                seen.iter()
                    .any(|&(s, thread, _)| s == site && thread != caller),
                "{site}: no worker thread ran: {seen:?}, caller {caller:?}"
            );
        }
        let off: Vec<_> = seen.iter().filter(|entry| entry.2 != utility).collect();
        assert!(off.is_empty(), "not at the caller's class: {off:?}");
        println!("{DONE}");
    }

    /// A file of one `side` × `side` pt page with the content `content`.
    #[cfg(target_os = "macos")]
    fn page_pdf(side: u32, content: &[u8]) -> Vec<u8> {
        let objects: [Vec<u8>; 4] = [
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {side} {side}] /Contents 4 0 R >>"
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
}

#[cfg(test)]
mod omitted_tail {
    use super::*;

    /// A page that leaves nothing out keeps a set with no heap and no count, and its term in
    /// the page record's charge ([`PageRecord::tables`]) is 0.
    #[test]
    fn empty_set_holds_nothing() {
        let content = "0 0 1 0 k 10 10 50 50 re f 1 0 0 0 k 100 100 50 50 re f";
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 300] /Contents 4 0 R >>".to_string(),
            format!(
                "<< /Length {} >>\nstream\n{content}\nendstream",
                content.len()
            ),
        ];
        let mut bytes = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (i, object) in objects.iter().enumerate() {
            offsets.push(bytes.len());
            bytes.extend(format!("{} 0 obj\n{object}\nendobj\n", i + 1).as_bytes());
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
            Document::open(
                ifpdf_model::Bytes::from(bytes),
                &ifpdf_model::Limits::default(),
            )
            .expect("open"),
        );
        let page = doc.page(1).expect("page 1").expect("page");
        let kept = KeptDocument::new(Arc::clone(&doc), 64 << 20);
        let mut options = Options::new(72);
        // The record is put by a render on the fill list in one pass: two threads, bands of
        // 32 rows on a page of 300.
        options.threads = 2;
        options.band_rows = 32;
        options.kept = Some(kept.clone());
        let rendered = render(&doc, &page, &options).expect("render");
        assert!(rendered.omitted.is_empty(), "{:?}", rendered.omitted);
        assert!(rendered.repaired.is_empty(), "{:?}", rendered.repaired);
        assert!(rendered.noted.is_empty(), "{:?}", rendered.noted);
        assert_eq!(kept.stats().pages, 1, "the page record is put");
        let record = [true, false]
            .into_iter()
            .find_map(|streaming| {
                kept.page(&kept::PageKey::of(&page, &options, streaming), None, 2)
            })
            .expect("the page record");
        let set = &record.tail.omitted;
        assert_eq!(set.list.capacity(), 0, "the empty set holds a heap");
        assert!(set.more.is_empty());
        assert_eq!(
            omitted_bytes(set)
                + repaired_bytes(&record.tail.repaired)
                + repaired_bytes(&record.tail.noted),
            0,
            "the empty sets' terms in the record's charge"
        );
    }
}
