//! PDF fonts by the Ghostscript 10.08.0 rules: the font program and the map of non-embedded fonts
//! (R5), glyph selection (R6), widths from the program (R7), the glyph by FAPI from the 16.16
//! character matrix (R8), caches and limits (R12).
//!
//!
//! FreeType is used only through the facade `ifpdf-freetype`; its types do not leak out, except
//! `Library` (created by the page render, R14). The transcendental functions come from the crate
//! `libm` (decision 2026-11-28).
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

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::sync::Arc;

use ifpdf_content::cmap::CMapFault;
use ifpdf_content::{Font, FontKind, Substitute};
use ifpdf_freetype::Face;
use ifpdf_model::{Document, Name};

mod bytes;
mod cff;
pub mod cidtable;
pub mod cjk;
pub mod embed;
mod encodings;
pub mod fontmap;
mod glyph;
mod info;
mod lru;
mod outline;
mod program;
pub mod scale;
mod select;
mod sfnt;
mod type1;
mod unicode;

pub use cff::CidMatrices;
pub use ifpdf_freetype::Library;
pub use outline::{Outline, OutlineKey, OutlineSegment, OutlineSource, control_bbox};
pub use program::{Format, Key};
pub use scale::{Resolution, would_cache};
pub use select::Pick;
pub use sfnt::{OpenType, open_type};
pub use type1::PRIVATE_MATRIX;
pub use unicode::{FontBox, Source};

use info::Info;
use lru::Lru;
use program::Fault;
use select::{CID_NOTDEF_CLAUSE, Hint, Selector};

/// The limits of `ifpdf-font` (R12).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limits {
    pub freetype: ifpdf_freetype::Limits,
    /// The caches of faces and glyphs, in bytes.
    pub cache: usize,
    /// Glyph requests per page.
    pub loads: u64,
    /// Changes of the character matrix of a font per page.
    pub sizes: u64,
    /// The bytes of programs decompressed and prepared per page (a substitute once), with repeats
    /// after a face is evicted from the cache (a page where fonts in a cycle outnumber what the cache
    /// holds would otherwise decompress them in a cycle without a limit), and the decompression work
    /// of `CIDToGIDMap` and `/ToUnicode`: the data read and the output of every filter of a chain,
    /// also of a stream that fails.
    ///
    pub programs: u64,
    /// The bytes of font information outside the caches per page: names, `/Differences`,
    /// `CIDToGIDMap`, rules and the glyph selection memory.
    pub held: usize,
    /// Width fitting is left out (tests only): none.
    #[doc(hidden)]
    pub no_fit: bool,
    /// The CID → Unicode table is left out: a CID substitution takes GID = CID (tests and
    /// stand only): none.
    #[doc(hidden)]
    pub no_cid_table: bool,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            freetype: ifpdf_freetype::Limits::default(),
            cache: 64 << 20,
            loads: 1 << 22,
            sizes: 1 << 20,
            programs: 1 << 30,
            held: 128 << 20,
            no_fit: false,
            no_cid_table: false,
        }
    }
}

/// A refusal: the font or glyph is not drawn (R5, R11).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// A non-embedded font for which no substitute file is found. `Symbol`, `ZapfDingbats` and a
    /// CID font without its program are substituted as the others are.
    Unmapped(Name),
    /// A broken program (bounds, R5).
    Broken(&'static str),
    /// gs draws, we do not.
    GsOnly(&'static str),
    /// The Type0 CMap is unknown or its stream was not parsed: the kind and the text with the
    /// CMap name.
    CMap(CMapFault),
    /// 'R8+': a kind not drawn yet, such as a FontMatrix in an unmeasured form or a glyph without
    /// an outline.
    Later(Cow<'static, str>),
    /// A limit is exhausted: what and how much.
    Limit {
        what: &'static str,
        limit: u64,
    },
    Pdf(ifpdf_model::Error),
}

impl Refusal {
    fn from_fault(fault: Fault) -> Self {
        match fault {
            Fault::Broken(why) => Refusal::Broken(why),
            Fault::Later(why) => Refusal::Later(why.into()),
            Fault::GsOnly(why) => Refusal::GsOnly(why),
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::Unmapped(name) => write!(f, "font outside the map /{}", escape(name)),
            Refusal::Broken(why) => write!(f, "broken font program ({why})"),
            Refusal::GsOnly(why) => write!(f, "font not drawn: {why}"),
            Refusal::CMap(why) => write!(f, "font not drawn: {why}"),
            Refusal::Later(why) => write!(f, "not supported yet: {why}"),
            Refusal::Limit { what, limit } => write!(f, "limit {what}: {limit}"),
            Refusal::Pdf(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Refusal {}

/// A PDF name for text: printable ASCII as is, other bytes as `#xx`.
fn escape(name: &Name) -> String {
    name.as_bytes()
        .iter()
        .map(|&b| {
            if b.is_ascii_graphic() && b != b'#' {
                char::from(b).to_string()
            } else {
                format!("#{b:02x}")
            }
        })
        .collect()
}

/// The font program (R5).
#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    pub format: Format,
    /// The original FontMatrix (TrueType: the identity): §4.1, §13.
    pub matrix: [f64; 6],
    pub cid: bool,
    /// OpenType `CFF2` table: `Format::TrueType` with `NO_HINTING`, ppem 1000, and GID-indexed CID
    /// routing.
    cff2: bool,
    /// TrueType with `glyf` whose bitmap-strike tables were stripped so FreeType treats it as
    /// scalable (Row 10a).
    stripped_strikes: bool,
    /// A substitution for a non-embedded font: the map file (a class 2 warning).
    pub substitute: Option<&'static str>,
    /// How the substitution was chosen: the map name, a gs alias or the flags.
    pub how: Option<Substitute>,
    /// Width fitting of the substitution by flags: the FontMatrix factor r = Sw/Sf < 1 on both
    /// axes, negative or tiny included; `None` means no fitting.
    ///
    pub fit: Option<f64>,
    /// The type by bytes did not match the descriptor key (a class 2 warning).
    pub mismatch: bool,
    /// The matrices of the glyphs and of the `/W` widths of CIDFontType0 (CFF): `None` if it
    /// is not CFF or FDSelect is not readable.
    pub cid_widths: Option<Arc<CidMatrices>>,
    /// The advance scales of a CID-keyed CFF with a FontMatrix in an FD.
    advances: Option<Arc<cff::FdAdvances>>,
    /// The program holds Multiple Master data: CFF (12, 24) or Type 1 `/Blend`. Under `/MMType1`
    /// it is read as an ordinary Type 1 program, as gs does.
    pub masters: bool,
    /// The embedded program is of a measured broken shape and is read as not embedded, as gs
    /// does, or holds `/WeightVector` (D9, [`WEIGHT_VECTOR`]): the fault text. The other fields
    /// describe the substitute.
    pub unread: Option<&'static str>,
    /// `/WeightVector` in the clear text of an embedded Type 1 program.
    weight_vector: bool,
    /// The embedded program was read after a repair, as gs reads it: the text of the render's
    /// `pdf.gs_repair` note ([`PRIVATE_MATRIX`]). The raised glyph count is told by
    /// [`Fonts::repairs`].
    pub repaired: Option<&'static str>,
    /// The embedded program was read by the standard where gs reads it otherwise: the clauses,
    /// given with each glyph picked ([`Fonts::by_standard`]).
    clauses: program::Clauses,
    /// The `maxp.numGlyphs` a simple TrueType program says, where the face has it raised
    /// ([`GLYPHS_RAISED`], `Fonts::install`).
    said_glyphs: Option<u32>,
}

impl Program {
    /// The matrix of the outline of glyph `gid`: the FontMatrix of the program, and for a CID-keyed
    /// CFF with a FontMatrix in an FD that of the FD × the top one ([`CidMatrices`]; `gid` is a CID
    /// there, [`Pick::gid`]). A translation is that of the program's FontMatrix. `None`: a glyph of
    /// a CID-keyed program under a matrix without an inverse, which leaves no marks; the other
    /// glyphs have theirs.
    fn glyph_matrix(&self, gid: u32) -> Result<Option<[f64; 6]>, Refusal> {
        let matrix = match &self.advances {
            None => self.matrix,
            Some(_) => {
                let [xx, xy, yx, yy] = self
                    .cid_widths
                    .as_ref()
                    .and_then(|m| m.of_cid(gid))
                    .ok_or(Refusal::Broken("CFF: FDSelect not readable"))?
                    .map(f64::from);
                [xx, xy, yx, yy, self.matrix[4], self.matrix[5]]
            }
        };
        let flat = self.cid && ifpdf_content::Matrix::new(matrix).singular();
        Ok((!flat).then_some(matrix))
    }
}

/// A TrueType program that holds bitmaps only: ISO 32000-2 Table 124 requires `glyf` and `loca` of a
/// `/FontFile2`. FreeType opens it and refuses every size; gs draws nothing of it. A program with
/// `glyf` that FreeType opens the same way, its strikes beside an outline of `.notdef` alone
/// (`src/truetype/ttobjs.c` 2.15.0, `tt_check_single_notdef`), is valid: it keeps the refusal of
/// the size, [`Refusal::GsOnly`].
const BITMAPS_ONLY: &str = "TrueType: no glyf table, bitmaps only";

/// The [`Fonts::repairs`] text of an embedded simple TrueType program whose `loca` holds more
/// glyphs than `maxp.numGlyphs` says.
pub const GLYPHS_RAISED: &str = "maxp.numGlyphs below the glyph count of loca: raised to it";

/// The [`Program::unread`] text of an embedded Type 1 program with `/WeightVector`.
///
pub const WEIGHT_VECTOR: &str = "Multiple Master program: /WeightVector";

/// The glyph width from the program (R7).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    /// `linearHoriAdvance` in program units.
    pub units: i64,
    /// `linearVertAdvance` in program units.
    pub vertical: i64,
    /// The width in 1/1000 em: TrueType is units·1000/upem; Type 1 and CFF are
    /// units·hypot(FontMatrix·(1, 0))·1000, the FontMatrix of a CID-keyed CFF with a matrix in an
    /// FD being FD × top dictionary for the FD of the glyph.
    pub advance: f64,
}

/// An outline segment of a glyph: 24.8 from the integer origin, the y axis down (§8).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Seg {
    Move([i64; 2]),
    Line([i64; 2]),
    Cubic([i64; 2], [i64; 2], [i64; 2]),
}

/// The glyph bitmap (§6.3, §7): the top-left pixel is (ox + x, oy + y) from the integer origin (ox,
/// oy), rows top to bottom, `pitch` bytes, the most significant bit on the left.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct GlyphBitmap {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub rows: u32,
    pub pitch: u32,
    pub bits: Vec<u8>,
    /// Whether the glyph falls into the gs cache (§9): no is the quirk of §7.3 at the edge.
    pub cached: bool,
}

/// The glyph image.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum GlyphImage {
    Bitmap(GlyphBitmap),
    Outline(Vec<Seg>),
    Empty,
}

impl GlyphImage {
    fn weight(&self) -> usize {
        64 + match self {
            GlyphImage::Bitmap(b) => b.bits.len(),
            GlyphImage::Outline(segs) => segs.len() * std::mem::size_of::<Seg>(),
            GlyphImage::Empty => 0,
        }
    }
}

/// The page count (R12).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Spent {
    pub loads: u64,
    pub sizes: u64,
    /// Program bytes with repeats (`Limits::programs`).
    pub programs: u64,
    pub opcodes: u64,
    /// The outline work of FreeType (`ifpdf_freetype::Limits::outline_work`).
    pub outline_work: u64,
    pub runs: u64,
    /// The bytes of the caches, FreeType and the font information (`Limits::held`).
    pub memory: usize,
    /// The bytes of the face and glyph caches.
    pub cache: usize,
    /// The peak of the program decompression buffer (the old and new capacity on growth): temporary
    /// memory beyond `memory` (a Flate bomb, step 6 A8).
    pub decode: usize,
}

/// A page count kept by both the data parsing and the glyph choice: the bytes of data
/// (`Limits::held`) and of programs with decompression work (`Limits::programs`).
pub(crate) struct Meter {
    held: usize,
    held_limit: usize,
    programs: u64,
    programs_limit: u64,
}

impl Meter {
    /// `bytes` of data into the `held` count; over the limit — `Limit`.
    pub(crate) fn hold(&mut self, bytes: usize) -> Result<(), Refusal> {
        self.room(bytes)?;
        self.held += bytes;
        Ok(())
    }

    /// Whether the rest of `held` is enough for `bytes` (without counting).
    pub(crate) fn room(&self, bytes: usize) -> Result<(), Refusal> {
        if self.held.saturating_add(bytes) > self.held_limit {
            return Err(Refusal::Limit {
                what: "held",
                limit: self.held_limit as u64,
            });
        }
        Ok(())
    }

    /// `bytes` of programs or of decompression work into the `programs` count.
    pub(crate) fn work(&mut self, bytes: u64) -> Result<(), Refusal> {
        self.programs = self.programs.saturating_add(bytes);
        if self.programs > self.programs_limit {
            return Err(Refusal::Limit {
                what: "programs",
                limit: self.programs_limit,
            });
        }
        Ok(())
    }
}

/// Bytes of an entry of the glyph-choice memory (`State::picks`): the pair and the table's control
/// byte.
const PICK_WEIGHT: usize = std::mem::size_of::<(u32, (Pick, Option<&'static str>))>() + 1;

/// The font's state on a page (not evicted: small).
struct State {
    /// Holds the `Arc` so that the address key does not go to another font.
    _font: Arc<Font>,
    info: Option<Info>,
    outcome: Result<Program, Refusal>,
    selector: Option<Selector>,
    /// gs's reading rules and the standard's clause where the choice by the standard differs:
    /// `None` for CID fonts (the rules are the same).
    gs: Option<(Selector, &'static str)>,
    untricked: bool,
    /// The code choice and the standard's clause, if gs's glyph is different.
    picks: HashMap<u32, (Pick, Option<&'static str>)>,
    /// The name of a Type 1 or CFF program, read once ([`Fonts::program_name`]).
    name: Option<Vec<u8>>,
    /// The last character matrix and the bits of the resolution axes ([`Fonts::count_size`]).
    size: Option<([i32; 4], [u64; 2])>,
}

struct Slot<'l> {
    face: Face<'l>,
    /// The glyph matrix and the bits of the resolution axes under which the face is set.
    size: Option<([i32; 4], [u64; 2])>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct GlyphKey {
    font: usize,
    gid: u32,
    char_tm: [i32; 4],
    /// The bits of the resolution axes.
    res: [u64; 2],
}

/// The message of the `ifpdf-cos` inflater error for a bad zlib header and for deflate data that
/// do not decode after a valid one; class B takes only the first.
const FLATE_UNREADABLE: &str = "unreadable FlateDecode";
/// The `pdf.by_standard` clauses of glyph choice: the glyph by the standard is not the one gs
/// has.
const TRUETYPE_CLAUSE: &str = "TrueType glyph selection (ISO 32000-1 §9.6.6.4, Table 115)";
const TYPE1_CLAUSE: &str = "Type 1 encoding (ISO 32000-1 §9.6.6.1, §9.6.6.2, Table 111, Table 114)";
const SUBSTITUTE_CLAUSE: &str =
    "built-in encoding of a non-embedded Type 1 (ISO 32000-2 9.6.5.1, Table 112, Annex D.1)";

/// The fonts of one page render (R14).
pub struct Fonts<'d, 'l> {
    doc: &'d Document,
    library: &'l Library,
    limits: Limits,
    states: HashMap<usize, State>,
    faces: Lru<usize, Slot<'l>>,
    glyphs: Lru<GlyphKey, GlyphImage>,
    loads: u64,
    sizes: u64,
    meter: Meter,
    memo: info::Memo,
    /// The substitutes opened on the page, by file.
    substitutes: HashMap<&'static str, Shared>,
    /// The peak of the program decompression buffer: the old and new capacity on growth (a Flate
    /// bomb, step 6 A8): `Spent::decode`.
    transient: usize,
    /// The standard clauses of the page's selected glyphs where the gs glyph is different.
    standard: BTreeSet<&'static str>,
    /// The names of the fonts with a selected glyph past the count their program says
    /// ([`Fonts::repairs`]).
    raised: BTreeSet<String>,
    /// The Unicode chain of text extraction: per font, the warnings of `/ToUnicode` streams that
    /// were given (the stream, the text), the warnings not yet taken.
    text: HashMap<usize, unicode::TextFont>,
    text_told: BTreeSet<(Option<ifpdf_model::ObjId>, String)>,
    text_notes: Vec<ifpdf_model::Warning>,
}

/// The charge to `programs` of one more opening of a substitute that the page holds already, where
/// its length is not smaller: the program is not prepared again, an opening costs about 0.3 ms.
///
const REOPEN: usize = 128 << 10;

/// A substitute ready for FreeType: one copy for all fonts of the page.
#[derive(Clone)]
struct Shared {
    bytes: Arc<[u8]>,
    matrix: [f64; 6],
}

/// The face opened while reading the program: into the cache without a second decompression.
struct Opened<'l> {
    face: Face<'l>,
    /// The bytes of the face.
    bytes: Arc<[u8]>,
    before: usize,
    /// The `cmap` subtables of a TrueType file ([`sfnt::cmap_records`]).
    cmaps: Option<Vec<(u16, u16)>>,
}

/// The `/BaseFont` for warning texts ([`Fonts::base_font`]).
fn printable(info: &Info) -> String {
    escape(&Name::new(info.base_font.clone()))
}

/// The file's `cmap` subtables — only for TrueType (rules of §12.2).
fn cmaps_of(program: &Program, bytes: &[u8]) -> Option<Vec<(u16, u16)>> {
    (program.format == Format::TrueType)
        .then(|| sfnt::cmap_records(bytes))
        .flatten()
}

/// The name of a Type 1 or CFF program: Type 1 by `/FontName`, CFF by its Name INDEX, also when
/// an OpenType file wraps it; none for TrueType outlines.
fn program_name(program: &Program, bytes: &[u8]) -> Option<Vec<u8>> {
    match program.format {
        Format::Type1 => type1::font_name(bytes),
        Format::Cff => cff::font_name(bytes),
        Format::TrueType => None,
    }
}

fn key_of(font: &Arc<Font>) -> usize {
    Arc::as_ptr(font) as *const () as usize
}

/// A refusal of the rasteriser. A program it does not open for a missing table that ISO 32000-2
/// Table 124 (`/FontFile2`: `glyf`, `head`, `hhea`, `hmtx`, `loca`, `maxp`) requires is outside its
/// format: [`Refusal::Broken`] (measure `p3f`: gs draws none of a program without `loca` or a
/// bitmap-only one, and draws a program without `hhea` or `hmtx` as neither the program nor the
/// font without it). The codes: FreeType `fterrdef.h`,
/// https://freetype.org/freetype2/docs/reference/ft2-error_code_values.html.
pub(crate) fn face_error(e: &ifpdf_freetype::Error) -> Refusal {
    match (e.kind, e.code) {
        (ifpdf_freetype::ErrorKind::Limit, _) => Refusal::Limit {
            what: "freetype",
            limit: 0,
        },
        (ifpdf_freetype::ErrorKind::Malformed, 0x8E) => {
            Refusal::Broken("font rasteriser: a required table is missing")
        }
        (ifpdf_freetype::ErrorKind::Malformed, 0x8F) => {
            Refusal::Broken("font rasteriser: hhea table missing")
        }
        (ifpdf_freetype::ErrorKind::Malformed, 0x90) => {
            Refusal::Broken("font rasteriser: loca table missing")
        }
        (ifpdf_freetype::ErrorKind::Malformed, 0x93) => {
            Refusal::Broken("font rasteriser: hmtx table missing")
        }
        _ => Refusal::GsOnly("the font rasteriser did not open the face"),
    }
}

impl<'d, 'l> Fonts<'d, 'l> {
    pub fn new(doc: &'d Document, library: &'l Library, limits: &Limits) -> Result<Self, Refusal> {
        Ok(Self {
            doc,
            library,
            limits: limits.clone(),
            states: HashMap::new(),
            faces: Lru::new(),
            glyphs: Lru::new(),
            loads: 0,
            transient: 0,
            sizes: 0,
            meter: Meter {
                held: 0,
                held_limit: limits.held,
                programs: 0,
                programs_limit: limits.programs,
            },
            memo: info::Memo::default(),
            substitutes: HashMap::new(),
            standard: BTreeSet::new(),
            raised: BTreeSet::new(),
            text: HashMap::new(),
            text_told: BTreeSet::new(),
            text_notes: Vec::new(),
        })
    }

    /// The standard clauses (`pdf.by_standard`): the glyphs selected on the page whose gs glyph
    /// is different, one clause per rule kind.
    pub fn by_standard(&self) -> Vec<&'static str> {
        self.standard.iter().copied().collect()
    }

    /// The repairs that changed a glyph selected on the page (`pdf.gs_repair`): the font's name as
    /// [`Fonts::base_font`] gives it and [`GLYPHS_RAISED`], for a glyph at or past the count its
    /// program says. A font whose selected glyphs all lie within it is not here: they are drawn as
    /// without the repair.
    pub fn repairs(&self) -> Vec<(String, &'static str)> {
        self.raised
            .iter()
            .map(|name| (name.clone(), GLYPHS_RAISED))
            .collect()
    }

    /// The font program: the kind and the substitution (R5).
    pub fn program(&mut self, font: &Arc<Font>) -> Result<Program, Refusal> {
        self.state(font);
        let key = key_of(font);
        self.states
            .get(&key)
            .map(|s| s.outcome.clone())
            .unwrap_or(Err(Refusal::Broken("no font state")))
    }

    /// The `/BaseFont` of the font for warning texts: printable ASCII as is, other bytes as `#xx`;
    /// `None` means no information.
    pub fn base_font(&mut self, font: &Arc<Font>) -> Option<String> {
        self.state(font);
        self.states.get(&key_of(font))?.info.as_ref().map(printable)
    }

    /// The glyph width of a code from the program (R7, §13).
    pub fn metrics(&mut self, font: &Arc<Font>, code: u32) -> Result<Metrics, Refusal> {
        self.count_load()?;
        let program = self.program(font)?;
        let key = key_of(font);
        let pick = self.pick(font, code)?;
        let library = self.library;
        let (Some(state), Some(slot)) = (self.states.get_mut(&key), self.faces.get(&key)) else {
            return Err(Refusal::Broken("no font face"));
        };
        // The width is `linearHoriAdvance` without hinting, independent of the size; the face needs
        // a size only until the first glyph.
        if slot.size.is_none() {
            size_face(slot, METRICS_TM, Resolution::from(72))?;
        }
        let cid = state.info.as_ref().is_some_and(|i| i.cid.is_some());
        let flags =
            glyph::flags(program.format, cid, program.cff2) | ifpdf_freetype::LoadFlags::NO_HINTING;
        // LLP64: glyph coordinates are not needed for the width — `linearHoriAdvance` with
        // `LINEAR_DESIGN` in program units, unscaled (`FT_Load_Glyph`, `src/base/ftobjs.c` 2.15.0);
        // the size is checked in `size_face`.
        let loaded = glyph::load(&mut slot.face, pick.gid, flags, &mut state.untricked, None)?;
        let _ = library;
        let (units, vertical) =
            loaded.map_or((0, 0), |l| (l.linear_advance, l.linear_vert_advance));
        let advance = match program.format {
            Format::TrueType => units as f64 * 1000.0 / f64::from(slot.face.units_per_em().max(1)),
            Format::Type1 | Format::Cff => match &program.advances {
                Some(advances) => {
                    let scale = advances.of_index(pick.gid).map_err(Refusal::from_fault)?;
                    units as f64 * scale
                }
                None => units as f64 * libm::hypot(program.matrix[0], program.matrix[1]) * 1000.0,
            },
        };
        Ok(Metrics {
            units,
            vertical,
            advance,
        })
    }

    /// The matrix M = FD × CIDFont (the linear part xx, xy, yx, yy in `f32`) of the glyph of a code
    /// for a CIDFontType0 with a CFF program: FD is by the FDSelect of the glyph of CID `code`
    /// (Identity). `None` if it is not a CIDFontType0 or FDSelect is not readable. The code itself is
    /// asked: the glyph is not chosen yet, its choice by the string code ([`Fonts::cid_code`]) comes
    /// later and holds to the end of the page.
    pub fn cid_matrix(&mut self, font: &Arc<Font>, code: u32) -> Result<Option<[f32; 4]>, Refusal> {
        let program = self.program(font)?;
        let cff = self
            .states
            .get(&key_of(font))
            .and_then(|s| s.info.as_ref())
            .and_then(|i| i.cid.as_ref())
            .is_some_and(|c| !c.truetype);
        if !cff || program.format != Format::Cff {
            return Ok(None);
        }
        Ok(program.cid_widths.and_then(|w| w.of_cid(code)))
    }

    /// The glyph of a code with the 16.16 character matrix (§4.2, FreeType order: xx, xy, yx, yy)
    /// and the resolution `res` (per axis, [`Resolution`]): §4.3–§9.
    pub fn glyph_at(
        &mut self,
        font: &Arc<Font>,
        code: u32,
        char_tm: [i32; 4],
        res: impl Into<Resolution>,
    ) -> Result<GlyphImage, Refusal> {
        let res = res.into();
        self.count_load()?;
        let program = self.program(font)?;
        let key = key_of(font);
        self.count_size(key, char_tm, res)?;
        let pick = self.pick(font, code)?;
        if !pick.draw {
            return Ok(GlyphImage::Empty);
        }
        let gkey = GlyphKey {
            font: key,
            gid: pick.gid,
            char_tm,
            res: res.bits(),
        };
        if let Some(image) = self.glyphs.get(&gkey) {
            return Ok(image.clone());
        }
        let image = self.render(key, &program, pick.gid, char_tm, res)?;
        let weight = image.weight();
        let room = self.limits.cache.saturating_sub(self.faces.bytes());
        if weight <= room {
            self.glyphs.insert(gkey, image.clone(), weight);
            self.glyphs.shrink(room, None);
        }
        Ok(image)
    }

    /// The glyph of a code with the show matrix `show` = Trm × the CTM of the gs chain (`f32`):
    /// char_tm = FontMatrix × show, then char_tm × diag(f32(1/f32(rx/72)), f32(1/f32(ry/72))) by
    /// the chaining of the gs matrices, 16.16 by §4.2, then [`Fonts::glyph_at`]. A char_tm past 16.16
    /// gives the outline of [`Fonts::overflow`].
    pub fn glyph(
        &mut self,
        font: &Arc<Font>,
        code: u32,
        show: [f32; 6],
        res: impl Into<Resolution>,
    ) -> Result<GlyphImage, Refusal> {
        let res = res.into();
        let matrix = self.matrix_of(font, code)?;
        match char_tm(matrix, show, res) {
            Some(char_tm) => self.glyph_at(font, code, char_tm, res),
            None => {
                let segments = self.overflow(font, code, matrix, show, res)?;
                Ok(if segments.is_empty() {
                    GlyphImage::Empty
                } else {
                    GlyphImage::Outline(segments)
                })
            }
        }
    }

    /// The glyph path for `Tr` 1, 2, 4–7 (§11.1): the outline of §8 at the same matrix at the
    /// **exact** origin `origin` (24.8 device, y down), without the threshold of §6.2; second-order
    /// curves per §8 item 4 from the glyph origin. A char_tm past 16.16: [`Fonts::overflow`].
    pub fn charpath(
        &mut self,
        font: &Arc<Font>,
        code: u32,
        show: [f32; 6],
        res: impl Into<Resolution>,
        origin: [i64; 2],
    ) -> Result<Vec<Seg>, Refusal> {
        let res = res.into();
        let matrix = self.matrix_of(font, code)?;
        let segments = match char_tm(matrix, show, res) {
            Some(char_tm) => self.outline_at(font, code, char_tm, res)?,
            None => self.overflow(font, code, matrix, show, res)?,
        };
        // Saturating addition: the start arrives saturated.
        let shift = |p: [i64; 2]| {
            [
                p[0].saturating_add(origin[0]),
                p[1].saturating_add(origin[1]),
            ]
        };
        Ok(segments.into_iter().map(|s| map_seg(s, shift)).collect())
    }

    /// The matrix of the glyph of a code ([`Program::glyph_matrix`]). Only a program whose glyphs
    /// have unlike matrices chooses the glyph for it. A glyph without one is refused alone.
    fn matrix_of(&mut self, font: &Arc<Font>, code: u32) -> Result<[f64; 6], Refusal> {
        let program = self.program(font)?;
        let gid = match program.advances {
            Some(_) => self.pick(font, code)?.gid,
            None => 0,
        };
        program
            .glyph_matrix(gid)?
            .ok_or(Refusal::Broken("CFF: FontMatrix without an inverse"))
    }

    /// The 16.16 overflow of the glyph matrix: the outline through the engine's own transform,
    /// with no fixed-point limit. The outline is taken at the show matrix scaled by 2^-k, the
    /// first k whose char_tm fits 16.16 (a power of two scales the `f32` chain exactly), and its
    /// 24.8 points are scaled back by 2^k in `i64`.
    fn overflow(
        &mut self,
        font: &Arc<Font>,
        code: u32,
        matrix: [f64; 6],
        show: [f32; 6],
        res: Resolution,
    ) -> Result<Vec<Seg>, Refusal> {
        for k in 1..62 {
            let s = 0.5f32.powi(k);
            let small = [
                show[0] * s,
                show[1] * s,
                show[2] * s,
                show[3] * s,
                show[4],
                show[5],
            ];
            if let Some(char_tm) = char_tm(matrix, small, res) {
                let segments = self.outline_at(font, code, char_tm, res)?;
                let up = |p: [i64; 2]| [p[0].saturating_mul(1 << k), p[1].saturating_mul(1 << k)];
                return Ok(segments.into_iter().map(|s| map_seg(s, up)).collect());
            }
        }
        Err(Refusal::Later(
            "16.16 overflow of the glyph matrix: no scale fits".into(),
        ))
    }

    /// The outline of a code at `char_tm` (24.8 device, y down, from the glyph origin).
    fn outline_at(
        &mut self,
        font: &Arc<Font>,
        code: u32,
        char_tm: [i32; 4],
        res: Resolution,
    ) -> Result<Vec<Seg>, Refusal> {
        self.count_load()?;
        let program = self.program(font)?;
        let key = key_of(font);
        self.count_size(key, char_tm, res)?;
        let pick = self.pick(font, code)?;
        if !pick.draw {
            return Ok(Vec::new());
        }
        let (Some(state), Some(slot)) = (self.states.get_mut(&key), self.faces.get(&key)) else {
            return Err(Refusal::Broken("no font face"));
        };
        let scaled = size_face(slot, char_tm, res)?;
        let cid = state.info.as_ref().is_some_and(|i| i.cid.is_some());
        let flags = glyph::flags(program.format, cid, program.cff2);
        let guard = llp64_glyph(&slot.face, scaled);
        let loaded = glyph::load(
            &mut slot.face,
            pick.gid,
            flags,
            &mut state.untricked,
            Some(&guard),
        )?;
        if loaded.is_none() {
            return Ok(Vec::new());
        }
        let segments = slot.face.outline().map_err(|e| face_error(&e))?;
        Ok(glyph::outline(&segments))
    }

    /// The glyph of a code by §12 without loading (for the A3 rules).
    #[doc(hidden)]
    pub fn pick_glyph(&mut self, font: &Arc<Font>, code: u32) -> Result<Pick, Refusal> {
        self.program(font)?;
        self.pick(font, code)
    }

    /// The glyph name of the program (for the A3 rules); `None` means no names.
    #[doc(hidden)]
    pub fn glyph_name(&mut self, font: &Arc<Font>, gid: u32) -> Option<String> {
        self.program(font).ok()?;
        let key = key_of(font);
        self.face(key).ok()?;
        self.faces.get(&key)?.face.glyph_name(gid).ok().flatten()
    }

    /// Whether an answer may depend on an earlier load beside the choice by a CID's first code
    /// ([`Fonts::cid_code`]): a face lost its tricky mark on a load, or a program left
    /// something a later one may read ([`Library::remembered`]), as bytecode that moved points
    /// of the twilight zone. A charstring that used the CFF operator `random` is counted too,
    /// though a later load no longer depends on it.
    pub fn loads_remembered(&self) -> bool {
        self.library.remembered() > 0 || self.states.values().any(|state| state.untricked)
    }

    /// The page count.
    pub fn spent(&self) -> Spent {
        let ft = self.library.spent();
        let cache = self.faces.bytes() + self.glyphs.bytes();
        Spent {
            loads: self.loads,
            sizes: self.sizes,
            programs: self.meter.programs,
            opcodes: ft.opcodes,
            outline_work: ft.outline_work,
            runs: ft.runs,
            memory: cache + ft.memory + self.meter.held,
            cache,
            decode: self.transient,
        }
    }

    /// The count `sizes` (R12): a change of the character matrix or of the resolution axis bits of a
    /// font, for `glyph_at` and `charpath` by one counter. A face keeps its size, so fonts in turn
    /// at fixed sizes cost nothing. The count is logical: it does not depend on the caches, and every
    /// real size change of a face (`size_face`) goes after such a change or after a face open, which
    /// `loads` counts.
    fn count_size(
        &mut self,
        key: usize,
        char_tm: [i32; 4],
        res: Resolution,
    ) -> Result<(), Refusal> {
        let state = self
            .states
            .get_mut(&key)
            .ok_or(Refusal::Broken("no font state"))?;
        let size = Some((char_tm, res.bits()));
        if state.size != size {
            self.sizes += 1;
            if self.sizes > self.limits.sizes {
                return Err(Refusal::Limit {
                    what: "sizes",
                    limit: self.limits.sizes,
                });
            }
            state.size = size;
        }
        Ok(())
    }

    fn count_load(&mut self) -> Result<(), Refusal> {
        self.loads += 1;
        if self.loads > self.limits.loads {
            return Err(Refusal::Limit {
                what: "loads",
                limit: self.limits.loads,
            });
        }
        Ok(())
    }

    /// The font state: the information and the program outcome (once per font).
    fn state(&mut self, font: &Arc<Font>) {
        let key = key_of(font);
        if self.states.contains_key(&key) {
            return;
        }
        let (info, outcome, opened, name) = match self.read(font) {
            Ok((info, program, opened, name)) => (Some(info), Ok(program), Some(opened), name),
            Err((info, refusal)) => (info, Err(refusal), None, None),
        };
        self.states.insert(
            key,
            State {
                _font: Arc::clone(font),
                info,
                outcome,
                selector: None,
                gs: None,
                untricked: false,
                picks: HashMap::new(),
                name,
                size: None,
            },
        );
        if let Some(opened) = opened
            && let Some(Ok(program)) = self.states.get(&key).map(|s| s.outcome.clone())
        {
            // A refusal here (no data) will repeat at the first access to the face.
            let _ = self.install(key, &program, opened);
            if matches!(program.how, Some(Substitute::Flags(_))) {
                self.fit(font, key);
            }
        }
    }

    /// Width fitting of the substitution by flags: over the codes 96…122 inside FirstChar…LastChar
    /// in ascending order, the nonzero `/Widths` W(c) as gs reads them (single precision) of the
    /// glyphs that exist in the substituted font (the glyph by the gs rules, without a page
    /// selection entry). Sw = Σ W(c)·0.001 and Sf = Σ linear advance / upem, both in `f64` in that
    /// order, both in em; r = Sw/Sf. Sw ≠ 0, Sf ≠ 0 and r < 1 mean FontMatrix × r on both axes,
    /// with no lower bound (r < 0 turns the glyph by 180° about its origin, a tiny r leaves nothing
    /// to fill); the shifts stay by `/Widths`. An Sw of exactly 0.0 means no fitting. The factor
    /// 0.001 is that of a TrueType substitute: every flags substitute of the map is a Liberation
    /// TrueType program. A face error means no fitting (the glyphs of the same font will give a
    /// refusal on show).
    ///
    fn fit(&mut self, font: &Arc<Font>, key: usize) {
        if self.limits.no_fit {
            return;
        }
        let (Some(state), Some(slot)) = (self.states.get_mut(&key), self.faces.get(&key)) else {
            return;
        };
        let Some(selector) = state
            .gs
            .as_ref()
            .map(|(gs, _)| gs)
            .or(state.selector.as_ref())
        else {
            return;
        };
        if slot.size.is_none() && size_face(slot, METRICS_TM, Resolution::from(72)).is_err() {
            return;
        }
        selector.apply(&mut slot.face);
        let upem = f64::from(slot.face.units_per_em().max(1));
        let flags =
            glyph::flags(Format::TrueType, false, false) | ifpdf_freetype::LoadFlags::NO_HINTING;
        let (mut sw, mut sf) = (0.0f64, 0.0f64);
        for code in 96u32..=122 {
            let Some(w) = font.listed_width_gs(code).filter(|w| *w != 0.0) else {
                continue;
            };
            let Ok((pick, _)) = selector.pick(&mut slot.face, code, Hint::default(), None) else {
                continue;
            };
            if pick.gid == 0 {
                continue;
            }
            let Ok(Some(loaded)) =
                glyph::load(&mut slot.face, pick.gid, flags, &mut state.untricked, None)
            else {
                continue;
            };
            sw += f64::from(w) * 0.001;
            sf += loaded.linear_advance as f64 / upem;
        }
        if let Some(sel) = state.selector.as_ref() {
            sel.apply(&mut slot.face);
        }
        let k = sw / sf;
        if sw != 0.0
            && sf != 0.0
            && k < 1.0
            && let Ok(program) = &mut state.outcome
        {
            program.matrix = [k, 0.0, 0.0, k, 0.0, 0.0];
            program.fit = Some(k);
        }
    }

    #[allow(clippy::type_complexity, clippy::result_large_err)]
    fn read(
        &mut self,
        font: &Arc<Font>,
    ) -> Result<(Info, Program, Opened<'l>, Option<Vec<u8>>), (Option<Info>, Refusal)> {
        // A non-embedded MMType1 is substituted as the same dictionary under `/Type1` (ISO
        // 32000-2 §9.6.2.3; gs draws it so); an embedded one is drawn like Type 1.
        //
        if font.kind == FontKind::Type3 {
            return Err((None, Refusal::Later("Type 3 is not a program".into())));
        }
        let budget = self.limits.freetype.program_bytes;
        let info = info::read(
            self.doc,
            &font.value,
            budget,
            &mut self.memo,
            &mut self.meter,
        )
        .map_err(|r| (None, r))?;
        if let Some(fault) = font.cmap_fault() {
            return Err((Some(info), Refusal::CMap(fault.clone())));
        }
        let (bytes, mut program) = match self.bytes_of(&info, font.substitute) {
            Ok(v) => v,
            Err(r) => {
                let failure = match &r {
                    Refusal::Broken(why) => Some(program::Failure::Fault(why)),
                    // Only the measured shape (`bk_flate_bad`): `/FlateDecode` alone and a bad
                    // zlib header; any other filter or decode error keeps the refusal.
                    Refusal::Pdf(e)
                        if e.kind == ifpdf_model::ErrorKind::Malformed
                            && e.message == FLATE_UNREADABLE
                            && info.program.as_ref().is_some_and(|(stream, _)| {
                                info::flate_bad_header(self.doc, stream)
                            }) =>
                    {
                        Some(program::Failure::Undecoded)
                    }
                    _ => None,
                };
                return match failure.and_then(|f| self.unread(font, &info, f)) {
                    Some(why) => self.unembedded(font, info, why, None),
                    None => Err((Some(info), r)),
                };
            }
        };
        // `/WeightVector` in an embedded Type 1 program: gs says the embedded font is invalid and
        // draws the same font without a program, under `/Type1` and `/MMType1` alike, whatever
        // else the clear text holds; decided before FreeType opens the program (`mm_bb` does not
        // open). Masters without it (`/Blend`, CFF (12, 24)) are drawn as an ordinary Type 1
        // program, as gs does (D9).
        if program.weight_vector
            && info.cid.is_none()
            && matches!(font.kind, FontKind::Type1 | FontKind::MMType1)
            && matches!(info.program, Some((_, Key::FontFile)))
        {
            if !self.doc.gs_stop() {
                return self.unembedded(font, info, WEIGHT_VECTOR, None);
            }
            // Under `-dPDFSTOPONERROR` gs draws the font without a program of an unknown name and
            // flags 32, whatever its own name and `/Flags` (32 and 34; 0, 4, 6, 33 and 96).
            //
            let unknown = ifpdf_content::substitute::choose(b"", 32);
            return self.unembedded(font, info, WEIGHT_VECTOR, Some(unknown));
        }
        // The `/W` width matrices and the FDs by glyph (up to 64 Ki each) count into `held`, once per
        // font.
        let widths = program.cid_widths.as_ref().map_or(0, |w| w.weight())
            + program.advances.as_ref().map_or(0, |a| a.weight());
        if let Err(r) = self.meter.hold(widths) {
            return Err((Some(info), r));
        }
        // Opening: the program passed the bounds, but FreeType does not open it — 'gs draws, we do
        // not' (R5), or a D1 shape. The opened face goes into the cache (`install`) without a
        // second decompression.
        match self.open(bytes, &program) {
            Ok((opened, _))
                if program.format == Format::TrueType
                    && !program.cff2
                    && !opened.face.is_scalable()
                    && matches!(sfnt::has_glyf(&opened.bytes), Ok(false)) =>
            {
                Err((Some(info), Refusal::Broken(BITMAPS_ONLY)))
            }
            Ok((opened, name))
                if program.format == Format::TrueType
                    && !program.cff2
                    && !opened.face.is_scalable()
                    && matches!(sfnt::has_glyf(&opened.bytes), Ok(true)) =>
            {
                if let Some(stripped) = sfnt::strip_bitmap_strikes(&opened.bytes) {
                    let stripped: Arc<[u8]> = Arc::from(stripped);
                    if let Ok((reopened, reopened_name)) = self.open(stripped, &program)
                        && reopened.face.is_scalable()
                    {
                        program.stripped_strikes = true;
                        return Ok((info, program, reopened, reopened_name));
                    }
                }
                Ok((info, program, opened, name))
            }
            Ok((opened, name)) => Ok((info, program, opened, name)),
            Err(e) => {
                let failure = (e.kind == ifpdf_freetype::ErrorKind::Malformed)
                    .then_some(program::Failure::Unopened(e.code));
                match failure.and_then(|f| self.unread(font, &info, f)) {
                    Some(why) => self.unembedded(font, info, why, None),
                    None => Err((Some(info), face_error(&e))),
                }
            }
        }
    }

    /// A face of the program bytes, with the `cmap` subtables and the program name.
    fn open(
        &mut self,
        bytes: Arc<[u8]>,
        program: &Program,
    ) -> Result<(Opened<'l>, Option<Vec<u8>>), ifpdf_freetype::Error> {
        let before = self.library.memory();
        let cmaps = cmaps_of(program, &bytes);
        let name = program_name(program, &bytes);
        let face = Face::new(self.library, Arc::clone(&bytes))?;
        Ok((
            Opened {
                face,
                bytes,
                before,
                cmaps,
            },
            name,
        ))
    }

    /// The note text of an embedded program of a D1 shape, or `None` when the refusal stays: not
    /// a listed shape, or class A under the stop variant of the gs reading.
    fn unread(&self, font: &Font, info: &Info, failure: program::Failure) -> Option<&'static str> {
        let (_, key) = info.program.as_ref()?;
        let holder = match (&info.cid, font.kind) {
            (Some(cid), _) if cid.truetype => program::Holder::CidType2,
            (Some(_), _) => program::Holder::CidType0,
            (None, FontKind::TrueType) => program::Holder::TrueType,
            (None, FontKind::Type1) => program::Holder::Type1,
            (None, FontKind::MMType1) => program::Holder::MMType1,
            (None, _) => return None,
        };
        match program::unread(holder, *key, failure)? {
            (program::Class::A, _) if self.doc.gs_stop() => None,
            (_, why) => Some(why),
        }
    }

    /// A font of a D1 shape read as not embedded: the stored `Info` has no program, so the
    /// substitute is that of the same font without a program, and a reopen after an eviction
    /// opens it again. `substitute` replaces that choice (D9 under the stop variant); a reopen
    /// takes it from [`Program::how`].
    #[allow(clippy::type_complexity, clippy::result_large_err)]
    fn unembedded(
        &mut self,
        font: &Font,
        info: Info,
        why: &'static str,
        substitute: Option<Substitute>,
    ) -> Result<(Info, Program, Opened<'l>, Option<Vec<u8>>), (Option<Info>, Refusal)> {
        let budget = self.limits.freetype.program_bytes;
        let info = info::without_program(
            self.doc,
            &font.value,
            info,
            budget,
            &mut self.memo,
            &mut self.meter,
        )
        .map_err(|r| (None, r))?;
        let (bytes, mut program) = match self.bytes_of(&info, substitute.or(font.substitute)) {
            Ok(v) => v,
            Err(r) => return Err((Some(info), r)),
        };
        program.unread = Some(why);
        match self.open(bytes, &program) {
            Ok((opened, name)) => Ok((info, program, opened, name)),
            Err(e) => Err((Some(info), face_error(&e))),
        }
    }

    /// The substitute `file` of `size` bytes, made by `prepare` at its first opening on the page:
    /// that one counts the size into `programs`, a further one at most [`REOPEN`].
    fn substitute(
        &mut self,
        file: &'static str,
        size: usize,
        prepare: impl FnOnce() -> Result<Shared, Refusal>,
    ) -> Result<Shared, Refusal> {
        if let Some(shared) = self.substitutes.get(file) {
            self.meter.work(size.min(REOPEN) as u64)?;
            return Ok(shared.clone());
        }
        self.meter.work(size as u64)?;
        let shared = prepare()?;
        self.substitutes.insert(file, shared.clone());
        Ok(shared)
    }

    /// The program bytes for FreeType and its description (a substitution by the map). Each call is
    /// counted into `programs`: the first open and the repeats after a face is evicted.
    fn bytes_of(
        &mut self,
        info: &Info,
        substitute: Option<Substitute>,
    ) -> Result<(Arc<[u8]>, Program), Refusal> {
        let budget = self.limits.freetype.program_bytes;
        match &info.program {
            Some((stream, key)) => {
                // Past the limit the other fonts of the page decode nothing more.
                self.meter.work(0)?;
                let decoded = info::decode(self.doc, stream, budget);
                self.transient = self.transient.max(decoded.peak);
                self.meter.work(decoded.spent)?;
                let data = decoded.data?;
                if data.len() > budget {
                    return Err(Refusal::Limit {
                        what: "program_bytes",
                        limit: budget as u64,
                    });
                }
                let p = program::prepare(&data, *key).map_err(Refusal::from_fault)?;
                Ok((
                    p.bytes,
                    Program {
                        format: p.format,
                        matrix: p.matrix,
                        cid: p.cid,
                        cff2: p.cff2,
                        stripped_strikes: false,
                        substitute: None,
                        how: None,
                        fit: None,
                        mismatch: p.mismatch,
                        cid_widths: p.widths,
                        advances: p.advances,
                        masters: p.masters,
                        unread: None,
                        weight_vector: p.weight_vector,
                        repaired: p.repaired,
                        clauses: p.clauses,
                        said_glyphs: None,
                    },
                ))
            }
            // A non-embedded CID font — PDFE CJK Sans.
            None if info.cid.is_some() => {
                let bytes = cjk::bytes().map_err(|_| Refusal::Broken("PDFE CJK Sans blob"))?;
                let shared = self.substitute(cjk::FILE, bytes.len(), || {
                    Ok(Shared {
                        bytes: Arc::clone(&bytes),
                        matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                    })
                })?;
                Ok((
                    shared.bytes,
                    Program {
                        format: Format::TrueType,
                        matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                        cid: false,
                        cff2: false,
                        stripped_strikes: false,
                        substitute: Some(cjk::FILE),
                        how: Some(Substitute::Cjk),
                        fit: None,
                        mismatch: false,
                        cid_widths: None,
                        advances: None,
                        masters: false,
                        unread: None,
                        weight_vector: false,
                        repaired: None,
                        clauses: [None; 2],
                        said_glyphs: None,
                    },
                ))
            }
            // Substitution — the same function as for data.
            None => match substitute
                .or_else(|| {
                    Some(ifpdf_content::substitute::choose(
                        &info.base_font,
                        info.flags,
                    ))
                })
                .and_then(|chosen| Some((chosen.file().and_then(fontmap::bytes)?, chosen)))
            {
                Some(((file, bytes), chosen)) => {
                    // Symbol, ZapfDingbats — a Type 1 program with the built-in encoding D.5, D.6,
                    // and for ZapfDingbats also AFM codes 128–141: the glyph is the PS programs
                    // branch; bytes and FontMatrix as for an embedded Type 1 (`program::prepare`,
                    // §4.1, §13).
                    let symbolic = matches!(chosen, Substitute::Symbolic(_));
                    let Shared { bytes, matrix } = self.substitute(file, bytes.len(), || {
                        if symbolic {
                            let p = program::prepare(bytes, Key::FontFile)
                                .map_err(Refusal::from_fault)?;
                            return Ok(Shared {
                                bytes: p.bytes,
                                matrix: p.matrix,
                            });
                        }
                        Ok(Shared {
                            bytes: Arc::from(bytes),
                            matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                        })
                    })?;
                    let format = if symbolic {
                        Format::Type1
                    } else {
                        Format::TrueType
                    };
                    Ok((
                        bytes,
                        Program {
                            format,
                            matrix,
                            cid: false,
                            cff2: false,
                            stripped_strikes: false,
                            substitute: Some(file),
                            how: Some(chosen),
                            fit: None,
                            mismatch: false,
                            cid_widths: None,
                            advances: None,
                            masters: false,
                            unread: None,
                            weight_vector: false,
                            repaired: None,
                            clauses: [None; 2],
                            said_glyphs: None,
                        },
                    ))
                }
                None => Err(Refusal::Unmapped(Name::new(info.base_font.clone()))),
            },
        }
    }

    /// The font face in the cache (open again after eviction).
    fn face(&mut self, key: usize) -> Result<(), Refusal> {
        if self.faces.contains(&key) {
            return Ok(());
        }
        let (info, substitute, raised, stripped_strikes) = self
            .states
            .get(&key)
            .and_then(|s| {
                // A program read as not embedded keeps the substitute of its first read (D9 under
                // the stop variant takes another than the font's own).
                let program = s.outcome.as_ref().ok();
                let chosen = program.filter(|p| p.unread.is_some());
                Some((
                    s.info.clone()?,
                    chosen.and_then(|p| p.how).or(s._font.substitute),
                    program.is_some_and(|p| p.said_glyphs.is_some()),
                    program.is_some_and(|p| p.stripped_strikes),
                ))
            })
            .ok_or(Refusal::Broken("no font information"))?;
        let (mut bytes, mut program) = self.bytes_of(&info, substitute)?;
        if stripped_strikes && let Some(stripped) = sfnt::strip_bitmap_strikes(&bytes) {
            bytes = Arc::from(stripped);
            program.stripped_strikes = true;
        }
        if raised && let Some(raise) = sfnt::glyph_count(&bytes) {
            raise.apply(Arc::make_mut(&mut bytes));
        }
        let before = self.library.memory();
        let cmaps = cmaps_of(&program, &bytes);
        let face = Face::new(self.library, Arc::clone(&bytes)).map_err(|e| face_error(&e))?;
        self.install(
            key,
            &program,
            Opened {
                face,
                bytes,
                before,
                cmaps,
            },
        )
    }

    /// An open face into the cache: removing tricky, the selection rules, evicting the old. A
    /// simple TrueType whose rules come out nonsymbolic is opened again with the glyph count of
    /// `loca` where `maxp` says less. Any other keeps the program's count, for the components of a
    /// composite too, as gs does: a symbolic font, and a CIDFontType2, whose GID past the count is
    /// CID 0 (ISO 32000-2 9.7.6.3).
    fn install(
        &mut self,
        key: usize,
        program: &Program,
        opened: Opened<'l>,
    ) -> Result<(), Refusal> {
        let Opened {
            mut face,
            mut bytes,
            before,
            cmaps,
        } = opened;
        let state = self
            .states
            .get_mut(&key)
            .ok_or(Refusal::Broken("no font state"))?;
        let info = state
            .info
            .clone()
            .ok_or(Refusal::Broken("no font information"))?;
        if state.untricked {
            face.untrick();
        }
        match &state.selector {
            Some(sel) => sel.apply(&mut face),
            None => {
                let truetype = program.format == Format::TrueType;
                // gs's rules first: the standard's rules choose the face's cmap last.
                let gs = info.cid.is_none().then(|| {
                    // Type 1 substitution (Symbol, ZapfDingbats) — the same clause for any
                    // `/Subtype`.
                    let symbolic = matches!(program.how, Some(Substitute::Symbolic(_)));
                    let clause = if info.program.is_none() && (info.type1 || symbolic) {
                        SUBSTITUTE_CLAUSE
                    } else if truetype {
                        TRUETYPE_CLAUSE
                    } else {
                        TYPE1_CLAUSE
                    };
                    let gs = Selector::new(
                        &info,
                        &mut face,
                        truetype,
                        program.cff2,
                        cmaps.as_deref(),
                        true,
                        None,
                    );
                    (gs, clause)
                });
                let cids = (info.cid.is_some() && program.cid)
                    .then(|| cff::sorted_cids(&bytes))
                    .transpose()
                    .map_err(Refusal::from_fault)?;
                let mut selector = Selector::new(
                    &info,
                    &mut face,
                    truetype,
                    program.cff2,
                    cmaps.as_deref(),
                    false,
                    cids,
                );
                if self.limits.no_cid_table {
                    selector.drop_cid_table();
                }
                // Choice rules — once per font, counted into `held`.
                let weight = selector.weight() + gs.as_ref().map_or(0, |(gs, _)| gs.weight());
                self.meter.hold(weight)?;
                if info.program.is_some()
                    && selector.nonsymbolic()
                    && let Some(raise) = sfnt::glyph_count(&bytes)
                {
                    // The old face lets the program go first: its count is set in place.
                    drop(face);
                    raise.apply(Arc::make_mut(&mut bytes));
                    face = match Face::new(self.library, Arc::clone(&bytes)) {
                        Ok(face) => face,
                        Err(e) => {
                            // Kept as the font's outcome: the next show does not open it again.
                            let refusal = face_error(&e);
                            state.outcome = Err(refusal.clone());
                            return Err(refusal);
                        }
                    };
                    selector.apply(&mut face);
                    if let Ok(program) = &mut state.outcome {
                        program.said_glyphs = Some(raise.said);
                    }
                }
                state.selector = Some(selector);
                state.gs = gs;
            }
        }
        // The bytes of a substitute lie once for all its faces (`Fonts::substitutes`).
        let own = if program.substitute.is_some() {
            0
        } else {
            bytes.len()
        };
        let weight = own + self.library.memory().saturating_sub(before);
        self.faces.insert(key, Slot { face, size: None }, weight);
        self.faces.shrink(self.limits.cache, Some(&key));
        let room = self.limits.cache.saturating_sub(self.faces.bytes());
        self.glyphs.shrink(room, None);
        Ok(())
    }

    /// The glyph of a code (§12), with the memory by code.
    fn pick(&mut self, font: &Arc<Font>, code: u32) -> Result<Pick, Refusal> {
        self.pick_with(font, code, None)
    }

    /// The code of a CID font string before the show: the CID glyph is selected by the code `raw`
    /// of length `len` (the substitution `/ToUnicode`, the notdef entry of a CID without a glyph)
    /// and remembered to the end of the page: as in gs, the CID glyph holds by the first code
    /// (measurement). `true` means the substitution glyph is empty (`.notdef` or the empty glyphs
    /// 1…[`cjk::PAD`]).
    pub fn cid_code(
        &mut self,
        font: &Arc<Font>,
        cid: u32,
        raw: u64,
        len: u8,
    ) -> Result<bool, Refusal> {
        let program = self.program(font)?;
        let pick = self.pick_with(font, cid, Some((raw, len)))?;
        Ok(program.how == Some(Substitute::Cjk)
            && (!pick.draw || (1..=cjk::PAD).contains(&pick.gid)))
    }

    fn pick_with(
        &mut self,
        font: &Arc<Font>,
        code: u32,
        raw: Option<(u64, u8)>,
    ) -> Result<Pick, Refusal> {
        let key = key_of(font);
        self.face(key)?;
        let (Some(state), Some(slot)) = (self.states.get_mut(&key), self.faces.get(&key)) else {
            return Err(Refusal::Broken("no font face"));
        };
        if let Ok(program) = &state.outcome {
            self.standard.extend(program.clauses.iter().flatten());
        }
        if let Some(&(pick, clause)) = state.picks.get(&code) {
            if let Some(clause) = clause {
                self.standard.insert(clause);
            }
            return Ok(pick);
        }
        let selector = state
            .selector
            .as_ref()
            .ok_or(Refusal::Broken("no selection rules"))?;
        let hint = Hint {
            raw,
            notdef: raw.and_then(|(raw, len)| font.notdef_cid(raw, len)),
        };
        let said = state.outcome.as_ref().ok().and_then(|p| p.said_glyphs);
        let (pick, differs) = selector.pick(&mut slot.face, code, hint, said)?;
        if said.is_some_and(|said| pick.gid >= said)
            && let Some(info) = &state.info
        {
            self.raised.insert(printable(info));
        }
        // The gs glyph — by gs's rules on the same face, then the standard's cmap back. The
        // FreeType limit is an error; any other gs refusal means a different glyph.
        let clause = match &state.gs {
            _ if differs => Some(CID_NOTDEF_CLAUSE),
            Some((gs, clause)) => {
                gs.apply(&mut slot.face);
                let theirs = gs.pick(&mut slot.face, code, Hint::default(), said);
                selector.apply(&mut slot.face);
                match theirs {
                    Ok((theirs, _)) if theirs == pick => None,
                    Err(limit @ Refusal::Limit { .. }) => return Err(limit),
                    _ => Some(*clause),
                }
            }
            None => None,
        };
        if let Some(clause) = clause {
            self.standard.insert(clause);
        }
        // The choice memory counts into `held` by table growth.
        let before = state.picks.capacity();
        state.picks.insert(code, (pick, clause));
        let grown = state.picks.capacity().saturating_sub(before);
        self.meter.hold(grown * PICK_WEIGHT)?;
        Ok(pick)
    }

    fn render(
        &mut self,
        key: usize,
        program: &Program,
        gid: u32,
        char_tm: [i32; 4],
        res: Resolution,
    ) -> Result<GlyphImage, Refusal> {
        let (Some(state), Some(slot)) = (self.states.get_mut(&key), self.faces.get(&key)) else {
            return Err(Refusal::Broken("no font face"));
        };
        let m = char_tm.map(i64::from);
        let scaled = size_face(slot, char_tm, res)?;
        let cid = state.info.as_ref().is_some_and(|i| i.cid.is_some());
        let flags = glyph::flags(program.format, cid, program.cff2);
        let guard = llp64_glyph(&slot.face, scaled);
        let Some(loaded) = glyph::load(
            &mut slot.face,
            gid,
            flags,
            &mut state.untricked,
            Some(&guard),
        )?
        else {
            return Ok(GlyphImage::Empty);
        };
        if !scale::is_bitmap(loaded.cbox, res) {
            let segments = slot.face.outline().map_err(|e| face_error(&e))?;
            return Ok(GlyphImage::Outline(glyph::outline(&segments)));
        }
        let cdim = cdim(&slot.face, &loaded, &scaled, m, res, cid || program.cid);
        let bitmap = slot
            .face
            .render_mono(glyph::ppem(program.format, program.cff2))
            .map_err(|e| face_error(&e))?;
        Ok(GlyphImage::Bitmap(GlyphBitmap {
            x: bitmap.left,
            y: -bitmap.top,
            width: bitmap.width,
            rows: bitmap.rows,
            pitch: bitmap.pitch,
            bits: bitmap.bits,
            cached: would_cache(cdim, res),
        }))
    }
}

/// The glyph matrix for widths (`metrics`): 100 pt at 72 ppi; the width does not depend on it
/// (`linearHoriAdvance`, `LINEAR_DESIGN`, no hinting). Not 1000 pt: for Type 1 and CFF a face with
/// an identity FontMatrix (upem 1) runs up to 512 px in the §4.3 decomposition, and the FreeType scale
/// 32 768·65 536 = 2³¹ does not fit `FT_Long` on LLP64 — widths from the program would be refused
/// on Windows (CI 46187696178).
pub(crate) const METRICS_TM: [i32; 4] = [100 << 16, 0, 0, 100 << 16];

/// The face's size and matrix from the glyph matrix (§4.3) — the only place of `FT_Set_Char_Size`
/// and `FT_Set_Transform`; FreeType is called only on a real change (`slot.size`).
fn size_face(
    slot: &mut Slot<'_>,
    char_tm: [i32; 4],
    res: Resolution,
) -> Result<scale::Scaled, Refusal> {
    let scaled = scale::decompose(char_tm.map(i64::from), res, slot.face.units_per_em());
    llp64_size(
        ifpdf_freetype::long_bits(),
        &scaled,
        slot.face.units_per_em(),
    )?;
    if slot.size != Some((char_tm, res.bits())) {
        slot.face
            .set_size(scaled.size, scaled.size, scaled.xr, scaled.yr)
            .map_err(|e| face_error(&e))?;
        slot.face.set_transform(scaled.matrix);
        slot.size = Some((char_tm, res.bits()));
    }
    Ok(scaled)
}

/// A refusal on LLP64 (`FT_Long` of `bits` bits), where FreeType would diverge from the 64-bit one
/// already at the size ([`scale::llp64_size_overflow`]): a page is never silently drawn
/// differently from Linux and macOS (principle 5). The glyph's coordinates are checked by
/// [`glyph::Llp64`] before loading.
pub(crate) fn llp64_size(bits: u32, scaled: &scale::Scaled, upem: u16) -> Result<(), Refusal> {
    if bits == 32 && scale::llp64_size_overflow(scaled, upem) {
        return Err(glyph::llp64_refusal());
    }
    Ok(())
}

/// A glyph check on LLP64 at the `scaled` size of the face `face` ([`glyph::Llp64`]).
fn llp64_glyph(face: &Face<'_>, scaled: scale::Scaled) -> glyph::Llp64 {
    glyph::Llp64 {
        bits: ifpdf_freetype::long_bits(),
        scaled,
        upem: face.units_per_em(),
    }
}

/// A segment with every point mapped by `f`.
fn map_seg(seg: Seg, f: impl Fn([i64; 2]) -> [i64; 2]) -> Seg {
    match seg {
        Seg::Move(p) => Seg::Move(f(p)),
        Seg::Line(p) => Seg::Line(f(p)),
        Seg::Cubic(a, b, c) => Seg::Cubic(f(a), f(b), f(c)),
    }
}

/// The 16.16 FreeType character matrix (xx, xy, yx, yy) from the program's FontMatrix and the show
/// matrix (§4.1–§4.2): the products are `ifpdf_content::Matrix`, rounded away from zero; `None`
/// means an int32 overflow.
pub fn char_tm(
    font_matrix: [f64; 6],
    show: [f32; 6],
    res: impl Into<Resolution>,
) -> Option<[i32; 4]> {
    use ifpdf_content::Matrix;
    let show = Matrix::read(show.map(f64::from), show.map(f64::from));
    // Division by resolution — by inversion in the float32 of the matrix R = diag(f32(rx/72),
    // f32(ry/72)): multipliers f32(1/f32(r/72)), not 72/r in double (at the point size before the
    // jump of the box width across 64·j — R-M-150-bitmap). An axis below 1 (or not a number) is
    // taken as 1.
    let [inv_x, inv_y] = res.into().0.map(|r| {
        let axis = (r.max(1.0) / 72.0) as f32;
        f64::from((1.0 / f64::from(axis)) as f32)
    });
    let scale = Matrix::new(font_matrix)
        .then(&show)
        .then(&Matrix::new([inv_x, 0.0, 0.0, inv_y, 0.0, 0.0]));
    let [xx, xy, yx, yy, _, _] = scale.gs.map(f64::from);
    let fix = |v: f64| {
        let f = v * 65536.0;
        let r = if f >= 0.0 {
            (f + 0.5).trunc()
        } else {
            (f - 0.5).trunc()
        };
        (r.is_finite() && r >= f64::from(i32::MIN) && r <= f64::from(i32::MAX)).then_some(r as i32)
    };
    // m = [R(xx), −R(xy), R(yx), −R(yy)]; FreeType: xx = m0, xy = m2, yx = m1, yy = m3.
    let (m0, m1, m2, m3) = (
        fix(xx)?,
        fix(xy)?.checked_neg()?,
        fix(yx)?,
        fix(yy)?.checked_neg()?,
    );
    Some([m0, m2, m1, m3])
}

/// The glyph box in pixels for the cache decision (§9): the box of the glyph itself from the
/// FreeType metrics in program units (§5.1: v·upem·72/(size·resolution)), united with FontBBox (for
/// CID, without the union), through the glyph matrix.
fn cdim(
    face: &Face<'_>,
    loaded: &ifpdf_freetype::Loaded,
    scaled: &scale::Scaled,
    m: [i64; 4],
    res: Resolution,
    cid: bool,
) -> [f64; 2] {
    let upem = f64::from(face.units_per_em().max(1));
    let size = scaled.size.max(1) as f64;
    let to_units = |v: i64, res: u32| v as f64 * upem * 72.0 / (size * f64::from(res.max(1)));
    let mt = &loaded.metrics;
    let mut b = [
        to_units(mt.hori_bearing_x, scaled.xr),
        to_units(mt.hori_bearing_y - mt.height, scaled.yr),
        to_units(mt.hori_bearing_x + mt.width, scaled.xr),
        to_units(mt.hori_bearing_y, scaled.yr),
    ];
    if !cid {
        let f = face.bbox().map(|v| v as f64);
        b = [
            b[0].min(f[0]),
            b[1].min(f[1]),
            b[2].max(f[2]),
            b[3].max(f[3]),
        ];
    }
    // m = char_tm × R⁻¹ (§4.1): row x' — by rx, row y' — by ry.
    let [kx, ky] = res.0.map(|r| r / 72.0 / 65536.0 / upem);
    let [xx, xy, yx, yy] = [
        m[0] as f64 * kx,
        m[1] as f64 * kx,
        m[2] as f64 * ky,
        m[3] as f64 * ky,
    ];
    let corners = [[b[0], b[1]], [b[0], b[3]], [b[2], b[1]], [b[2], b[3]]];
    let pts = corners.map(|[x, y]| [xx * x + xy * y, yx * x + yy * y]);
    let ext = |axis: fn(&[f64; 2]) -> f64| {
        let lo = pts.iter().map(axis).fold(f64::INFINITY, f64::min);
        let hi = pts.iter().map(axis).fold(f64::NEG_INFINITY, f64::max);
        hi - lo
    };
    [ext(|p| p[0]), ext(|p| p[1])]
}

/// Corpus paths for the A5 check (step 2): program features without rendering.
#[doc(hidden)]
pub mod probe {
    use crate::program::Key;
    use crate::{cff, sfnt};

    /// `tt-nocmap` — TrueType without `cmap`; `cid-cff` — CID-keyed CFF without a FontMatrix in the
    /// Top DICT; `type1c-2048` — CFF with FontMatrix 1/2048.
    pub fn path(data: &[u8], key: Key) -> Option<&'static str> {
        match key {
            Key::FontFile2 => {
                sfnt::check_truetype(data).ok()?;
                sfnt::table(data, b"cmap")
                    .ok()?
                    .is_none()
                    .then_some("tt-nocmap")
            }
            Key::FontFile3CidType0C | Key::FontFile3Type1C | Key::FontFile3 => {
                let p = cff::parse(data).ok()?;
                let ros = p.entries.iter().any(|e| e.op == 1230);
                let matrix = p.entries.iter().find(|e| e.op == 1207);
                match (ros, matrix) {
                    (true, None) => Some("cid-cff"),
                    (false, Some(m)) => {
                        let v: Vec<f64> = m.operands.iter().map(|o| o.value).collect();
                        let k = 1.0 / 2048.0;
                        let near = |x: f64| (x - k).abs() < 1e-12;
                        matches!(v.as_slice(), [a, 0.0, 0.0, d, _, _] if near(*a) && near(*d))
                            .then_some("type1c-2048")
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// CIDs of a CID-keyed CFF by charset (without CID 0).
    pub fn cids(data: &[u8]) -> Vec<u32> {
        cff::cids(data).unwrap_or_default()
    }

    /// The FontMatrix of a CFF (bare or in an OpenType wrapper) for a dry run of the corpus:
    /// whether there is a ROS, the FontMatrix of the top dictionary and of each FD: `None` — no
    /// entry, `Some(None)` — broken. Not CFF or broken — `None`.
    #[allow(clippy::type_complexity)]
    pub fn font_matrices(
        data: &[u8],
    ) -> Option<(
        bool,
        Option<Option<[f64; 6]>>,
        Vec<Option<Option<[f64; 6]>>>,
    )> {
        if data.starts_with(b"OTTO") {
            return cff::font_matrices(&sfnt::extract_cff(data).ok()?).ok();
        }
        cff::font_matrices(data).ok()
    }
}

/// What the code went through since the last question, for the tests of its steps.
#[cfg(test)]
pub(crate) mod steps {
    use std::cell::Cell;

    #[derive(Clone, Copy)]
    pub(crate) enum Step {
        /// Items of `/Differences`, the code numbers too.
        Walked,
        /// Streams of a `CIDToGIDMap` or a `/ToUnicode` that were decoded.
        Decoded,
        /// Owners of an object the embedding looked at, and CIDs its rounds went through.
        Owners,
        /// Bytes of the dictionaries a plan copied.
        Copied,
    }

    thread_local! {
        static STEPS: [Cell<usize>; 4] = const { [const { Cell::new(0) }; 4] };
    }

    pub(crate) fn add(step: Step, count: usize) {
        STEPS.with(|steps| steps[step as usize].set(steps[step as usize].get() + count));
    }

    /// The count of `step` on this thread, which starts anew.
    pub(crate) fn take(step: Step) -> usize {
        STEPS.with(|steps| steps[step as usize].take())
    }
}

#[cfg(test)]
mod tests;
