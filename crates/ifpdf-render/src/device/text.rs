//! Text on the device (brief S1-18, R5, R8–R11; `docs/research/25_gs_text_rules.md`): a FreeType
//! glyph by FAPI — a bitmap at an integer origin (§3, §6–§7) or an outline of §8 with the 'centre'
//! fill; the modes `Tr` 0, 3, 4, 7 and text clipping (§11); Type 3 — clipping by the `d1` cache
//! frame (§14); font refusals — a list after the pass (R11).
//!
//! The colour — by the S1-15 conversion (`Converter::paint(…, Op::Fill)`), as for paths: text has
//! no painting path of its own. The registration of spot colourants — by `cs`/`CS`, as for paths:
//! for text it is not its own (queue line R7–R9).

use std::collections::BTreeSet;
use std::sync::Arc;

use ifpdf_content::{Feature, Font, FontKind, GState, Glyph, Paint};
use ifpdf_font::{Fonts, GlyphImage, Refusal, Seg};
use ifpdf_raster::clip::{clip, clip_with};
use ifpdf_raster::{Area, Coverage, Fill, Path, PixelRect, Rule, Runs};

use super::Device;
use super::compose::Look;
use crate::census::{FONT, Refused};
use crate::{Error, SUBSTITUTE_CJK, SUBSTITUTE_CJK_BLANK};

/// The path matrix in device pixels: the points already come in the device.
const DEVICE: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// An upper estimate of the bytes of a device path per glyph segment of text clipping (diff review
/// of step 4, N1): a path element — up to three `f64` points and a tag, 56 bytes; a ×2 reserve —
/// the growth of the `Vec` of subpath elements.
const CLIP_SEGMENT: u64 = 2 * (3 * 16 + 8);

/// An addition to [`CLIP_SEGMENT`] for each `Move` (the short repeat review, N1): a subpath (48
/// bytes, ×2 reserve — the growth of the `Vec` of subpaths) and the first buffer of its elements (4
/// × 56). A glyph of single-point contours — one `Move` per segment.
const CLIP_MOVE: u64 = 2 * 48 + 4 * 56;

/// A Type 3 glyph for the time of its region (§14): the integer origin, the unrounded origin and
/// the clip by the `d1` cache frame.
struct Type3Frame {
    /// The integer origin (ox, oy) and the unrounded one in pixels — for a known position.
    origin: Option<([i32; 2], [f64; 2])>,
    /// Clipping of the glyph drawing: the cache frame or the clip by the `d1` frame (the cache
    /// refused).
    cut: Option<Arc<Area>>,
    /// The compositor, a glyph in the cache (`d1`, the cache did not refuse): the glyph fills are
    /// accumulated and painted as one object — the union at the end of the glyph (measurement
    /// S1-20, step 5b, T2).
    collect: Option<Collect>,
    /// A `d1` glyph in the cache (`would_cache`, with and without the compositor): its stroke is
    /// part of the glyph shape and is painted with the fill colour of the text with the flag `op`
    /// (ISO 32000-1 Table 113; measurement S1-34 Sh0.2). When the cache refuses, gs paints the
    /// stroke with the stroke colour — it stays so.
    cached: bool,
}

/// The fills of a Type 3 glyph with a cache until its end, and the kind of the first of them.
#[derive(Default)]
struct Collect {
    parts: Vec<Runs>,
    look: Option<Look>,
    /// The state of the first part whose fill is a shading pattern (ISO 32000-2 9.6.4: the glyph
    /// is the union of its parts, painted once with the show's fill; S1-263 P3-4): the union is
    /// painted as the region of that shading, the state bound to the page's resources at the
    /// glyph's end.
    shade: Option<ifpdf_content::GStateOwned>,
    /// The compositor stack depth at `d1`: only the fills of this level are accumulated (a group or
    /// mask inside a glyph is its own level; diff review of steps 5a and 5b, item 9).
    depth: usize,
}

/// After how many parts the glyph fills are merged into one (diff review of steps 5a and 5b, item
/// 3): the size of the union is bounded by the cache frame, the number of parts — by this
/// threshold.
const MERGE_PARTS: usize = 256;

/// With how many previous glyphs of a showing the overlap is checked in modes 1, 2, 5, 6 under the
/// compositor (a `pdf.by_standard` record; memory and work are bounded).
const OVERLAP_GLYPHS: usize = 64;

/// Which glyph overlap of a showing to check ([`Device::text_glyphs_may_differ`]).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Watch {
    Off,
    /// Any: the glyphs are composed with each other.
    Any,
    /// The fill of a glyph over the stroke of the previous one (a different colourant).
    FillOverStroke,
}

/// A showing glyph for the overlap check: the frame, the fill, the stroke and their bytes (in
/// [`Device::memory_now`] through [`Text::held`]; diff review of step 5g, item 1).
pub(super) struct Seen {
    bounds: PixelRect,
    fill: Runs,
    stroke: Runs,
    bytes: u64,
}

/// The painting of glyph paths of a showing in modes 1, 2, 5, 6 under the compositor: the colour of
/// the fill (modes 2, 6) and of the stroke (`true` — paint, `false` — only the recognizer memory),
/// their OPM 1, the pen of the glyph path.
struct Outlines<'p> {
    fill: Option<(ifpdf_color::Ink, bool)>,
    stroke: Option<(ifpdf_color::Ink, bool, bool)>,
    /// The shading pattern of the fill and stroke (brief S1-73 P2, T4) and the layout frame `R` of
    /// the showing (by the standard — a glyph as an object; in the gs mode a showing is one object,
    /// `None`).
    fill_shading: Option<Shaded<'p>>,
    stroke_shading: Option<Shaded<'p>>,
    /// Modes 2 and 6: the fill and the stroke are one object (ISO 32000-1 §11.7.4.4).
    both: bool,
    pen_matrix: [f32; 6],
    pen: super::stroke::Pen,
}

/// The shading pattern of a glyph path under the compositor and the layout frame `R` (`None` — the
/// area frame).
type Shaded<'p> = (Arc<ifpdf_content::PatternRef<'p>>, Option<PixelRect>);

impl Collect {
    /// A part into the union; [`MERGE_PARTS`] gathered — the parts are handed to the merge.
    fn add(&mut self, runs: Runs) -> Option<Vec<Runs>> {
        self.parts.push(runs);
        (self.parts.len() >= MERGE_PARTS).then(|| std::mem::take(&mut self.parts))
    }
}

/// The cost of [`union`]: the walk of the bitmap of the common frame (the pixels of the frame and
/// segments) and its bytes.
fn union_cost(parts: &[Runs]) -> (u64, u64) {
    let bounds: Vec<PixelRect> = parts.iter().filter_map(Runs::bounds).collect();
    let (Some(x0), Some(y0), Some(x1), Some(y1)) = (
        bounds.iter().map(|b| b.x0).min(),
        bounds.iter().map(|b| b.y0).min(),
        bounds.iter().map(|b| b.x1).max(),
        bounds.iter().map(|b| b.y1).max(),
    ) else {
        return (0, 0);
    };
    let width = (i64::from(x1) - i64::from(x0)) as u64;
    let rows = (i64::from(y1) - i64::from(y0)) as u64;
    let covered: u64 = parts.iter().map(Runs::count).sum();
    (
        width.saturating_mul(rows).saturating_add(covered),
        width.div_ceil(8).saturating_mul(rows),
    )
}

/// The union of the sets `parts` (through the bitmap of their common frame). The cost —
/// [`union_cost`]: call it through [`Device::union_counted`].
fn union(parts: &[Runs]) -> Runs {
    let bounds: Vec<PixelRect> = parts.iter().filter_map(Runs::bounds).collect();
    let (Some(x0), Some(y0), Some(x1), Some(y1)) = (
        bounds.iter().map(|b| b.x0).min(),
        bounds.iter().map(|b| b.y0).min(),
        bounds.iter().map(|b| b.x1).max(),
        bounds.iter().map(|b| b.y1).max(),
    ) else {
        return Runs::default();
    };
    if let [only] = parts {
        return only.clone();
    }
    let width = (i64::from(x1) - i64::from(x0)) as u64;
    let rows = (i64::from(y1) - i64::from(y0)) as u64;
    let pitch = width.div_ceil(8);
    let mut bits = vec![0u8; (pitch * rows) as usize];
    for part in parts {
        for (row, spans) in part.rows() {
            let r = (i64::from(row) - i64::from(y0)) as u64;
            for &[a, b] in spans {
                for c in (i64::from(a) - i64::from(x0))..(i64::from(b) - i64::from(x0)) {
                    let c = c as u64;
                    if let Some(byte) = bits.get_mut((r * pitch + c / 8) as usize) {
                        *byte |= 0x80 >> (c % 8);
                    }
                }
            }
        }
    }
    Runs::from_bitmap(x0, y0, width as u32, rows as u32, pitch as u32, &bits)
}

/// Different class 2 font warnings per page (substitution, type not by key): beyond that — only the
/// count (diff review of step 5, item 6: 10⁶ font dictionaries — not 10⁶ records).
const FONT_NOTES: usize = 100;

/// D5 of brief S1-168: the `pdf.by_standard` text of a shown code outside FirstChar…LastChar that
/// takes a non-zero `/MissingWidth` under the width fitting of a substitution by flags (measure
/// `s1168_syn`, `w_fit_mw`).
pub(crate) const MISSING_WIDTH_FIT: &str = "width of a code outside FirstChar…LastChar under width fitting is /MissingWidth as it is (ISO 32000-2 Table 109)";

/// D7 of brief S1-168: the `pdf.by_standard` text of a shown code with a listed non-zero width
/// under the width fitting of a substitution by flags with a negative factor (`research/37` §1.2,
/// measure `s1168_fit`, `wn_follow`, `wf_n5000`).
const NEGATIVE_FIT: &str = "width fitting of a substitute with a negative factor: each glyph advances by its /Widths width (ISO 32000-2 §9.4.4, Table 109)";

/// The code of a reading where gs departs silently from the standard (brief S1-168, D9).
const GS_READING: &str = "pdf.gs_reading";

/// Per font (the `Arc` address) and CID the code that asked for it first ([`Text::cids`]).
type FirstCodes = std::collections::HashMap<(usize, u32), Option<(u64, u8)>>;

/// The text of the page: the render fonts of the page, the resolution, the refusals and warnings.
pub(crate) struct Text<'d> {
    fonts: Fonts<'d, 'd>,
    /// The resolution by axes (brief S1-78 P2a, item 1).
    res: ifpdf_font::Resolution,
    /// The first font refusal of the show in hand (S1-263 P5-6): the code and text of the record
    /// that leaves the show out ([`Device::paint_text`]), and whether the whole show is (a refusal
    /// of the font, not of one glyph).
    left: Option<(&'static str, String, bool)>,
    warnings: Vec<ifpdf_model::Warning>,
    /// The fonts (by `Arc` address) already reported: substitution, type not by key.
    told: BTreeSet<usize>,
    /// The `pdf.by_standard` texts already said on the page: a record — once per page, not per
    /// event (security review of step 5: 10⁶ empty clips — one record).
    said: BTreeSet<&'static str>,
    /// The font warning texts already said: a repeat is merged; there are no more than
    /// [`FONT_NOTES`] of them, the rest — into the count `unnoted`.
    noted: BTreeSet<String>,
    unnoted: u64,
    /// The substituted CID fonts of the page (the `Arc` address, the name) and the number of
    /// characters drawn empty (brief S1-41, R7): the record — at the end of the page.
    blank: Vec<(usize, String, u64)>,
    /// The start of the last Type 3 glyph of a showing: the glyph region takes it.
    pending: Option<Option<[i64; 2]>>,
    frames: Vec<Type3Frame>,
    /// The bytes of the path of a showing (modes 1, 2, 5, 6 under the compositor, the gs mode)
    /// while it is filled and stroked: in [`Device::memory_now`] (security review f2d1bce6).
    held: u64,
    /// The bytes of the showing glyphs against which overlaps are checked (modes 1, 2, 5, 6 under
    /// the compositor, by the standard): in [`Device::memory_now`] (diff review of step 5g, item
    /// 1).
    watched: u64,
    /// S1-233 P3 (T2), a put: per CID of a Type 0 font (the `Arc` address) the code that asked for
    /// it first, its bytes and length, `None` for a width query: the engine keeps its glyph by
    /// that one ([`Fonts::cid_code`]).
    cids: Option<FirstCodes>,
    /// A CID was asked for by another code than its first.
    two_codes: bool,
    /// S1-276 D3 (row 7): the glyph loads of the show in hand the cull made
    /// ([`Device::cull_show`]), in load order, each with whether its glyph is left out (its box
    /// misses H): the drawing takes them in place of its first loads.
    loads: std::collections::VecDeque<(Load, bool)>,
}

/// S1-276 D3 (row 7): a glyph load the cull made, handed to the drawing.
enum Load {
    /// [`Fonts::glyph`]'s answer (modes 0 and 4 by the cache's bitmap or outline).
    Image(Result<GlyphImage, Refusal>),
    /// [`Fonts::charpath`]'s answer (modes 0 and 4 drawn as outlines, modes 1, 2, 5, 6).
    Path(Result<Vec<Seg>, Refusal>),
}

/// S1-276 D3 (row 7): the box of a glyph the cull loaded.
enum GlyphBox {
    /// No pixel: an empty glyph.
    Empty,
    /// The box, 2 pixels each way included.
    At(PixelRect),
    /// None known (a refusal, a path beyond the fixed range): the show is drawn, the glyph too.
    Unknown,
}

impl<'d> Text<'d> {
    pub(crate) fn new(fonts: Fonts<'d, 'd>, axes: [f64; 2]) -> Text<'d> {
        Text {
            fonts,
            res: ifpdf_font::Resolution(axes),
            left: None,
            warnings: Vec::new(),
            told: BTreeSet::new(),
            said: BTreeSet::new(),
            noted: BTreeSet::new(),
            unnoted: 0,
            blank: Vec::new(),
            pending: None,
            frames: Vec::new(),
            held: 0,
            watched: 0,
            cids: None,
            two_codes: false,
            loads: std::collections::VecDeque::new(),
        }
    }

    /// S1-276 D3 (row 7): the show in hand ended; the cull's loads it did not take go.
    pub(super) fn loads_end(&mut self) {
        self.loads.clear();
    }

    /// S1-233 P3 (T2), a put: keep the first code of each CID from here on.
    pub(super) fn watch_codes(&mut self) {
        self.cids = Some(FirstCodes::new());
    }

    /// The CID `cid` of `font` is asked for by `code`.
    fn code_seen(&mut self, font: &Arc<Font>, cid: u32, code: Option<(u64, u8)>) {
        if font.kind != FontKind::Type0 {
            return;
        }
        if let Some(cids) = self.cids.as_mut() {
            let key = (Arc::as_ptr(font) as *const () as usize, cid);
            self.two_codes |= *cids.entry(key).or_insert(code) != code;
        }
    }

    /// S1-233 P3 (T2), a put: no answer of the font engine depended on an earlier question, so a
    /// later render may leave questions out (`design.md`, 'P3 audit' (b)): no CID asked for by two
    /// codes, no font state changed by a load.
    pub(super) fn closed(&self) -> bool {
        !self.two_codes && !self.fonts.loads_remembered()
    }

    /// The bytes of the showing path being rasterized now and of the overlap-check glyphs.
    pub(crate) fn held(&self) -> u64 {
        self.held.saturating_add(self.watched)
    }

    pub(crate) fn spent(&self) -> ifpdf_font::Spent {
        self.fonts.spent()
    }

    /// `pdf.by_standard` with the text `text` — once per page.
    fn by_standard(&mut self, text: &'static str) {
        if self.said.insert(text) {
            self.warnings
                .push(crate::warning(ifpdf_content::BY_STANDARD, text.into()));
        }
    }

    /// A class 2 font warning: the same text — one record, different ones — no more than
    /// [`FONT_NOTES`].
    fn font_note(&mut self, text: String) {
        self.font_note_as("pdf.content", text);
    }

    /// A font record of `code` under the cap of [`font_note`](Self::font_note): the D1 note of
    /// brief S1-168 replaces a class 2 note, so it counts against the same [`FONT_NOTES`] (diff
    /// review P1, item 4).
    fn font_note_as(&mut self, code: &'static str, text: String) {
        if self.noted.contains(&text) {
            return;
        }
        if self.noted.len() >= FONT_NOTES {
            self.unnoted = self.unnoted.saturating_add(1);
            return;
        }
        self.noted.insert(text.clone());
        self.warnings.push(crate::warning(code, text));
    }

    /// Text warnings; a glyph choice by the standard where gs has another glyph — one
    /// `pdf.by_standard` per page with items (brief S1-18, step 5).
    pub(crate) fn take_warnings(&mut self) -> Vec<ifpdf_model::Warning> {
        if self.unnoted > 0 {
            self.warnings.push(crate::warning(
                "pdf.content",
                format!(
                    "{} more font warnings (class 2) not shown: limit {FONT_NOTES} different per page",
                    self.unnoted
                ),
            ));
            self.unnoted = 0;
        }
        for (_, name, n) in std::mem::take(&mut self.blank) {
            if n > 0 {
                self.warnings.push(crate::warning(
                    "pdf.content",
                    format!("CID font /{name}: {n} {SUBSTITUTE_CJK_BLANK}"),
                ));
            }
        }
        let clauses = self.fonts.by_standard();
        if !clauses.is_empty() {
            self.warnings.push(crate::warning(
                ifpdf_content::BY_STANDARD,
                format!("by the standard: {}", clauses.join("; ")),
            ));
        }
        std::mem::take(&mut self.warnings)
    }

    /// The width of a code from the program (`Sink::width`, R7): a font refusal — no answer, a
    /// limit — a device error.
    pub(crate) fn width(&mut self, font: &Arc<Font>, code: u32) -> Result<Option<f64>, Error> {
        self.code_seen(font, code, None);
        match self.fonts.metrics(font, code) {
            Ok(m) => Ok(Some(m.advance)),
            Err(Refusal::Limit { what, limit }) => Err(self.limit(what, limit)),
            Err(Refusal::Pdf(e)) => Err(Error::Pdf(e)),
            Err(_) => Ok(None),
        }
    }

    /// FontMatrix·(1, 0) of the Type 1 substitute program of a non-embedded simple font
    /// (`Sink::substitute_type1`, brief S1-168, D8): for an embedded program (one read as not
    /// embedded too), CFF, TrueType, CID and on refusal — `None`.
    pub(crate) fn substitute_type1(&mut self, font: &Arc<Font>) -> Option<[f32; 2]> {
        let program = self.fonts.program(font).ok()?;
        (matches!(program.format, ifpdf_font::Format::Type1)
            && !program.cid
            && program.substitute.is_some()
            && program.unread.is_none())
        .then(|| [program.matrix[0] as f32, program.matrix[1] as f32])
    }

    /// FontMatrix·(1, 0) of a Type 1 or CFF program of a simple font (`Sink::font_matrix`): for
    /// TrueType and on refusal — `None`.
    pub(crate) fn font_matrix(&mut self, font: &Arc<Font>) -> Option<[f32; 2]> {
        let program = self.fonts.program(font).ok()?;
        match program.format {
            ifpdf_font::Format::Type1 | ifpdf_font::Format::Cff if !program.cid => {
                Some([program.matrix[0] as f32, program.matrix[1] as f32])
            }
            _ => None,
        }
    }

    /// The matrix M = FD × CIDFont of a CIDFontType0 glyph (`Sink::cid_matrix`, `research/25`
    /// §25.1): for CIDFontType2, non-CFF and on refusal — `None`.
    pub(crate) fn cid_matrix(&mut self, font: &Arc<Font>, code: u32) -> Option<[f32; 4]> {
        self.fonts.cid_matrix(font, code).ok().flatten()
    }

    /// The `ifpdf-font` limit — in page numbers.
    fn limit(&self, what: &'static str, limit: u64) -> Error {
        let spent = self.fonts.spent();
        let (what, need) = match what {
            "loads" => ("font_loads", spent.loads),
            "sizes" => ("font_sizes", spent.sizes),
            "programs" => ("font_programs", spent.programs),
            "held" => ("font_held", spent.memory as u64),
            "program_bytes" => ("font_program_bytes", limit.saturating_add(1)),
            "llp64" => ("font_llp64", limit.saturating_add(1)),
            _ => ("font_freetype", spent.memory as u64),
        };
        Error::Limit {
            what,
            need: need.max(limit.saturating_add(1)),
            limit,
        }
    }

    /// A font refusal (S1-263 P5-6): a limit or a model error is an error; any other leaves the
    /// show in hand out, its note on the page and kept for the show's record: `pdf.content`
    /// naming the clause for font input the standard forbids — ISO 32000-2 9.7.5.2 for a Type0
    /// `/Encoding` name outside the predefined CMaps, 9.9 for a program outside its format's bounds
    /// ([`Refusal::Broken`]; brief S1-280 P1, S4) — else `render.unmodelled` with the kind's text.
    fn refuse(&mut self, font: &Font, refusal: Refusal) -> Result<(), Error> {
        let clause = match &refusal {
            Refusal::CMap(_) => matches!(font.cmap, Some(ifpdf_content::CMapKind::Predefined(_)))
                .then_some("9.7.5.2"),
            Refusal::Broken(_) => Some("9.9"),
            _ => None,
        };
        self.refuse_by(font, refusal, clause)
    }

    /// A glyph whose position is unknown (no width; R7) leaves its show out by [`Text::refuse`]'s
    /// rule: `pdf.content` naming ISO 32000-2 9.7.4.3 and Table 115 for a vertical font whose `/W2`
    /// did not parse (brief S1-280 P1, S4), `render.unmodelled` from any other cause (the file may
    /// be valid).
    fn no_width(&mut self, font: &Font) -> Result<(), Error> {
        let clause = font
            .vertical_widths_unparsed()
            .then_some("9.7.4.3, Table 115");
        self.refuse_by(font, Refusal::Later(NO_WIDTH.into()), clause)
    }

    /// [`Text::refuse`] with the clause that forbids the font input, if any.
    fn refuse_by(
        &mut self,
        font: &Font,
        refusal: Refusal,
        clause: Option<&str>,
    ) -> Result<(), Error> {
        let refusal = match refusal {
            Refusal::Limit { what, limit } => return Err(self.limit(what, limit)),
            Refusal::Pdf(e) => return Err(Error::Pdf(e)),
            other => other,
        };
        let Some(refused) = refused_font(refusal, font_feature(font)) else {
            return Ok(());
        };
        let note = match clause {
            Some(clause) => ("pdf.content", forbidden_text(&refused.kind, clause)),
            None => (super::UNMODELLED, super::unmodelled_text(&refused.kind)),
        };
        self.font_note_as(note.0, note.1.clone());
        self.left.get_or_insert((note.0, note.1, false));
        Ok(())
    }

    /// The record of the show in hand left out by a font refusal, taken: its code, text and
    /// whether the whole show is left out.
    pub(crate) fn take_left(&mut self) -> Option<(&'static str, String, bool)> {
        self.left.take()
    }

    /// The showing codes of a CID font — into the glyph choice before drawing (brief S1-41, R2, R7:
    /// the CID glyph by the first code on the page); for a substitution — the count of characters
    /// drawn empty.
    pub(crate) fn codes<'g>(
        &mut self,
        font: &Arc<Font>,
        glyphs: impl IntoIterator<Item = &'g Glyph>,
    ) -> Result<(), Error> {
        if font.kind != FontKind::Type0 {
            self.fit_notes(font, glyphs);
            return Ok(());
        }
        let mut blank = 0u64;
        for glyph in glyphs {
            self.code_seen(font, glyph.code, Some((glyph.raw, glyph.len)));
            match self.fonts.cid_code(font, glyph.code, glyph.raw, glyph.len) {
                Ok(true) => blank += 1,
                Ok(false) => {}
                Err(refusal) => {
                    self.refuse(font, refusal)?;
                    return Ok(());
                }
            }
        }
        // The substitute, not `Font::substitute`: a CID font whose embedded program is read as not
        // embedded (brief S1-168, D1) is drawn with PDFE CJK Sans too.
        let cjk = self
            .fonts
            .program(font)
            .is_ok_and(|p| p.how == Some(ifpdf_content::Substitute::Cjk));
        if cjk {
            let key = Arc::as_ptr(font) as *const () as usize;
            match self.blank.iter_mut().find(|(k, _, _)| *k == key) {
                Some((_, _, n)) => *n = n.saturating_add(blank),
                None => {
                    let name = self.fonts.base_font(font).unwrap_or_default();
                    self.blank.push((key, name, blank));
                }
            }
        }
        Ok(())
    }

    /// The `pdf.by_standard` notes of the width fitting of a substitution by flags, one of each per
    /// page. D5 of brief S1-168: a shown code outside FirstChar…LastChar takes a non-zero
    /// `/MissingWidth` (ISO 32000-2 Table 109) while the fit factor k < 1, and gs scales that
    /// width. D7: a shown code with a listed non-zero width advances by it at k < 0 (ISO 32000-2
    /// §9.4.4), and gs reverses the advance.
    fn fit_notes<'g>(&mut self, font: &Arc<Font>, glyphs: impl IntoIterator<Item = &'g Glyph>) {
        let outside_due = !self.said.contains(MISSING_WIDTH_FIT);
        let listed_due = !self.said.contains(NEGATIVE_FIT);
        if !(outside_due || listed_due) {
            return;
        }
        let Some(k) = self.fonts.program(font).ok().and_then(|p| p.fit) else {
            return;
        };
        let (mut outside, mut listed) = (false, false);
        for g in glyphs {
            outside |= font.missing_width(g.code).is_some_and(|w| w != 0.0);
            listed |= font.listed_width(g.code).is_some_and(|w| w != 0.0);
        }
        if outside_due && outside && k < 1.0 {
            self.by_standard(MISSING_WIDTH_FIT);
        }
        if listed_due && listed && k < 0.0 {
            self.by_standard(NEGATIVE_FIT);
        }
    }

    /// The font program is ready: class 2 warnings — once per font (R5). `Ok(false)` — the refusal
    /// is recorded, the glyphs of the font are not drawn. An embedded program read as not embedded
    /// (brief S1-168, D1) gives a `pdf.gs_repair` note instead of the class 2 one; the render takes
    /// it into `repairs`.
    fn ready(&mut self, font: &Arc<Font>) -> Result<bool, Error> {
        let program = match self.fonts.program(font) {
            Ok(program) => program,
            Err(refusal) => {
                self.refuse(font, refusal)?;
                if let Some(left) = self.left.as_mut() {
                    left.2 = true;
                }
                return Ok(false);
            }
        };
        let key = Arc::as_ptr(font) as *const () as usize;
        if self.told.insert(key) {
            let name = self.fonts.base_font(font).unwrap_or_default();
            if let Some(fault) = program.unread {
                let file = program.substitute.unwrap_or_default();
                self.font_note_as(
                    crate::GS_REPAIR,
                    format!(
                        "font /{name}: embedded program not read ({fault}): read as not embedded, substituted with {file}"
                    ),
                );
            } else if program.how == Some(ifpdf_content::Substitute::Cjk) {
                // A non-embedded CID font (brief S1-41, R7): the class 'by decision'.
                self.font_note(format!(
                    "CID font /{name} is not embedded: {SUBSTITUTE_CJK}"
                ));
            } else if let Some(file) = program.substitute {
                // Outside the map (brief S1-41, R6): by the flags with width fitting, or a gs
                // alias.
                let how = match program.how {
                    Some(ifpdf_content::Substitute::Flags(_)) => crate::SUBSTITUTE_FLAGS,
                    Some(ifpdf_content::Substitute::Alias(_)) => crate::SUBSTITUTE_ALIAS,
                    _ => "",
                };
                let fit = program
                    .fit
                    .map_or(String::new(), |k| format!(", width fitting ×{k:.4}"));
                self.font_note(format!(
                    "font /{name} is not embedded: substituted with {file}{how}{fit} (class 2)"
                ));
            }
            if program.mismatch {
                self.font_note(format!(
                    "font program /{name} is not of the type of the descriptor key: by bytes (class 2)"
                ));
            }
            // D9 of brief S1-168: an embedded `/MMType1` program with Multiple Master data violates
            // ISO 32000-2 §9.6.2.3; gs reads it silently as an ordinary Type 1 program.
            if font.kind == FontKind::MMType1 && program.masters && program.unread.is_none() {
                let sign = match program.format {
                    ifpdf_font::Format::Cff => "CFF operator (12, 24)",
                    _ => "/Blend",
                };
                self.font_note_as(
                    GS_READING,
                    format!(
                        "font /{name}: /MMType1 program with Multiple Master data ({sign}): read as an ordinary Type 1 program (ISO 32000-2 §9.6.2.3)"
                    ),
                );
            }
        }
        Ok(true)
    }
}

/// The flag of the census of the font kind.
fn font_feature(font: &Font) -> Feature {
    match font.kind {
        // D9 of brief S1-168: an embedded `/MMType1` program is drawn as Type 1, as the census
        // counts it (D2).
        FontKind::Type1 | FontKind::MMType1 => Feature::TextType1,
        FontKind::TrueType => Feature::TextTrueType,
        FontKind::Type3 => Feature::TextType3,
        FontKind::Type0 => match font.cmap {
            Some(ifpdf_content::CMapKind::IdentityV) => Feature::TextType0Vertical,
            Some(ifpdf_content::CMapKind::Predefined(_)) => Feature::TextType0Predefined,
            Some(ifpdf_content::CMapKind::Stream) => Feature::TextType0Stream,
            _ => Feature::TextType0Identity,
        },
    }
}

/// The integer origin of §3: (c + 128) >> 8 on each axis, saturating into `i32`.
/// The glyph position with a pattern tile shift by an integer number of pixels (brief S1-49, part
/// 3, rule 3): the origin in 24.8 — by 256·shift, exactly.
/// The paint of a glyph path (modes 1, 2, 5, 6): a solid colour `T` or a shading pattern (brief
/// S1-73 P2, T1).
enum GlyphInk<'a, T> {
    Ink(T),
    Shading(Arc<ifpdf_content::PatternRef<'a>>),
}

impl<'a, T> GlyphInk<'a, T> {
    fn of(ink: Option<T>, shading: Option<Arc<ifpdf_content::PatternRef<'a>>>) -> Option<Self> {
        match (shading, ink) {
            (Some(pattern), _) => Some(GlyphInk::Shading(pattern)),
            (None, Some(ink)) => Some(GlyphInk::Ink(ink)),
            (None, None) => None,
        }
    }
}

fn shifted(gs: ifpdf_content::GlyphGs, offset: (i32, i32)) -> ifpdf_content::GlyphGs {
    ifpdf_content::GlyphGs {
        origin: [
            gs.origin[0].saturating_add(256 * i64::from(offset.0)),
            gs.origin[1].saturating_add(256 * i64::from(offset.1)),
        ],
        ..gs
    }
}

fn integral(origin: [i64; 2]) -> [i32; 2] {
    origin.map(|c| {
        let v = c.saturating_add(128) >> 8;
        v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
    })
}

/// A device path from 24.8 segments (the y axis down) with the shift `shift` (24.8): FreeType
/// contours are closed (§8).
pub(super) fn device_path(segments: &[Seg], shift: [i64; 2], path: &mut Path) {
    let px = |p: [i64; 2]| {
        (
            p[0].saturating_add(shift[0]) as f64 / 256.0,
            p[1].saturating_add(shift[1]) as f64 / 256.0,
        )
    };
    let mut open = false;
    for seg in segments {
        match *seg {
            Seg::Move(p) => {
                if open {
                    path.close();
                }
                let (x, y) = px(p);
                path.move_to(x, y);
                open = true;
            }
            Seg::Line(p) => {
                let (x, y) = px(p);
                path.line_to(x, y);
            }
            Seg::Cubic(a, b, c) => {
                let (a, b, c) = (px(a), px(b), px(c));
                path.curve_to(a.0, a.1, b.0, b.1, c.0, c.1);
            }
        }
    }
    if open {
        path.close();
    }
}

/// The flattening tolerance of an outline glyph (§8 item 6, §20.2): 0.001 · the smallest non-zero
/// modulus of the elements of Trm × CTM, no more than the flatness of the state; below 0.2 — 0, the
/// rasterizer clamp raises it to 0.2: the result max(0.2; min(0.001·m; φ)).
pub(super) fn char_flatness(show: [f32; 6], state: f64) -> f64 {
    let least = show[..4]
        .iter()
        .map(|v| f64::from(v.abs()))
        .filter(|v| *v != 0.0)
        .fold(f64::INFINITY, f64::min);
    let f = if least.is_finite() {
        0.001 * least
    } else {
        0.0
    };
    let f = f.min(state);
    if f < 0.2 { 0.0 } else { f }
}

/// The intersection of two regions.
fn meet(a: &Area, b: &Area) -> Area {
    match (a, b) {
        (Area::Rect(x), Area::Rect(y)) => Area::Rect(x.intersect(y)),
        (Area::Rect(r), Area::Runs(runs)) | (Area::Runs(runs), Area::Rect(r)) => {
            Area::Runs(runs.clip_rect(r))
        }
        (Area::Runs(x), Area::Runs(y)) => Area::Runs(x.intersect(y)),
    }
}

impl Device<'_> {
    /// Text showing (R8–R10). Invisible — nothing; Type 3 is drawn by its own region.
    pub(super) fn paint_text(
        &mut self,
        paint: &Paint<'_>,
        font: &Arc<Font>,
        glyphs: &[Glyph],
    ) -> Result<(), Error> {
        if !paint.visible {
            return Ok(());
        }
        if self.text.is_none() {
            // The text census gave nothing (guard): there is nothing to draw with.
            self.unexpected.insert(font_feature(font));
            return Ok(());
        }
        let render = paint.state.text.render;
        // Compositor: the text group `TK` is opened by the first drawing showing (§10).
        if self.composing() && !glyphs.is_empty() && !matches!(render, 3 | 7) {
            self.compose_text_show(paint.state, render)?;
        }
        if let Some(type3) = &font.type3 {
            if type3.substituted {
                // S1-263 P5-6: the show left out, its record born by `Device::paint_text`'s caller;
                // the standard requires `/FontBBox` and `/Encoding` (Table 110; brief S1-280 P1, S4).
                if let Some(text) = self.text.as_mut() {
                    let kind = forbidden_text(TYPE3_SUBSTITUTED, "Table 110");
                    text.font_note_as("pdf.content", kind.clone());
                    text.left.get_or_insert(("pdf.content", kind, true));
                }
                return Ok(());
            }
            // The glyph region goes right after the batch: its start is the last glyph.
            let offset = self.offset();
            if let (Some(text), Some(last)) = (self.text.as_mut(), glyphs.last()) {
                text.pending = Some(last.gs.map(|gs| shifted(gs, offset).origin));
            }
            return Ok(());
        }
        match render {
            3 | 7 => return Ok(()),
            1 | 2 | 5 | 6 => return self.paint_outlines(paint, font, glyphs, render),
            _ => {}
        }
        let ready = match self.text.as_mut() {
            Some(text) => text.ready(font)? && text.codes(font, glyphs).map(|()| true)?,
            None => false,
        };
        // A fill with a tiling pattern (brief S1-49, part 3, rule 1): the region is what an
        // ordinary glyph fill would paint; the tiles — as interpreter cells after the batch (under
        // the compositor — in the group of rule 2).
        let tiled = super::tiling_color(&paint.state.fill);
        // A fill with a shading pattern (brief S1-73 P2, T1): the region is what an ordinary glyph
        // fill would paint (the collection as for a tile), the shading paints it (the flag `op`).
        // In a `d1` glyph in the cache the region is a part of the glyph's shape (ISO 32000-2
        // 9.6.4, S1-263 P4-1): where the glyph collects it joins the union the shading paints at
        // the glyph's end.
        let shading = super::shading_fill_pattern(paint.state);
        if let Some(pattern) = shading {
            if !ready {
                return Ok(());
            }
            let collect = self.in_cached_glyph() && self.glyph_collecting();
            // The layout frame `R` of the fill `Tr` 0, 4 — of the glyph (gs measurement,
            // `measurements.md`, 'P2, step 1').
            for glyph in glyphs {
                self.tiling_collect_begin();
                let result = self.fill_glyphs(paint, font, std::slice::from_ref(glyph));
                let taken = self.tiling_collect_take();
                let runs = result.and(taken)?;
                if collect {
                    self.collect_shaded(runs, paint.state)?;
                } else {
                    crate::shading::pattern_area(self, runs, paint.state, &pattern, false)?;
                }
            }
            return Ok(());
        }
        if !ready {
            if tiled {
                self.tiling_collect_begin();
                return self.tiling_collect_end(super::fill_pattern(paint.state), paint.state);
            }
            return Ok(());
        }
        if tiled {
            self.tiling_collect_begin();
            let result = self.fill_glyphs(paint, font, glyphs);
            let region = self.tiling_collect_take();
            let region = result.and(region)?;
            let pattern = super::fill_pattern(paint.state);
            // `Tr` 2, 6, the fill of the batch separately from the stroke (T3): touched the
            // tiling-pattern stroke of the previous glyphs of the showing — into the discrepancy
            // count.
            self.fill_meets_tiled_stroke(&region, Some(pattern));
            // Under transparency the group a late stroke may follow (brief S1-85, R1, R3): a
            // frame holding both parts, the fill's area grown by a bound of the pen.
            if self.composing() && super::compose::fill_stroke_grouped(paint.state) {
                let rect = super::compose::rect_of(&region);
                let frame = if rect.is_empty() {
                    ifpdf_blend::Rect::new(0, 0, self.width, self.height)
                } else {
                    let reach = pen_reach(paint.state, glyphs, self.gs_mode());
                    super::compose::grown(&rect, reach, self.width, self.height)
                };
                let frame = self.tile_cut(frame);
                self.fs_next = Some(super::compose::FsSpec::of_show(paint.state, frame));
            }
            self.tiling_region(false, pattern, region, paint.state);
            self.fs_next = None;
            return Ok(());
        }
        if !self.color(paint.state)? {
            return Ok(());
        }
        self.fill_glyphs(paint, font, glyphs)
    }

    /// S1-276 D1, D3 (row 7): whether the window culls the show of `glyphs` in `paint` (called by
    /// [`Device::cull`] past its guards). The glyph loads the drawing makes first are made here,
    /// in its order and number ([`Fonts::cid_code`] of a Type 0 font's codes, then one load per
    /// glyph with a position, the call the drawing makes: [`Fonts::glyph`] for modes 0 and 4,
    /// [`Fonts::charpath`] where they are drawn as outlines and for modes 1, 2, 5, 6). A glyph's
    /// box comes from its load: a bitmap's box (2 pixels each way), the outline's control points
    /// ([`ifpdf_raster::reach_rows`]), a stroked mode's widened by its pen's reach
    /// ([`Device::glyph_stroke_box`]); never a font's box or an em. A show whose every glyph
    /// misses H, or whose boxes' union cut by its clip's box ([`Device::area`], the call the
    /// drawing makes) misses it, is culled: it keeps the converter's event, the §5.4 mark, the
    /// compositor's glyph count and [`super::ImageCut::cut`]. Otherwise the loads go to the
    /// drawing ([`Text`]'s `loads`), a glyph whose box misses H left out (not rasterised, the cut
    /// set).
    ///
    /// Not culled, no load made: a Type 3 font, modes 3 and 7, a pattern colour, the first
    /// predicate of [`Device::whole_path_readers`] or [`Device::whole_glyph_readers`], overprint
    /// whose `op_seen` hangs on the draw ([`Device::cull_overprint`]), a stroked mode under the
    /// compositor (its glyph count and groups follow the drawing's branch) or past the page's
    /// first §5.4 writer, a font program refused, a CID code refused, and a font whose loads
    /// already left something a later load reads ([`Fonts::loads_remembered`]: a load the drawing
    /// would not make, its colour drawing nothing, must not move it). A show with a refused load
    /// or a glyph without a known box is drawn.
    pub(super) fn cull_show(
        &mut self,
        paint: &Paint<'_>,
        font: &Arc<Font>,
        glyphs: &[Glyph],
    ) -> Result<bool, Error> {
        let state = paint.state;
        let render = state.text.render;
        let stroked = matches!(render, 1 | 2 | 5 | 6);
        let filled = matches!(render, 0 | 2 | 4 | 6);
        let pattern = |color: &ifpdf_content::Color<'_>| {
            matches!(&*color.space, ifpdf_content::ColorSpace::Pattern { .. })
        };
        if font.type3.is_some()
            || matches!(render, 3 | 7)
            || glyphs.is_empty()
            || (filled && pattern(&state.fill))
            || (stroked && pattern(&state.stroke))
            || (stroked && (self.composing() || !self.strokes.unwritten()))
            || self.whole_path_readers(state, stroked).0
            || self.whole_glyph_readers(state)
            || self.cull_overprint(state, stroked, None).is_none()
        {
            return Ok(false);
        }
        let outline = self.no_glyph_cache
            || self
                .compose
                .as_ref()
                .is_some_and(|compose| compose.glyph_outline());
        let gs_mode = self.gs_mode();
        let Some(text) = self.text.as_mut() else {
            return Ok(false);
        };
        if text.fonts.loads_remembered() || text.fonts.program(font).is_err() {
            return Ok(false);
        }
        if font.kind == FontKind::Type0 {
            for glyph in glyphs {
                if text
                    .fonts
                    .cid_code(font, glyph.code, glyph.raw, glyph.len)
                    .is_err()
                {
                    return Ok(false);
                }
            }
        }
        let pen = glyphs
            .iter()
            .find_map(|g| g.gs)
            .map(|g| text_pen(state, g.matrix, gs_mode));
        let mut loads = std::collections::VecDeque::new();
        let mut boxes = Vec::new();
        for glyph in glyphs {
            // A glyph without a position is loaded by no drawing (R7).
            let Some(gs) = glyph.gs else {
                continue;
            };
            let [ox, oy] = integral(gs.origin);
            let outline_box = |segments: &[Seg], shift: [i64; 2]| {
                if segments.is_empty() {
                    return GlyphBox::Empty;
                }
                let mut path = Path::new(DEVICE);
                device_path(segments, shift, &mut path);
                let drawn = match (stroked, pen) {
                    (true, Some((matrix, pen))) => {
                        Device::glyph_stroke_box(&path.with_pen(matrix), state, &pen)
                    }
                    (true, None) => None,
                    (false, _) => match (
                        ifpdf_raster::reach_rows(&path, 0.0),
                        ifpdf_raster::reach_cols(&path, 0.0),
                    ) {
                        (Some((y0, y1)), Some((x0, x1))) => Some(PixelRect { x0, y0, x1, y1 }),
                        _ => None,
                    },
                };
                drawn.map_or(GlyphBox::Unknown, GlyphBox::At)
            };
            let (load, drawn) = if stroked || outline {
                let origin = if stroked {
                    gs.origin
                } else {
                    [i64::from(ox) * 256, i64::from(oy) * 256]
                };
                let answer = text
                    .fonts
                    .charpath(font, glyph.code, gs.matrix, text.res, origin);
                let drawn = match &answer {
                    Ok(segments) => outline_box(segments, [0, 0]),
                    Err(_) => GlyphBox::Unknown,
                };
                (Load::Path(answer), drawn)
            } else {
                let answer = text.fonts.glyph(font, glyph.code, gs.matrix, text.res);
                let drawn = match &answer {
                    Ok(GlyphImage::Empty) => GlyphBox::Empty,
                    Ok(GlyphImage::Bitmap(b)) => {
                        // As the drawing places it (§7.1, the quirk of §7.3).
                        let quirk = |n: i64| if !b.cached && n <= -1 { n + 1 } else { n };
                        let left = quirk(i64::from(ox) + i64::from(b.x));
                        let top = quirk(i64::from(oy) + i64::from(b.y));
                        match (i32::try_from(left), i32::try_from(top)) {
                            _ if b.width == 0 || b.rows == 0 => GlyphBox::Empty,
                            (Ok(left), Ok(top)) => GlyphBox::At(PixelRect {
                                x0: left.saturating_sub(2),
                                y0: top.saturating_sub(2),
                                x1: left.saturating_add_unsigned(b.width).saturating_add(2),
                                y1: top.saturating_add_unsigned(b.rows).saturating_add(2),
                            }),
                            _ => GlyphBox::Empty,
                        }
                    }
                    Ok(GlyphImage::Outline(segments)) => {
                        outline_box(segments, [i64::from(ox) * 256, i64::from(oy) * 256])
                    }
                    Err(_) => GlyphBox::Unknown,
                };
                (Load::Image(answer), drawn)
            };
            loads.push_back(load);
            boxes.push(drawn);
        }
        let mut union: Option<PixelRect> = None;
        let mut unknown = false;
        let mut outs = Vec::with_capacity(boxes.len());
        for drawn in &boxes {
            outs.push(match drawn {
                GlyphBox::Empty => false,
                GlyphBox::Unknown => {
                    unknown = true;
                    false
                }
                GlyphBox::At(rect) => {
                    let out = self.image_cut.misses(rect);
                    if !out {
                        union = Some(union.map_or(*rect, |u| union_rect(&u, rect)));
                    }
                    out
                }
            });
        }
        let culled = !unknown
            && match union {
                None => true,
                Some(drawn) => {
                    let clip = self.area(&state.clip)?.outer();
                    self.image_cut.misses(&drawn.intersect(&clip))
                }
            };
        if culled {
            if let Some(converter) = self.converter.as_mut() {
                converter.event();
                converter.set_kind(Some(ifpdf_color::Kind::Text));
                converter.set_black_point(state.black_point);
            }
            self.strokes.mark(&paint.kind);
            if let Some(compose) = self.compose.as_mut() {
                compose.next_glyphs(boxes.len() as u64);
            }
            self.image_cut.cut = true;
            return Ok(true);
        }
        if outs.iter().any(|out| *out) {
            self.image_cut.cut = true;
        }
        if let Some(text) = self.text.as_mut() {
            text.loads = loads.into_iter().zip(outs).collect();
        }
        Ok(false)
    }

    /// The glyphs of the batch by fill (modes 0 and 4) — in the clip of the state.
    fn fill_glyphs(
        &mut self,
        paint: &Paint<'_>,
        font: &Arc<Font>,
        glyphs: &[Glyph],
    ) -> Result<(), Error> {
        let area = self.area(&paint.state.clip)?;
        let area = self.glyph_cut(area);
        if area.is_empty() {
            return Ok(());
        }
        // S1-233 P3: the window's cut (T1), a served call's record of the paint (T2).
        let mut show = self.show_cut(paint.state, glyphs);
        if self.show_served(paint.state, &show) {
            return Ok(());
        }
        for glyph in glyphs {
            let Some(gs) = glyph.gs else {
                // The position is unknown (no width): the glyph is not placed (R7).
                if let Some(text) = self.text.as_mut() {
                    text.no_width(font)?;
                }
                continue;
            };
            let outcome = self.fill_glyph(font, glyph.code, gs, paint.state, (&area, &mut show));
            match outcome {
                Ok(()) => {}
                Err(Fail::Refusal(refusal)) => {
                    if let Some(text) = self.text.as_mut() {
                        text.refuse(font, refusal)?;
                    }
                }
                Err(Fail::Error(error)) => return Err(error),
            }
        }
        self.show_kept(show);
        Ok(())
    }

    /// Mode 0 and the fill of mode 4: a bitmap at an integer origin (§7) or an outline of §8 with
    /// the 'centre' fill.
    fn fill_glyph(
        &mut self,
        font: &Arc<Font>,
        code: u32,
        gs: ifpdf_content::GlyphGs,
        state: &GState<'_>,
        (area, show): (&Area, &mut super::shows::ShowCut),
    ) -> Result<(), Fail> {
        let gs = shifted(gs, self.offset());
        show.glyph_at(integral(gs.origin));
        let Some(text) = self.text.as_mut() else {
            return Ok(());
        };
        // Compositor (measurement S1-20, step 5b, rule T1): a glyph is an outline at an integer
        // origin with the 'centre' fill, without the cache bitmap — only on the CMYK page buffer
        // of the separation class (S1-120 D1). The CMYK composite class
        // (`Options::glyph_bitmap_in_compositor`) and the buffer of an RGB or gray device —
        // always a bitmap, as without a compositor ([`Compose::glyph_outline`], S1-71 P2a).
        if let Some(compose) = self.compose.as_mut() {
            compose.next_glyph();
        }
        // S1-123 D2: with `Keys::no_glyph_cache` (`-dNOCACHE`) the same outline fill on every
        // buffer, with and without the compositor (gs 10.08 measured).
        // S1-276 D3 (row 7): the cull's load in place of the first one; a glyph left out is not
        // rasterised.
        let handed = text.loads.pop_front();
        let out = handed.as_ref().is_some_and(|(_, out)| *out);
        if self.no_glyph_cache
            || self
                .compose
                .as_ref()
                .is_some_and(|compose| compose.glyph_outline())
        {
            let [ox, oy] = integral(gs.origin);
            let origin = [i64::from(ox) * 256, i64::from(oy) * 256];
            let segments = match handed {
                Some((Load::Path(answer), _)) => answer?,
                _ => text
                    .fonts
                    .charpath(font, code, gs.matrix, text.res, origin)?,
            };
            if out {
                return Ok(());
            }
            let mut path = Path::new(DEVICE);
            device_path(&segments, [0, 0], &mut path);
            let flatness = char_flatness(gs.matrix, state.flatness);
            return self
                .show_outline(&path, flatness, area, state, show)
                .map_err(Fail::Error);
        }
        let image = match handed {
            Some((Load::Image(answer), _)) => answer?,
            _ => text.fonts.glyph(font, code, gs.matrix, text.res)?,
        };
        if out {
            return Ok(());
        }
        let [ox, oy] = integral(gs.origin);
        match image {
            GlyphImage::Empty => Ok(()),
            GlyphImage::Bitmap(b) => {
                // §7.1; an uncached one — a quirk of §7.3: the edge n ≤ −1 is shifted by +1.
                let quirk = |n: i64| if !b.cached && n <= -1 { n + 1 } else { n };
                let left = quirk(i64::from(ox) + i64::from(b.x));
                let top = quirk(i64::from(oy) + i64::from(b.y));
                let (Ok(left), Ok(top)) = (i32::try_from(left), i32::try_from(top)) else {
                    return Ok(());
                };
                if b.width == 0 || b.rows == 0 {
                    return Ok(());
                }
                let drawn = (
                    (top, top.saturating_add_unsigned(b.rows)),
                    (left, left.saturating_add_unsigned(b.width)),
                );
                let runs = || Runs::from_bitmap(left, top, b.width, b.rows, b.pitch, &b.bits);
                self.show_bitmap(drawn, runs, area, state, show)
                    .map_err(Fail::Error)
            }
            GlyphImage::Outline(segments) => {
                let shift = [i64::from(ox) * 256, i64::from(oy) * 256];
                let mut path = Path::new(DEVICE);
                device_path(&segments, shift, &mut path);
                let flatness = char_flatness(gs.matrix, state.flatness);
                self.show_outline(&path, flatness, area, state, show)
                    .map_err(Fail::Error)
            }
        }
    }

    /// A glyph path at the exact origin (§11.1) — a device path; `None` — the font refusal is
    /// recorded.
    fn outline_path(&mut self, font: &Arc<Font>, glyph: &Glyph) -> Result<Option<Path>, Error> {
        let offset = self.offset();
        let Some(text) = self.text.as_mut() else {
            return Ok(None);
        };
        let Some(gs) = glyph.gs else {
            // The position is unknown (no width): the glyph is not placed (R7).
            text.no_width(font)?;
            return Ok(None);
        };
        let gs = shifted(gs, offset);
        // S1-276 D3 (row 7): the cull's load in place of the first one; a glyph left out is not
        // rasterised.
        let (answer, out) = match text.loads.pop_front() {
            Some((Load::Path(answer), out)) => (answer, out),
            _ => (
                text.fonts
                    .charpath(font, glyph.code, gs.matrix, text.res, gs.origin),
                false,
            ),
        };
        match answer {
            Ok(_) if out => Ok(None),
            Ok(segments) => {
                let mut path = Path::new(DEVICE);
                device_path(&segments, [0, 0], &mut path);
                Ok(Some(path))
            }
            Err(refusal) => {
                text.refuse(font, refusal)?;
                Ok(None)
            }
        }
    }

    /// Modes 1, 2, 5, 6 (`research/25` §11.1; ISO 32000-1 §9.3.6; brief S1-18, step 5): the glyph
    /// path at the exact origin — an 'any part' fill with the fill colour (2, 6) and a stroke by
    /// the S1-24 stroker with the stroke colour. The clip of 5 and 6 — at `ET`, as for 4 and 7.
    ///
    /// The order is per glyph: fill, then stroke (§9.3.6: 'filling and stroking them one at a time
    /// … rather than first filling and then stroking them all at once'). gs fills the whole line,
    /// then strokes it (measurement of step 5, `measurements.md`): with equal colours the order is
    /// not visible; with different ones and an overlap of the glyph fill with the stroke of the
    /// previous ones — a discrepancy, with a count. The gs mode — the gs order. Under the
    /// compositor — [`Device::compose_outlines`].
    ///
    /// A stroke with a tiling pattern (brief S1-73 P2, T1, T3): the stroke area of the batch — into
    /// the queue before the tiles, exactly one per drawing, an empty one too: after it the
    /// interpreter hands over the stroke cell.
    fn paint_outlines(
        &mut self,
        paint: &Paint<'_>,
        font: &Arc<Font>,
        glyphs: &[Glyph],
        render: u8,
    ) -> Result<(), Error> {
        let state = paint.state;
        let region = self.outlines(paint, font, glyphs, render)?;
        if super::tiling_color(&state.stroke) {
            let id = state.stroke.pattern.as_ref().and_then(|p| p.id);
            self.tiling_region(true, id, region, state);
        }
        Ok(())
    }

    /// Drawing in modes 1, 2, 5, 6 ([`Device::paint_outlines`]); the result — the stroke area by a
    /// tiling pattern (without it — empty).
    fn outlines(
        &mut self,
        paint: &Paint<'_>,
        font: &Arc<Font>,
        glyphs: &[Glyph],
        render: u8,
    ) -> Result<Runs, Error> {
        let state = paint.state;
        let ready = match self.text.as_mut() {
            Some(text) => text.ready(font)? && text.codes(font, glyphs).map(|()| true)?,
            None => false,
        };
        if !ready || glyphs.is_empty() {
            return Ok(Runs::default());
        }
        let opm1 = |device: &Self| device.converter.as_ref().is_some_and(|c| c.opm1());
        // The shading pattern of the fill and stroke (brief S1-73 P2, T1): the region is what a
        // solid colour would mark, past the colour conversion; under the compositor — as an
        // object (T4). In a `d1` glyph in the cache the text's fill and stroke are parts of the
        // glyph's shape painted with the show's fill, the stroke colour unused (ISO 32000-2 9.6.4,
        // 8.6.8; S1-263 P4-1, P4-4): a shading pattern of the show's fill paints them as its
        // region ([`Device::shaded_glyph_outlines`]), a solid one in its ink.
        let aside = self.in_cached_glyph();
        if aside && let Some(pattern) = super::shading_fill_pattern(state) {
            return self.shaded_glyph_outlines(font, glyphs, render, state, &pattern);
        }
        let fill_shading = (matches!(render, 2 | 6) && !aside)
            .then(|| super::shading_fill_pattern(state))
            .flatten();
        let stroke_shading = (!aside)
            .then(|| super::stroke::shading_pattern(state))
            .flatten();
        // A stroke with a tiling pattern (T1): the region is what a solid colour would mark, it is
        // painted by the tiles of the interpreter cell after drawing. A `d1` glyph — aside (guard).
        let stroke_tiled = !aside && super::tiling_color(&state.stroke);
        let fill = if matches!(render, 2 | 6) && fill_shading.is_none() && self.color(state)? {
            Some((self.ink.clone(), self.mask.clone()))
        } else {
            None
        };
        let fill_opm1 = opm1(self);
        let stroke = match stroke_shading {
            Some(_) => None,
            None if stroke_tiled => None,
            None if aside => {
                if fill.is_some() || self.color(state)? {
                    Some((self.ink.clone(), self.mask.clone(), true))
                } else {
                    None
                }
            }
            None => self
                .text_stroke_color(state)?
                .map(|painted| (self.ink.clone(), self.mask.clone(), painted)),
        };
        let stroke_opm1 = opm1(self);
        if fill.is_none()
            && stroke.is_none()
            && fill_shading.is_none()
            && stroke_shading.is_none()
            && !stroke_tiled
        {
            return Ok(Runs::default());
        }
        let area = self.area(&state.clip)?;
        let area = self.glyph_cut(area);
        let Some(show) = glyphs.iter().find_map(|g| g.gs).map(|g| g.matrix) else {
            for glyph in glyphs {
                self.outline_path(font, glyph)?;
            }
            return Ok(Runs::default());
        };
        let (pen_matrix, pen) = text_pen(state, show, self.gs_mode());
        if self.composing() && self.glyph_collecting() {
            // In a Type 3 glyph with a cache (`d1`) text is part of the glyph: the cache is a mask
            // without transparency, painted with the colour of the outer text (diff review of step
            // 5g, item 3; as a path in a glyph, [`Device::compose_path`]). The fill and stroke of
            // glyph paths — into the union of the glyph; a stroke without a fill too (ISO 32000-2
            // 9.6.4: the union of the glyph's strokes; S1-263 P4-4).
            for glyph in glyphs {
                let Some(path) = self.outline_path(font, glyph)? else {
                    continue;
                };
                if let Some(ink) = &fill {
                    self.fill_outline(&path, ink, &area, state)?;
                }
                if matches!(stroke, Some((_, _, true))) {
                    let raster = path.with_pen(pen_matrix);
                    let runs = self.glyph_stroke_area(&raster, state, &pen, false)?;
                    self.compose_marks(runs, state)?;
                }
            }
            return Ok(Runs::default());
        }
        if self.composing() {
            // A stroke with a tiling pattern (T4): the fill of modes 2, 6 — as an object, the
            // stroke — by the area of the showing (the batch) and a group of tiles with `CA`, as
            // for a path stroke. The layout frame `R` of a shading pattern — of the showing, as
            // outside the compositor (a stroke; a fill of modes 2, 6); in the gs mode a showing is
            // one object.
            let laid = !self.gs_mode();
            let fill_layout = match &fill_shading {
                Some(_) if laid => Some(self.show_layout(font, glyphs, &area, state, None)?),
                _ => None,
            };
            let stroke_layout = match &stroke_shading {
                Some(_) if laid => {
                    Some(self.show_layout(font, glyphs, &area, state, Some((pen_matrix, &pen)))?)
                }
                _ => None,
            };
            let outlines = Outlines {
                fill: fill.map(|(ink, _)| (ink, fill_opm1)),
                stroke: stroke.map(|(ink, _, painted)| (ink, painted, stroke_opm1)),
                fill_shading: fill_shading.map(|p| (p, fill_layout)),
                stroke_shading: stroke_shading.map(|p| (p, stroke_layout)),
                both: matches!(render, 2 | 6),
                pen_matrix,
                pen,
            };
            if !stroke_tiled {
                self.compose_outlines(font, glyphs, &outlines, &area, state)?;
                return Ok(Runs::default());
            }
            // `Tr` 2, 6 under transparency (brief S1-85, R1–R4): one implicit group per paint
            // (a glyph by the standard, the show in gs mode: the interpreter's batches) holds
            // the fill and the stroke's area; it stays open until the stroke's cell.
            if outlines.both && super::compose::fill_stroke_grouped(state) {
                let (runs, _) = self.tiled_stroke_region(font, glyphs, state, pen_matrix, &pen)?;
                self.fs_want = Some(runs.clone());
                let painted = if outlines.fill.is_some() || outlines.fill_shading.is_some() {
                    self.compose_outlines(font, glyphs, &outlines, &area, state)
                } else {
                    Ok(())
                };
                let want = self.fs_want.take();
                painted?;
                if let Some(want) = want {
                    let rect = super::compose::rect_of(&want);
                    let spec = super::compose::FsSpec::of(state, rect, rect);
                    if let Some(group) = self.fill_stroke_open(&spec, Some(&[&want]))? {
                        self.fs_push(group, false, true);
                    }
                }
                return Ok(runs);
            }
            if outlines.fill.is_some() || outlines.fill_shading.is_some() {
                self.compose_outlines(font, glyphs, &outlines, &area, state)?;
            }
            let (runs, _) = self.tiled_stroke_region(font, glyphs, state, pen_matrix, &pen)?;
            return Ok(runs);
        }
        // Equal colours (or a stroke without painting) — the order is not visible; a shading
        // pattern in a fill and a stroke — different colourants (brief S1-73 P2, T2).
        let has_fill = fill.is_some() || fill_shading.is_some();
        let has_stroke = matches!(stroke, Some((_, _, true))) || stroke_shading.is_some();
        let same = match (&fill, &stroke) {
            _ if fill_shading.is_some() || stroke_shading.is_some() => !(has_fill && has_stroke),
            (Some((fi, fm)), Some((si, sm, true))) => {
                fm == sm
                    && fm
                        .iter()
                        .enumerate()
                        .all(|(k, on)| !on || fi.values.get(k) == si.values.get(k))
            }
            _ => true,
        };
        let fill = GlyphInk::of(fill, fill_shading);
        let stroke = GlyphInk::of(stroke.map(|(i, m, p)| ((i, m), p)), stroke_shading);
        // A stroke with a shading pattern: the shading layout (`R`, §3.2) in gs — by the stroke
        // area of the whole showing (measurement `measurements.md`, 'P2, step 1'). Without a fill —
        // one region; with a fill (modes 2, 6) — painting per glyph (T2) with the `R` of the
        // showing. A fill with a shading pattern in modes 2, 6: the gs `R` — by the fill area of
        // the whole showing (the showing path is filled as a whole; the same measurement).
        let mut fill_layout = None;
        if let Some(GlyphInk::Shading(_)) = &fill {
            let mut layout: Option<PixelRect> = None;
            for glyph in glyphs {
                if let Some(path) = self.outline_path(font, glyph)? {
                    let runs =
                        self.outline_runs(&path, &area, state, ifpdf_raster::Variant::Opaque)?;
                    if let Some(b) = runs.bounds() {
                        layout = Some(layout.map_or(b, |r| union_rect(&r, &b)));
                    }
                }
            }
            fill_layout = Some(layout.unwrap_or(PixelRect {
                x0: 0,
                y0: 0,
                x1: 0,
                y1: 0,
            }));
        }
        let mut stroke_layout = None;
        if let Some(GlyphInk::Shading(pattern)) = &stroke {
            let mut parts = Vec::new();
            let mut layout: Option<PixelRect> = None;
            for glyph in glyphs {
                if let Some(path) = self.outline_path(font, glyph)? {
                    self.far |= path.beyond_fixed();
                    let raster = path.with_pen(pen_matrix);
                    let runs = self.glyph_stroke_region(&raster, state, &pen)?;
                    if let Some(b) = runs.bounds() {
                        layout = Some(layout.map_or(b, |r| union_rect(&r, &b)));
                    }
                    if fill.is_none() {
                        parts.push(runs);
                    }
                }
            }
            if fill.is_none() {
                let runs = self.union_counted(&parts)?;
                crate::shading::pattern_area(self, runs, state, pattern, true)?;
                return Ok(Runs::default());
            }
            // A stroke marks nothing — empty areas, no frame needed.
            stroke_layout = Some(layout.unwrap_or(PixelRect {
                x0: 0,
                y0: 0,
                x1: 0,
                y1: 0,
            }));
        }
        if stroke_tiled {
            // The fill of the batch, then the area of its stroke — tiles after drawing: by the
            // standard the batch is a glyph (T3), in the gs mode — a showing (the gs order). A fill
            // that touched the stroke of the previous glyphs of the showing — into the discrepancy
            // count, as for a solid colour (T2).
            for glyph in glyphs {
                if let (Some(ink), Some(path)) = (&fill, self.outline_path(font, glyph)?) {
                    let runs = self.glyph_fill(&path, ink, fill_layout, &area, state)?;
                    self.fill_meets_tiled_stroke(&runs, None);
                }
            }
            let (runs, stroked) =
                self.tiled_stroke_region(font, glyphs, state, pen_matrix, &pen)?;
            self.tiled_stroke_done(stroked, state.stroke.pattern.as_ref().and_then(|p| p.id));
            return Ok(runs);
        }
        if self.gs_mode() && !same {
            // The gs order: the whole line by fill, then by stroke.
            for glyph in glyphs {
                if let (Some(ink), Some(path)) = (&fill, self.outline_path(font, glyph)?) {
                    self.glyph_fill(&path, ink, fill_layout, &area, state)?;
                }
            }
            for glyph in glyphs {
                if let (Some(ink), Some(path)) = (&stroke, self.outline_path(font, glyph)?) {
                    self.glyph_stroke(path, pen_matrix, &pen, ink, stroke_layout, state)?;
                }
            }
            return Ok(Runs::default());
        }
        // The frame of what the strokes of the previous glyphs of the line painted: a fill that
        // touched it with different colours would not have overlapped the stroke in gs (an upper
        // estimate).
        let mut stroked: Option<PixelRect> = None;
        for glyph in glyphs {
            let Some(path) = self.outline_path(font, glyph)? else {
                continue;
            };
            if let Some(ink) = &fill {
                let runs = self.glyph_fill(&path, ink, fill_layout, &area, state)?;
                if !same
                    && let (Some(drawn), Some(before)) = (runs.bounds(), stroked)
                    && !drawn.intersect(&before).is_empty()
                {
                    self.count_text_differs();
                }
            }
            if let Some(ink) = &stroke
                && let Some(b) =
                    self.glyph_stroke(path, pen_matrix, &pen, ink, stroke_layout, state)?
            {
                stroked = Some(match stroked {
                    Some(r) => union_rect(&r, &b),
                    None => b,
                });
            }
        }
        Ok(Runs::default())
    }

    /// Modes 1, 2, 5, 6 in a `d1` glyph in the cache whose show paints with the shading pattern
    /// `pattern` (ISO 32000-2 9.6.4, 8.6.8; S1-263 P4-1): each glyph's fill (2, 6) and stroke
    /// areas are parts of the glyph's shape; where the glyph collects they join its union,
    /// otherwise the shading paints them as its region, with the show's fill.
    fn shaded_glyph_outlines(
        &mut self,
        font: &Arc<Font>,
        glyphs: &[Glyph],
        render: u8,
        state: &GState<'_>,
        pattern: &ifpdf_content::PatternRef<'_>,
    ) -> Result<Runs, Error> {
        let area = self.area(&state.clip)?;
        let area = self.glyph_cut(area);
        let Some(show) = glyphs.iter().find_map(|g| g.gs).map(|g| g.matrix) else {
            for glyph in glyphs {
                self.outline_path(font, glyph)?;
            }
            return Ok(Runs::default());
        };
        let (pen_matrix, pen) = text_pen(state, show, self.gs_mode());
        let composing = self.composing();
        let collect = composing && self.glyph_collecting();
        for glyph in glyphs {
            let Some(path) = self.outline_path(font, glyph)? else {
                continue;
            };
            let mut parts = Vec::new();
            if matches!(render, 2 | 6) {
                parts.push(self.outline_runs(
                    &path,
                    &area,
                    state,
                    ifpdf_raster::Variant::Opaque,
                )?);
            }
            self.far |= path.beyond_fixed();
            let raster = path.with_pen(pen_matrix);
            parts.push(if composing {
                self.glyph_stroke_area(&raster, state, &pen, false)?
            } else {
                self.glyph_stroke_region(&raster, state, &pen)?
            });
            let runs = self.union_counted(&parts)?;
            if collect {
                self.collect_shaded(runs, state)?;
            } else {
                crate::shading::pattern_area(self, runs, state, pattern, false)?;
            }
        }
        Ok(Runs::default())
    }

    /// The stroke area of a batch with a tiling pattern — the one a solid colour would mark (as for
    /// a path stroke with a pattern, `Pass::Shading`), and its frame.
    fn tiled_stroke_region(
        &mut self,
        font: &Arc<Font>,
        glyphs: &[Glyph],
        state: &GState<'_>,
        pen_matrix: [f32; 6],
        pen: &super::stroke::Pen,
    ) -> Result<(Runs, Option<PixelRect>), Error> {
        let mut parts = Vec::new();
        let mut frame: Option<PixelRect> = None;
        for glyph in glyphs {
            let Some(path) = self.outline_path(font, glyph)? else {
                continue;
            };
            self.far |= path.beyond_fixed();
            let raster = path.with_pen(pen_matrix);
            let runs = self.glyph_stroke_region(&raster, state, pen)?;
            if let Some(b) = runs.bounds() {
                frame = Some(frame.map_or(b, |r| union_rect(&r, &b)));
            }
            parts.push(runs);
        }
        Ok((self.union_counted(&parts)?, frame))
    }

    /// A batch stroke with a tiling pattern by the standard outside the compositor: its frame —
    /// added to the frame of the strokes of the previous glyphs of the showing
    /// ([`Device::fill_meets_tiled_stroke`]).
    fn tiled_stroke_done(
        &mut self,
        stroked: Option<PixelRect>,
        pattern: Option<ifpdf_model::ObjId>,
    ) {
        if self.gs_mode() || self.composing() {
            return;
        }
        let depth = self.tilings_depth();
        let before = self
            .text_stroked
            .filter(|(d, ..)| *d == depth)
            .map(|(_, r, _)| r);
        if let Some(b) = stroked {
            let rect = before.map_or(b, |r| union_rect(&r, &b));
            self.text_stroked = Some((depth, rect, pattern));
        }
    }

    /// The fill of the glyph `runs` touched the tiling-pattern stroke of the previous glyphs of the
    /// showing (by the standard — per glyph; gs — the whole line by fill, then by stroke, §9.3.6):
    /// into the discrepancy count, as for a solid colour. `fill` — the tiling pattern of the fill
    /// (`Some`), the same as of the stroke — the order is not visible.
    fn fill_meets_tiled_stroke(&mut self, runs: &Runs, fill: Option<Option<ifpdf_model::ObjId>>) {
        let Some((depth, before, stroke)) = self.text_stroked else {
            return;
        };
        if depth != self.tilings_depth() || fill == Some(stroke) {
            return;
        }
        if let Some(drawn) = runs.bounds()
            && !drawn.intersect(&before).is_empty()
        {
            self.count_text_differs();
        }
    }

    /// The fill of a glyph path (modes 2 and 6) with the paint `ink`: a solid colour —
    /// [`Device::fill_outline`], a shading pattern — the same area, painted by the shading (the
    /// flag `op`; brief S1-73 P2, T1) with the layout frame `layout` (`R` of the showing); the
    /// result — the painted set.
    fn glyph_fill(
        &mut self,
        path: &Path,
        ink: &GlyphInk<'_, (ifpdf_color::Ink, Vec<bool>)>,
        layout: Option<PixelRect>,
        area: &Area,
        state: &GState<'_>,
    ) -> Result<Runs, Error> {
        match ink {
            GlyphInk::Ink(ink) => self.fill_outline(path, ink, area, state),
            GlyphInk::Shading(pattern) => {
                let runs = self.outline_runs(path, area, state, ifpdf_raster::Variant::Opaque)?;
                let part = runs.clone();
                match layout {
                    Some(layout) => crate::shading::pattern_area_laid(
                        self, part, state, pattern, false, layout,
                    )?,
                    None => crate::shading::pattern_area(self, part, state, pattern, false)?,
                }
                Ok(runs)
            }
        }
    }

    /// The stroke of a glyph path (modes 1, 2, 5, 6) with the paint `ink`: a solid colour —
    /// [`Device::stroke_outline`], a shading pattern — the stroke area, painted by the shading (the
    /// flag `OP`; brief S1-73 P2, T1) with the layout frame `layout` (`R` of the showing); the
    /// result — the frame of the painted.
    fn glyph_stroke(
        &mut self,
        path: Path,
        matrix: [f32; 6],
        pen: &super::stroke::Pen,
        ink: &GlyphInk<'_, ((ifpdf_color::Ink, Vec<bool>), bool)>,
        layout: Option<PixelRect>,
        state: &GState<'_>,
    ) -> Result<Option<PixelRect>, Error> {
        match ink {
            GlyphInk::Ink(((values, mask), painted)) => {
                let ink = (values.clone(), mask.clone(), *painted);
                self.stroke_outline(path, matrix, pen, &ink, state)
            }
            GlyphInk::Shading(pattern) => {
                self.far |= path.beyond_fixed();
                let raster = path.with_pen(matrix);
                let runs = self.glyph_stroke_region(&raster, state, pen)?;
                let bounds = runs.bounds();
                match layout {
                    Some(layout) => {
                        crate::shading::pattern_area_laid(self, runs, state, pattern, true, layout)?
                    }
                    None => crate::shading::pattern_area(self, runs, state, pattern, true)?,
                }
                Ok(bounds)
            }
        }
    }

    /// The 'any part' fill of a glyph path (modes 2 and 6, §11.1) with the values `ink`; the result
    /// — the painted set.
    fn fill_outline(
        &mut self,
        path: &Path,
        ink: &(ifpdf_color::Ink, Vec<bool>),
        area: &Area,
        state: &GState<'_>,
    ) -> Result<Runs, Error> {
        self.ink.clone_from(&ink.0);
        self.mask.clone_from(&ink.1);
        let runs = self.outline_runs(path, area, state, ifpdf_raster::Variant::Opaque)?;
        self.put_text_runs(&runs, state)?;
        Ok(runs)
    }

    /// The 'any part' fill set of a glyph path (§11.1) with the variant `variant`, with the work
    /// count; the pixels painted twice by the raster — into the `double` of the device.
    fn outline_runs(
        &mut self,
        path: &Path,
        area: &Area,
        state: &GState<'_>,
        variant: ifpdf_raster::Variant,
    ) -> Result<Runs, Error> {
        if path.is_empty() {
            return Ok(Runs::default());
        }
        self.far |= path.beyond_fixed();
        let limits = self.raster_limits();
        let fill = Fill {
            rule: Rule::NonZero,
            coverage: Coverage::AnyPart,
            variant,
            flatness: state.flatness,
            clip: area,
            frame: &self.frame,
            limits: &limits,
        };
        let (runs, work) = ifpdf_raster::fill(path, &fill).map_err(|e| self.raster_error(e))?;
        self.account(&work)?;
        self.double = work.double;
        Ok(runs)
    }

    /// The end of a show painted for a tiling part in the implicit group, or of the page: the
    /// watch's glyphs of its paints go, and their bytes leave `Text::watched` (diff review P1 of
    /// S1-85, item 1).
    pub(crate) fn fs_seen_drop(&mut self) {
        let freed = self
            .fs_seen
            .drain(..)
            .fold(0u64, |sum, gone| sum.saturating_add(gone.bytes));
        if let Some(text) = self.text.as_mut() {
            text.watched = text.watched.saturating_sub(freed);
        }
    }

    /// Modes 1, 2, 5, 6 under the compositor (brief S1-20, step 5g; `research/27` §17.11 item 4).
    /// By the standard a glyph is its own object (ISO 32000-1 §9.3.8: with `TK` false the glyphs
    /// are composed with each other; §9.3.6 — fill and stroke per glyph): a stroke (1, 5) — a
    /// stroke object, modes 2 and 6 — a fill and a stroke as one object (§11.7.4.4: an implicit
    /// group, as for `B`). gs builds the path of the whole showing and strokes it (or fills and
    /// strokes it with one `B`) once (measurement of step 5g, `method/m_tstroke.py`): the overlap
    /// of the glyphs of the showing is composed once, and the stroke lies over the fills of all
    /// glyphs. Where the overlap changes this — a `pdf.by_standard` record; the gs mode — the whole
    /// showing as one object.
    fn compose_outlines(
        &mut self,
        font: &Arc<Font>,
        glyphs: &[Glyph],
        outlines: &Outlines,
        area: &Area,
        state: &GState<'_>,
    ) -> Result<(), Error> {
        if self.gs_mode() {
            // The gs mode: the path of the whole showing (charpath) — fill and stroke once.
            if let Some(compose) = self.compose.as_mut() {
                compose.next_glyph();
            }
            let Some((path, bytes)) = self.show_path(font, glyphs)? else {
                return Ok(());
            };
            // The showing path lives while it is filled and stroked: its bytes — in the memory of
            // the page, the raster — the remainder.
            self.hold_path(bytes)?;
            let parts = self.outline_parts(path, outlines, area, state);
            if let Some(text) = self.text.as_mut() {
                text.held = 0;
            }
            let (fill, fill_double, stroke, stroke_double) = parts?;
            return self.compose_outline(outlines, fill, stroke, fill_double, stroke_double, state);
        }
        // An overlap of glyphs changes the result: we watch it only then (ISO 32000-1 §9.3.8) and
        // only up to the first record on the page — there is one (diff review of step 5g, item 1).
        let mut watch = self.text_glyphs_may_differ(outlines, state);
        if self.text_glyphs_noted() {
            watch = Watch::Off;
        }
        let mut seen: std::collections::VecDeque<Seen> = std::collections::VecDeque::new();
        // A show the interpreter paints glyph by glyph for a tiling part in the implicit group
        // (brief S1-85, R4): the watch keeps its glyphs across the show's paints, as one
        // paint of the solid show does.
        let stroking = self.fs_stroking().is_some();
        let shared = self.fs_want.is_some() || stroking;
        if shared {
            seen = std::mem::take(&mut self.fs_seen);
            // The watch of the solid show ([`Device::text_glyphs_may_differ`] with both parts;
            // the other one paints at its cell): the group under the implicit group decides
            // (at the late stroke the implicit group is on top), and a tiling part is a paint
            // other than the other part's, as a shading part (T2).
            let knockout = if stroking {
                self.fs_stroking_knockout()
            } else {
                self.compose
                    .as_ref()
                    .is_some_and(super::compose::Compose::top_knockout)
            };
            watch = if self.text_glyphs_noted() || state.soft_mask.is_some() {
                Watch::Off
            } else if super::compose::text_repeat_changes(state, true, true) && !knockout {
                Watch::Any
            } else {
                Watch::FillOverStroke
            };
        }
        let result =
            self.compose_glyph_outlines(font, glyphs, outlines, area, state, watch, &mut seen);
        if shared {
            self.fs_seen = seen;
        } else if let Some(text) = self.text.as_mut() {
            text.watched = 0;
        }
        result
    }

    /// The glyphs of a showing one by one ([`Device::compose_outlines`] by the standard); `seen` —
    /// the overlap-check glyphs, their bytes — in `Text::watched`.
    #[allow(clippy::too_many_arguments)]
    fn compose_glyph_outlines(
        &mut self,
        font: &Arc<Font>,
        glyphs: &[Glyph],
        outlines: &Outlines,
        area: &Area,
        state: &GState<'_>,
        mut watch: Watch,
        seen: &mut std::collections::VecDeque<Seen>,
    ) -> Result<(), Error> {
        for glyph in glyphs {
            if let Some(compose) = self.compose.as_mut() {
                compose.next_glyph();
            }
            let Some(path) = self.outline_path(font, glyph)? else {
                continue;
            };
            let (fill, fill_double, stroke, stroke_double) =
                self.outline_parts(path, outlines, area, state)?;
            if watch != Watch::Off {
                // The part a tiling cell paints: the stroke's area of this paint, or the
                // fill's area of the open group (brief S1-85, R4).
                let (want, own_fill) = (self.fs_want.clone(), self.fs_stroking_fill());
                let stroke_seen = want
                    .as_ref()
                    .filter(|_| stroke.is_empty())
                    .unwrap_or(&stroke);
                let fill_seen = own_fill
                    .as_ref()
                    .filter(|_| fill.is_empty())
                    .unwrap_or(&fill);
                self.watch_glyph(watch, seen, fill_seen, stroke_seen)?;
                if self.text_glyphs_noted() {
                    watch = Watch::Off;
                    seen.clear();
                    if let Some(text) = self.text.as_mut() {
                        text.watched = 0;
                    }
                }
            }
            self.compose_outline(outlines, fill, stroke, fill_double, stroke_double, state)?;
        }
        Ok(())
    }

    /// The fill (modes 2, 6) and the stroke of the glyph or showing path `path` before painting:
    /// the sets and the pixels painted twice by the raster. A stroke without painting — only the
    /// pass of the recognizer memory.
    fn outline_parts(
        &mut self,
        path: Path,
        outlines: &Outlines,
        area: &Area,
        state: &GState<'_>,
    ) -> Result<(Runs, u64, Runs, u64), Error> {
        let (fill, fill_double) = match &outlines.fill {
            _ if outlines.fill_shading.is_some() => {
                let op = super::compose::Op::Fill;
                let variant = super::compose::text_variant(state, op);
                let runs = self.outline_runs(&path, area, state, variant)?;
                (runs, std::mem::take(&mut self.double))
            }
            Some((ink, _)) => {
                self.ink.clone_from(ink);
                let op = if outlines.both {
                    super::compose::Op::FillOfB
                } else {
                    super::compose::Op::Fill
                };
                let variant = self.glyph_variant(state, op);
                let runs = self.outline_runs(&path, area, state, variant)?;
                (runs, std::mem::take(&mut self.double))
            }
            None => (Runs::default(), 0),
        };
        let (stroke, stroke_double) = match &outlines.stroke {
            _ if outlines.stroke_shading.is_some() => {
                let raster = path.with_pen(outlines.pen_matrix);
                let runs = self.glyph_stroke_area(&raster, state, &outlines.pen, outlines.both)?;
                (runs, std::mem::take(&mut self.double))
            }
            Some((ink, true, _)) => {
                self.ink.clone_from(ink);
                let raster = path.with_pen(outlines.pen_matrix);
                let runs = self.glyph_stroke_area(&raster, state, &outlines.pen, outlines.both)?;
                (runs, std::mem::take(&mut self.double))
            }
            Some((_, false, _)) => {
                let raster = path.with_pen(outlines.pen_matrix);
                self.stroke_raster(&raster, state, false, Some(&outlines.pen))?;
                (Runs::default(), 0)
            }
            None => (Runs::default(), 0),
        };
        Ok((fill, fill_double, stroke, stroke_double))
    }

    /// The path of the whole showing at the exact origin (charpath, §11.1) — the gs mode under the
    /// compositor (`research/27` §17.11 item 4). The segments and the memory estimate of the path
    /// are checked against the limits along the way, before writing (as for text clipping). A glyph
    /// with a font refusal does not enter; an empty path — `None`; otherwise the path and the
    /// estimate of its bytes.
    fn show_path(
        &mut self,
        font: &Arc<Font>,
        glyphs: &[Glyph],
    ) -> Result<Option<(Path, u64)>, Error> {
        let limits = self.raster_limits();
        let (now, page_memory) = (self.memory_now(), self.limits.memory);
        let (mut segments_total, mut moves_total, mut bytes): (u64, u64, u64) = (0, 0, 0);
        let mut path = Path::new(DEVICE);
        let offset = self.offset();
        for glyph in glyphs {
            let Some(text) = self.text.as_mut() else {
                return Ok(None);
            };
            let Some(gs) = glyph.gs else {
                text.no_width(font)?;
                continue;
            };
            let gs = shifted(gs, offset);
            let segments = match text
                .fonts
                .charpath(font, glyph.code, gs.matrix, text.res, gs.origin)
            {
                Ok(segments) => segments,
                Err(refusal) => {
                    text.refuse(font, refusal)?;
                    continue;
                }
            };
            segments_total = segments_total.saturating_add(segments.len() as u64);
            if segments_total > limits.edges as u64 {
                return Err(Error::Limit {
                    what: "edges",
                    need: segments_total,
                    limit: limits.edges as u64,
                });
            }
            let moves = segments.iter().filter(|s| matches!(s, Seg::Move(_)));
            moves_total = moves_total.saturating_add(moves.count() as u64);
            bytes = segments_total
                .saturating_mul(CLIP_SEGMENT)
                .saturating_add(moves_total.saturating_mul(CLIP_MOVE));
            if bytes > limits.memory {
                return Err(Error::Limit {
                    what: "memory",
                    need: now.saturating_add(bytes),
                    limit: page_memory,
                });
            }
            device_path(&segments, [0, 0], &mut path);
        }
        Ok((!path.is_empty()).then_some((path, bytes)))
    }

    /// The showing path of `bytes` bytes is held until the end of the raster: in the memory of the
    /// page (the peak — in `spent.memory`), beyond the limit — `Limit` (security review f2d1bce6).
    fn hold_path(&mut self, bytes: u64) -> Result<(), Error> {
        let now = self.memory_now();
        let total = now.saturating_add(bytes);
        if total > self.limits.memory {
            self.spent.memory = self.spent.memory.max(now);
            return Err(Error::Limit {
                what: "memory",
                need: total,
                limit: self.limits.memory,
            });
        }
        self.spent.memory = self.spent.memory.max(total);
        if let Some(text) = self.text.as_mut() {
            text.held = bytes;
        }
        Ok(())
    }

    /// A glyph object (or a showing in the gs mode): the stroke — [`Device::compose_stroke`], modes
    /// 2 and 6 — [`Device::compose_fill_stroke`] with the frame of what was drawn.
    fn compose_outline(
        &mut self,
        outlines: &Outlines,
        fill: Runs,
        stroke: Runs,
        fill_double: u64,
        stroke_double: u64,
        state: &GState<'_>,
    ) -> Result<(), Error> {
        // The late stroke of an open implicit group (brief S1-85, R3): its inner look.
        if !outlines.both
            && let Some(look) = self.fs_stroking().map(|g| g.stroke.clone())
        {
            self.fs_stroke_part(&stroke)?;
            if outlines.stroke_shading.is_some() {
                let inner = look.part_state(state, true);
                return self.compose_shaded_outline(outlines, fill, stroke, fill_double, &inner);
            }
            let Some((ink, true, _)) = &outlines.stroke else {
                return Ok(());
            };
            self.ink.clone_from(ink);
            self.double = stroke_double;
            return self.compose_look(&stroke, &look);
        }
        if outlines.fill_shading.is_some() || outlines.stroke_shading.is_some() {
            if outlines.both && super::compose::fill_stroke_grouped(state) {
                return self.compose_shaded_outline_grouped(
                    outlines,
                    fill,
                    stroke,
                    fill_double,
                    stroke_double,
                    state,
                );
            }
            return self.compose_shaded_outline(outlines, fill, stroke, fill_double, state);
        }
        if !outlines.both {
            let Some((ink, true, _)) = &outlines.stroke else {
                return Ok(());
            };
            self.ink.clone_from(ink);
            self.double = stroke_double;
            return self.compose_stroke(&stroke, state);
        }
        if fill.is_empty() && stroke.is_empty() {
            return Ok(());
        }
        if !stroke.is_empty() {
            self.text_overprint_group(state);
        }
        let frame = super::compose::drawn_frame(&fill, &stroke);
        let part = |runs: Runs, ink: Option<&(ifpdf_color::Ink, bool)>, look, double| {
            super::compose::Part {
                runs,
                ink: ink.map(|(ink, _)| ink.clone()).unwrap_or_default(),
                opm1: ink.is_some_and(|(_, opm1)| *opm1),
                look,
                double,
            }
        };
        let stroke_ink = match &outlines.stroke {
            Some((ink, true, opm1)) => Some((ink.clone(), *opm1)),
            _ => None,
        };
        let fill_part = part(fill, outlines.fill.as_ref(), Look::of(state), fill_double);
        let stroke_part = part(
            stroke,
            stroke_ink.as_ref(),
            Look::stroke(state),
            stroke_double,
        );
        self.compose_fill_stroke(fill_part, stroke_part, state, frame)
    }

    /// Text `Tr` 2, 6 with a shading pattern in the fill and/or the stroke under
    /// transparency (brief S1-85, R1, R2, R4): the implicit group of the solid glyph (of the
    /// show in gs mode), its kind, mask rule and records, with the frame of what is drawn; a
    /// pattern part is the single object of its pattern on the part's area, painted with
    /// the part's inner look ([`Look::part_state`]).
    fn compose_shaded_outline_grouped(
        &mut self,
        outlines: &Outlines,
        fill: Runs,
        stroke: Runs,
        fill_double: u64,
        stroke_double: u64,
        state: &GState<'_>,
    ) -> Result<(), Error> {
        if fill.is_empty() && stroke.is_empty() {
            return Ok(());
        }
        if !stroke.is_empty() {
            self.text_overprint_group(state);
        }
        let frame = super::compose::drawn_frame(&fill, &stroke);
        let fill_ink = match (&outlines.fill_shading, &outlines.fill) {
            (None, Some((ink, opm1))) => Some((ink.clone(), *opm1, fill_double)),
            _ => None,
        };
        let stroke_ink = match (&outlines.stroke_shading, &outlines.stroke) {
            (None, Some((ink, true, opm1))) => Some((ink.clone(), *opm1, stroke_double)),
            _ => None,
        };
        let part = |runs: Runs, ink: Option<(ifpdf_color::Ink, bool, u64)>, look| {
            let (ink, opm1, double) = ink.unwrap_or_default();
            super::compose::Part {
                runs,
                ink,
                opm1,
                look,
                double,
            }
        };
        let fill_part = part(fill, fill_ink, Look::of(state));
        let stroke_part = part(stroke, stroke_ink, Look::stroke(state));
        let mut paint = |dev: &mut Self, part: &mut super::compose::Part, look: &Look, stroke| {
            let shaded = if stroke {
                &outlines.stroke_shading
            } else {
                &outlines.fill_shading
            };
            let Some((pattern, layout)) = shaded else {
                return dev.compose_part(part, look);
            };
            let inner = look.part_state(state, stroke);
            let runs = std::mem::take(&mut part.runs);
            dev.shade_runs(runs, &inner, pattern, stroke, *layout)
        };
        self.compose_fill_stroke_by(fill_part, stroke_part, state, frame, &mut paint)
    }

    /// A glyph (or show) object with a shading pattern in the fill or the stroke (brief S1-73 P2,
    /// T4, T5): modes 1, 5 — the stroke by the shading object; 2, 6 without the implicit group
    /// (§11.7.4.4; with it — [`Device::compose_shaded_outline_grouped`]) — the fill object (solid
    /// colour or shading), then the stroke.
    fn compose_shaded_outline(
        &mut self,
        outlines: &Outlines,
        fill: Runs,
        stroke: Runs,
        fill_double: u64,
        state: &GState<'_>,
    ) -> Result<(), Error> {
        if outlines.both {
            match (&outlines.fill_shading, &outlines.fill) {
                (Some((pattern, layout)), _) => {
                    self.shade_runs(fill, state, pattern, false, *layout)?
                }
                (None, Some((ink, _))) if !fill.is_empty() => {
                    self.ink.clone_from(ink);
                    self.double = fill_double;
                    self.compose_look(&fill, &Look::of(state))?;
                }
                _ => {}
            }
        }
        match (&outlines.stroke_shading, &outlines.stroke) {
            (Some((pattern, layout)), _) => self.shade_runs(stroke, state, pattern, true, *layout),
            (None, Some((ink, true, _))) if !stroke.is_empty() => {
                self.ink.clone_from(ink);
                self.compose_look(&stroke, &Look::stroke(state))
            }
            _ => Ok(()),
        }
    }

    /// The region `runs` is painted by the shading pattern (`stroke` — a stroke) with the layout
    /// frame `layout`.
    fn shade_runs(
        &mut self,
        runs: Runs,
        state: &GState<'_>,
        pattern: &ifpdf_content::PatternRef<'_>,
        stroke: bool,
        layout: Option<PixelRect>,
    ) -> Result<(), Error> {
        match layout {
            Some(layout) => {
                crate::shading::pattern_area_laid(self, runs, state, pattern, stroke, layout)
            }
            None => crate::shading::pattern_area(self, runs, state, pattern, stroke),
        }
    }

    /// The layout frame `R` of a shading pattern of a showing (brief S1-73 P2, measurement 'P2,
    /// step 1'): the union of the frames of the glyph fill area (`pen` — `None`) or of their
    /// stroke; empty — a zero frame.
    fn show_layout(
        &mut self,
        font: &Arc<Font>,
        glyphs: &[Glyph],
        area: &Area,
        state: &GState<'_>,
        pen: Option<([f32; 6], &super::stroke::Pen)>,
    ) -> Result<PixelRect, Error> {
        let mut layout: Option<PixelRect> = None;
        for glyph in glyphs {
            let Some(path) = self.outline_path(font, glyph)? else {
                continue;
            };
            let runs = match pen {
                None => self.outline_runs(&path, area, state, ifpdf_raster::Variant::Opaque)?,
                Some((matrix, pen)) => {
                    self.far |= path.beyond_fixed();
                    let raster = path.with_pen(matrix);
                    self.glyph_stroke_region(&raster, state, pen)?
                }
            };
            if let Some(b) = runs.bounds() {
                layout = Some(layout.map_or(b, |r| union_rect(&r, &b)));
            }
        }
        Ok(layout.unwrap_or(PixelRect {
            x0: 0,
            y0: 0,
            x1: 0,
            y1: 0,
        }))
    }

    /// Which glyph overlap of a showing gives a result different from gs (a showing is one object,
    /// its stroke over the fills): painting again changes the result outside a knockout group — any
    /// (ISO 32000-1 §9.3.8: with `TK` false the glyphs are composed with each other); otherwise,
    /// with different colourants of the fill and stroke (modes 2, 6) — the fill of a glyph over the
    /// stroke of the previous one (§9.3.6). Under a soft mask — its own check (`text_overlap`).
    fn text_glyphs_may_differ(&self, outlines: &Outlines, state: &GState<'_>) -> Watch {
        if state.soft_mask.is_some() {
            return Watch::Off;
        }
        let Some(compose) = self.compose.as_ref() else {
            return Watch::Off;
        };
        let stroke =
            matches!(outlines.stroke, Some((_, true, _))) || outlines.stroke_shading.is_some();
        let fill = outlines.fill.is_some() || outlines.fill_shading.is_some();
        if super::compose::text_repeat_changes(state, fill, stroke) && !compose.top_knockout() {
            return Watch::Any;
        }
        if let (Some((fill_ink, _)), Some((stroke_ink, true, _))) =
            (&outlines.fill, &outlines.stroke)
        {
            let same = fill_ink == stroke_ink
                && state.alpha.fill.to_bits() == state.alpha.stroke.to_bits()
                && state.overprint.fill == state.overprint.stroke;
            if !same {
                return Watch::FillOverStroke;
            }
        }
        // A shading pattern in the fill or the stroke — the colourants are different (T2).
        let shaded = outlines.fill_shading.is_some() || outlines.stroke_shading.is_some();
        if shaded && outlines.both && fill && stroke {
            return Watch::FillOverStroke;
        }
        Watch::Off
    }

    /// Whether a glyph (fill `fill` and stroke `stroke`) overlaps the previous glyphs of the
    /// showing (the last [`OVERLAP_GLYPHS`]) as `watch` demands: yes — a `pdf.by_standard` record
    /// ([`Device::text_glyphs_differ`]). The intersections — into the page work before them, the
    /// glyph copies — into memory before the allocation (diff review of step 5g, item 1).
    fn watch_glyph(
        &mut self,
        watch: Watch,
        seen: &mut std::collections::VecDeque<Seen>,
        fill: &Runs,
        stroke: &Runs,
    ) -> Result<(), Error> {
        let bounds = match (fill.bounds(), stroke.bounds()) {
            (Some(a), Some(b)) => union_rect(&a, &b),
            (Some(a), None) | (None, Some(a)) => a,
            (None, None) => return Ok(()),
        };
        let own = (fill.spans() + stroke.spans()) as u64 + rect_rows(&bounds);
        let work: u64 = seen
            .iter()
            .filter(|before| !before.bounds.intersect(&bounds).is_empty())
            .map(|before| {
                let theirs = (before.fill.spans() + before.stroke.spans()) as u64
                    + rect_rows(&before.bounds);
                2 * (own + theirs)
            })
            .fold(0, u64::saturating_add);
        self.spent.work = self.spent.work.saturating_add(work);
        if self.spent.work > self.limits.work {
            return Err(Error::Limit {
                what: "work",
                need: self.spent.work,
                limit: self.limits.work,
            });
        }
        let meets =
            |a: &Runs, b: &Runs| !a.is_empty() && !b.is_empty() && !a.intersect(b).is_empty();
        let hit = seen.iter().any(|before| {
            if before.bounds.intersect(&bounds).is_empty() {
                return false;
            }
            match watch {
                Watch::Any => {
                    meets(&before.fill, fill)
                        || meets(&before.fill, stroke)
                        || meets(&before.stroke, fill)
                        || meets(&before.stroke, stroke)
                }
                // A fill over the stroke of the previous glyph, not covered by its own stroke.
                _ => {
                    let under = before.stroke.intersect(fill);
                    under.count() > under.intersect(stroke).count()
                }
            }
        });
        if hit {
            self.text_glyphs_differ();
            if self.text_glyphs_noted() {
                return Ok(());
            }
        }
        let freed = if seen.len() == OVERLAP_GLYPHS {
            seen.pop_front().map_or(0, |gone| gone.bytes)
        } else {
            0
        };
        if let Some(text) = self.text.as_mut() {
            text.watched = text.watched.saturating_sub(freed);
        }
        let bytes = fill.memory().saturating_add(stroke.memory());
        let now = self.memory_now();
        let total = now.saturating_add(bytes);
        if total > self.limits.memory {
            self.spent.memory = self.spent.memory.max(now);
            return Err(Error::Limit {
                what: "memory",
                need: total,
                limit: self.limits.memory,
            });
        }
        self.spent.memory = self.spent.memory.max(total);
        if let Some(text) = self.text.as_mut() {
            text.watched = text.watched.saturating_add(bytes);
        }
        seen.push_back(Seen {
            bounds,
            fill: fill.clone(),
            stroke: stroke.clone(),
            bytes,
        });
        Ok(())
    }

    /// The stroke of a glyph path with the pen `pen` (matrix `matrix`) with the values `ink`; the
    /// result — the frame of the painted.
    fn stroke_outline(
        &mut self,
        path: Path,
        matrix: [f32; 6],
        pen: &super::stroke::Pen,
        ink: &(ifpdf_color::Ink, Vec<bool>, bool),
        state: &GState<'_>,
    ) -> Result<Option<PixelRect>, Error> {
        self.ink.clone_from(&ink.0);
        self.mask.clone_from(&ink.1);
        self.far |= path.beyond_fixed();
        let raster = path.with_pen(matrix);
        self.stroke_raster(&raster, state, ink.2, Some(pen))
    }

    /// The painting of a set of glyphs. In the compositor a glyph is an object, as a fill (brief
    /// S1-20, step 5; `research/27` §10); otherwise — the common [`super::Painter`] of the device:
    /// the pixel limit, the planes, the dropping of the 'smooth colour' (brief S1-17, R14;
    /// consolidation S1-24).
    pub(super) fn put_text_runs(&mut self, runs: &Runs, state: &GState<'_>) -> Result<(), Error> {
        // A fill of text with a tiling pattern (brief S1-49, part 3): the region — into the
        // collection.
        if self.tiling_collecting() {
            return self.tiling_part(runs.clone());
        }
        if self.composing() {
            return self.compose_marks(runs.clone(), state);
        }
        self.put_runs(runs)
    }

    /// The text clip region (§11.1): the union of the glyph paths at the exact origin, non-zero
    /// rule, 'centre' coverage, inside `parent`. Without glyphs (an implicit `ET` at a `Tr` change,
    /// as gs) — everything is clipped; glyphs without an outline — no clip (ISO 32000-1 §9.3.6),
    /// and for an implicit `ET` (`implicit`, broken input) — everything is clipped, as gs (diff
    /// review of step 4, N10); a glyph with a font refusal — everything is clipped (R11: under a
    /// clip with a skipped glyph nothing is drawn).
    pub(super) fn text_clip_area(
        &mut self,
        parent: &Area,
        glyphs: &[(Arc<Font>, Glyph)],
        flatness: f64,
        implicit: bool,
    ) -> Result<Area, Error> {
        let empty = Area::Runs(Runs::default());
        if glyphs.is_empty() || self.text.is_none() {
            if self.text.is_none() {
                self.unexpected.insert(Feature::TextClip);
            }
            return Ok(empty);
        }
        // The path is accumulated before the raster: its segments and memory estimate are checked
        // against the limits of one region (`edges`, the remainder `memory`) along the way, before
        // writing into the path (N1). A segment is no smaller than an edge after flattening, so the
        // raster's `edges` limit would be reached by itself, but after the allocation of the whole
        // path.
        let limits = self.raster_limits();
        let (now, page_memory) = (self.memory_now(), self.limits.memory);
        let (mut segments_total, mut moves_total): (u64, u64) = (0, 0);
        let mut path = Path::new(DEVICE);
        let mut refused = false;
        let offset = self.offset();
        for (font, glyph) in glyphs {
            let Some(text) = self.text.as_mut() else {
                return Ok(empty);
            };
            if !text.ready(font)? {
                refused = true;
                continue;
            }
            text.codes(font, std::iter::once(glyph))?;
            let Some(gs) = glyph.gs else {
                text.no_width(font)?;
                refused = true;
                continue;
            };
            let gs = shifted(gs, offset);
            match text
                .fonts
                .charpath(font, glyph.code, gs.matrix, text.res, gs.origin)
            {
                Ok(segments) => {
                    segments_total = segments_total.saturating_add(segments.len() as u64);
                    if segments_total > limits.edges as u64 {
                        return Err(Error::Limit {
                            what: "edges",
                            need: segments_total,
                            limit: limits.edges as u64,
                        });
                    }
                    let moves = segments.iter().filter(|s| matches!(s, Seg::Move(_)));
                    moves_total = moves_total.saturating_add(moves.count() as u64);
                    let bytes = segments_total
                        .saturating_mul(CLIP_SEGMENT)
                        .saturating_add(moves_total.saturating_mul(CLIP_MOVE));
                    if bytes > limits.memory {
                        return Err(Error::Limit {
                            what: "memory",
                            need: now.saturating_add(bytes),
                            limit: page_memory,
                        });
                    }
                    device_path(&segments, [0, 0], &mut path);
                }
                Err(refusal) => {
                    text.refuse(font, refusal)?;
                    refused = true;
                }
            }
        }
        if refused {
            return Ok(empty);
        }
        if path.is_empty() {
            // Glyphs without an outline (spaces): ISO 32000-1 §9.3.6 — 'no clipping shall occur';
            // gs clips everything (`research/25` §11.1), the standard is stronger than gs. An
            // implicit `ET` at a `Tr` change is broken input: as gs.
            if implicit {
                return Ok(empty);
            }
            if let Some(text) = self.text.as_mut() {
                // The same text as for a clip without glyphs of the reading: repeats are merged by
                // `render`.
                text.by_standard(ifpdf_content::CLIP_NO_GLYPHS);
            }
            return Ok(parent.clone());
        }
        self.far |= path.beyond_fixed();
        let limits = self.raster_limits();
        let result = clip_with(
            parent,
            &path,
            Rule::NonZero,
            Coverage::Center,
            flatness,
            &self.frame,
            &limits,
        )
        .map_err(|e| self.raster_error(e))?;
        match result {
            Some((area, work)) => {
                self.account(&work)?;
                Ok(area)
            }
            None => Ok(empty),
        }
    }

    /// Entry into a Type 3 glyph (§14, §11.3): in mode 3 — a skip. The glyph record is set also on
    /// a skip: `leave` always comes.
    pub(super) fn enter_glyph(&mut self, render: u8) -> bool {
        if let Some(compose) = self.compose.as_mut() {
            compose.next_glyph();
        }
        let origin = self
            .text
            .as_mut()
            .and_then(|text| text.pending.take())
            .flatten()
            .map(|o| (integral(o), [o[0] as f64 / 256.0, o[1] as f64 / 256.0]));
        if let Some(text) = self.text.as_mut() {
            text.frames.push(Type3Frame {
                origin,
                cut: None,
                collect: None,
                cached: false,
            });
        }
        render != 3
    }

    /// The end of a Type 3 glyph: the accumulated fills of a glyph with a cache — as one object
    /// (into the outer glyph with a cache, if it accumulates, — as its part).
    pub(super) fn leave_glyph(&mut self) -> Result<(), Error> {
        let Some(frame) = self.text.as_mut().and_then(|text| text.frames.pop()) else {
            return Ok(());
        };
        let finish = self.finish_glyph(frame);
        if let Some(compose) = self.compose.as_mut() {
            compose.next_glyph();
        }
        finish
    }

    /// The accumulated fills of a glyph with a cache — as one object.
    fn finish_glyph(&mut self, frame: Type3Frame) -> Result<(), Error> {
        let Some(Collect {
            parts,
            look: Some(look),
            shade,
            ..
        }) = frame.collect
        else {
            return Ok(());
        };
        let runs = self.union_counted(&parts)?;
        if runs.is_empty() {
            return Ok(());
        }
        if self.collecting().is_some() {
            self.collect_add(runs)?;
            if let Some(outer) = self.collecting() {
                outer.look.get_or_insert(look);
                if outer.shade.is_none() {
                    outer.shade = shade;
                }
            }
            return Ok(());
        }
        self.paint_union(runs, &look, shade.as_ref())
    }

    /// The union `runs` of a glyph with a cache as one object: with the shading pattern of `shade`
    /// as its region (S1-263 P3-4), else in the current ink with `look`.
    fn paint_union(
        &mut self,
        runs: Runs,
        look: &Look,
        shade: Option<&ifpdf_content::GStateOwned>,
    ) -> Result<(), Error> {
        let Some(owned) = shade else {
            return self.compose_look(&runs, look);
        };
        let Some(resources) = self.resources.clone() else {
            return Ok(());
        };
        let state = owned.bind(&resources);
        match crate::device::shading_fill_pattern(&state) {
            Some(pattern) => crate::shading::pattern_area(self, runs, &state, &pattern, false),
            None => Ok(()),
        }
    }

    /// A part of a glyph with a cache whose fill is a shading pattern: its shape joins the union
    /// with the state kept for the glyph's end ([`Collect::shade`]; ISO 32000-2 9.6.4, S1-263
    /// P3-4). `false`: no glyph collects here.
    pub(crate) fn collect_shaded(&mut self, runs: Runs, state: &GState<'_>) -> Result<bool, Error> {
        let Some(collect) = self.collecting() else {
            return Ok(false);
        };
        if collect.shade.is_none() {
            collect.shade = Some(state.owned());
        }
        self.compose_marks(runs, state)?;
        Ok(true)
    }

    /// S1-123 D3 (diff review P1, finding 1): with `Keys::no_glyph_cache` a stroke inside a
    /// collecting `d1` glyph is painted where it stands, so the fills collected before it are
    /// painted first, as one object with their look in the current ink (the fill ink of the
    /// glyph), and the union starts empty again (gs 10.08 measured: the stroke over the fill).
    pub(super) fn paint_glyph_union(&mut self) -> Result<(), Error> {
        let Some(collect) = self.collecting() else {
            return Ok(());
        };
        let parts = std::mem::take(&mut collect.parts);
        let shade = collect.shade.take();
        let Some(look) = collect.look.take() else {
            return Ok(());
        };
        let runs = self.union_counted(&parts)?;
        if runs.is_empty() {
            return Ok(());
        }
        self.paint_union(runs, &look, shade.as_ref())
    }

    /// A part into the union of a glyph with a cache; after [`MERGE_PARTS`] parts — a merge.
    fn collect_add(&mut self, runs: Runs) -> Result<(), Error> {
        let Some(full) = self.collecting().and_then(|c| c.add(runs)) else {
            return Ok(());
        };
        let merged = self.union_counted(&full)?;
        if let Some(collect) = self.collecting() {
            collect.parts.push(merged);
        }
        Ok(())
    }

    /// [`union`] with the count (security review 9bb13c1c): the walk of the bitmap of the common
    /// frame — into the page work, its bytes — into memory, the limit check before the allocation.
    /// The frame of a glyph with a cache is bounded by the cache frame (`would_cache`), so the cost
    /// is of the order of the glyph raster.
    pub(super) fn union_counted(&mut self, parts: &[Runs]) -> Result<Runs, Error> {
        if let [only] = parts {
            return Ok(only.clone());
        }
        let (work, bytes) = union_cost(parts);
        let memory = self.memory_now().saturating_add(bytes);
        if memory > self.limits.memory {
            return Err(Error::Limit {
                what: "memory",
                need: memory,
                limit: self.limits.memory,
            });
        }
        self.spent.work = self.spent.work.saturating_add(work);
        if self.spent.work > self.limits.work {
            return Err(Error::Limit {
                what: "work",
                need: self.spent.work,
                limit: self.limits.work,
            });
        }
        self.spent.memory = self.spent.memory.max(memory);
        Ok(union(parts))
    }

    /// A Type 3 glyph with a cache that accumulates fills (the compositor) — at the stack level of
    /// its `d1`.
    fn collecting(&mut self) -> Option<&mut Collect> {
        let depth = self.compose.as_ref().map_or(0, |c| c.stack_depth());
        self.text
            .as_mut()
            .and_then(|text| text.frames.last_mut())
            .and_then(|frame| frame.collect.as_mut())
            .filter(|collect| collect.depth == depth)
    }

    /// Inside a `d1` glyph in the cache (the innermost Type 3 glyph).
    pub(crate) fn in_cached_glyph(&self) -> bool {
        self.text
            .as_ref()
            .and_then(|text| text.frames.last())
            .is_some_and(|frame| frame.cached)
    }

    /// The drawing goes into the raster of the gs glyph cache: a `d1` glyph in the cache is open, not
    /// necessarily the innermost one (a nested glyph is drawn into the cache of the outer).
    pub(crate) fn draws_to_glyph_cache(&self) -> bool {
        self.text
            .as_ref()
            .is_some_and(|text| text.frames.iter().any(|frame| frame.cached))
    }

    /// Inside a Type 3 glyph.
    pub(crate) fn in_glyph(&self) -> bool {
        self.text
            .as_ref()
            .is_some_and(|text| !text.frames.is_empty())
    }

    /// A Type 3 glyph with a cache accumulates fills (the compositor) at the current stack level.
    /// With `Keys::no_glyph_cache` (S1-123 D3) a `d1` glyph collects its fills but not its
    /// strokes, and `cached` is false.
    pub(crate) fn glyph_collecting(&self) -> bool {
        let depth = self.compose.as_ref().map_or(0, |c| c.stack_depth());
        self.text
            .as_ref()
            .and_then(|text| text.frames.last())
            .and_then(|frame| frame.collect.as_ref())
            .is_some_and(|collect| collect.depth == depth)
    }

    /// A fill in the compositor: in a Type 3 glyph with a cache — into its union, otherwise — an
    /// object.
    pub(crate) fn compose_marks(&mut self, runs: Runs, state: &GState<'_>) -> Result<(), Error> {
        if self.glyph_collecting() {
            // The glyph cache is a mask without transparency: no pixels painted twice.
            self.double = 0;
        }
        if let Some(collect) = self.collecting() {
            if !runs.is_empty() {
                if collect.look.is_none() {
                    collect.look = Some(Look::of(state));
                }
                self.collect_add(runs)?;
            }
            return Ok(());
        }
        self.compose_fill(&runs, state)
    }

    /// `d1` in a Type 3 glyph (§14): the cache frame relative to the integer origin — the shift
    /// ⌈−min⌉ + 1, the size trunc(max − min) + 3; the cache refused (§9) — a clip by the `d1` frame
    /// at the unrounded origin (not measured: the T family).
    pub(super) fn glyph_d1(
        &mut self,
        operands: &[ifpdf_model::Object],
        state: &GState<'_>,
    ) -> Result<(), Error> {
        let numbers: Vec<f64> = operands.iter().filter_map(number).collect();
        let [_, _, llx, lly, urx, ury] = numbers[..] else {
            return Ok(());
        };
        let res = match &self.text {
            Some(text) => text.res,
            None => return Ok(()),
        };
        let Some(Some(([ox, oy], exact))) = self
            .text
            .as_ref()
            .and_then(|t| t.frames.last())
            .map(|f| f.origin)
        else {
            return Ok(());
        };
        // The `d1` frame relative to the integer origin: the linear part of the glyph matrix of the
        // gs chain (`f32`), the corners — in fixed-point 24.8 with truncation toward zero
        // (measurement §19-120 at 72–600 ppi and §19-127 at 150, 300: 300 × 0.040000003 =
        // 12.0000008 gives 12, 300 × 0.5833333 = 174.99999 gives 174).
        let m = state.ctm.gs.map(f64::from);
        let fixed = |v: f64| (v * 256.0).trunc() / 256.0;
        let corners = [[llx, lly], [llx, ury], [urx, lly], [urx, ury]];
        let rel = corners.map(|[x, y]| [fixed(m[0] * x + m[2] * y), fixed(m[1] * x + m[3] * y)]);
        let extent = |axis: fn(&[f64; 2]) -> f64| {
            let lo = rel.iter().map(axis).fold(f64::INFINITY, f64::min);
            let hi = rel.iter().map(axis).fold(f64::NEG_INFINITY, f64::max);
            (lo, hi)
        };
        let ((x_lo, x_hi), (y_lo, y_hi)) = (extent(|p| p[0]), extent(|p| p[1]));
        if ![x_lo, x_hi, y_lo, y_hi].iter().all(|v| v.is_finite()) {
            return Ok(());
        }
        let cdim = [x_hi - x_lo, y_hi - y_lo];
        // The cache frame: the shift ⌈−min⌉ + 1, the size trunc(max − min) + 3 (§14).
        let shift = [(-x_lo).ceil() + 1.0, (-y_lo).ceil() + 1.0];
        let size = [(x_hi - x_lo).trunc() + 3.0, (y_hi - y_lo).trunc() + 3.0];
        // S1-123 D3: with `Keys::no_glyph_cache` (`-dNOCACHE`) the glyph takes the branch of a
        // refused cache for its cut and for `cached` (gs 10.08 measured).
        let cached = !self.no_glyph_cache && ifpdf_font::would_cache(cdim, res);
        let cut = if cached {
            let to = |v: f64| v.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
            let x0 = f64::from(ox) - shift[0];
            let y0 = f64::from(oy) - shift[1];
            Area::Rect(PixelRect {
                x0: to(x0),
                y0: to(y0),
                x1: to(x0 + size[0]),
                y1: to(y0 + size[1]),
            })
        } else {
            // The cache refused (§9): an 'any part' clip by a rectangle from the corner of the `d1`
            // frame at the unrounded origin of the size of the cache frame, without a shift
            // (measurement §19-127 at 600 ppi — one point, the T family).
            let x0 = exact[0] + x_lo;
            let y0 = exact[1] + y_lo;
            let mut path = Path::new(DEVICE);
            path.rect(x0, y0, size[0], size[1]);
            let base = Arc::clone(&self.base);
            let limits = self.raster_limits();
            match clip(
                &base,
                &path,
                Rule::NonZero,
                state.flatness,
                &self.frame,
                &limits,
            )
            .map_err(|e| self.raster_error(e))?
            {
                Some((area, work)) => {
                    self.account(&work)?;
                    area
                }
                None => return Ok(()),
            }
        };
        // Rule T2 for the fills stays by the cache itself, the switch or not (S1-123 D3).
        let collect = self.composing() && ifpdf_font::would_cache(cdim, res);
        let depth = self.compose.as_ref().map_or(0, |c| c.stack_depth());
        if let Some(frame) = self.text.as_mut().and_then(|t| t.frames.last_mut()) {
            frame.cut = Some(Arc::new(cut));
            frame.cached = cached;
            if collect {
                frame.collect = Some(Collect {
                    depth,
                    ..Collect::default()
                });
            }
        }
        Ok(())
    }

    /// The drawing region inside Type 3 glyphs: clipping by the cache frames of all open glyphs (a
    /// nested one is drawn into the cache of the outer). Fills, glyphs and images (N3).
    pub(crate) fn glyph_cut(&self, area: Arc<Area>) -> Arc<Area> {
        let Some(text) = &self.text else {
            return area;
        };
        let mut area = area;
        for frame in &text.frames {
            if let Some(cut) = &frame.cut {
                area = Arc::new(meet(&area, cut));
            }
        }
        area
    }
}

/// A bound in pixels of how far the stroke of the glyphs `glyphs` reaches beyond their
/// outlines (brief S1-85, R1: the frame of a group opened before the stroke's area exists):
/// half the pen through its matrix, times the miter limit (at least 2), plus 2 pixels.
fn pen_reach(state: &GState<'_>, glyphs: &[Glyph], gs: bool) -> u32 {
    let Some(show) = glyphs.iter().find_map(|g| g.gs).map(|g| g.matrix) else {
        return u32::MAX;
    };
    let (m, pen) = text_pen(state, show, gs);
    let scale = m[..4]
        .iter()
        .map(|v| f64::from(*v).powi(2))
        .sum::<f64>()
        .sqrt();
    let k = if state.line.join == 0 {
        state.line.miter.max(2.0)
    } else {
        2.0
    };
    let reach = f64::from(pen.width) / 2.0 * scale * k + 2.0;
    if reach.is_finite() && reach < f64::from(u32::MAX) {
        reach.ceil() as u32
    } else {
        u32::MAX
    }
}

/// The pen of a glyph path (`research/25` §11.1; ISO 32000-1 §9.3.6; brief S1-18, step 5): the pen
/// matrix and the width with the dash.
///
/// gs: the pen matrix is Trm × CTM (`show`), the half-width h' = |Trm⁻¹·(hw, 0)|, the dash — in
/// text space (measurement of step 5: `[0.06 0.06] 0 d` at 150 pt — dashes of 9 pt, `[6 6]` —
/// solid). By the standard the line parameters are in user space. With a Trm that is a similarity
/// (rotation, reflection, equal scale s) the gs pen is the same, and the user-space dash is lengths
/// / s in text space: the gs arithmetic, the rule of the standard. Otherwise (`Tz` ≠ 100, unequal
/// or skewed Tm) the gs pen is an ellipse: by the standard the pen is the CTM with the width of the
/// state. The gs mode — the gs rule.
fn text_pen(state: &GState<'_>, show: [f32; 6], gs: bool) -> ([f32; 6], super::stroke::Pen) {
    let text = &state.text;
    let th = text.gs.scale / 100.0;
    let params = ifpdf_content::Matrix {
        exact: [0.0; 6],
        gs: [text.gs.size * th, 0.0, 0.0, text.gs.size, 0.0, text.gs.rise],
    };
    let [a, b, c, d, ..] = params.then(&text.matrix).gs;
    let hw = (state.line.width.abs() / 2.0) as f32;
    let dashed = !state.line.dash.array.is_empty();
    // h' = |Trm⁻¹·(hw, 0)|: the inverse transform of the vector (hw, 0) as a row by [a b; c d].
    let (a64, b64, c64, d64) = (f64::from(a), f64::from(b), f64::from(c), f64::from(d));
    let det = a64 * d64 - b64 * c64;
    let h = f64::from(hw);
    let inverse = if det != 0.0 && det.is_finite() {
        let (x, y) = (d64 * h / det, -b64 * h / det);
        (x * x + y * y).sqrt() as f32
    } else {
        0.0
    };
    let similar = (a == d && b == -c) || (a == -d && b == c);
    let gs_pen = super::stroke::Pen {
        width: 2.0 * inverse,
        dash_divisor: 1.0,
        differs: false,
    };
    // The gs pen beyond the `f32` range (a tiny Trm): there is no gs rule — the branch of the
    // standard (diff review of step 5, item 4).
    let finite = gs_pen.width.is_finite();
    if gs && finite {
        return (show, gs_pen);
    }
    if similar && finite {
        let s = (a64 * a64 + b64 * b64).sqrt();
        let divisor = if dashed && s.is_finite() && s > 0.0 {
            s
        } else {
            1.0
        };
        return (
            show,
            super::stroke::Pen {
                dash_divisor: divisor,
                differs: divisor != 1.0,
                ..gs_pen
            },
        );
    }
    (
        state.ctm.gs,
        super::stroke::Pen {
            width: state.line.width.abs() as f32,
            dash_divisor: 1.0,
            differs: hw > 0.0 || dashed,
        },
    )
}

/// The union frame.
/// Rows in the frame (the cost of a pass over the rows of the set).
fn rect_rows(rect: &PixelRect) -> u64 {
    (i64::from(rect.y1) - i64::from(rect.y0)).max(0) as u64
}

fn union_rect(a: &PixelRect, b: &PixelRect) -> PixelRect {
    PixelRect {
        x0: a.x0.min(b.x0),
        y0: a.y0.min(b.y0),
        x1: a.x1.max(b.x1),
        y1: a.y1.max(b.y1),
    }
}

/// The operand number by the gs reading (`research/21` §1.1).
fn number(object: &ifpdf_model::Object) -> Option<f64> {
    match object {
        ifpdf_model::Object::Int(v) => Some(*v as f64),
        ifpdf_model::Object::Real(v) => Some(f64::from(v.gs().0)),
        _ => None,
    }
}

/// A glyph failure: a font refusal (into the list) or a page error.
enum Fail {
    Refusal(Refusal),
    Error(Error),
}

impl From<Refusal> for Fail {
    fn from(refusal: Refusal) -> Self {
        Fail::Refusal(refusal)
    }
}

/// The kind of a Type 3 font without the entries Table 110 requires, substituted and not drawn
/// (S1-263 P5-6; brief S1-280 P1, S4).
const TYPE3_SUBSTITUTED: &str = "font outside the map: Type 3 without /Encoding or /FontBBox";

/// The kind of a glyph whose position is unknown: no width (R7).
const NO_WIDTH: &str = "glyph position is unknown: no width";

/// The note of a show left out by font input the standard forbids: the kind and the clause of
/// ISO 32000-2 (brief S1-280 P1, S4).
fn forbidden_text(kind: &str, clause: &str) -> String {
    format!("{kind} (ISO 32000-2 {clause}): the show is not drawn")
}

/// The list entry of a font refusal (brief S1-18, R11; S1-255, I10): a font the engine does not
/// draw (outside the map, a broken program, one it does not draw, an unusable CMap) is under the
/// font key [`FONT`], a later one under `R8+`; a limit or a model error is no entry.
pub(crate) fn refused_font(refusal: Refusal, feature: Feature) -> Option<Refused> {
    let (task, feature, kind) = match refusal {
        Refusal::Limit { .. } | Refusal::Pdf(_) => return None,
        Refusal::Unmapped(_) => (FONT, Feature::TextUnembedded, refusal.to_string()),
        Refusal::Broken(_) => (FONT, feature, refusal.to_string()),
        Refusal::GsOnly(why) => (FONT, feature, why.to_string()),
        Refusal::CMap(why) => (FONT, feature, why),
        Refusal::Later(why) => ("R8+", feature, why.to_string()),
    };
    Some(Refused {
        task,
        feature,
        kind,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// §3: (c + 128) >> 8 — rounding a half up, for negatives too.
    #[test]
    fn integral_origin_rounds_half_up() {
        assert_eq!(integral([10 * 256 + 128, 50 * 256 + 127]), [11, 50]);
        assert_eq!(integral([-3 * 256 - 77, -128]), [-3, 0]);
        assert_eq!(integral([i64::MAX, i64::MIN]), [i32::MAX, i32::MIN]);
    }

    /// §8 item 6: 0.001 · the smallest non-zero modulus, no more than flatness, < 0.2 — 0.
    #[test]
    fn char_flatness_rule() {
        let near = |a: f64, b: f64| (a - b).abs() < 1e-12;
        assert!(near(
            char_flatness([300.0, 0.0, 0.0, -300.0, 5.0, 5.0], 1.0),
            0.3
        ));
        assert!(near(
            char_flatness([1500.0, 0.0, 0.0, -2000.0, 0.0, 0.0], 1.0),
            1.0
        ));
        assert!(near(
            char_flatness([1500.0, 0.0, 0.0, -2000.0, 0.0, 0.0], 0.5),
            0.5
        ));
        assert_eq!(char_flatness([100.0, 0.0, 0.0, -100.0, 0.0, 0.0], 1.0), 0.0);
        assert!(near(
            char_flatness([0.0, 900.0, -400.0, 0.0, 0.0, 0.0], 1.0),
            0.4
        ));
    }
}
