//! The text of a page as a list: fonts, effective sizes in points, the place and box of each glyph
//! (ISO 32000-2, 9.4.4). The page is interpreted as a render interprets it, but nothing is drawn.
//!
//! # Examples
//!
//! ```no_run
//! use ifpdf_model::{Bytes, Document, Limits};
//! use ifpdf_text::{Options, page_text};
//!
//! let bytes = std::fs::read("input.pdf")?;
//! let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
//! let page = doc.page(1).ok_or("no page 1")??;
//! let list = page_text(&doc, &page, &Options::default())?;
//! for run in &list.runs {
//!     let font = &list.fonts[run.font];
//!     println!("{}, {:.1} pt: {}", font.plain_name, run.size.height, run.text);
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

mod heights;
mod inks;
mod place;
mod shape;
mod walk;

use std::fmt;

use ifpdf_content::{Feature, Interpreter, Outcome};
use ifpdf_model::{Document, LayerChoiceError, Page, Warning};

pub use ifpdf_content::FontKind;
pub use ifpdf_geometry::{Ink, Paint, PatternKind};
pub use ifpdf_model::{AnnotationChoice, LayerChoice, Rect};
pub use place::{Nesting, Place};

use ifpdf_geometry::{follow, shown};
use walk::{Used, Walk, resolve};

/// What [`page_text`] lists.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    /// Whose appearances give text, as `ifpdf_render::Options::annotations`.
    /// [`AnnotationChoice::Print`].
    pub annotations: AnnotationChoice,
    /// Which states of optional content the list follows, as `ifpdf_render::Options::layers`.
    pub layers: LayerChoice,
    pub limits: Limits,
    /// The cancel flag: once set, the call returns [`Error::Cancelled`], whatever else happened.
    pub cancel: ifpdf_host::Cancel,
    /// Judge whether each glyph shows on the page ([`Glyph::shown`]): what later paints cover,
    /// what the clip cuts away, alpha, the rendering mode and masks. `false`: nothing is computed
    /// and every [`Glyph::shown`] is `None`.
    pub shown: bool,
    /// With [`shown`](Self::shown) on, the glyphs to judge: `None`, every glyph with a quad;
    /// `Some`, a rectangle in the space of [`Glyph::quad`] (the page's default user space), and
    /// only a glyph whose quad's axis-aligned box meets it, edges included, is judged: a point or
    /// a line meets what it touches. The others are `None`, with no warning. The work budget is
    /// spent on the judged glyphs alone, and a judged glyph's share is of its whole area, covers
    /// outside the rectangle counted. The page is still walked whole: a call per band pays the
    /// walk each time, the rectangle saves the test's work, not the walk's. A rectangle with a
    /// number that is not finite, or with left above right or bottom above top, is
    /// [`Error::Options`]. Not read with [`shown`](Self::shown) off.
    pub shown_within: Option<Rect>,
    /// The paints of the page left out, by name ([`ifpdf_content::PaintName`]): empty by default. An
    /// explicit choice of the caller, the one it gives `ifpdf_render::Options::left_out`, so that an
    /// object hidden on the screen is not read here. The names are of the page read; one that names
    /// no paint of it does nothing. A show left out gives no glyph and still moves the text
    /// position; a `Do` gives nothing of all it draws. With [`shown`](Self::shown) on, a paint left
    /// out covers no glyph; a path with `W` still clips.
    pub left_out: ifpdf_content::PaintNames,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            annotations: AnnotationChoice::Print,
            layers: LayerChoice::default(),
            limits: Limits::default(),
            cancel: ifpdf_host::Cancel::new(),
            shown: false,
            shown_within: None,
            left_out: ifpdf_content::PaintNames::default(),
        }
    }
}

/// The limits of [`page_text`], inclusive.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    /// The limits of the content interpreter, as `ifpdf_render::Options::content`. Its `held` also
    /// bounds, in a count of its own, the bytes kept for the chains of streams that paint pattern
    /// cells and for the runs of a cell after its first (`text.limit`).
    pub content: ifpdf_content::Limits,
    /// The glyphs of the list, 2^22; a glyph with several characters of Unicode text counts once
    /// for each. At the limit the list takes about half a gigabyte in long shows and 1.5 GB when
    /// every show holds one glyph.
    pub glyphs: u64,
    /// The work of the test of [`Options::shown`] for one page, in the units of
    /// `ifpdf_geometry::WORK_PER_MS` (nominally 10 ns each; the test runs about 30,000 units per
    /// ms on pages of many one-glyph runs): 2^22. Past it, the judged glyphs not reached are
    /// `None`, with one `text.shown` warning. Set by measurement: the largest work of six
    /// production pages was 25,661 units; twice that, rounded up to a power of two, is below the
    /// floor of 2^22, which is taken. A page of 10,000 glyphs each half under its own turned box
    /// took about 2.5 million. A glyph whose area more than 4,096 opaque covers meet stops the
    /// test as a limit does, with `geometry.limit`.
    pub shown: u64,
    /// The limits of the geometry the test of [`Options::shown`] stores and flattens, as
    /// `ifpdf_geometry::Limits`: `objects` (the painted objects of the page, the group frames of the
    /// test, the page's included, and its soft masks, each in a count of its own), `points` and
    /// `flattened` (the points one run's test flattens). Its `content` is not read: the page runs
    /// once, under [`content`](Self::content). A hit of `objects` or `points` leaves every glyph
    /// `None`, a hit of `flattened` the glyphs not reached; each with one `text.shown` warning naming
    /// `geometry.limit`.
    ///
    /// `points` also bounds, in a count of its own and with [`Options::shown`] off too, what the
    /// inks of the list keep ([`Run::fill`], [`Run::stroke`]): 4 units for an ink and 1 for each
    /// 16 bytes of its name, in each distinct list of inks and in the record of a pattern cell.
    /// What is read to find them (each colour that is not the last one again, whatever is kept of
    /// it) counts in the same units apart, against 16 times `points`: 2^28 at the default, which a
    /// million one-glyph shows in changing colours of 32 inks stay under. A hit of either is no
    /// error: from there [`Run::paints_known`] is `false`, for the runs in pattern cells
    /// and the parts painted with a coloured pattern on the whole page, with one `text.paints`
    /// warning.
    pub geometry: ifpdf_geometry::Limits,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            content: ifpdf_content::Limits::default(),
            glyphs: 1 << 22,
            shown: 1 << 22,
            geometry: ifpdf_geometry::Limits::default(),
        }
    }
}

/// The text of a page ([`page_text`]).
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct PageText {
    /// In drawing order, which is the order of [`Run::place`]. The runs of a pattern cell follow
    /// the run or the object the cell paints.
    pub runs: Vec<Run>,
    /// The fonts of the runs, each once, in order of first use.
    pub fonts: Vec<Font>,
    /// The warnings of the page content and of this call (`text.*`).
    pub warnings: Vec<Warning>,
    /// The work of the test of [`Options::shown`], for measurements; 0 with it off.
    #[doc(hidden)]
    pub shown_work: u64,
}

/// The glyphs of one text show (`Tj`, `TJ`, `'`, `"`): one font, size, matrix and rendering mode.
/// Neighbouring shows are not joined, even when they continue one word.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub place: Place,
    /// Index in [`PageText::fonts`].
    pub font: usize,
    pub size: Size,
    /// The direction of the baseline on the page as it is shown, `/Rotate` applied: degrees
    /// counter-clockwise from the left-to-right direction, in (-180, 180].
    pub angle: f64,
    /// The letters are mirror images.
    pub mirrored: bool,
    /// Vertical writing: the letters stand on their baselines (`angle`), the line runs down, at
    /// `angle` - 90 degrees.
    pub vertical: bool,
    /// The text rendering mode, 0 to 7 (ISO 32000-2, Table 104).
    pub mode: u8,
    /// What the fill paints, in modes 0, 2, 4 and 6; `None`: not filled, a fill that paints
    /// nothing (a Separation `None`), or, with [`paints_known`](Self::paints_known) `false`,
    /// possibly a fill whose inks are not known.
    ///
    /// The paint is that of the object of `ifpdf_geometry::PageGeometry` the show paints: the inks
    /// of the colour space in the order of its components with their tints. A shading pattern
    /// gives the inks of its shading, an uncoloured tiling pattern those of the colour given with
    /// it. The inks of a coloured tiling pattern are those of the paints of its cell, nested
    /// patterns included, each tint `None`; none: the cell paints nothing. An ink `All` prints on
    /// every plate.
    ///
    /// It differs from that object in four cases:
    /// - the list follows [`Options::layers`], the geometry reads all content: a paint the layers
    ///   hide in a cell gives no ink;
    /// - a coloured cell that shows text in a Type 3 font is not known;
    /// - a coloured cell that inherits its colours from the content around it and is painted again
    ///   under others gives the inks of all of them or is not known; the geometry has those of the
    ///   first painting;
    /// - an uncoloured pattern set in a Pattern space without an underlying space paints in the
    ///   colours of the content around it: it is not known, and so is a coloured cell that paints
    ///   with it; the geometry gives no ink for it.
    ///
    /// A run inside a pattern cell ([`pattern`](Self::pattern)) has its own paint there. An
    /// uncoloured cell painted in several colours gives one run with the inks of all of them; a
    /// tint that is not the same in all is `None`.
    pub fill: Option<Paint>,
    /// What the stroke paints, in modes 1, 2, 5 and 6, as [`fill`](Self::fill).
    pub stroke: Option<Paint>,
    /// `false`: a `None` of [`fill`](Self::fill) or [`stroke`](Self::stroke) stands for inks the
    /// list does not know, and the run may print in any ink. So for a run in a Type 3 font, whose
    /// glyph procedures paint; for the cases "not known" of [`fill`](Self::fill); and past the
    /// limit [`Limits::geometry`]. A part that is known is given all the same.
    ///
    /// A pattern cell runs once in the list, or once for each chain of streams that paint it, where
    /// it takes a name from them. Where that run may not tell the inks of every
    /// painting, all runs in pattern cells and all parts painted with a coloured pattern on the
    /// page are not known:
    /// - a cell repeats under another colour, rendering mode or font inherited from the content
    ///   around it;
    /// - a cell repeats, and a coloured cell of the page names a resource that neither its own
    ///   resources nor the page's have: each stream that paints it can give another one;
    /// - a cell repeats, and a form or a cell of the page runs inside itself;
    /// - a coloured cell runs first inside an uncoloured one, where its colours are ignored.
    pub paints_known: bool,
    /// Set for text inside a tiling pattern cell: the run is one copy, at the place of the cell
    /// itself, and repeats at every whole multiple of these steps inside the area the pattern
    /// paints.
    pub pattern: Option<Tiling>,
    /// The height of a lower case letter and of a capital at this size, points on the page. `None`
    /// for Type 3 and where neither a letter nor the descriptor gives one; a composite font
    /// without `/ToUnicode` is never measured.
    pub x_height: Option<Height>,
    pub cap_height: Option<Height>,
    /// The Unicode text of the run: what the file gives, glyph after glyph.
    pub text: String,
    pub glyphs: Vec<Glyph>,
}

impl Run {
    /// Rendering mode 3: neither filled nor stroked (ISO 32000-2, 9.3.6).
    pub fn invisible(&self) -> bool {
        self.mode == 3
    }

    /// The part of `text` that glyph `index` stands for; `None` when the file does not tell.
    pub fn unicode(&self, index: usize) -> Option<&str> {
        let (from, to) = self.glyphs.get(index)?.text;
        self.text
            .get(from as usize..to as usize)
            .filter(|part| !part.is_empty())
    }
}

/// The effective text size in points (1/72 inch) on the page: the text size times the text matrix,
/// every matrix around it and `/UserUnit`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Size {
    /// Across the baseline: the size of the letters, what "8 pt" names. A slant does not change it.
    pub height: f64,
    /// Along the baseline, horizontal scaling (`Tz`) included; equal to `height` for undistorted
    /// text.
    pub width: f64,
}

/// The steps of a tiling pattern, vectors in the page's default user space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tiling {
    pub x: [f64; 2],
    pub y: [f64; 2],
}

/// The height of a letter at the size of a run.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Height {
    /// The top of the letter above the baseline at the run's size, points on the page.
    pub points: f64,
    pub from: HeightFrom,
}

/// Where a height comes from.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HeightFrom {
    /// Measured on the outline of this letter, in the font the engine draws with: `x` or `H`, or
    /// another letter with a flat top where the font lacks them.
    Outline(char),
    /// `/XHeight` or `/CapHeight` of the font descriptor: what the file claims, not measured. A
    /// value of 0 or below counts as absent.
    Descriptor,
}

/// A glyph of a run.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Glyph {
    /// The character code; for a Type 0 font the code the string holds, before its CMap.
    pub code: u32,
    /// The glyph origin in the page's default user space: the space of `/MediaBox`, before
    /// `/UserUnit` and `/Rotate`. `ifpdf_render::geometry` gives the matrix from this space to
    /// the pixels of a render. `None`: the place is unknown (a font without widths whose program
    /// cannot be read stands before it on the line).
    pub origin: Option<[f64; 2]>,
    /// The box of the outline the engine draws, in the same space: the corners left-bottom,
    /// right-bottom, right-top, left-top as the letter reads, the sides along and across the
    /// baseline. It is exact: the extrema of the unhinted curves, not their control points, so a
    /// height can be measured by it. The line width of a stroked mode is not counted. `None` for a
    /// glyph that draws nothing (a space), for Type 3 and where the outline or the place is
    /// unknown.
    pub quad: Option<[[f64; 2]; 4]>,
    /// The range in [`Run::text`].
    text: (u32, u32),
    /// Whether the glyph shows on the page, under [`Options::shown`]. `None`: not judged: the
    /// option is off, the glyph has no quad, it is outside [`Options::shown_within`], it belongs
    /// to a Type 3 run or a run of a tiling cell, its paint is not finite, the test stopped at its
    /// budget or a limit before it, or the page could not be walked for the test (the budget, a
    /// limit and a failed walk each with one `text.shown` warning).
    pub shown: Option<Shown>,
}

/// How much of a glyph shows ([`Glyph::shown`]). Hidden optional content is not listed at all
/// ([`Options::layers`]); the page boxes are not applied. Which share counts as shown, and what to
/// do with [`unsure`](Self::unsure), is the caller's choice.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shown {
    /// The part of the glyph's area that shows, from 0 to 1. The area is the glyph's
    /// [`Glyph::quad`]; in a stroked mode its sides are moved out by the reach of the stroke. The
    /// area is a box, never smaller than the ink, so 0 means the ink is wholly hidden: under
    /// later opaque fills and images, clipped away, at alpha 0, in rendering mode 3 or 7 or in a
    /// colour that paints nothing, or outside a soft mask's frame where the mask is 0. A share
    /// above 0 can come from the box's empty corners.
    pub share: f32,
    /// The share is above 0, and something the test does not evaluate may hide more: a later
    /// paint under overprint or in another blend mode; a later stroke, pattern, shading or masked
    /// image; a later paint in a knockout group the glyph shares with it; a later annotation
    /// appearance with `/CA` or `/ca` other than 1 or `/BM` not Normal; a soft mask on the glyph;
    /// the glyph's own white under overprint (CMYK all 0, `OPM` 1). Later text is never a cover
    /// and does not set it.
    pub unsure: bool,
}

/// A font of [`PageText::fonts`].
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Font {
    /// The font dictionary, as `[num, gen]`; `None` for a direct one.
    pub object: Option<[u32; 2]>,
    /// `/BaseFont` (Type 3: `/Name`) as in the file, subset prefix included; empty when absent.
    pub name: String,
    /// `name` without the subset prefix (`ABCDEF+`); equal to `name` when there is none.
    pub plain_name: String,
    /// [`FontKind::Type3`]: glyphs are drawings, the size of a run says little about their height.
    pub kind: FontKind,
    /// The file embeds a program for the font.
    pub embedded: bool,
    /// The font file the engine draws with instead: the font is not embedded, or its program
    /// cannot be read. Boxes and measured heights are the substitute's, not the named font's.
    pub substitute: Option<String>,
}

/// Why [`page_text`] gives no list.
#[non_exhaustive]
#[derive(Debug)]
pub enum Error {
    /// `text.cancelled`.
    Cancelled,
    /// `text.limit`: no part of the list is returned.
    Limit { what: String, need: u64, limit: u64 },
    /// `text.options`: a layer of [`LayerChoice::States`] or [`LayerChoice::Configuration`] is not in
    /// the catalog `/OCGs`, or
    /// [`Options::shown_within`] is not finite or not ordered while [`Options::shown`] is on.
    Options(String),
    /// The code of the document model (`pdf.*`).
    Pdf(ifpdf_model::Error),
}

impl Error {
    pub fn code(&self) -> &'static str {
        match self {
            Error::Cancelled => "text.cancelled",
            Error::Limit { .. } => "text.limit",
            Error::Options(_) => "text.options",
            Error::Pdf(error) => error.kind.code(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Cancelled => f.write_str("the text list is cancelled"),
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

/// A limit of the fonts, which does not tell the need.
fn limit_error(what: &str, limit: u64) -> Error {
    Error::Limit {
        what: format!("fonts: {what}"),
        need: limit.saturating_add(1),
        limit,
    }
}

/// The text of `page`: every text show a render of the page executes, in drawing order.
///
/// Counted: text in form XObjects, in tiling pattern cells (once per cell, not per tile) and in the
/// annotation appearances a print shows, those the engine builds itself for an annotation without
/// `/AP` included (a form field's value, a `FreeText`). Not counted: text in content hidden by
/// `options.layers`, in the group of a soft mask and inside the glyph procedures of a Type 3 font.
/// Text outside the page boxes, clipped away or painted over is listed. With `options.shown` each
/// glyph tells how much of it shows ([`Glyph::shown`]), judged by later paints, the clip, alpha,
/// the rendering mode and masks over one pass of the interpreter; the list itself stays what it is
/// without it.
///
/// A font that cannot be read spoils its own runs: they stay in the list without boxes and
/// heights, with one `text.font` warning. Broken content for which a render refuses the page gives
/// a `text.content` warning at its place, not an error: the operator or the annotation was skipped,
/// so text may be missing, or stand under the font set before. `text.annotation`: the appearance of
/// an annotation is left out, because the engine does not draw it or its place cannot be told from
/// the page alone.
///
/// Runs on the calling thread; the cost is close to one pass over the page content.
pub fn page_text(doc: &Document, page: &Page<'_>, options: &Options) -> Result<PageText, Error> {
    let found = list(doc, page, options);
    // Cancel wins: the interpreter reports it as an error of its own, and late in a page it may
    // not see the flag at all.
    if options.cancel.is_cancelled() {
        return Err(Error::Cancelled);
    }
    found
}

fn list(doc: &Document, page: &Page<'_>, options: &Options) -> Result<PageText, Error> {
    if options.shown
        && let Some(r) = options.shown_within
        && !(r.is_finite() && r.left <= r.right && r.bottom <= r.top)
    {
        return Err(Error::Options(format!(
            "shown_within [{} {} {} {}]: finite numbers with left <= right and bottom <= top are \
             needed",
            r.left, r.bottom, r.right, r.top
        )));
    }
    let (layers, mut warnings) = doc.chosen_layers(&options.layers).map_err(|e| match e {
        LayerChoiceError::Pdf(error) => Error::Pdf(error),
        unknown => Error::Options(unknown.to_string()),
    })?;
    let limits = ifpdf_font::Limits::default();
    let unready = |error: &dyn fmt::Display| {
        Error::Pdf(ifpdf_model::Error::new(
            ifpdf_model::ErrorKind::Unsupported,
            format!("page fonts: {error}"),
        ))
    };
    let library = ifpdf_font::Library::new(&limits.freetype).map_err(|e| unready(&e))?;
    let fonts = ifpdf_font::Fonts::new(doc, &library, &limits).map_err(|e| unready(&e))?;
    let mut interpreter = Interpreter::with_layers(
        doc,
        layers,
        ifpdf_content::Options {
            limits: options.limits.content,
            annotations: options.annotations,
            ..ifpdf_content::Options::default()
        },
    );
    interpreter.set_gs_reading(true);
    interpreter.set_viewer_appearances(true);
    interpreter.set_cancel(options.cancel.clone());
    interpreter.set_left_out(options.left_out.clone());
    let mut walk = Walk::new(fonts, options.limits, page.rotate(), page.user_unit());
    let mut follower = None;
    let outcome = if options.shown {
        walk.ordinals = true;
        let fonts = ifpdf_font::Fonts::new(doc, &library, &limits).map_err(|e| unready(&e))?;
        let layers = (&options.layers, options.annotations);
        let geometry = options.limits.geometry;
        let cancel = options.cancel.clone();
        match follow::Follower::new(doc, page, fonts, layers, geometry, cancel) {
            Ok(mut found) => {
                let mut tee = follow::Tee::new(&mut walk, Some(&mut found));
                let outcome = interpreter.run(page, &mut tee);
                let texts = tee.texts();
                let failure = tee.failure();
                follower = Some(if tee.dropped() {
                    Err(failure)
                } else {
                    Ok(found)
                });
                debug_assert_eq!(
                    walk.text_paints, texts,
                    "the text walk counts every text paint"
                );
                outcome
            }
            Err(error) => {
                follower = Some(Err(Some(error)));
                interpreter.run(page, &mut walk)
            }
        }
    } else {
        interpreter.run(page, &mut walk)
    };
    if let Some(error) = walk.error.take() {
        return Err(error);
    }
    let outcome = outcome?;
    content_warnings(&outcome, &mut warnings);
    // Before the heights: those ask codes that are not on the page.
    warnings.extend(walk.fonts.text_warnings());
    // By the index of the run: before any run is dropped or moved.
    let inks = std::mem::replace(&mut walk.inks, inks::Inks::new(0));
    warnings.extend(inks.finish(&mut walk.runs, loops(&outcome)));
    let fixed = outcome.features.contains(&Feature::AnnotationFixedPrint);
    if fixed {
        let mut at = 0;
        let mut drops = Vec::with_capacity(walk.runs.len());
        let mut fixed = walk.fixed.iter().copied().peekable();
        walk.runs.retain(|_| {
            let drop = fixed.next_if_eq(&at).is_some();
            drops.push(drop);
            at += 1;
            !drop
        });
        if walk.ordinals {
            let mut drops = drops.into_iter();
            walk.batches.retain(|_| !drops.next().unwrap_or(false));
        }
    }
    // The cells of a show run before the show is over.
    if !walk.runs.is_sorted_by(|a, b| a.place <= b.place) {
        if walk.ordinals {
            let runs = std::mem::take(&mut walk.runs);
            let batches = std::mem::take(&mut walk.batches);
            let mut pairs: Vec<(Run, Vec<u64>)> = runs.into_iter().zip(batches).collect();
            pairs.sort_by(|a, b| a.0.place.cmp(&b.0.place));
            (walk.runs, walk.batches) = pairs.into_iter().unzip();
        } else {
            walk.runs.sort_by(|a, b| a.place.cmp(&b.place));
        }
    }
    let fonts = finish(doc, &mut walk, &mut warnings)?;
    let mut shown_work = 0;
    if let Some(follower) = follower {
        let followed = follower.map_err(|failure| failure.map(Box::new));
        shown_work = judge(&mut walk, followed, fixed, options, &mut warnings)?;
    }
    Ok(PageText {
        runs: walk.runs,
        fonts,
        warnings,
        shown_work,
    })
}

/// The glyphs to judge: a quad whose axis-aligned box meets `within`, edges included; with
/// `None`, every quad.
fn selected(quad: &[[f64; 2]; 4], within: Option<Rect>) -> bool {
    let Some(r) = within else {
        return true;
    };
    let xs = quad.iter().map(|p| p[0]);
    let ys = quad.iter().map(|p| p[1]);
    let (x0, x1) = (
        xs.clone().fold(f64::INFINITY, f64::min),
        xs.fold(f64::NEG_INFINITY, f64::max),
    );
    let (y0, y1) = (
        ys.clone().fold(f64::INFINITY, f64::min),
        ys.fold(f64::NEG_INFINITY, f64::max),
    );
    x0 <= r.right && r.left <= x1 && y0 <= r.top && r.bottom <= y1
}

fn shown_warning(text: String) -> Warning {
    Warning {
        code: "text.shown",
        text,
        object: None,
        offset: None,
    }
}

/// The test of [`Options::shown`] over the listed runs in list order: each glyph to judge gets
/// its [`Glyph::shown`]; one `text.shown` warning where the test stops or cannot run. Gives the
/// test's work.
fn judge(
    walk: &mut Walk<'_, '_>,
    follower: Result<follow::Follower<'_, '_>, Option<Box<ifpdf_geometry::Error>>>,
    fixed: bool,
    options: &Options,
    warnings: &mut Vec<Warning>,
) -> Result<u64, Error> {
    let within = options.shown_within;
    let total: usize = walk
        .runs
        .iter()
        .flat_map(|run| &run.glyphs)
        .filter(|glyph| {
            glyph
                .quad
                .as_ref()
                .is_some_and(|quad| selected(quad, within))
        })
        .count();
    let followed =
        follower.and_then(|follower| follower.finish(fixed).map_err(|e| Some(Box::new(e))));
    let followed = match followed {
        Ok(followed) => followed,
        Err(failure) => {
            let text = match failure.as_deref() {
                Some(ifpdf_geometry::Error::Cancelled) => return Err(Error::Cancelled),
                Some(error) => format!(
                    "the visibility test is off for this page: {}: {error}; no glyph is judged",
                    error.code()
                ),
                None => {
                    String::from("the visibility test is off for this page; no glyph is judged")
                }
            };
            warnings.push(shown_warning(text));
            return Ok(0);
        }
    };
    let flattened = options.limits.geometry.flattened;
    let mut shares = shown::Shares::new(
        &followed,
        options.limits.shown,
        flattened,
        options.cancel.clone(),
    );
    let mut left = total;
    let mut stopped = false;
    for (run, batches) in walk.runs.iter_mut().zip(&walk.batches) {
        let picked: Vec<usize> = (0..run.glyphs.len())
            .filter(|at| {
                run.glyphs
                    .get(*at)
                    .and_then(|glyph| glyph.quad.as_ref())
                    .is_some_and(|quad| selected(quad, within))
            })
            .collect();
        if picked.is_empty() || stopped {
            continue;
        }
        let quads: Vec<shown::Quad> = picked
            .iter()
            .filter_map(|at| run.glyphs.get(*at)?.quad)
            .collect();
        let verdicts = shares.run(batches, run.mode, &quads);
        for (at, found) in picked.iter().zip(&verdicts.found) {
            if let Some(glyph) = run.glyphs.get_mut(*at) {
                glyph.shown = found.map(|judged| Shown {
                    share: judged.share,
                    unsure: judged.unsure,
                });
            }
        }
        if let Some(error) = verdicts.stopped {
            if matches!(error, ifpdf_geometry::Error::Cancelled) {
                return Err(Error::Cancelled);
            }
            stopped = true;
            let missed = left.saturating_sub(verdicts.at);
            let text = if verdicts.budget {
                format!(
                    "the visibility test stopped at its budget of {} work units: {missed} of \
                     {total} glyphs not judged",
                    options.limits.shown
                )
            } else {
                format!(
                    "the visibility test stopped at a limit ({}: {error}): {missed} of {total} \
                     glyphs not judged",
                    error.code()
                )
            };
            warnings.push(shown_warning(text));
        }
        left = left.saturating_sub(picked.len());
    }
    Ok(shares.work())
}

/// The interpreter skipped a form or a pattern cell that runs inside itself.
fn loops(outcome: &Outcome) -> bool {
    let mut said = outcome.drawn.iter().chain(&outcome.refused);
    said.any(|text| text.starts_with("form loop:") || text.starts_with("pattern loop:"))
}

/// The warnings of the page content. A repair for which a render refuses the page becomes
/// `text.content`: the render's own rule, all but the drawn kinds.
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
            warning.code = "text.content";
        }
        warnings.push(warning);
    }
    warnings.extend_from_slice(&outcome.warnings);
    for (feature, text) in [
        (
            Feature::AnnotationFixedPrint,
            "Watermark with /FixedPrint: its text is left out, its place depends on the sheet of a print (ISO 32000-2 12.5.6.22)",
        ),
        (
            Feature::AnnotationNoRotate,
            "annotation with the NoRotate flag on a page with /Rotate: its text is left out, the engine does not place it (ISO 32000-2 12.5.3)",
        ),
        (
            Feature::AnnotationSynth,
            "annotation whose appearance the engine does not draw: its text is left out (ISO 32000-2 12.5.5)",
        ),
    ] {
        if outcome.features.contains(&feature) {
            warnings.push(Warning {
                code: "text.annotation",
                text: text.to_owned(),
                object: None,
                offset: None,
            });
        }
    }
}

/// The fonts of the runs in order of first use, and the heights of the runs.
fn finish(
    doc: &Document,
    walk: &mut Walk<'_, '_>,
    warnings: &mut Vec<Warning>,
) -> Result<Vec<Font>, Error> {
    let mut fonts = Vec::new();
    let mut known: Vec<Option<(usize, heights::Heights)>> = vec![None; walk.used.len()];
    for run in &mut walk.runs {
        let (Some(slot), Some(used)) = (known.get_mut(run.font), walk.used.get(run.font)) else {
            continue;
        };
        let (at, heights) = match *slot {
            Some(found) => found,
            None => {
                let heights = heights::heights(doc, &mut walk.fonts, used)?;
                let font = font(doc, &mut walk.fonts, used);
                if let Some(why) = &used.broken {
                    warnings.push(Warning {
                        code: "text.font",
                        text: format!(
                            "font {}: {why}: what cannot be read has no boxes",
                            font.name
                        ),
                        object: used.font.object(),
                        offset: None,
                    });
                }
                let found = (fonts.len(), heights);
                fonts.push(font);
                *slot = Some(found);
                found
            }
        };
        run.font = at;
        // Without an area there is no height: `Size::width` is 0 where the baseline has no length.
        if run.size.height > 0.0 && run.size.width > 0.0 {
            let [x_height, cap_height] = heights.map(|height| {
                height.map(|(points, from)| Height {
                    points: points * run.size.height,
                    from,
                })
            });
            run.x_height = x_height;
            run.cap_height = cap_height;
        }
    }
    Ok(fonts)
}

fn font(doc: &Document, fonts: &mut ifpdf_font::Fonts<'_, '_>, used: &Used) -> Font {
    let font = &used.font;
    let key: &[u8] = if font.kind == FontKind::Type3 {
        b"Name"
    } else {
        b"BaseFont"
    };
    // The stand-in for a font name that is not found has a dictionary of the engine's own.
    let value = (!font.stands_in()).then_some(&font.value);
    let name = value
        .and_then(|value| value.key(key))
        .and_then(|value| resolve(doc, value))
        .and_then(|value| Some(value.object()?.as_name()?.to_vec()))
        .map(|name| String::from_utf8_lossy(&name).into_owned())
        .unwrap_or_default();
    // ISO 32000-2, 9.9.2: six upper case letters and a plus sign.
    let plain_name = match name.split_once('+') {
        Some((prefix, rest))
            if prefix.len() == 6 && prefix.bytes().all(|b| b.is_ascii_uppercase()) =>
        {
            rest.to_owned()
        }
        _ => name.clone(),
    };
    Font {
        object: font.object().map(|id| [id.num, u32::from(id.r#gen)]),
        name,
        plain_name,
        kind: font.kind,
        embedded: fonts.embeds_program(font),
        substitute: used.substitute.map(str::to_owned),
    }
}
