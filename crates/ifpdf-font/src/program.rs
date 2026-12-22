//! The font program type and the preparation for FreeType (brief S1-18, R5; research/25 §12.1,
//! §4.4, §16).

use std::sync::Arc;

use crate::bytes::slice;
use crate::{cff, sfnt, type1};

/// Refusal to parse a program: broken (bounds), 'R8+' or 'gs draws, we do not'.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fault {
    Broken(&'static str),
    Later(&'static str),
    /// gs draws, we do not.
    GsOnly(&'static str),
}

/// The default FontMatrix of CFF and Type 1.
pub(crate) const DEFAULT_MATRIX: [f64; 6] = [0.001, 0.0, 0.0, 0.001, 0.0, 0.0];

/// The program stream key in the descriptor and its `/Subtype` (for `FontFile3`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    FontFile,
    FontFile2,
    /// `FontFile3` with `/Subtype` `Type1C`, `CIDFontType0C` or `OpenType`.
    FontFile3Type1C,
    FontFile3CidType0C,
    FontFile3OpenType,
    /// `FontFile3` without a known `/Subtype`.
    FontFile3,
}

/// The program format as FreeType sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Format {
    TrueType,
    Type1,
    /// A bare CFF (including one taken out of OpenType); `cid` means CID-keyed.
    Cff,
}

/// The type by the first bytes (§12.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sniffed {
    TrueType,
    OpenTypeCff,
    Type1,
    Cff,
}

fn sniff(data: &[u8]) -> Option<Sniffed> {
    let head = |n: usize| slice(data, 0, n);
    if head(4) == Some(&[0, 1, 0, 0]) || head(4) == Some(b"true") || head(4) == Some(b"ttcf") {
        Some(Sniffed::TrueType)
    } else if head(4) == Some(b"OTTO") {
        Some(Sniffed::OpenTypeCff)
    } else if head(3) == Some(b"%!P") {
        Some(Sniffed::Type1)
    } else if head(3) == Some(&[1, 0, 4]) {
        Some(Sniffed::Cff)
    } else if head(2) == Some(&[0x80, 0x01]) {
        Some(Sniffed::Type1)
    } else {
        None
    }
}

fn by_key(key: Key) -> Sniffed {
    match key {
        Key::FontFile => Sniffed::Type1,
        Key::FontFile2 => Sniffed::TrueType,
        Key::FontFile3OpenType => Sniffed::OpenTypeCff,
        Key::FontFile3Type1C | Key::FontFile3CidType0C | Key::FontFile3 => Sniffed::Cff,
    }
}

/// The clauses of a program read by the standard where gs differs (`pdf.by_standard`): several can
/// hold of one program.
pub(crate) type Clauses = [Option<&'static str>; 2];

/// A program for FreeType: bytes, format, the source FontMatrix.
#[derive(Clone, Debug)]
pub(crate) struct Prepared {
    pub bytes: Arc<[u8]>,
    pub format: Format,
    pub matrix: [f64; 6],
    pub cid: bool,
    pub cff2: bool,
    /// The type by bytes does not match the key: gs is silent, we give a class 2 warning.
    pub mismatch: bool,
    /// The `/W` width matrices of CIDFontType0 (CFF only).
    pub widths: Option<Arc<cff::CidMatrices>>,
    /// Multiple Master data (brief S1-34, R4; brief S1-168, D9): for CFF — the Top DICT operator
    /// (12, 24) MultipleMaster, for Type 1 — `/Blend` in the clear-text part. BaseFontName
    /// (12, 22) and BaseFontBlend (12, 23) are signs of an instance, not of masters.
    pub masters: bool,
    /// `/WeightVector` in the clear-text part of a Type 1 program (brief S1-168, D9, measure
    /// `s1168_mm`): gs reads the font as not embedded, whatever else the clear text holds.
    pub weight_vector: bool,
    /// The program read after a repair, as gs reads it (S1-280-P3f): its text
    /// ([`type1::PRIVATE_MATRIX`]).
    pub repaired: Option<&'static str>,
    /// The program read by the standard where gs differs: the clauses ([`type1::MATRIX_CLAUSE`],
    /// [`type1::PAINT_CLAUSE`]).
    pub clauses: Clauses,
}

/// Multiple Master masters in a program (R4): ISO 32000-1 §9.6.2.3 requires of an embedded MMType1
/// 'an ordinary Type 1 font program, not a multiple master font program'.
fn cff_masters(data: &[u8]) -> bool {
    cff::parse(data).is_ok_and(|p| p.entries.iter().any(|e| e.op == cff::MULTIPLE_MASTER))
}

/// `key` in the clear-text part of a Type 1 program (before `eexec`).
fn type1_clear_key(data: &[u8], key: &[u8]) -> bool {
    type1::split(data)
        .ok()
        .and_then(|(eexec, _)| data.get(..eexec))
        .is_some_and(|clear| type1::find_key(clear, key, 0).is_some())
}

/// The Type 1 masters sign: `/Blend` alone (brief S1-168, D9: gs draws a program with `/Blend` or
/// the axis keys and without `/WeightVector` as a plain Type 1, measure `s1168_mm`, `mm_bo`,
/// `mm_ax`).
fn type1_masters(data: &[u8]) -> bool {
    type1_clear_key(data, b"/Blend")
}

/// The type by bytes, then by key; bounds; an identity FontMatrix for Type 1 and CFF.
pub(crate) fn prepare(data: &[u8], key: Key) -> Result<Prepared, Fault> {
    if data.is_empty() {
        return Err(Fault::Broken("empty font program"));
    }
    let keyed = by_key(key);
    let sniffed = sniff(data);
    let kind = sniffed.unwrap_or(keyed);
    let mismatch = sniffed.is_some_and(|s| s != keyed)
        && !(s_is_sfnt(sniffed) && matches!(key, Key::FontFile3OpenType));
    let truetype = |data: &[u8]| -> Result<Prepared, Fault> {
        sfnt::check_truetype(data)?;
        Ok(Prepared {
            bytes: Arc::from(data),
            format: Format::TrueType,
            matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            cid: false,
            cff2: false,
            mismatch,
            widths: None,
            masters: false,
            weight_vector: false,
            repaired: None,
            clauses: [None; 2],
        })
    };
    let cff = |data: &[u8]| -> Result<Prepared, Fault> {
        let n = cff::normalize(data)?;
        Ok(Prepared {
            bytes: Arc::from(n.bytes),
            format: Format::Cff,
            matrix: n.matrix,
            cid: n.cid,
            cff2: false,
            mismatch,
            widths: n.widths.map(Arc::new),
            masters: cff_masters(data),
            weight_vector: false,
            repaired: None,
            clauses: [None; 2],
        })
    };
    match kind {
        Sniffed::TrueType => truetype(data),
        Sniffed::OpenTypeCff => {
            if sfnt::has_glyf(data)? {
                truetype(data)
            } else if sfnt::has_cff2(data)? {
                sfnt::check_cff2(data)?;
                Ok(Prepared {
                    bytes: Arc::from(data),
                    format: Format::TrueType,
                    matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                    cid: false,
                    cff2: true,
                    mismatch,
                    widths: None,
                    masters: false,
                    weight_vector: false,
                    repaired: None,
                    clauses: [
                        Some("OpenType CFF2 font program (ISO 32000-2 Table 125)"),
                        None,
                    ],
                })
            } else {
                cff(&sfnt::extract_cff(data)?)
            }
        }
        Sniffed::Cff => cff(data),
        Sniffed::Type1 => {
            let n = type1::normalize(data)?;
            Ok(Prepared {
                bytes: Arc::from(n.bytes),
                format: Format::Type1,
                matrix: n.matrix,
                cid: false,
                cff2: false,
                mismatch,
                widths: None,
                masters: type1_masters(data),
                weight_vector: type1_clear_key(data, b"/WeightVector"),
                repaired: n.repaired,
                clauses: n.clauses,
            })
        }
    }
}

/// OpenType under `FontFile3/OpenType` with a TrueType header is not a mismatch.
fn s_is_sfnt(s: Option<Sniffed>) -> bool {
    matches!(s, Some(Sniffed::TrueType | Sniffed::OpenTypeCff))
}

/// The dictionary that holds an embedded program, as the D1 list names it (brief S1-168, D1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Holder {
    /// A simple `/TrueType` font.
    TrueType,
    /// A simple `/Type1` font.
    Type1,
    /// A simple `/MMType1` font.
    MMType1,
    /// A `/CIDFontType2` descendant.
    CidType2,
    /// A `/CIDFontType0` descendant.
    CidType0,
}

/// Why the engine does not read an embedded program, for the D1 list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    /// The fault text of [`prepare`].
    Fault(&'static str),
    /// The stream does not decode: an error of code `pdf.malformed` (never `pdf.limit`).
    Undecoded,
    /// FreeType does not open the prepared program: its `FT_Error`.
    Unopened(i32),
}

/// What gs does with a D1 shape besides drawing the font as not embedded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Class {
    /// "An embedded font is invalid": under `-dPDFSTOPONERROR` gs draws none of the font's text,
    /// so the stop variant of the gs reading keeps the refusal.
    A,
    /// "cannot process embedded stream": the same under `-dPDFSTOPONERROR`.
    B,
}

/// `FT_Err_Unknown_File_Format` (FreeType `fterrdef.h`, https://freetype.org/freetype2/docs/reference/ft2-error_code_values.html).
const UNKNOWN_FILE_FORMAT: i32 = 0x02;

/// D1 of brief S1-168: the measured shapes of an embedded program that gs 10.08 draws exactly as
/// the same font without the program, at 72 and 300 ppi (`twin:gs`, `twin:gs3` 0; measures
/// `s1168_bk` and `s1168_noopen` in `docs/tasks/S1-168/measurements.md`), or at 72 ppi (measures
/// `p3f`, `p3f_s1` and `p3f_rev` of S1-280-P3f, `s296` and `s296b` of S1-296). Class A when gs
/// draws none of the font's text under `-dPDFSTOPONERROR` (gs:gsstop ≠ 0), class B otherwise. A
/// shape joins only by a measurement; any other key, fault, limit or FreeType error keeps the
/// refusal.
const SHAPES: &[(Holder, Key, Failure, Class)] = &[
    // bk_tt_trunc, bk_tt_flate
    (
        Holder::TrueType,
        Key::FontFile2,
        Failure::Fault("sfnt: table past the end of the program"),
        Class::A,
    ),
    // d14_dir, d14_dirh, d14_dir3, d14_junk (S1-280-P3f measure `p3f_s1`): cut inside the table
    // directory, after its header, inside the version tag; bytes that are no font. Under
    // `-dPDFSTOPONERROR` gs draws the substitute of an unknown name here, not followed (gs:gsstop 199)
    (
        Holder::TrueType,
        Key::FontFile2,
        Failure::Fault("sfnt: table directory past the end of the program"),
        Class::A,
    ),
    // bk_t0_trunc
    (
        Holder::CidType2,
        Key::FontFile2,
        Failure::Fault("sfnt: table past the end of the program"),
        Class::A,
    ),
    // bk_t1_junk
    (
        Holder::Type1,
        Key::FontFile,
        Failure::Fault("Type 1: no eexec"),
        Class::A,
    ),
    // bk_cff_trunc
    (
        Holder::Type1,
        Key::FontFile3Type1C,
        Failure::Fault("CFF: INDEX past the end of the program"),
        Class::A,
    ),
    // bk_c0_trunc
    (
        Holder::CidType0,
        Key::FontFile3CidType0C,
        Failure::Fault("CFF: INDEX past the end of the program"),
        Class::A,
    ),
    // bk_otf_trunc
    (
        Holder::TrueType,
        Key::FontFile3OpenType,
        Failure::Fault("OpenType: CFF table past the end"),
        Class::A,
    ),
    // c_tt_noopen, c_t0_noopen, c_t1_noopen (FT_Error 0x02; the S1-18 fixtures without `hmtx` and
    // without `loca` give 0x8F and 0x90, and gs draws them otherwise)
    (
        Holder::TrueType,
        Key::FontFile2,
        Failure::Unopened(UNKNOWN_FILE_FORMAT),
        Class::A,
    ),
    (
        Holder::CidType2,
        Key::FontFile2,
        Failure::Unopened(UNKNOWN_FILE_FORMAT),
        Class::A,
    ),
    (
        Holder::Type1,
        Key::FontFile,
        Failure::Unopened(UNKNOWN_FILE_FORMAT),
        Class::A,
    ),
    // bk_empty, bk_t1_empty, bk_cff_empty
    (
        Holder::TrueType,
        Key::FontFile2,
        Failure::Fault("empty font program"),
        Class::B,
    ),
    (
        Holder::Type1,
        Key::FontFile,
        Failure::Fault("empty font program"),
        Class::B,
    ),
    (
        Holder::Type1,
        Key::FontFile3Type1C,
        Failure::Fault("empty font program"),
        Class::B,
    ),
    // cff_two (S1-280-P3f measure `p3f`: gs:gsstop 0), cff_TrueType (measure `p3f_rev`, the same)
    (
        Holder::Type1,
        Key::FontFile3Type1C,
        Failure::Fault("several fonts in CFF"),
        Class::B,
    ),
    (
        Holder::TrueType,
        Key::FontFile3Type1C,
        Failure::Fault("several fonts in CFF"),
        Class::B,
    ),
    // cff_otf_t1, cff_otf_tt, cff_otf_mm (S1-296 measure `s296`), mf_mm (measure `s296b`)
    (
        Holder::Type1,
        Key::FontFile3OpenType,
        Failure::Fault("several fonts in CFF"),
        Class::B,
    ),
    (
        Holder::TrueType,
        Key::FontFile3OpenType,
        Failure::Fault("several fonts in CFF"),
        Class::B,
    ),
    (
        Holder::MMType1,
        Key::FontFile3OpenType,
        Failure::Fault("several fonts in CFF"),
        Class::B,
    ),
    (
        Holder::MMType1,
        Key::FontFile3Type1C,
        Failure::Fault("several fonts in CFF"),
        Class::B,
    ),
    // mf_j (S1-296 measure `s296b`: gs:gsstop 901), cff_cid0 (measure `s296`: blank in gs with and
    // without the program, its ordering is Identity)
    (
        Holder::CidType0,
        Key::FontFile3CidType0C,
        Failure::Fault("several fonts in CFF"),
        Class::A,
    ),
    // cff_otf_cid0 (S1-296 measure `s296`: blank as cff_cid0); the class is that of mf_j by analogy
    (
        Holder::CidType0,
        Key::FontFile3OpenType,
        Failure::Fault("several fonts in CFF"),
        Class::A,
    ),
    // bk_flate_bad, bk_t1_flate_bad, bk_cff_flate_bad
    (
        Holder::TrueType,
        Key::FontFile2,
        Failure::Undecoded,
        Class::B,
    ),
    (Holder::Type1, Key::FontFile, Failure::Undecoded, Class::B),
    (
        Holder::Type1,
        Key::FontFile3Type1C,
        Failure::Undecoded,
        Class::B,
    ),
];

/// The D1 class of a program the engine does not read, with the text of the note; `None` keeps the
/// refusal.
pub(crate) fn unread(holder: Holder, key: Key, failure: Failure) -> Option<(Class, &'static str)> {
    let (.., class) = SHAPES
        .iter()
        .find(|(h, k, f, _)| (*h, *k, *f) == (holder, key, failure))?;
    let text = match failure {
        Failure::Fault(why) => why,
        Failure::Undecoded => "the stream does not decode",
        Failure::Unopened(_) => "font rasteriser: unknown file format",
    };
    Some((*class, text))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The FreeType rows of D1 (brief S1-168, measure `s1168_noopen`; diff review P1, item 3):
    /// `FT_Err_Unknown_File_Format` (0x02, https://freetype.org/freetype2/docs/reference/ft2-error_code_values.html)
    /// under `/FontFile2` of a simple TrueType or a CIDFontType2 and under `/FontFile` of a Type 1
    /// font is class A; the errors of the S1-18 fixtures without `hmtx` and without `loca` (0x8F,
    /// 0x90), and 0x02 under a CIDFontType0, keep the refusal.
    #[test]
    fn unopened_rows() {
        let rows = [
            (Holder::TrueType, Key::FontFile2),
            (Holder::CidType2, Key::FontFile2),
            (Holder::Type1, Key::FontFile),
        ];
        for (holder, key) in rows {
            assert_eq!(
                unread(holder, key, Failure::Unopened(0x02)),
                Some((Class::A, "font rasteriser: unknown file format")),
                "{holder:?}"
            );
            for code in [0x8F, 0x90] {
                assert_eq!(unread(holder, key, Failure::Unopened(code)), None);
            }
        }
        for key in [Key::FontFile2, Key::FontFile3CidType0C] {
            assert_eq!(unread(Holder::CidType0, key, Failure::Unopened(0x02)), None);
        }
    }
}
