//! The fonts for showing text: the codes and widths where the PDF gives them (§9.4.4, §9.7.4.3),
//! with the Ghostscript reading decisions. There are no font programs here: the widths from a
//! program are given by the sink ([`crate::Sink::width`]).
//!
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_model::{Error, ErrorKind, Name, ObjId, Object, Rect, Value};

use crate::cmap::{self, CMap, CMapFault, CMapFaultKind};
use crate::matrix::Matrix;
use crate::memo::{ENTRY, Memo, Place};
use crate::read::{FREE, Reads, gs_number, number, resolve};
use crate::substitute::Substitute;

/// A glyph of a showing: the code, the width in text space units (`w0` §9.4.4: `/Widths` / 1000,
/// for Type 3 through `/FontMatrix`; without widths in the PDF, from the program, the answer of
/// [`crate::Sink::width`]) and the `Trm` of the exact chain. Where there is no width it is `None`,
/// and the positions up to the next `Td`, `TD`, `Tm`, `T*`, `BT` are `None` too, in both chains.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glyph {
    pub code: u32,
    /// The code of a string (a big-endian value) and its length in bytes: for a simple font, a
    /// byte; for Type0, the code before the CMap (`/ToUnicode` of the substitution of a CID
    /// font).
    pub raw: u64,
    pub len: u8,
    pub width: Option<f64>,
    pub matrix: Option<Matrix>,
    /// The gs chain.
    pub gs: Option<GlyphGs>,
}

/// A glyph in the gs position chain: the start is the current device point (`f64`) rounded to 24.8
/// (`round½↑(v·256)`; for WMode 1, with the v offset by §10.4), and the showing matrix Trm × CTM
/// as `f32` (§4.1), one for the whole string. To a whole pixel (§3) the start is rounded by the
/// renderer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlyphGs {
    pub origin: [i64; 2],
    pub matrix: [f32; 6],
}

/// The kind of a font for showing and the census.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum FontKind {
    Type1,
    MMType1,
    TrueType,
    Type3,
    Type0,
}

/// The Type0 encoding.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CMapKind {
    IdentityH,
    IdentityV,
    /// A predefined CMap by name.
    Predefined(Name),
    /// A CMap stream.
    Stream,
}

/// A string code: the glyph choice, the value and the length.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Code {
    /// The glyph choice: a byte of a simple font, a CID of Type0.
    pub(crate) code: u32,
    /// The value of a string code (for Type0, before the CMap).
    pub(crate) raw: u64,
    /// The length of the code in bytes of the string.
    pub(crate) len: usize,
    /// An incomplete last Type0 code: CID 0, as gs does.
    pub(crate) partial: bool,
    /// An invalid or unmapped code: the CID by ISO 32000-1 §9.7.6.2–9.7.6.3; gs divides
    /// differently.
    pub(crate) by_standard: bool,
}

/// A dictionary number: exact and as gs reads it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Num {
    pub(crate) exact: f64,
    pub(crate) gs: f32,
}

impl Num {
    const fn new(value: f32) -> Num {
        Num {
            exact: value as f64,
            gs: value,
        }
    }

    fn of(object: &Object) -> Option<Num> {
        let exact = number(object)?;
        let (gs, _) = gs_number(object)?;
        Some(Num {
            exact,
            gs: gs as f32,
        })
    }
}

/// The font widths.
#[derive(Clone, Debug)]
enum Widths {
    /// A simple font: `/FirstChar`, `/LastChar`, `/Widths`, `/MissingWidth` (§13).
    Simple {
        first: i64,
        last: i64,
        widths: Vec<Num>,
        missing: Num,
    },
    /// Type0 with a known CMap: `/W` by CID (the first match, §12.4) and `/DW`.
    Cid { default: Num, ranges: Index<Num> },
    /// From the font program: a simple font without `/Widths`, or they are discarded (§13).
    Program,
    /// Not known: the CMap is unknown or not parsed (a font refusal).
    Unknown,
}

/// Where the width of a code comes from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Width {
    /// `/Widths` of a simple font: in thousandths (for Type 3, in glyph units).
    Widths(Num),
    /// `/W` or `/DW` of a CID font, in thousandths.
    Cid(Num),
    /// From the program: ask the sink.
    Program,
    Unknown,
}

/// The vertical metrics of WMode 1 (§10.4): `/DW2`, `/W2`.
#[derive(Clone, Debug)]
struct Vertical {
    /// `vy`, `w1y` from `/DW2`; the defaults are 880 and −1000.
    default: [Num; 2],
    /// `/W2`: `w1y`, `vx`, `vy`. `None` means an element not by Table 115: gs takes the metrics
    /// from the program (not measured); for us the positions are unknown.
    ranges: Option<Index<[Num; 3]>>,
}

/// The WMode 1 metrics of a code in thousandths: `w1y` and the vector `v`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct VMetrics {
    pub(crate) w1y: Num,
    pub(crate) vx: Num,
    pub(crate) vy: Num,
}

/// A CID segment: one value for all, or its own for each.
#[derive(Clone, Debug)]
struct Range<T> {
    first: u32,
    value: RangeValue<T>,
}

#[derive(Clone, Debug)]
enum RangeValue<T> {
    Same(T),
    Each(Vec<T>),
}

/// CID segments → a value with the gs rule 'the first match in array order' (§12.4, §10.4): pieces
/// without overlaps, each point belongs to the first segment in the file that covers it. Built in
/// O(n log n): the covered part is stored as merged intervals, each is merged once.
#[derive(Clone, Debug)]
struct Index<T> {
    ranges: Vec<Range<T>>,
    /// Pieces `[first, last]` → the number of the segment, ascending by `first`.
    pieces: Vec<(u32, u32, u32)>,
}

impl<T: Copy> Index<T> {
    /// Segments `(first, last, value)` in file order; empty ones (`last < first`) are skipped.
    fn new(ranges: Vec<(u32, u32, RangeValue<T>)>) -> Index<T> {
        let mut covered: BTreeMap<u64, u64> = BTreeMap::new();
        let mut pieces = Vec::new();
        let mut kept = Vec::new();
        for (first, last, value) in ranges {
            if last < first {
                continue;
            }
            let (a, b) = (u64::from(first), u64::from(last));
            let mut overlap: Vec<(u64, u64)> = Vec::new();
            if let Some((&s, &e)) = covered.range(..a).next_back()
                && e >= a
            {
                overlap.push((s, e));
            }
            overlap.extend(covered.range(a..=b).map(|(&s, &e)| (s, e)));
            let index = kept.len() as u32;
            let mut cursor = a;
            for &(s, e) in &overlap {
                if s > cursor {
                    pieces.push((cursor as u32, (s - 1) as u32, index));
                }
                cursor = cursor.max(e + 1);
            }
            if cursor <= b {
                pieces.push((cursor as u32, last, index));
            }
            let lo = overlap.first().map_or(a, |&(s, _)| s.min(a));
            let hi = overlap.last().map_or(b, |&(_, e)| e.max(b));
            for (s, _) in &overlap {
                covered.remove(s);
            }
            covered.insert(lo, hi);
            kept.push(Range { first, value });
        }
        pieces.sort_unstable_by_key(|piece| piece.0);
        Index {
            ranges: kept,
            pieces,
        }
    }

    fn get(&self, cid: u32) -> Option<T> {
        let at = self.pieces.partition_point(|piece| piece.0 <= cid);
        let &(_, last, index) = self.pieces.get(at.checked_sub(1)?)?;
        if cid > last {
            return None;
        }
        let range = self.ranges.get(index as usize)?;
        match &range.value {
            RangeValue::Same(value) => Some(*value),
            RangeValue::Each(values) => values.get((cid - range.first) as usize).copied(),
        }
    }

    /// The bytes of the segments and pieces: the elements by `size_of`.
    fn weight(&self) -> usize {
        let each = std::mem::size_of::<T>();
        std::mem::size_of::<(u32, u32, u32)>() * self.pieces.len()
            + self
                .ranges
                .iter()
                .map(|range| {
                    32 + match &range.value {
                        RangeValue::Same(_) => 0,
                        RangeValue::Each(values) => each * values.len(),
                    }
                })
                .sum::<usize>()
    }
}

/// Type 3: `/FontMatrix`, the glyph procedures by code.
#[derive(Clone, Debug)]
pub struct Type3 {
    pub matrix: [f64; 6],
    /// `/FontMatrix` as gs reads it.
    pub matrix_gs: [f32; 6],
    /// A degenerate `/FontMatrix` (A: SG9).
    pub degenerate: bool,
    /// The glyph procedure by code (§14): the name from `/Encoding` (`/Differences` over
    /// `/BaseEncoding`, without it StandardEncoding) → `/CharProcs`. The name from `/Differences`
    /// is not in `/CharProcs`: there is no glyph (ISO 32000-1 §9.6.5: 'no glyph shall be painted';
    /// gs draws `/.notdef`); a code outside `/Differences` (the encoding is not complete, the input
    /// violates Table 110) is as in gs: no procedure, `/.notdef`.
    pub procs: BTreeMap<u32, Value>,
    /// The codes whose `/CharProcs` value is not a stream (broken input, Table 110: the value
    /// 'shall be a content stream'): gs gives a showing operator error, the rest of the string is
    /// not drawn, the position is as before the operator (measurement: the `*-proc-*` cases of
    /// `ifpdf-render/tests/text.tsv`).
    pub broken: BTreeSet<u32>,
    /// Whether the font has its own `/Resources`.
    pub resources: bool,
    /// gs does not load the font and substitutes its own from the distribution (no `/Encoding`,
    /// the name `/ZapfDingbatsEncoding` or an unknown one): the renderer refuses with 'gs draws,
    /// we do not'.
    pub substituted: bool,
    /// The codes whose name from `/Differences` is not in `/CharProcs` while `/.notdef` is: by the
    /// standard there is no glyph, gs draws `/.notdef` (`pdf.by_standard`).
    pub(crate) gs_notdef: BTreeSet<u32>,
    /// `/MissingWidth` of the descriptor: the gs width of the codes outside FirstChar…LastChar (by
    /// the standard, 0, Table 110).
    pub(crate) gs_missing: f64,
}

/// The font of the `Tf` resource.
#[derive(Clone, Debug)]
pub struct Font {
    /// The font dictionary.
    pub value: Value,
    pub kind: FontKind,
    pub cmap: Option<CMapKind>,
    pub type3: Option<Type3>,
    /// Drawn with its own program: a `FontFile*` stream of the descriptor (for Type 0, of the
    /// descendant) whose first filter is not one of `UNDRAWN_FILTERS`; Type 3 always. A Type 0 font
    /// refused by CMap keeps `true` whatever the filter.
    pub embedded: bool,
    /// The substitution of a non-embedded font: a simple `Type1`, `MMType1`, `TrueType` is R6,
    /// Type0 with a non-embedded descendant is [`Substitute::Cjk`] (R7; for a refusal by CMap,
    /// `None`); for an embedded one and Type 3, `None`.
    ///
    pub substitute: Option<Substitute>,
    /// The parsed CMap of a Type0, not `Identity-*`; `Err` is the font refusal (an unknown
    /// name, a broken stream; R5).
    table: Option<Result<Arc<CMap>, CMapFault>>,
    widths: Widths,
    vertical: Option<Vertical>,
    /// The warnings of reading the font (code, text): set at `Tf`.
    pub(crate) notes: Vec<(&'static str, String)>,
    /// The filter name of a font program that gs cannot decode; the font is read as not
    /// embedded, and the run says so once, where it loads the font.
    pub(crate) unread: Option<Vec<u8>>,
    /// The `/FontBBox` of the descriptor (for Type 0, the descendant's; for Type 3, the font's own),
    /// in glyph space with its corners in order ([`font_box`]).
    pub(crate) bbox: Option<Rect>,
    /// The place of the dictionary: the key of the font memory and the owner of the resources of a
    /// direct Type 3.
    pub(crate) place: Place,
}

impl Font {
    /// The object of the font dictionary, if it is an indirect object (the object of the D3
    /// warning).
    pub fn object(&self) -> Option<ifpdf_model::ObjId> {
        match self.place {
            Place::Object(id) => Some(id),
            _ => None,
        }
    }

    /// The notdef entry of the CMap for the code `raw` of length `len` (Type0 not `Identity-*`;
    /// §9.7.6.3, paragraph 1: a CID without a glyph in the CIDFont). `None`: there is no entry or
    /// no CMap.
    pub fn notdef_cid(&self, raw: u64, len: u8) -> Option<u32> {
        match &self.table {
            Some(Ok(table)) => table.notdef_of(usize::from(len), raw),
            _ => None,
        }
    }

    /// An estimate of the bytes of a parsed font for `Spent::held`: the width indexes and the table
    /// of Type 3 procedures.
    pub(crate) fn weight(&self) -> usize {
        let widths = match &self.widths {
            Widths::Simple { widths, .. } => std::mem::size_of::<Num>() * widths.len(),
            Widths::Cid { ranges, .. } => ranges.weight(),
            Widths::Program | Widths::Unknown => 0,
        };
        let vertical = self
            .vertical
            .as_ref()
            .and_then(|v| v.ranges.as_ref())
            .map_or(0, |ranges| ranges.weight());
        let procs = self
            .type3
            .as_ref()
            .map_or(0, |type3| 2 * ENTRY * type3.procs.len());
        let notes: usize = self.notes.iter().map(|(_, text)| ENTRY + text.len()).sum();
        2 * ENTRY + widths + vertical + procs + notes
    }

    /// The bytes (an estimate) that a kept font holds and nothing in `known` does: the font, its CMap
    /// with the bases, the parsed object its dictionary lies in. Fonts share the last two, so each part
    /// goes into `known` by its address: that says something only while the part is alive, so `known`
    /// may not outlive the fonts.
    #[doc(hidden)]
    pub fn kept(&self, known: &mut BTreeSet<usize>) -> usize {
        let mut bytes = 0usize;
        let mut part = |address: usize, weight: &dyn Fn() -> usize| {
            let new = known.insert(address);
            if new {
                bytes = bytes.saturating_add(weight());
            }
            new
        };
        part(std::ptr::from_ref(self).addr(), &|| self.weight());
        let parsed = self.value.parsed();
        part(Arc::as_ptr(parsed).addr(), &|| {
            crate::read::parsed_bytes(parsed)
        });
        let mut at = self.table.as_ref().and_then(|table| table.as_ref().ok());
        while let Some(cmap) = at {
            // The bases of a known one are known.
            if !part(Arc::as_ptr(cmap).addr(), &|| cmap.weight()) {
                break;
            }
            at = cmap.base();
        }
        bytes
    }

    /// There are no widths in the PDF or they do not apply (the `font_program_metrics` feature):
    /// from the font program; for an unknown or broken CMap they are unknown.
    pub fn program_widths(&self) -> bool {
        matches!(self.widths, Widths::Program | Widths::Unknown)
    }

    /// The `/Widths` element of a code of a simple font in thousandths: only a code inside
    /// FirstChar…LastChar with an array element (the fit of the width of the substitution);
    /// otherwise `None`.
    pub fn listed_width(&self, code: u32) -> Option<f64> {
        let Widths::Simple {
            first,
            last,
            widths,
            ..
        } = &self.widths
        else {
            return None;
        };
        let code = i64::from(code);
        if code < *first || code > *last {
            return None;
        }
        let index = usize::try_from(code - first).ok()?;
        widths.get(index).map(|w| w.exact)
    }

    /// The `/Widths` element of a code as gs reads it: a real in single precision, an integer exact
    /// up to 2²⁴; the same codes as [`Font::listed_width`] (the width fit of a substitute).
    ///
    pub fn listed_width_gs(&self, code: u32) -> Option<f32> {
        let Widths::Simple {
            first,
            last,
            widths,
            ..
        } = &self.widths
        else {
            return None;
        };
        let code = i64::from(code);
        if code < *first || code > *last {
            return None;
        }
        let index = usize::try_from(code - first).ok()?;
        widths.get(index).map(|w| w.gs)
    }

    /// The `/MissingWidth` of the descriptor that a code outside FirstChar…LastChar of a simple
    /// font takes (ISO 32000-2 Table 109); `None` inside the range, for Type 0 and when the
    /// widths come from the program.
    pub fn missing_width(&self, code: u32) -> Option<f64> {
        let Widths::Simple {
            first,
            last,
            missing,
            ..
        } = &self.widths
        else {
            return None;
        };
        let code = i64::from(code);
        (code < *first || code > *last).then_some(missing.exact)
    }

    /// One-byte codes: a simple font.
    pub fn single_byte(&self) -> bool {
        self.kind != FontKind::Type0
    }

    /// Vertical writing: `Identity-V` or `/WMode 1` of the CMap body.
    pub fn vertical(&self) -> bool {
        self.vertical.is_some()
    }

    /// Vertical writing whose `/W2` did not parse (ISO 32000-2 Table 115, 9.7.4.3; the font's note
    /// "CID font /W2 is not by Table 115"): the vertical positions are unknown.
    pub fn vertical_widths_unparsed(&self) -> bool {
        self.vertical
            .as_ref()
            .is_some_and(|vertical| vertical.ranges.is_none())
    }

    /// A font refusal by CMap: an unknown name or a broken stream.
    pub fn cmap_refusal(&self) -> Option<&str> {
        self.cmap_fault().map(|fault| fault.text.as_str())
    }

    /// The refusal of [`Font::cmap_refusal`] with its kind.
    pub fn cmap_fault(&self) -> Option<&CMapFault> {
        match &self.table {
            Some(Err(fault)) => Some(fault),
            _ => None,
        }
    }

    /// The choice of a glyph by the codes of a string: a byte for a simple font, a CID for Type0.
    pub fn codes<'s>(&'s self, bytes: &'s [u8]) -> impl Iterator<Item = u32> + 's {
        let mut at = 0;
        std::iter::from_fn(move || {
            let rest = bytes.get(at..).filter(|rest| !rest.is_empty())?;
            let code = self.next_code(rest);
            at += code.len.max(1);
            Some(code.code)
        })
    }

    /// The next code of a non-empty string `bytes`: a byte for a simple font; for Type0, two bytes
    /// for `Identity-*`, otherwise by the CMap. An incomplete last code of Type0 is CID 0.
    ///
    pub(crate) fn next_code(&self, bytes: &[u8]) -> Code {
        let first = bytes.first().copied().unwrap_or(0);
        if self.single_byte() {
            return Code {
                code: u32::from(first),
                raw: u64::from(first),
                len: 1,
                partial: false,
                by_standard: false,
            };
        }
        if let Some(Ok(table)) = &self.table {
            let d = table.decode(bytes);
            return Code {
                code: d.cid,
                raw: d.code,
                len: d.len,
                partial: d.kind == cmap::Kind::Partial,
                by_standard: d.gs_differs,
            };
        }
        match bytes {
            [high, low, ..] => {
                let code = u32::from(*high) << 8 | u32::from(*low);
                Code {
                    code,
                    raw: u64::from(code),
                    len: 2,
                    partial: false,
                    by_standard: false,
                }
            }
            _ => Code {
                code: 0,
                raw: 0,
                len: bytes.len(),
                partial: true,
                by_standard: false,
            },
        }
    }

    /// The width `w0` of a code in text space units by the standard; `None` means it is not in the
    /// PDF (from the program or unknown). For a Type 3 font it is W·a of its `/FontMatrix` with its
    /// sign, 0 at a = 0: under a rotation only the horizontal component of the transformed width is
    /// used (ISO 32000-2 Table 110, `Widths`).
    pub fn width(&self, code: u32) -> Option<f64> {
        match self.raw_width(code) {
            Width::Widths(w) | Width::Cid(w) => Some(self.text_width(w.exact, false)),
            Width::Program | Width::Unknown => None,
        }
    }

    /// The width `w0` in text units from thousandths. For Type 3 it is W·a ([`Font::width`]); in gs
    /// mode (`gs_mode`) the length of the vector FontMatrix·(W, 0) with the sign of W, as gs does.
    ///
    pub(crate) fn text_width(&self, raw: f64, gs_mode: bool) -> f64 {
        match &self.type3 {
            Some(type3) if gs_mode => type3_width(raw, type3.matrix[0], type3.matrix[1]),
            Some(type3) => horizontal(raw, type3.matrix[0]),
            None => raw / 1000.0,
        }
    }

    /// The `/FontMatrix` of a Type 3 font turns or mirrors its widths (a < 0 or b ≠ 0): the standard
    /// and gs then move a glyph of a width unlike 0 by unlike amounts.
    pub(crate) fn type3_turned(&self) -> bool {
        self.type3
            .as_ref()
            .is_some_and(|type3| type3.matrix[0] < 0.0 || type3.matrix[1] != 0.0)
    }

    /// The width of a Type 3 code by the standard (0 outside FirstChar…LastChar, Table 110) is not
    /// the one of gs (`/MissingWidth`).
    pub(crate) fn type3_width_differs(&self, code: u32) -> bool {
        let Some(type3) = &self.type3 else {
            return false;
        };
        let Widths::Simple {
            first,
            last,
            widths,
            ..
        } = &self.widths
        else {
            return false;
        };
        let code = i64::from(code);
        let outside = code < *first
            || code > *last
            || usize::try_from(code - first).map_or(true, |k| k >= widths.len());
        outside && type3.gs_missing != 0.0
    }

    /// Where the width of a code comes from, and its value (§12.4, §13).
    pub(crate) fn raw_width(&self, code: u32) -> Width {
        match &self.widths {
            Widths::Unknown => Width::Unknown,
            Widths::Program => Width::Program,
            Widths::Simple {
                first,
                last,
                widths,
                missing,
            } => {
                let code = i64::from(code);
                if code < *first || code > *last {
                    return Width::Widths(*missing);
                }
                usize::try_from(code - first)
                    .ok()
                    .and_then(|index| widths.get(index).copied())
                    .map_or(Width::Widths(*missing), Width::Widths)
            }
            Widths::Cid { default, ranges } => Width::Cid(ranges.get(code).unwrap_or(*default)),
        }
    }

    /// WMode 1: the shift −v that the gs chain adds to the origin of the glyph of `code` shown
    /// with the matrix `matrix` ([`GlyphGs::matrix`]), in device 24.8, by the computation of the
    /// chain itself. `None`: a horizontal font or a code without vertical metrics. Read-only:
    /// nothing the interpreter gives the renderer depends on it.
    pub fn vertical_shift(&self, code: u32, matrix: [f32; 6]) -> Option<[i64; 2]> {
        let Width::Cid(w0) = self.raw_width(code) else {
            return None;
        };
        let v = self.vmetrics(code, w0)?;
        Some(crate::text::vertical_shift(matrix, &v))
    }

    /// The WMode 1 metrics of the CID `code` (§10.4) with the horizontal width `w0` in thousandths;
    /// `None` means `/W2` with an error (the metrics from the program, not measured).
    pub(crate) fn vmetrics(&self, code: u32, w0: Num) -> Option<VMetrics> {
        let vertical = self.vertical.as_ref()?;
        let half = Num {
            exact: w0.exact / 2.0,
            gs: w0.gs / 2.0,
        };
        let ranges = vertical.ranges.as_ref()?;
        Some(match ranges.get(code) {
            Some([w1y, vx, vy]) => VMetrics { w1y, vx, vy },
            None => VMetrics {
                w1y: vertical.default[1],
                vx: half,
                vy: vertical.default[0],
            },
        })
    }
}

/// A font parse refusal: class G at `Tf` (the reason text).
pub(crate) type Refusal = String;

/// Why a font did not load.
#[derive(Clone, Debug)]
pub(crate) enum Unloaded {
    /// A Type0 `/Encoding` that names no CMap ([`CMapFaultKind::UnknownName`]).
    CMap(CMapFault),
    Other(Refusal),
}

impl Unloaded {
    pub(crate) fn text(&self) -> &str {
        match self {
            Unloaded::CMap(fault) => &fault.text,
            Unloaded::Other(text) => text,
        }
    }
}

impl std::fmt::Display for Unloaded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.text())
    }
}

impl From<&str> for Unloaded {
    fn from(text: &str) -> Self {
        Unloaded::Other(text.into())
    }
}

/// Parse the font dictionary `value` (already dereferenced). `unmapped`: a CMap stream without any
/// mapping gives the font [`CMap::unmapped`], the answer of the run's sink to
/// [`crate::Sink::draws_broken_cmaps`]; a font memory lives for one run, so for one answer.
pub(crate) fn load(
    memo: &mut Memo<'_>,
    value: Value,
    place: Place,
    unmapped: bool,
) -> Result<Result<Font, Unloaded>, Error> {
    let reads: &mut dyn Reads = memo;
    let Some(dict) = value.dict() else {
        return Ok(Err("font resource is not a dictionary".into()));
    };
    let subtype = match dict.get(b"Subtype") {
        Some(Object::Name(name)) => name.clone(),
        Some(Object::Ref(_)) => match value.key(b"Subtype") {
            Some(child) => match resolve(reads, child)? {
                Some(found) => match found.object() {
                    Some(Object::Name(name)) => name.clone(),
                    _ => return Ok(Err("font /Subtype is not a name".into())),
                },
                None => return Ok(Err("font /Subtype refers to a missing object".into())),
            },
            None => return Ok(Err("font has no /Subtype".into())),
        },
        _ => return Ok(Err("font has no /Subtype".into())),
    };
    let kind = match subtype.as_bytes() {
        b"Type1" => FontKind::Type1,
        b"MMType1" => FontKind::MMType1,
        b"TrueType" => FontKind::TrueType,
        b"Type3" => FontKind::Type3,
        b"Type0" => FontKind::Type0,
        _ => return Ok(Err("font /Subtype is not from Table 108".into())),
    };
    match kind {
        FontKind::Type0 => type0(memo, value, place, unmapped),
        FontKind::Type3 => type3(memo, value, place),
        _ => {
            let mut notes = Vec::new();
            let widths = match simple_widths(reads, &value, &mut notes)? {
                Ok(widths) => widths,
                Err(refusal) => return Ok(Err(Unloaded::Other(refusal))),
            };
            // `/Type1` and `/TrueType` only; `/MMType1` is not measured.
            let unread = match kind {
                FontKind::Type1 | FontKind::TrueType => unread_program(reads, &value)?,
                _ => None,
            };
            let embedded = unread.is_none() && embedded(reads, &value)?;
            // A non-embedded `/MMType1` is substituted as the same dictionary under
            // `/Type1`.
            let substitute = match kind {
                FontKind::Type1 | FontKind::MMType1 | FontKind::TrueType if !embedded => {
                    Some(substitute_of(reads, &value)?)
                }
                _ => None,
            };
            let bbox = descriptor_box(reads, &value)?;
            Ok(Ok(Font {
                value,
                kind,
                cmap: None,
                type3: None,
                embedded,
                substitute,
                table: None,
                widths,
                vertical: None,
                notes,
                unread,
                bbox,
                place,
            }))
        }
    }
}

/// The value of a key after dereferencing; no key gives `None`.
fn get(reads: &mut dyn Reads, value: &Value, key: &[u8]) -> Result<Option<Value>, Error> {
    match value.key(key) {
        Some(child) => resolve(reads, child),
        None => Ok(None),
    }
}

/// The number of a value (after dereferencing).
fn number_of(reads: &mut dyn Reads, value: Option<Value>) -> Result<Option<Num>, Error> {
    match value {
        Some(value) => {
            Ok(resolve(reads, value)?.and_then(|found| found.object().and_then(Num::of)))
        }
        None => Ok(None),
    }
}

/// An array of numbers; an element is a number or a reference to a number. `None` means not an
/// array or a non-number is present. Past the first walk of the array more than `free` elements are
/// charged ([`Reads::again`]), before the copy takes memory.
fn numbers(reads: &mut dyn Reads, value: &Value, free: usize) -> Result<Option<Vec<Num>>, Error> {
    let Some(Object::Array(items)) = value.object() else {
        return Ok(None);
    };
    reads.again(value, items.len(), free)?;
    let mut out = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let found = match item {
            Object::Ref(_) => number_of(reads, value.item(index))?,
            other => Num::of(other),
        };
        match found {
            Some(found) => out.push(found),
            None => return Ok(None),
        }
    }
    Ok(Some(out))
}

/// Whether the font descriptor `font` has a program (`FontFile`, `FontFile2`, `FontFile3`; ISO
/// 32000-1 §9.9).
fn embedded(reads: &mut dyn Reads, font: &Value) -> Result<bool, Error> {
    let Some(descriptor) = get(reads, font, b"FontDescriptor")? else {
        return Ok(false);
    };
    for key in [&b"FontFile"[..], b"FontFile2", b"FontFile3"] {
        if get(reads, &descriptor, key)?.is_some_and(|found| found.stream().is_some()) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The `/FontBBox` of `holder`, a font descriptor or a Type 3 font (ISO 32000-2 9.8.1, 9.6.4), in
/// glyph space: references are followed, also at its numbers. `None`: not four numbers, no area, or
/// an object that cannot be read. It serves the bounds in reports only, so a malformed one refuses
/// nothing.
fn font_box(reads: &mut dyn Reads, holder: Option<&Value>) -> Result<Option<Rect>, Error> {
    let read = |reads: &mut dyn Reads| -> Result<Option<Rect>, Error> {
        let Some(holder) = holder else {
            return Ok(None);
        };
        let Some(bbox) = get(reads, holder, b"FontBBox")? else {
            return Ok(None);
        };
        let mut sides = [0.0; 4];
        for (index, side) in sides.iter_mut().enumerate() {
            let Some(found) = number_of(reads, bbox.item(index))? else {
                return Ok(None);
            };
            *side = found.exact;
        }
        let [x0, y0, x1, y1] = sides;
        let bbox = Rect {
            left: x0.min(x1),
            bottom: y0.min(y1),
            right: x0.max(x1),
            top: y0.max(y1),
        };
        Ok((bbox.right > bbox.left && bbox.top > bbox.bottom).then_some(bbox))
    };
    match read(reads) {
        Err(error) if error.kind == ErrorKind::Malformed => Ok(None),
        found => found,
    }
}

/// [`font_box`] of the font descriptor of `font`, a simple font or a CIDFont.
fn descriptor_box(reads: &mut dyn Reads, font: &Value) -> Result<Option<Rect>, Error> {
    let descriptor = get(reads, font, b"FontDescriptor")?;
    font_box(reads, descriptor.as_ref())
}

/// Whether `filter`, the first filter name of a font program stream, is one that gs cannot
/// decode, so that it draws the font as one without a program. ISO 32000-2 §7.4 does not list
/// these names and §9.8 makes the font program of a descriptor optional. The caller finds the
/// stream (the first of `/FontFile`, `/FontFile2`, `/FontFile3` that is a stream) and the name
/// (`/Filter`, or the first item of its array) with its own reader; it holds for a `/Type1` or
/// `/TrueType` font and for the CIDFont of a `/Type0` font, not for `/MMType1`.
///
///
pub fn undrawn_font_filter(filter: &[u8]) -> bool {
    crate::ops::UNDRAWN_FILTERS.contains(&filter)
}

/// The filter name of the font program of `font`, a simple font or the CIDFont of a `/Type0`
/// font, for which [`undrawn_font_filter`] holds.
fn unread_program(reads: &mut dyn Reads, font: &Value) -> Result<Option<Vec<u8>>, Error> {
    let Some(descriptor) = get(reads, font, b"FontDescriptor")? else {
        return Ok(None);
    };
    for key in [&b"FontFile"[..], b"FontFile2", b"FontFile3"] {
        let Some(program) = get(reads, &descriptor, key)? else {
            continue;
        };
        if program.stream().is_none() {
            continue;
        }
        let Some(filter) = get(reads, &program, b"Filter")? else {
            return Ok(None);
        };
        let first = match filter.item(0) {
            Some(item) => resolve(reads, item)?,
            None => Some(filter),
        };
        return Ok(first
            .as_ref()
            .and_then(Value::object)
            .and_then(Object::as_name)
            .filter(|name| undrawn_font_filter(name))
            .map(<[u8]>::to_vec));
    }
    Ok(None)
}

/// Substitution of a non-embedded simple font by `/BaseFont` and the descriptor's `/Flags`: a
/// `/BaseFont` that is not a name is an empty name, no descriptor or `/Flags` that is not a number
/// gives flags 0; fractional flags take the integer part, as `ifpdf-font`.
fn substitute_of(reads: &mut dyn Reads, font: &Value) -> Result<Substitute, Error> {
    let base = match get(reads, font, b"BaseFont")? {
        Some(found) => match found.object() {
            Some(Object::Name(name)) => name.as_bytes().to_vec(),
            _ => Vec::new(),
        },
        None => Vec::new(),
    };
    let flags = match get(reads, font, b"FontDescriptor")? {
        Some(descriptor) => {
            number_of(reads, descriptor.key(b"Flags"))?.map_or(0, |n| n.exact as i64)
        }
        None => 0,
    };
    Ok(crate::substitute::choose(&base, flags))
}

/// The integer value of a key; `Err` means not an integer.
fn integer_of(
    reads: &mut dyn Reads,
    value: Option<Value>,
) -> Result<Result<Option<i64>, ()>, Error> {
    Ok(match number_of(reads, value)? {
        Some(n) if n.exact.fract() == 0.0 && n.exact.abs() < 1e9 => Ok(Some(n.exact as i64)),
        Some(_) => Err(()),
        None => Ok(None),
    })
}

/// `/FirstChar`, `/LastChar`, `/Widths`, `/MissingWidth` of a simple font by the gs rules: the
/// defaults are 0 and 255, and also when FirstChar > LastChar; no `/Widths`, not an array of
/// numbers or shorter than LastChar − FirstChar + 1: the widths come from the program.
///
fn simple_widths(
    reads: &mut dyn Reads,
    value: &Value,
    notes: &mut Vec<(&'static str, String)>,
) -> Result<Result<Widths, Refusal>, Error> {
    let first = match integer_of(reads, value.key(b"FirstChar"))? {
        Ok(first) => first,
        Err(()) => return Ok(Err("font /FirstChar is not an integer".into())),
    };
    let last = match integer_of(reads, value.key(b"LastChar"))? {
        Ok(last) => last,
        Err(()) => return Ok(Err("font /LastChar is not an integer".into())),
    };
    let (mut first, mut last) = (first.unwrap_or(0), last.unwrap_or(255));
    if first > last {
        notes.push((
            "pdf.content",
            "/FirstChar is greater than /LastChar: 0 and 255".into(),
        ));
        (first, last) = (0, 255);
    }
    let Some(widths) = get(reads, value, b"Widths")? else {
        return Ok(Ok(Widths::Program));
    };
    let Some(widths) = numbers(reads, &widths, FREE)? else {
        notes.push((
            "pdf.content",
            "font /Widths is not an array of numbers: widths from the program".into(),
        ));
        return Ok(Ok(Widths::Program));
    };
    if (widths.len() as i64) < last - first + 1 {
        notes.push((
            "pdf.content",
            "/Widths is shorter than /LastChar − /FirstChar + 1: widths from the program".into(),
        ));
        return Ok(Ok(Widths::Program));
    }
    let missing = match get(reads, value, b"FontDescriptor")? {
        Some(descriptor) => number_of(reads, descriptor.key(b"MissingWidth"))?,
        None => None,
    }
    .unwrap_or(Num::new(0.0));
    Ok(Ok(Widths::Simple {
        first,
        last,
        widths,
        missing,
    }))
}

fn type0(
    memo: &mut Memo<'_>,
    value: Value,
    place: Place,
    unmapped: bool,
) -> Result<Result<Font, Unloaded>, Error> {
    let mut notes = Vec::new();
    let unknown = |text: String| CMapFault::new(CMapFaultKind::UnknownName, text);
    let (cmap, table) = match get(memo, &value, b"Encoding")? {
        Some(encoding) if encoding.stream().is_some() => {
            let table = stream_cmap(memo, &encoding, 0)?;
            if let Ok(table) = &table {
                notes.extend(table.notes.iter().map(|n| ("pdf.content", n.clone())));
                notes.extend(table.repairs().into_iter().map(|n| ("pdf.gs_repair", n)));
                if let Ok(Some(dict)) = integer_of(memo, encoding.key(b"WMode"))?
                    && dict != i64::from(table.wmode)
                {
                    // Table 118: 'shall be the same as the value of WMode in the CMap file'; gs
                    // takes the body.
                    notes.push((
                        "pdf.content",
                        format!(
                            "/WMode of the CMap dictionary ({dict}) is not the one in the body ({}): by the body",
                            table.wmode
                        ),
                    ));
                }
            }
            let table = match table {
                Err(fault) if unmapped && fault.kind == CMapFaultKind::NoMapping => {
                    notes.push((
                        "pdf.gs_repair",
                        format!(
                            "{fault} (ISO 32000-2 9.7.5.3): read as codes of 4 bytes, each CID 0"
                        ),
                    ));
                    Ok(Arc::new(CMap::unmapped()))
                }
                table => table,
            };
            (CMapKind::Stream, Some(table))
        }
        Some(encoding) => match encoding.object() {
            Some(Object::Name(name)) => match name.as_bytes() {
                b"Identity-H" => (CMapKind::IdentityH, None),
                b"Identity-V" => (CMapKind::IdentityV, None),
                other => match cmap::predefined(other) {
                    Some(table) => {
                        let table = table.map_err(|why| CMapFault::new(CMapFaultKind::Broken, why));
                        (CMapKind::Predefined(name.clone()), Some(table))
                    }
                    // An unknown name gs reads exactly as `Identity-H`, silently; ISO 32000-2
                    // §9.7.5.2 allows only the names of Table 116.
                    //
                    None if cmap::read_as_identity_h(other) => {
                        notes.push((
                            "pdf.gs_reading",
                            format!(
                                "CMap /{} is not predefined (ISO 32000-2 Table 116): read as Identity-H",
                                String::from_utf8_lossy(other)
                            ),
                        ));
                        (CMapKind::IdentityH, None)
                    }
                    None => {
                        let text = format!("CMap /{} is unknown", crate::run::quoted(other));
                        (CMapKind::Predefined(name.clone()), Some(Err(unknown(text))))
                    }
                },
            },
            _ => {
                return Ok(Err(Unloaded::CMap(unknown(
                    "Type0 font /Encoding is neither a name nor a stream".into(),
                ))));
            }
        },
        None => {
            return Ok(Err(Unloaded::CMap(unknown(
                "Type0 font has no /Encoding".into(),
            ))));
        }
    };
    let reads: &mut dyn Reads = memo;
    let descendant = match get(reads, &value, b"DescendantFonts")? {
        Some(array) => match array.item(0) {
            Some(first) => resolve(reads, first)?,
            None => None,
        },
        None => None,
    };
    let Some(descendant) = descendant.filter(|found| found.dict().is_some()) else {
        return Ok(Err("Type0 font has no /DescendantFonts dictionary".into()));
    };
    let known = !matches!(table, Some(Err(_)));
    let widths = if known {
        let default = number_of(reads, descendant.key(b"DW"))?.unwrap_or(Num::new(1000.0));
        match get(reads, &descendant, b"W")? {
            Some(w) => {
                let (ranges, fault) = w_ranges(reads, &w)?;
                if fault {
                    notes.push((
                        "pdf.content",
                        "CID font /W is not by Table 115: the widths read before the fault are kept, the other CIDs have /DW"
                            .into(),
                    ));
                }
                Widths::Cid {
                    default,
                    ranges: Index::new(ranges),
                }
            }
            None => Widths::Cid {
                default,
                ranges: Index::new(Vec::new()),
            },
        }
    } else {
        Widths::Unknown
    };
    let wmode1 = match &table {
        Some(Ok(table)) => table.wmode == 1,
        _ => cmap == CMapKind::IdentityV,
    };
    let vertical = if wmode1 {
        let default = match get(reads, &descendant, b"DW2")? {
            Some(dw2) => match numbers(reads, &dw2, FREE)? {
                Some(values) if values.len() >= 2 => [
                    values.first().copied().unwrap_or(Num::new(880.0)),
                    values.get(1).copied().unwrap_or(Num::new(-1000.0)),
                ],
                _ => [Num::new(880.0), Num::new(-1000.0)],
            },
            None => [Num::new(880.0), Num::new(-1000.0)],
        };
        let ranges = match get(reads, &descendant, b"W2")? {
            Some(w2) => {
                let found = w2_ranges(reads, &w2)?.map(Index::new);
                if found.is_none() {
                    notes.push((
                        "pdf.content",
                        "CID font /W2 is not by Table 115: the positions are unknown".into(),
                    ));
                }
                found
            }
            None => Some(Index::new(Vec::new())),
        };
        Some(Vertical { default, ranges })
    } else {
        None
    };
    // The CIDFont program with a filter gs cannot decode is read as no program, as for a simple
    // font; a refusal by CMap keeps its descriptor.
    let unread = if known {
        unread_program(reads, &descendant)?
    } else {
        None
    };
    let embedded = unread.is_none() && embedded(reads, &descendant)?;
    // A non-embedded CID font is PDFE CJK Sans; a refusal by CMap has none.
    let substitute = (!embedded && known).then_some(Substitute::Cjk);
    let bbox = descriptor_box(reads, &descendant)?;
    Ok(Ok(Font {
        value,
        kind: FontKind::Type0,
        cmap: Some(cmap),
        type3: None,
        embedded,
        substitute,
        table,
        widths,
        vertical,
        notes,
        unread,
        bbox,
        place,
    }))
}

/// The CMap stream `encoding`: once per run per object, the weight is in `held`; the base is the
/// body's `usecmap`, otherwise the dictionary's `/UseCMap` ([`dictionary_base`]). `Err` is the
/// font refusal.
fn stream_cmap(
    memo: &mut Memo<'_>,
    encoding: &Value,
    depth: usize,
) -> Result<Result<Arc<CMap>, CMapFault>, Error> {
    let id = stream_id(encoding);
    if let Some(found) = memo.cmaps.get(&id) {
        return Ok(found.clone());
    }
    if depth > cmap::MAX_STREAM_DEPTH {
        return Ok(Err(too_deep()));
    }
    // While a stream is being parsed, a reference to it is a cycle.
    let cycle = CMapFault::new(CMapFaultKind::Cycle, "CMap stream: /UseCMap is circular");
    memo.cmaps.insert(id, Err(cycle));
    let not_parsed = |fault: CMapFault| {
        CMapFault::new(
            fault.kind,
            format!("CMap stream not parsed: {}", fault.text),
        )
    };
    let data = memo.decode(encoding)?;
    // What is held already of the entries of this stream.
    let mut held = 0;
    let built = match cmap::parse_body(&data) {
        Err(fault) => Err(not_parsed(fault)),
        Ok(mut parsed) => {
            let base = match parsed.usecmap() {
                Some(name) => cmap::body_base(name).map(Some),
                None => dictionary_base(memo, encoding, &mut parsed, depth, &mut held)?,
            };
            match base {
                Ok(base) => cmap::assemble(parsed, base)
                    .map(Arc::new)
                    .map_err(not_parsed),
                Err(fault) => Err(fault),
            }
        }
    };
    if let Ok(table) = &built {
        let weight = (ENTRY + table.weight()).saturating_sub(held);
        memo.retain(weight, Some(encoding.holder()))?;
    }
    memo.cmaps.insert(id, built.clone());
    Ok(built)
}

fn too_deep() -> CMapFault {
    CMapFault::new(
        CMapFaultKind::Limit,
        format!(
            "CMap stream: /UseCMap deeper than {}",
            cmap::MAX_STREAM_DEPTH
        ),
    )
}

/// The object of a CMap stream.
fn stream_id(stream: &Value) -> ObjId {
    stream.id().unwrap_or_else(|| stream.holder())
}

/// The base by `/UseCMap` of the dictionary of the CMap stream `encoding` (ISO 32000-2 9.7.5.3, a
/// name or a stream). gs reads the stream without a base where the name is unknown, the object is
/// of another type, the base is the stream itself or maps no code; any other refusal of the base is
/// one of the font. The entries of `parsed` live while the base and its own bases are read, so they
/// are retained before, in `held`.
fn dictionary_base(
    memo: &mut Memo<'_>,
    encoding: &Value,
    parsed: &mut cmap::Parsed,
    depth: usize,
    held: &mut usize,
) -> Result<Result<Option<Arc<CMap>>, CMapFault>, Error> {
    let weight = parsed.weight();
    let mut ignore = |what: &str, base: bool| {
        parsed.ignore_base(
            format!("CMap stream: /UseCMap {what} (ISO 32000-2 9.7.5.3): read without it"),
            base,
        );
        Ok(Ok(None))
    };
    let Some(base) = get(memo, encoding, b"UseCMap")? else {
        return Ok(Ok(None));
    };
    if base.stream().is_some() {
        if stream_id(&base) == stream_id(encoding) {
            return ignore("is the stream itself", true);
        }
        *held = weight;
        memo.retain(weight, Some(encoding.holder()))?;
        return match stream_cmap(memo, &base, depth + 1)? {
            // A base another font has read before knows no `depth`: its own chain counts.
            Ok(base) if base.is_deepest() => Ok(Err(too_deep())),
            Ok(base) => Ok(Ok(Some(base))),
            Err(fault) => match fault.kind {
                CMapFaultKind::NoMapping => ignore("is a stream that maps no code", true),
                // Unmeasured: what gs reads where the body of a base names an unknown CMap.
                CMapFaultKind::UnknownBase => {
                    Ok(Err(CMapFault::new(CMapFaultKind::Broken, fault.text)))
                }
                _ => Ok(Err(fault)),
            },
        };
    }
    match base.object() {
        Some(Object::Name(name)) => match cmap::predefined(name.as_bytes()) {
            Some(Ok(found)) => Ok(Ok(Some(found))),
            Some(Err(why)) => Ok(Err(CMapFault::new(CMapFaultKind::Broken, why))),
            None => {
                let name = crate::run::quoted(name.as_bytes());
                ignore(&format!("/{name} is unknown"), true)
            }
        },
        _ => ignore("is neither a name nor a stream", false),
    }
}

/// A CID from a number: an integer 0…2³² − 1.
fn cid_of(value: Num) -> Option<u32> {
    let v = value.exact;
    (v.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(&v)).then_some(v as u32)
}

/// The integer of a value (after dereferencing); a real one is none, an integral one too.
fn integer(reads: &mut dyn Reads, value: Option<Value>) -> Result<Option<i64>, Error> {
    let found = match value {
        Some(value) => resolve(reads, value)?,
        None => None,
    };
    Ok(match found.as_ref().and_then(Value::object) {
        Some(Object::Int(value)) => Some(*value),
        _ => None,
    })
}

/// `/W` segments `(first, last, widths)` in file order.
type WRanges = Vec<(u32, u32, RangeValue<Num>)>;

/// The `/W` segments (9.7.4.3, Table 115) and whether the array departs from the table. Such an
/// array is read as gs reads it: the first group with a wrong element ends the reading, and the
/// groups before it count; an element of `c [w1 … wn]` that is no number gives its CID nothing, the
/// next ones count; a group with a negative first CID is dropped.
///
fn w_ranges(reads: &mut dyn Reads, w: &Value) -> Result<(WRanges, bool), Error> {
    let mut ranges = Vec::new();
    let Some(Object::Array(items)) = w.object() else {
        return Ok((ranges, true));
    };
    let len = items.len();
    reads.again(w, len, FREE)?;
    let mut fault = false;
    let mut index = 0;
    while index < len {
        let Some(first) = integer(reads, w.item(index))? else {
            return Ok((ranges, true));
        };
        let next = match w.item(index + 1) {
            Some(next) => resolve(reads, next)?,
            None => None,
        };
        // An integer beyond the 32 bits names no CID: as a wrong element. A negative one drops the
        // group.
        let (Ok(first), Some(next)) = (
            u32::try_from(first.max(0)).map(|cid| (first >= 0).then_some(cid)),
            next,
        ) else {
            return Ok((ranges, true));
        };
        fault |= first.is_none();
        if let Some(Object::Array(widths)) = next.object() {
            fault |= !each_width(reads, &next, widths, first, &mut ranges)?;
            index += 2;
            continue;
        }
        let last = match next.object() {
            Some(Object::Int(last)) => u32::try_from((*last).max(0)).ok().map(|cid| (*last, cid)),
            _ => None,
        };
        let (Some((last, cid)), Some(width)) = (last, number_of(reads, w.item(index + 2))?) else {
            return Ok((ranges, true));
        };
        // `c_first` over `c_last` has no effect, a negative `c_last` too.
        if let Some(first) = first
            && last >= i64::from(first)
        {
            ranges.push((first, cid, RangeValue::Same(width)));
        }
        index += 3;
    }
    Ok((ranges, fault))
}

/// The elements of the array `group` inside `/W` or `/W2` that are uncharged at each walk
/// ([`Reads::again`]). None of an object of its own: each group over it keeps 16 bytes a number,
/// so two million groups over 64 numbers would be 2 GB.
fn group_free(group: &Value) -> usize {
    match group.id() {
        Some(_) => 0,
        None => FREE,
    }
}

/// The widths `items` of the array `array` for the CIDs from `first`: a segment for each run of
/// numbers. `false` — an element is no number. Without `first` nothing is kept, and the walk is
/// charged all the same.
fn each_width(
    reads: &mut dyn Reads,
    array: &Value,
    items: &[Object],
    first: Option<u32>,
    ranges: &mut WRanges,
) -> Result<bool, Error> {
    reads.again(array, items.len(), group_free(array))?;
    let mut good = true;
    let mut run: Vec<Num> = Vec::new();
    let mut close = |run: &mut Vec<Num>, end: usize| {
        let at = u32::try_from(end - run.len()).ok();
        if let Some(first) = first.zip(at).and_then(|(first, at)| first.checked_add(at))
            && !run.is_empty()
        {
            let last = first.saturating_add(run.len() as u32 - 1);
            ranges.push((first, last, RangeValue::Each(std::mem::take(run))));
        }
        run.clear();
    };
    for (index, item) in items.iter().enumerate() {
        let found = match item {
            Object::Ref(_) => number_of(reads, array.item(index))?,
            other => Num::of(other),
        };
        match found {
            Some(found) => run.push(found),
            None => {
                good = false;
                close(&mut run, index);
            }
        }
    }
    close(&mut run, items.len());
    Ok(good)
}

/// The `/W2` segments (9.7.4.3, Table 115) in file order: `c [w1y vx vy …]` (only a whole number
/// of triples) and `c_first c_last w1y vx vy`; `None` means not by the table.
#[allow(clippy::type_complexity)]
fn w2_ranges(
    reads: &mut dyn Reads,
    w2: &Value,
) -> Result<Option<Vec<(u32, u32, RangeValue<[Num; 3]>)>>, Error> {
    let Some(Object::Array(items)) = w2.object() else {
        return Ok(None);
    };
    let len = items.len();
    reads.again(w2, len, FREE)?;
    let mut ranges = Vec::new();
    let mut index = 0;
    while index < len {
        let Some(first) = number_of(reads, w2.item(index))?.and_then(cid_of) else {
            return Ok(None);
        };
        let Some(next) = w2.item(index + 1) else {
            return Ok(None);
        };
        let next = resolve(reads, next)?;
        match next.as_ref().and_then(Value::object) {
            Some(Object::Array(_)) => {
                let Some(next) = next else {
                    return Ok(None);
                };
                let Some(values) = numbers(reads, &next, group_free(&next))? else {
                    return Ok(None);
                };
                let triples: Vec<[Num; 3]> = values.as_chunks::<3>().0.to_vec();
                if !triples.is_empty() {
                    let last = first.saturating_add(triples.len() as u32 - 1);
                    ranges.push((first, last, RangeValue::Each(triples)));
                }
                index += 2;
            }
            Some(other) => {
                let Some(last) = Num::of(other).and_then(cid_of) else {
                    return Ok(None);
                };
                let mut triple = [Num::new(0.0); 3];
                for (slot, offset) in triple.iter_mut().zip(2..5) {
                    let Some(found) = number_of(reads, w2.item(index + offset))? else {
                        return Ok(None);
                    };
                    *slot = found;
                }
                ranges.push((first, last, RangeValue::Same(triple)));
                index += 5;
            }
            None => return Ok(None),
        }
    }
    Ok(Some(ranges))
}

/// The base encoding of Type 3 by name (gs takes both `/StandardEncoding` and
/// `/SymbolEncoding`); `None` means an unknown name.
fn base_encoding(name: &[u8]) -> Option<&'static str> {
    Some(match name {
        b"StandardEncoding" => STANDARD,
        b"WinAnsiEncoding" => WIN_ANSI,
        b"MacRomanEncoding" => MAC_ROMAN,
        b"MacExpertEncoding" => MAC_EXPERT,
        b"SymbolEncoding" => SYMBOL,
        _ => return None,
    })
}

/// The name of a code in an encoding (the table is 256 names separated by spaces, '.' means no
/// name).
fn encoding_name(table: &'static str, code: u32) -> Option<&'static str> {
    table
        .split(' ')
        .nth(code as usize)
        .filter(|name| *name != ".")
}

/// The names of the codes 0…255 of an encoding by name (ISO 32000-1, Annex D) for comparing with
/// the `ifpdf-font` tables.
#[doc(hidden)]
pub fn encoding_names(name: &[u8]) -> Option<Vec<Option<&'static str>>> {
    let table = base_encoding(name)?;
    Some((0..256).map(|code| encoding_name(table, code)).collect())
}

fn type3(memo: &mut Memo<'_>, value: Value, place: Place) -> Result<Result<Font, Unloaded>, Error> {
    let reads: &mut dyn Reads = memo;
    let Some(matrix) = get(reads, &value, b"FontMatrix")? else {
        return Ok(Err("Type 3 font has no /FontMatrix".into()));
    };
    // The length is checked before the walk: a shared array of a million numbers would otherwise be
    // walked for every font.
    if !matches!(matrix.object(), Some(Object::Array(items)) if items.len() == 6) {
        return Ok(Err("Type 3 font /FontMatrix is not 6 numbers".into()));
    }
    let numbers6 = match numbers(reads, &matrix, FREE)? {
        Some(numbers) => match <[Num; 6]>::try_from(numbers) {
            Ok(matrix) => matrix,
            Err(_) => return Ok(Err("Type 3 font /FontMatrix is not 6 numbers".into())),
        },
        None => return Ok(Err("Type 3 font /FontMatrix is not 6 numbers".into())),
    };
    let matrix = numbers6.map(|n| n.exact);
    let matrix_gs = numbers6.map(|n| n.gs);
    let degenerate = Matrix::new(matrix).singular();
    let mut notes = Vec::new();
    // The four Type 3 keys are required (§14): without a `/FontBBox` of four numbers gs does not
    // load the font and substitutes its own.
    let bbox = match get(reads, &value, b"FontBBox")? {
        Some(bbox) => {
            matches!(bbox.object(), Some(Object::Array(items)) if items.len() == 4)
                && numbers(reads, &bbox, FREE)?.is_some()
        }
        None => false,
    };
    let mut widths = match simple_widths(reads, &value, &mut notes)? {
        Ok(widths) => widths,
        Err(refusal) => return Ok(Err(Unloaded::Other(refusal))),
    };
    // A code outside FirstChar…LastChar of Type 3 has width 0 (ISO 32000-2 Table 110: 'the width
    // shall be 0'); the descriptor's `/MissingWidth` does not apply here. gs takes `/MissingWidth`
    // (measurement `T-w-outside-mw`): the standard overrides gs.
    let mut gs_missing = 0.0;
    if let Widths::Simple { missing, .. } = &mut widths {
        gs_missing = missing.exact;
        *missing = Num::new(0.0);
    }
    let Some(procs) = get(reads, &value, b"CharProcs")? else {
        return Ok(Err("Type 3 font has no /CharProcs".into()));
    };
    if procs.dict().is_none() {
        return Ok(Err("Type 3 font /CharProcs is not a dictionary".into()));
    }
    // The encoding (§14): a dictionary has `/BaseEncoding` (an invalid name is a gs complaint and
    // StandardEncoding), without it StandardEncoding, then `/Differences`; a name is the same base
    // without `/Differences`. No `/Encoding`, `/ZapfDingbatsEncoding` or an unknown name: gs does
    // not load the font and substitutes its own.
    let encoding = get(memo, &value, b"Encoding")?;
    let mut substituted = false;
    if !bbox {
        substituted = true;
        notes.push((
            "pdf.content",
            "Type 3 font /FontBBox is missing or not 4 numbers (Table 110): the font is not drawn"
                .into(),
        ));
    }
    let mut unknown = false;
    let (base, names) = match &encoding {
        Some(encoding) => match encoding.object() {
            Some(Object::Name(name)) => match base_encoding(name.as_bytes()) {
                Some(base) => {
                    notes.push((
                        "pdf.content",
                        "Type 3 font /Encoding is a name, not a dictionary (Table 110): the encoding by name"
                            .into(),
                    ));
                    (Some(base), Arc::default())
                }
                None => {
                    unknown = true;
                    (None, Arc::default())
                }
            },
            _ => {
                let reads: &mut dyn Reads = memo;
                let base = match get(reads, encoding, b"BaseEncoding")? {
                    Some(found) => match found.object() {
                        Some(Object::Name(name)) => match base_encoding(name.as_bytes()) {
                            Some(base) => base,
                            None => {
                                // The standard sets no behaviour for an invalid name; gs repairs it
                                // with a complaint: rule (3), G until the maintainer's decision.
                                //
                                notes.push((
                                    "pdf.gs_repair",
                                    "Type 3 font /BaseEncoding is not from Table 112: StandardEncoding taken"
                                        .into(),
                                ));
                                STANDARD
                            }
                        },
                        _ => STANDARD,
                    },
                    None => STANDARD,
                };
                match differences(memo, encoding)? {
                    Ok(names) => {
                        if names.real {
                            notes.push((
                                "pdf.content",
                                "Type 3 font /Differences has a real number for a code (Table 112): read as the integer it equals"
                                    .into(),
                            ));
                        }
                        (Some(base), names)
                    }
                    Err(refusal) => return Ok(Err(Unloaded::Other(refusal))),
                }
            }
        },
        None => {
            unknown = true;
            (None, Arc::default())
        }
    };
    if unknown {
        substituted = true;
        notes.push((
            "pdf.content",
            "Type 3 font /Encoding is missing or not a dictionary of a known encoding: the font is not drawn"
                .into(),
        ));
    }
    // gs substitution: gs does not execute font procedures, and neither do we.
    let base = if substituted { None } else { base };
    let notdef = match get(memo, &procs, b".notdef")? {
        Some(proc) if proc.stream().is_some() => Some(proc),
        _ => None,
    };
    let mut table = BTreeMap::new();
    let mut broken = BTreeSet::new();
    let mut gs_notdef = BTreeSet::new();
    if let Some(base) = base {
        for code in 0..256u32 {
            let name = names
                .get(&code)
                .map(|name| name.as_bytes())
                .or_else(|| encoding_name(base, code).map(str::as_bytes));
            let proc = match name {
                Some(name) => match get(memo, &procs, name)? {
                    Some(proc) if proc.stream().is_some() => Some(proc),
                    Some(_) => {
                        broken.insert(code);
                        continue;
                    }
                    None => None,
                },
                None => None,
            };
            let proc = if names.contains_key(&code) {
                if proc.is_none() && notdef.is_some() {
                    gs_notdef.insert(code);
                }
                proc
            } else {
                proc.or_else(|| notdef.clone())
            };
            if let Some(proc) = proc {
                table.insert(code, proc);
            }
        }
    }
    let resources = value.key(b"Resources").is_some();
    let bbox = font_box(memo, Some(&value))?;
    Ok(Ok(Font {
        value,
        kind: FontKind::Type3,
        cmap: None,
        type3: Some(Type3 {
            matrix,
            matrix_gs,
            degenerate,
            procs: table,
            broken,
            resources,
            substituted,
            gs_notdef,
            gs_missing,
        }),
        embedded: true,
        substitute: None,
        table: None,
        widths,
        vertical: None,
        notes,
        unread: None,
        bbox,
        place,
    }))
}

/// The Type 3 glyph width by the standard (ISO 32000-2 Table 110, `Widths`): W·a. A zero is +0.0.
pub(crate) fn horizontal(w: f64, a: f64) -> f64 {
    w * a + 0.0
}

/// The Type 3 glyph width by gs: sign(W)·|(W·a, W·b)|. The IEEE root of the sum of squares: for b =
/// 0 it gives |W·a| exactly.
pub(crate) fn type3_width(w: f64, a: f64, b: f64) -> f64 {
    let (x, y) = (w * a, w * b);
    let length = (x * x + y * y).sqrt();
    if w < 0.0 { -length } else { length }
}

/// The codes 0…255 and the `/Differences` names of the encoding `encoding`. An array by reference
/// (or an encoding by reference) is parsed once per run: a shared `/Encoding` of N Type 3 fonts
/// would otherwise be walked N times.
pub(crate) fn differences(memo: &mut Memo<'_>, encoding: &Value) -> Result<Differences, Error> {
    let key = match encoding.dict().and_then(|dict| dict.get(b"Differences")) {
        Some(Object::Ref(id)) => Some(*id),
        Some(_) => encoding.id(),
        None => return Ok(Ok(Arc::default())),
    };
    if let Some(key) = key
        && let Some(found) = memo.differences.get(&key)
    {
        return Ok(found.clone());
    }
    let found = parse_differences(memo, encoding)?;
    if let Some(key) = key {
        let size = found.as_ref().map_or(0, |names| names.len());
        memo.objects += ENTRY * (1 + size);
        memo.differences.insert(key, found.clone());
    }
    Ok(found)
}

/// Parse of `/Differences` (Table 112): a number is the next code, a name is the code and the next
/// one. An array that breaks 9.6.5 has the rule gs has for every font: a code named twice has the
/// last name, the names before the first number go from code 0. The items are charged at each
/// parse.
fn parse_differences(memo: &mut Memo<'_>, encoding: &Value) -> Result<Differences, Error> {
    let mut names = Names::default();
    if let Some(differences) = get(memo, encoding, b"Differences")?
        && let Some(Object::Array(items)) = differences.object()
    {
        memo.charge(items.len(), Some(differences.holder()))?;
        let mut code: i64 = 0;
        for (index, item) in items.iter().enumerate() {
            let resolved;
            let item = match item {
                Object::Ref(_) => {
                    resolved = match differences.item(index) {
                        Some(child) => resolve(memo, child)?,
                        None => None,
                    };
                    resolved
                        .as_ref()
                        .and_then(Value::object)
                        .unwrap_or(&Object::Null)
                }
                other => other,
            };
            match item {
                Object::Int(start) => code = *start,
                Object::Real(real) if real.value().fract() == 0.0 => {
                    names.real = true;
                    code = real.value() as i64;
                }
                Object::Name(name) => {
                    if let Ok(slot) = u32::try_from(code)
                        && slot <= 255
                    {
                        names.by_code.insert(slot, name.clone());
                    }
                    code = code.saturating_add(1);
                }
                _ => return Ok(Err("Type 3 font /Differences is not by Table 112".into())),
            }
        }
    }
    Ok(Ok(Arc::new(names)))
}

/// The names of a `/Differences` array by code.
#[derive(Default)]
pub(crate) struct Names {
    by_code: BTreeMap<u32, Name>,
    /// A code is a real number equal to an integer.
    real: bool,
}

impl std::ops::Deref for Names {
    type Target = BTreeMap<u32, Name>;

    fn deref(&self) -> &Self::Target {
        &self.by_code
    }
}

/// The result of parsing `/Differences`: the codes and the names, or a refusal.
pub(crate) type Differences = Result<Arc<Names>, Refusal>;

// The ISO 32000-1 encodings, Annex D: 256 names separated by spaces, '.' means no name.
//
//
//
const STANDARD: &str = ". . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . space exclam quotedbl numbersign dollar percent ampersand quoteright parenleft parenright asterisk plus comma hyphen period slash zero one two three four five six seven eight nine colon semicolon less equal greater question at A B C D E F G H I J K L M N O P Q R S T U V W X Y Z bracketleft backslash bracketright asciicircum underscore quoteleft a b c d e f g h i j k l m n o p q r s t u v w x y z braceleft bar braceright asciitilde . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . exclamdown cent sterling fraction yen florin section currency quotesingle quotedblleft guillemotleft guilsinglleft guilsinglright fi fl . endash dagger daggerdbl periodcentered . paragraph bullet quotesinglbase quotedblbase quotedblright guillemotright ellipsis perthousand . questiondown . grave acute circumflex tilde macron breve dotaccent dieresis . ring cedilla . hungarumlaut ogonek caron emdash . . . . . . . . . . . . . . . . AE . ordfeminine . . . . Lslash Oslash OE ordmasculine . . . . . ae . . . dotlessi . . lslash oslash oe germandbls . . . .";
const WIN_ANSI: &str = ". . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . space exclam quotedbl numbersign dollar percent ampersand quotesingle parenleft parenright asterisk plus comma hyphen period slash zero one two three four five six seven eight nine colon semicolon less equal greater question at A B C D E F G H I J K L M N O P Q R S T U V W X Y Z bracketleft backslash bracketright asciicircum underscore grave a b c d e f g h i j k l m n o p q r s t u v w x y z braceleft bar braceright asciitilde bullet Euro bullet quotesinglbase florin quotedblbase ellipsis dagger daggerdbl circumflex perthousand Scaron guilsinglleft OE bullet Zcaron bullet bullet quoteleft quoteright quotedblleft quotedblright bullet endash emdash tilde trademark scaron guilsinglright oe bullet zcaron Ydieresis space exclamdown cent sterling currency yen brokenbar section dieresis copyright ordfeminine guillemotleft logicalnot hyphen registered macron degree plusminus twosuperior threesuperior acute mu paragraph periodcentered cedilla onesuperior ordmasculine guillemotright onequarter onehalf threequarters questiondown Agrave Aacute Acircumflex Atilde Adieresis Aring AE Ccedilla Egrave Eacute Ecircumflex Edieresis Igrave Iacute Icircumflex Idieresis Eth Ntilde Ograve Oacute Ocircumflex Otilde Odieresis multiply Oslash Ugrave Uacute Ucircumflex Udieresis Yacute Thorn germandbls agrave aacute acircumflex atilde adieresis aring ae ccedilla egrave eacute ecircumflex edieresis igrave iacute icircumflex idieresis eth ntilde ograve oacute ocircumflex otilde odieresis divide oslash ugrave uacute ucircumflex udieresis yacute thorn ydieresis";
const MAC_ROMAN: &str = ". . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . space exclam quotedbl numbersign dollar percent ampersand quotesingle parenleft parenright asterisk plus comma hyphen period slash zero one two three four five six seven eight nine colon semicolon less equal greater question at A B C D E F G H I J K L M N O P Q R S T U V W X Y Z bracketleft backslash bracketright asciicircum underscore grave a b c d e f g h i j k l m n o p q r s t u v w x y z braceleft bar braceright asciitilde . Adieresis Aring Ccedilla Eacute Ntilde Odieresis Udieresis aacute agrave acircumflex adieresis atilde aring ccedilla eacute egrave ecircumflex edieresis iacute igrave icircumflex idieresis ntilde oacute ograve ocircumflex odieresis otilde uacute ugrave ucircumflex udieresis dagger degree cent sterling section bullet paragraph germandbls registered copyright trademark acute dieresis . AE Oslash . plusminus . . yen mu . . . . . ordfeminine ordmasculine . ae oslash questiondown exclamdown logicalnot . florin . . guillemotleft guillemotright ellipsis space Agrave Atilde Otilde OE oe endash emdash quotedblleft quotedblright quoteleft quoteright divide . ydieresis Ydieresis fraction currency guilsinglleft guilsinglright fi fl daggerdbl periodcentered quotesinglbase quotedblbase perthousand Acircumflex Ecircumflex Aacute Edieresis Egrave Iacute Icircumflex Idieresis Igrave Oacute Ocircumflex . Ograve Uacute Ucircumflex Ugrave dotlessi circumflex tilde macron breve dotaccent ring cedilla hungarumlaut ogonek caron";
const MAC_EXPERT: &str = ". . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . space exclamsmall Hungarumlautsmall centoldstyle dollaroldstyle dollarsuperior ampersandsmall Acutesmall parenleftsuperior parenrightsuperior twodotenleader onedotenleader comma hyphen period fraction zerooldstyle oneoldstyle twooldstyle threeoldstyle fouroldstyle fiveoldstyle sixoldstyle sevenoldstyle eightoldstyle nineoldstyle colon semicolon . threequartersemdash . questionsmall . . . . Ethsmall . . onequarter onehalf threequarters oneeighth threeeighths fiveeighths seveneighths onethird twothirds . . . . . . ff fi fl ffi ffl parenleftinferior . parenrightinferior Circumflexsmall hypheninferior Gravesmall Asmall Bsmall Csmall Dsmall Esmall Fsmall Gsmall Hsmall Ismall Jsmall Ksmall Lsmall Msmall Nsmall Osmall Psmall Qsmall Rsmall Ssmall Tsmall Usmall Vsmall Wsmall Xsmall Ysmall Zsmall colonmonetary onefitted rupiah Tildesmall . . asuperior centsuperior . . . . Aacutesmall Agravesmall Acircumflexsmall Adieresissmall Atildesmall Aringsmall Ccedillasmall Eacutesmall Egravesmall Ecircumflexsmall Edieresissmall Iacutesmall Igravesmall Icircumflexsmall Idieresissmall Ntildesmall Oacutesmall Ogravesmall Ocircumflexsmall Odieresissmall Otildesmall Uacutesmall Ugravesmall Ucircumflexsmall Udieresissmall . eightsuperior fourinferior threeinferior sixinferior eightinferior seveninferior Scaronsmall . centinferior twoinferior . Dieresissmall . Caronsmall osuperior fiveinferior . commainferior periodinferior Yacutesmall . dollarinferior . . Thornsmall . nineinferior zeroinferior Zcaronsmall AEsmall Oslashsmall questiondownsmall oneinferior Lslashsmall . . . . . . Cedillasmall . . . . . OEsmall figuredash hyphensuperior . . . . exclamdownsmall . Ydieresissmall . onesuperior twosuperior threesuperior foursuperior fivesuperior sixsuperior sevensuperior ninesuperior zerosuperior . esuperior rsuperior tsuperior . . isuperior ssuperior dsuperior . . . . . lsuperior Ogoneksmall Brevesmall Macronsmall bsuperior nsuperior msuperior commasuperior periodsuperior Dotaccentsmall Ringsmall . . . .";
const SYMBOL: &str = ". . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . space exclam universal numbersign existential percent ampersand suchthat parenleft parenright asteriskmath plus comma minus period slash zero one two three four five six seven eight nine colon semicolon less equal greater question congruent Alpha Beta Chi Delta Epsilon Phi Gamma Eta Iota theta1 Kappa Lambda Mu Nu Omicron Pi Theta Rho Sigma Tau Upsilon sigma1 Omega Xi Psi Zeta bracketleft therefore bracketright perpendicular underscore radicalex alpha beta chi delta epsilon phi gamma eta iota phi1 kappa lambda mu nu omicron pi theta rho sigma tau upsilon omega1 omega xi psi zeta braceleft bar braceright similar . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . Euro Upsilon1 minute lessequal fraction infinity florin club diamond heart spade arrowboth arrowleft arrowup arrowright arrowdown degree plusminus second greaterequal multiply proportional partialdiff bullet divide notequal equivalence approxequal ellipsis arrowvertex arrowhorizex carriagereturn aleph Ifraktur Rfraktur weierstrass circlemultiply circleplus emptyset intersection union propersuperset reflexsuperset notsubset propersubset reflexsubset element notelement angle gradient registerserif copyrightserif trademarkserif product radical dotmath logicalnot logicaland logicalor arrowdblboth arrowdblleft arrowdblup arrowdblright arrowdbldown lozenge angleleft registersans copyrightsans trademarksans summation parenlefttp parenleftex parenleftbt bracketlefttp bracketleftex bracketleftbt bracelefttp braceleftmid braceleftbt braceex . angleright integral integraltp integralex integralbt parenrighttp parenrightex parenrightbt bracketrighttp bracketrightex bracketrightbt bracerighttp bracerightmid bracerightbt .";

#[cfg(test)]
mod tests {
    use super::*;

    /// A value of the object `text` in a file, for the readers of a font dictionary.
    fn with<T>(text: &str, read: impl FnOnce(&mut Memo<'_>, Value) -> T) -> T {
        let doc = crate::edit::files::document(&[text.to_string()], &["".to_string()]);
        let limits = crate::Limits::default();
        let mut memo = Memo::new(&doc, limits, crate::memo::IccRead::Off, Arc::default());
        let id = ObjId { num: 3, r#gen: 0 };
        let value = memo.fetch(id).unwrap().unwrap();
        read(&mut memo, value)
    }

    /// A `/W` not by Table 115 counts up to its first wrong group, the other CIDs have `/DW` (−1
    /// here); a wrong width of an inner array leaves its CID to a later group. The rows are the
    /// shapes measured on gs (measure `fonts`, groups `w0` and `w2`).
    #[test]
    fn broken_w_is_read_up_to_the_fault() {
        let no = -1.0;
        let rows: [(&str, [f64; 4], bool); 15] = [
            ("[36 [900] 38 38 300]", [900.0, no, 300.0, no], false),
            ("[37 36 900 38 [300]]", [no, no, 300.0, no], false),
            ("5", [no; 4], true),
            ("[(x)]", [no; 4], true),
            ("[36 [900] /x [300] 38 [200]]", [900.0, no, no, no], true),
            ("[36 [900] 37.0 [300]]", [900.0, no, no, no], true),
            ("[36 [900] 37.5 [300]]", [900.0, no, no, no], true),
            ("[36 37.0 900 38 [300]]", [no; 4], true),
            ("[36 [900] 37 38 (x) 39 [200]]", [900.0, no, no, no], true),
            ("[36 37 900 38]", [900.0, 900.0, no, no], true),
            ("[36 37 900 38 39]", [900.0, 900.0, no, no], true),
            ("[36 [900 (x) 300]]", [900.0, no, 300.0, no], true),
            (
                "[36 [900 null 300] 37 [200 100]]",
                [900.0, 200.0, 300.0, no],
                true,
            ),
            ("[-1 [700 700] 36 [900]]", [900.0, no, no, no], true),
            ("[-1 39 700 37 [900]]", [no, 900.0, no, no], true),
        ];
        for (text, want, fault) in rows {
            let (ranges, found) = with(text, |memo, value| w_ranges(memo, &value).unwrap());
            let index = Index::new(ranges);
            let got = [36, 37, 38, 39].map(|cid| index.get(cid).map_or(no, |width| width.exact));
            assert_eq!((got, found), (want, fault), "{text}");
        }
    }

    /// `/Differences` of a Type 3 font not by 9.6.5: the last name of a code, the names before the
    /// first number from code 0, a real code equal to an integer with its note.
    #[test]
    fn differences_not_by_the_standard() {
        type Row<'a> = (&'a str, &'a [(u32, &'a str)], bool);
        let rows: [Row<'_>; 3] = [
            ("[36 /a /b 36 /c]", &[(36, "c"), (37, "b")], false),
            ("[/a /b 36 /c]", &[(0, "a"), (1, "b"), (36, "c")], false),
            ("[36.0 /a]", &[(36, "a")], true),
        ];
        for (text, want, noted) in rows {
            let font = format!(
                "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1 1] /FontMatrix [1 0 0 1 0 0] \
                 /FirstChar 36 /LastChar 36 /Widths [1] /CharProcs << >> \
                 /Encoding << /Differences {text} >> >>"
            );
            with(&font, |memo, value| {
                let encoding = get(memo, &value, b"Encoding").unwrap().unwrap();
                let names = parse_differences(memo, &encoding).unwrap().unwrap();
                let got: Vec<_> = (names.iter())
                    .map(|(code, name)| (*code, String::from_utf8_lossy(name.as_bytes())))
                    .collect();
                let want: Vec<_> = want
                    .iter()
                    .map(|&(code, name)| (code, name.into()))
                    .collect();
                assert_eq!(got, want, "{text}");
                let place = Place::Object(ObjId { num: 3, r#gen: 0 });
                let font = type3(memo, value, place).unwrap().unwrap();
                let note = |(_, note): &(_, String)| note.contains("/Differences");
                assert_eq!(font.notes.iter().any(note), noted, "{text}");
            });
        }
    }
}
