//! CFF: bounds before FreeType, an identity FontMatrix in the Top DICT, a bare CFF from OpenType.
//!
//!
//! FontMatrix insertion: the Top DICT INDEX is built anew, all offsets in the rewritten
//! dictionaries are 5 bytes (operator 29), so the length of the new Top DICT does not depend on the
//! offset values. Absolute offsets shift by the difference in the length of the Top DICT INDEX:
//! `CharStrings`, `Private`, `charset` > 2, `Encoding` > 1, `FDSelect`; `charset` 0–2 and
//! `Encoding` 0–1 are built-in tables (`src/cff/cffload.c` of FreeType). The FDArray is built anew
//! at the end of the program with the shifted `Private` of its dictionaries; the FontMatrix of the
//! sub-fonts is not touched. `Subrs` is counted from Private and does not change. A `PaintType`
//! stays: ISO 32000-2 9.9.1 ignores it, and FreeType draws no outline by it. Several fonts, CFF2
//! outside OpenType and an offset into the header, Name, Top DICT, String or Global Subr INDEX —
//! `Broken`.
//!
//! Of the Font DICTs the first 256 are read: an FD index is a `Card8`, the count of the INDEX a
//! `Card16` (Technical Note 5176, section 19, Tables 27 and 29,
//! https://adobe-type-tools.github.io/font-tech-notes/pdfs/5176.CFF.pdf), and FreeType takes no more. The
//! DICTs of one program are held to [`DICT_BYTES`].

use std::collections::BTreeMap;

use crate::bytes::{be, byte, slice};
use crate::program::{DEFAULT_MATRIX, Fault};

const BAD_INDEX: Fault = Fault::Broken("CFF: INDEX past the end of the program");
const BAD_DICT: Fault = Fault::Broken("CFF: broken DICT");

/// INDEX: the end and the items (absolute ranges).
pub(crate) struct Index {
    pub end: usize,
    pub items: Vec<(usize, usize)>,
}

/// The header of an INDEX with a check: `offSize` 1–4, the offsets are within the program. The count of
/// the items and `offSize`; an empty INDEX has none.
fn index_header(data: &[u8], pos: usize) -> Result<(usize, usize), Fault> {
    let count = be(data, pos, 2).ok_or(BAD_INDEX)?;
    if count == 0 {
        return Ok((0, 0));
    }
    let off_size = usize::from(byte(data, pos + 2).ok_or(BAD_INDEX)?);
    if !(1..=4).contains(&off_size) {
        return Err(Fault::Broken("CFF: INDEX offSize outside 1–4"));
    }
    let table_len = (count + 1).checked_mul(off_size).ok_or(BAD_INDEX)?;
    if pos + 3 + table_len > data.len() {
        return Err(BAD_INDEX);
    }
    Ok((count, off_size))
}

/// INDEX with a check: [`index_header`], offsets do not decrease, the end is within the program.
pub(crate) fn read_index(data: &[u8], pos: usize) -> Result<Index, Fault> {
    let (count, off_size) = index_header(data, pos)?;
    if count == 0 {
        return Ok(Index {
            end: pos + 2,
            items: Vec::new(),
        });
    }
    let table = pos + 3;
    let table_len = (count + 1) * off_size;
    let base = table + table_len - 1;
    let mut items = Vec::with_capacity(count);
    let mut prev = be(data, table, off_size).ok_or(BAD_INDEX)?;
    if prev < 1 {
        return Err(Fault::Broken("CFF: INDEX offset is less than 1"));
    }
    for i in 1..=count {
        let off = be(data, table + i * off_size, off_size).ok_or(BAD_INDEX)?;
        if off < prev {
            return Err(Fault::Broken("CFF: INDEX offsets decrease"));
        }
        items.push((base + prev, base + off));
        prev = off;
    }
    let end = base + prev;
    if end > data.len() {
        return Err(BAD_INDEX);
    }
    Ok(Index { end, items })
}

/// A DICT operand: the value and the range of the raw bytes.
#[derive(Clone, Debug)]
pub(crate) struct Operand {
    pub value: f64,
    pub raw: (usize, usize),
}

/// A DICT entry: the operator (`12 x` — 1200 + x), the operands, the range of the operator.
#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub op: u16,
    pub operands: Vec<Operand>,
    pub op_raw: (usize, usize),
}

/// A real operand (operator 30): nibble notation; `i` — the first byte after 30.
fn real(data: &[u8], mut i: usize, end: usize) -> Result<(f64, usize), Fault> {
    let mut text = String::new();
    loop {
        if i >= end {
            return Err(BAD_DICT);
        }
        let b = byte(data, i).ok_or(BAD_DICT)?;
        i += 1;
        for nibble in [b >> 4, b & 0xF] {
            match nibble {
                0..=9 => text.push(char::from(b'0' + nibble)),
                0xA => text.push('.'),
                0xB => text.push('E'),
                0xC => text.push_str("E-"),
                0xE => text.push('-'),
                0xF => return Ok((text.parse::<f64>().unwrap_or(0.0), i)),
                _ => return Err(BAD_DICT),
            }
        }
    }
}

/// The bytes of a kept operator and of a kept operand: the sizes of [`Entry`] and [`Operand`] on 64
/// bits, fixed so that a program is refused on every platform or on none.
const OPERATOR: usize = 48;
const OPERAND: usize = 24;
/// The bytes of the range of an INDEX item.
const RANGE: usize = 16;

/// The bytes that the Top DICT and the Font DICTs of a program take: the entries that are kept, the
/// operands as they are written in the program (a real number has no longest form), the ranges of the
/// Font DICTs, the DICTs that are written. The number is that of the entries of 257 DICTs of all 277
/// operators (Technical Note 5176, section 4: the bytes 0–21, of which 12 opens a second one) with 48
/// operands each: far over what a font without repeated operators has.
pub(crate) const DICT_BYTES: usize = 257 * 277 * (OPERATOR + 48 * OPERAND);
const DICT_LIMIT: Fault = Fault::Broken("CFF: limit of DICT bytes: 85426800");

/// Take `bytes` from what is `left` of the program's sum ([`DICT_BYTES`]).
fn take(left: &mut usize, bytes: usize) -> Result<(), Fault> {
    *left = left.checked_sub(bytes).ok_or(DICT_LIMIT)?;
    Ok(())
}

/// Parsing a DICT in `data[start..end]`; the entries, and the bytes of the operands, are paid from
/// `left` before they are kept.
pub(crate) fn parse_dict(
    data: &[u8],
    start: usize,
    end: usize,
    left: &mut usize,
) -> Result<Vec<Entry>, Fault> {
    if end > data.len() || start > end {
        return Err(BAD_DICT);
    }
    let at = |i: usize| {
        if i < end {
            byte(data, i).ok_or(BAD_DICT)
        } else {
            Err(BAD_DICT)
        }
    };
    let mut out = Vec::new();
    let mut operands = Vec::new();
    let mut i = start;
    while i < end {
        let b0 = at(i)?;
        let begin = i;
        let value = match b0 {
            0..=11 | 13..=21 => {
                take(left, OPERATOR)?;
                out.push(Entry {
                    op: u16::from(b0),
                    operands: std::mem::take(&mut operands),
                    op_raw: (i, i + 1),
                });
                i += 1;
                continue;
            }
            12 => {
                let b1 = at(i + 1)?;
                take(left, OPERATOR)?;
                out.push(Entry {
                    op: 1200 + u16::from(b1),
                    operands: std::mem::take(&mut operands),
                    op_raw: (i, i + 2),
                });
                i += 2;
                continue;
            }
            28 => {
                let v = i16::from_be_bytes([at(i + 1)?, at(i + 2)?]);
                i += 3;
                f64::from(v)
            }
            29 => {
                let v = i32::from_be_bytes([at(i + 1)?, at(i + 2)?, at(i + 3)?, at(i + 4)?]);
                i += 5;
                f64::from(v)
            }
            30 => {
                let (v, next) = real(data, i + 1, end)?;
                i = next;
                v
            }
            32..=246 => {
                i += 1;
                f64::from(i32::from(b0) - 139)
            }
            247..=254 => {
                let b1 = i32::from(at(i + 1)?);
                i += 2;
                let b0 = i32::from(b0);
                f64::from(if b0 <= 250 {
                    (b0 - 247) * 256 + b1 + 108
                } else {
                    -(b0 - 251) * 256 - b1 - 108
                })
            }
            _ => return Err(BAD_DICT),
        };
        if operands.len() >= 48 {
            return Err(BAD_DICT);
        }
        take(left, OPERAND + (i - begin))?;
        operands.push(Operand {
            value,
            raw: (begin, i),
        });
    }
    Ok(out)
}

/// A 5-byte integer (operator 29).
fn int5(v: isize) -> Result<[u8; 5], Fault> {
    let v = i32::try_from(v).map_err(|_| Fault::Broken("CFF: offset is greater than 2³¹"))?;
    let b = v.to_be_bytes();
    Ok([29, b[0], b[1], b[2], b[3]])
}

/// An INDEX from items (offSize — the smallest sufficient).
pub(crate) fn build_index(items: &[Vec<u8>]) -> Vec<u8> {
    if items.is_empty() {
        return vec![0, 0];
    }
    let total: usize = items.iter().map(Vec::len).sum::<usize>() + 1;
    let size: usize = match total {
        0..=0xFF => 1,
        0x100..=0xFFFF => 2,
        0x1_0000..=0xFF_FFFF => 3,
        _ => 4,
    };
    let mut out = Vec::with_capacity(3 + (items.len() + 1) * size + total);
    out.extend_from_slice(&(items.len() as u16).to_be_bytes());
    out.push(size as u8);
    let mut off = 1usize;
    let push = |out: &mut Vec<u8>, v: usize| {
        for k in (0..size).rev() {
            out.push((v >> (8 * k)) as u8);
        }
    };
    push(&mut out, off);
    for item in items {
        off += item.len();
        push(&mut out, off);
    }
    for item in items {
        out.extend_from_slice(item);
    }
    out
}

const CHARSET: u16 = 15;
const ENCODING: u16 = 16;
const CHARSTRINGS: u16 = 17;
const PRIVATE: u16 = 18;
#[cfg(test)]
const FONT_NAME_SID: u16 = 2;
#[cfg(test)]
const FAMILY_NAME_SID: u16 = 3;
const FONT_MATRIX: u16 = 1207;
/// The Top DICT operator (12, 24) MultipleMaster.
pub(crate) const MULTIPLE_MASTER: u16 = 1224;
const ROS: u16 = 1230;
const FD_ARRAY: u16 = 1236;
const FD_SELECT: u16 = 1237;
#[cfg(test)]
const CID_FONT_NAME: u16 = 1238;

/// The identity FontMatrix: `1 0 0 1 0 0 FontMatrix`.
const IDENTITY: [u8; 8] = [140, 139, 139, 140, 139, 139, 12, 7];

/// The only non-negative integer operand.
fn single(entry: &Entry) -> Result<usize, Fault> {
    match entry.operands.as_slice() {
        [o] if o.value >= 0.0 && o.value.fract() == 0.0 && o.value < 2_147_483_648.0 => {
            Ok(o.value as usize)
        }
        _ => Err(Fault::Broken("CFF: offset is not an integer")),
    }
}

/// `Private`: size and offset.
fn private(entry: &Entry) -> Result<(usize, usize), Fault> {
    match entry.operands.as_slice() {
        [size, offset]
            if [size.value, offset.value]
                .iter()
                .all(|v| *v >= 0.0 && v.fract() == 0.0 && *v < 2_147_483_648.0) =>
        {
            Ok((size.value as usize, offset.value as usize))
        }
        _ => Err(Fault::Broken("CFF: broken Private")),
    }
}

/// Whether the offset of an entry shifts: the built-in `charset` 0–2 and `Encoding` 0–1 — no.
fn shifts(entry: &Entry) -> Result<bool, Fault> {
    Ok(match entry.op {
        CHARSET => single(entry)? > 2,
        ENCODING => single(entry)? > 1,
        CHARSTRINGS | FD_SELECT => true,
        _ => false,
    })
}

/// The absolute offset lies beyond the header INDEXes and within the program.
fn check_offset(offset: usize, header_end: usize, len: usize) -> Result<(), Fault> {
    if offset < header_end {
        return Err(Fault::Broken("CFF: offset into the header INDEXes"));
    }
    if offset >= len {
        return Err(Fault::Broken("CFF: offset past the end of the program"));
    }
    Ok(())
}

fn check_private(entries: &[Entry], header_end: usize, len: usize) -> Result<(), Fault> {
    for e in entries.iter().filter(|e| e.op == PRIVATE) {
        let (size, offset) = private(e)?;
        if size > 0 {
            check_offset(offset, header_end, len)?;
        }
        if offset.saturating_add(size) > len {
            return Err(Fault::Broken("CFF: Private past the end of the program"));
        }
    }
    Ok(())
}

fn copy(out: &mut Vec<u8>, data: &[u8], range: (usize, usize)) -> Result<(), Fault> {
    out.extend_from_slice(slice(data, range.0, range.1).ok_or(BAD_DICT)?);
    Ok(())
}

/// The dictionary anew: the shifted offsets are 5 bytes plus `delta`; `FDArray` — `fd_array`; the
/// FontMatrix is removed, and in the Top DICT (`top`) the operator (12, 24) MultipleMaster too.
///
/// gs 10.08 draws a CFF whose Top DICT holds (12, 24) as the same program without it, under
/// `/Type1` and `/MMType1`, and FreeType does not open it with the operator.
///
fn rewrite(
    data: &[u8],
    entries: &[Entry],
    delta: isize,
    fd_array: isize,
    top: bool,
) -> Result<Vec<u8>, Fault> {
    let moved = |v: usize| int5(v as isize + delta);
    let mut out = Vec::new();
    for e in entries {
        match e.op {
            FONT_MATRIX => continue,
            MULTIPLE_MASTER if top => continue,
            FD_ARRAY => out.extend_from_slice(&int5(fd_array)?),
            PRIVATE => {
                let (_, offset) = private(e)?;
                let size = e.operands.first().ok_or(BAD_DICT)?;
                copy(&mut out, data, size.raw)?;
                out.extend_from_slice(&moved(offset)?);
            }
            _ if shifts(e)? => out.extend_from_slice(&moved(single(e)?)?),
            _ => {
                for o in &e.operands {
                    copy(&mut out, data, o.raw)?;
                }
            }
        }
        copy(&mut out, data, e.op_raw)?;
    }
    Ok(out)
}

/// The FontMatrix of an entry: six numbers; otherwise `None`.
fn matrix_of(entries: &[Entry]) -> Option<Option<[f64; 6]>> {
    let e = entries.iter().find(|e| e.op == FONT_MATRIX)?;
    let v: Vec<f64> = e.operands.iter().map(|o| o.value).collect();
    Some(<[f64; 6]>::try_from(v).ok())
}

/// A parsed CFF: the header INDEXes and the Top DICT.
pub(crate) struct Parsed {
    pub name: Index,
    pub top: Index,
    #[cfg_attr(not(test), allow(dead_code))]
    pub strings: Index,
    pub header_end: usize,
    pub entries: Vec<Entry>,
}

/// [`parse_within`] with the whole sum of a program.
pub(crate) fn parse(data: &[u8]) -> Result<Parsed, Fault> {
    parse_within(data, &mut { DICT_BYTES })
}

/// Header, Name, Top DICT, String and Global Subr INDEX; the entries are paid from `left`.
fn parse_within(data: &[u8], left: &mut usize) -> Result<Parsed, Fault> {
    if data.len() < 4 {
        return Err(Fault::Broken("CFF: header is shorter than 4 bytes"));
    }
    match byte(data, 0) {
        Some(1) => {}
        Some(2) => return Err(Fault::Broken("CFF2 is only allowed in an OpenType program")),
        _ => return Err(Fault::Broken("CFF: header version")),
    }
    let hdr = usize::from(byte(data, 2).ok_or(BAD_INDEX)?);
    let off_size = byte(data, 3).ok_or(BAD_INDEX)?;
    if hdr < 4 || !(1..=4).contains(&off_size) {
        return Err(Fault::Broken("CFF: header"));
    }
    let name = read_index(data, hdr)?;
    match name.items.len() {
        1 => {}
        0 => return Err(Fault::Broken("CFF: empty Name INDEX")),
        // ISO 32000-2 9.9 and the CFF format allow one font in a PDF `FontFile3`: broken input;
        // gs draws it as the font without a program.
        _ => return Err(Fault::Broken("several fonts in CFF")),
    }
    let top = read_index(data, name.end)?;
    let &[(top_start, top_end)] = top.items.as_slice() else {
        return Err(Fault::Broken("CFF: Top DICT INDEX"));
    };
    let strings = read_index(data, top.end)?;
    let gsubrs = read_index(data, strings.end)?;
    let entries = parse_dict(data, top_start, top_end, left)?;
    Ok(Parsed {
        name,
        top,
        strings,
        header_end: gsubrs.end,
        entries,
    })
}

/// The program's own name: entry 0 of the Name INDEX as bytes; `None` without a readable
/// non-empty one.
pub(crate) fn font_name(data: &[u8]) -> Option<Vec<u8>> {
    let name = read_index(data, usize::from(byte(data, 2)?)).ok()?;
    let &(s, t) = name.items.first()?;
    slice(data, s, t)
        .filter(|n| !n.is_empty())
        .map(<[u8]>::to_vec)
}

/// Result of the CFF preparation.
pub(crate) struct Normalized {
    pub bytes: Vec<u8>,
    pub matrix: [f64; 6],
    pub cid: bool,
    /// The matrices of the glyphs: their shapes and the widths `/W` of a CIDFontType0; `None`
    /// — the FDSelect is not readable.
    pub widths: Option<CidMatrices>,
    /// The advance scales of a CID-keyed CFF with a FontMatrix in an FD.
    pub advances: Option<FdAdvances>,
    /// [`FD_MATRIX_CLAUSE`] where gs loses glyphs that the standard draws.
    pub clause: Option<&'static str>,
}

/// The clause of a Font DICT without a FontMatrix after one with it, none in the Top DICT: its
/// glyphs are drawn at the default of the operator, where gs draws none of them; in the other
/// order of the FDs gs takes the default too.
pub(crate) const FD_MATRIX_CLAUSE: &str = "FontMatrix absent in a Font DICT of a CID-keyed CFF: \
     the default 0.001 0 0 0.001 0 0 (Adobe Technical Note 5176, Table 9)";

/// The advance of a CID-keyed CFF with a FontMatrix in an FD: units × 1000 × the length of the
/// first row of M, M = FD × top dictionary as in [`CidMatrices`] (no top matrix: M = FD), in `f64`.
/// The FD is that of the glyph FreeType loads: it takes the index of a bare CID-keyed CFF for a CID
/// and finds the GID through the charset, the lowest for a repeated CID (`src/cff/cffgload.c`,
/// `src/cff/cffload.c` 2.15.0); a program with an unreadable charset does not open there.
///
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum FdAdvances {
    /// 1000 × the length by FD, FD by glyph index in ascending order; an empty second list means one
    /// scale for all glyphs.
    Scales(Vec<f64>, Vec<(u16, u8)>),
    /// The matrices differ and the FDSelect is not readable.
    Unreadable,
}

impl FdAdvances {
    /// The scale of the glyph loaded for `index`: glyph 0 where the charset has no such CID
    /// ([`crate::glyph::load`]).
    pub(crate) fn of_index(&self, index: u32) -> Result<f64, Fault> {
        match self {
            Self::Unreadable => Err(Fault::Broken("CFF: FDSelect not readable")),
            Self::Scales(scales, fds) => {
                let fd = u16::try_from(index)
                    .ok()
                    .and_then(|index| fds.binary_search_by_key(&index, |&(i, _)| i).ok())
                    .and_then(|at| fds.get(at))
                    .or(fds.first())
                    .map_or(0, |&(_, fd)| usize::from(fd));
                scales
                    .get(fd)
                    .copied()
                    .ok_or(Fault::Broken("CFF: no FDArray"))
            }
        }
    }

    /// Bytes in memory (the `held` count).
    pub(crate) fn weight(&self) -> usize {
        std::mem::size_of::<Self>()
            + match self {
                Self::Scales(scales, fds) => {
                    std::mem::size_of_val(&scales[..]) + std::mem::size_of_val(&fds[..])
                }
                Self::Unreadable => 0,
            }
    }
}

/// The advance scales (see [`FdAdvances`]); `None` — no ROS or no FD with a FontMatrix: the scale is
/// that of the program's FontMatrix.
fn fd_advances(
    data: &[u8],
    entries: &[Entry],
    fd_dicts: &[Vec<Entry>],
    glyphs: usize,
) -> Option<FdAdvances> {
    let own: Vec<Option<[f64; 6]>> = fd_dicts.iter().map(|fd| matrix_of(fd).flatten()).collect();
    if !entries.iter().any(|e| e.op == ROS) || own.iter().all(Option::is_none) {
        return None;
    }
    let top = matrix_of(entries).flatten();
    let rows: Vec<[f64; 2]> = own
        .iter()
        .map(|fd| match (fd, top) {
            (Some(m), None) => [m[0], m[1]],
            (Some(m), Some(t)) => [m[0] * t[0] + m[1] * t[2], m[0] * t[1] + m[1] * t[3]],
            (None, t) => {
                let t = t.unwrap_or(DEFAULT_MATRIX);
                [t[0], t[1]]
            }
        })
        .collect();
    let scales: Vec<f64> = rows
        .iter()
        .map(|&[x, y]| libm::hypot(x, y) * 1000.0)
        .collect();
    if scales.iter().all(|s| Some(s) == scales.first()) {
        return Some(FdAdvances::Scales(
            scales.into_iter().take(1).collect(),
            Vec::new(),
        ));
    }
    let by_index = || {
        let at = single(entries.iter().find(|e| e.op == FD_SELECT)?).ok()?;
        let fds = fd_select(data, at, glyphs, scales.len())?;
        let cids = charset_cids(data, entries, glyphs).ok()?;
        let mut list: Vec<(u16, u8)> = std::iter::once(0)
            .chain(cids)
            .zip(fds)
            .filter_map(|(cid, fd)| Some((u16::try_from(cid).ok()?, fd)))
            .collect();
        list.sort_by_key(|&(cid, _)| cid);
        list.dedup_by_key(|&mut (cid, _)| cid);
        Some(list)
    };
    Some(match by_index() {
        Some(list) => FdAdvances::Scales(scales, list),
        None => FdAdvances::Unreadable,
    })
}

/// The matrices of the glyphs of a CFF, by CID: gs draws a glyph of a CID-keyed font by the product
/// of the FontMatrix of its FD and that of the top dictionary, and the program for FreeType has
/// neither ([`normalize`]).
///
/// The same M serves the widths `/W` of CIDFontType0: gs carries the width back through M⁻¹ and
/// forward through the glyph matrix M × S, M = f32(FD × top dictionary), the linear part (xx, xy,
/// yx, yy) in `f32`, FD by the glyph's FDSelect. The FontMatrix of the top dictionary is [0.001 0 0
/// 0.001] by default, that of an FD is the identity; if the top one is absent and the FD has one,
/// it is FD × 1000 (each element f32(1000·x)). Without ROS there is one M = the program's
/// FontMatrix. gs loses the glyphs of an FD without a matrix after one with it where the top one is
/// absent; that is not repeated ([`FD_MATRIX_CLAUSE`]).
#[derive(Clone, Debug, PartialEq)]
pub struct CidMatrices {
    /// M by FD; when all FDs have the same M, one entry.
    matrices: Vec<[f32; 4]>,
    /// FD by CID, in ascending CID order; empty means a single M.
    by_cid: Vec<(u16, u8)>,
    /// The FD of glyph 0, for a CID outside the charset.
    notdef: u8,
}

impl CidMatrices {
    /// M of the glyph with CID `cid` (for a CFF without ROS, of glyph `cid`).
    pub fn of_cid(&self, cid: u32) -> Option<[f32; 4]> {
        if self.by_cid.is_empty() {
            return self.matrices.first().copied();
        }
        let fd = u16::try_from(cid)
            .ok()
            .and_then(|c| self.by_cid.binary_search_by_key(&c, |&(c, _)| c).ok())
            .and_then(|i| self.by_cid.get(i))
            .map_or(self.notdef, |&(_, fd)| fd);
        self.matrices.get(usize::from(fd)).copied()
    }

    /// Bytes in memory (the `held` count).
    pub(crate) fn weight(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.matrices.len() * std::mem::size_of::<[f32; 4]>()
            + self.by_cid.len() * std::mem::size_of::<(u16, u8)>()
    }
}

/// The linear part of the FontMatrix in `f32`.
fn linear(m: [f64; 6]) -> [f32; 4] {
    [m[0] as f32, m[1] as f32, m[2] as f32, m[3] as f32]
}

/// The product a × b (row by matrix) in `f64` from `f32`, the elements — `f32`.
///
fn product(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let [a0, a1, a2, a3] = a.map(f64::from);
    let [b0, b1, b2, b3] = b.map(f64::from);
    [
        (a0 * b0 + a1 * b2) as f32,
        (a0 * b1 + a1 * b3) as f32,
        (a2 * b0 + a3 * b2) as f32,
        (a2 * b1 + a3 * b3) as f32,
    ]
}

/// FDSelect (formats 0 and 3): the FD by GID; a broken one — `None`.
fn fd_select(data: &[u8], at: usize, glyphs: usize, fds: usize) -> Option<Vec<u8>> {
    let ok = |fd: u8| usize::from(fd) < fds;
    match byte(data, at)? {
        0 => {
            let out = slice(data, at + 1, at + 1 + glyphs)?.to_vec();
            out.iter().all(|&fd| ok(fd)).then_some(out)
        }
        3 => {
            let ranges = be(data, at + 1, 2)?;
            let mut out = Vec::with_capacity(glyphs);
            let mut pos = at + 3;
            for i in 0..ranges {
                let first = be(data, pos, 2)?;
                let fd = byte(data, pos + 2)?;
                let next = be(data, pos + 3, 2)?;
                if (i == 0 && first != 0) || first != out.len() || next <= first || !ok(fd) {
                    return None;
                }
                out.resize(next.min(glyphs).max(out.len()), fd);
                pos += 3;
            }
            (out.len() == glyphs).then_some(out)
        }
        _ => None,
    }
}

/// The matrices of the glyphs (see [`CidMatrices`]).
fn cid_matrices(
    data: &[u8],
    entries: &[Entry],
    fd_dicts: &[Vec<Entry>],
    glyphs: usize,
) -> Option<CidMatrices> {
    let top = matrix_of(entries);
    let top_present = matches!(top, Some(Some(_)));
    let top = linear(match top {
        Some(Some(m)) => m,
        _ => DEFAULT_MATRIX,
    });
    if !entries.iter().any(|e| e.op == ROS) || fd_dicts.is_empty() {
        return Some(CidMatrices {
            matrices: vec![top],
            by_cid: Vec::new(),
            notdef: 0,
        });
    }
    let matrices: Vec<[f32; 4]> = fd_dicts
        .iter()
        .map(|fd| {
            let own = match matrix_of(fd) {
                Some(Some(m)) => linear(m),
                _ => [1.0, 0.0, 0.0, 1.0],
            };
            let own = match (top_present, matrix_of(fd)) {
                (false, Some(Some(_))) => own.map(|x| (1000.0 * f64::from(x)) as f32),
                _ => own,
            };
            product(own, top)
        })
        .collect();
    if matrices.iter().all(|m| Some(m) == matrices.first()) {
        return Some(CidMatrices {
            matrices: matrices.into_iter().take(1).collect(),
            by_cid: Vec::new(),
            notdef: 0,
        });
    }
    let at = single(entries.iter().find(|e| e.op == FD_SELECT)?).ok()?;
    let fds = fd_select(data, at, glyphs, matrices.len())?;
    let cids = charset_cids(data, entries, glyphs).ok()?;
    let mut by_cid: Vec<(u16, u8)> = cids
        .iter()
        .zip(fds.iter().skip(1))
        .filter_map(|(&cid, &fd)| Some((u16::try_from(cid).ok()?, fd)))
        .collect();
    // A CID twice in the charset (no standard allows it): FreeType draws the glyph of the lowest GID
    // (`src/cff/cffload.c` 2.15.0). The sort is stable, so the FD of that glyph stays.
    by_cid.sort_by_key(|&(cid, _)| cid);
    by_cid.dedup_by_key(|&mut (cid, _)| cid);
    Some(CidMatrices {
        matrices,
        by_cid,
        notdef: *fds.first()?,
    })
}

/// The Font DICTs that a program can have: an FD index is one byte.
const FONT_DICTS: usize = 256;

/// The first [`FONT_DICTS`] Font DICTs of the arrays at `offsets`, in their order. An INDEX that several
/// operators name is read once, its items are paid from `left`. Every offset is given to `check` before
/// it is read, and every DICT after. Past the last DICT an INDEX is not read, only its header checked.
fn font_dicts(
    data: &[u8],
    offsets: impl Iterator<Item = Result<usize, Fault>>,
    left: &mut usize,
    check: impl Fn(usize) -> Result<(), Fault>,
    check_dict: impl Fn(&[Entry]) -> Result<(), Fault>,
) -> Result<Vec<Vec<Entry>>, Fault> {
    let mut dicts: Vec<Vec<Entry>> = Vec::new();
    let mut arrays: BTreeMap<usize, Vec<(usize, usize)>> = BTreeMap::new();
    for offset in offsets {
        let offset = offset?;
        check(offset)?;
        let (count, _) = index_header(data, offset)?;
        if dicts.len() >= FONT_DICTS {
            continue;
        }
        let items = match arrays.entry(offset) {
            std::collections::btree_map::Entry::Occupied(known) => known.into_mut(),
            std::collections::btree_map::Entry::Vacant(new) => {
                // Those read, and those kept.
                take(left, RANGE * (count + count.min(FONT_DICTS)))?;
                let mut items = read_index(data, offset)?.items;
                items.truncate(FONT_DICTS);
                items.shrink_to_fit();
                new.insert(items)
            }
        };
        for &(s, t) in items.iter().take(FONT_DICTS - dicts.len()) {
            let dict = parse_dict(data, s, t, left)?;
            check_dict(&dict)?;
            dicts.push(dict);
        }
    }
    Ok(dicts)
}

/// A bare CFF with an identity FontMatrix in the Top DICT, none in the Font DICTs and without the
/// operator (12, 24); the bounds are checked. The matrices of the glyphs are in
/// [`Normalized::matrix`] and [`Normalized::widths`]: FreeType applies one of an FD at one unit per
/// em, so it rounds the outline.
pub(crate) fn normalize(data: &[u8]) -> Result<Normalized, Fault> {
    normalize_within(data, DICT_BYTES)
}

/// [`normalize`] with `left` bytes for the DICTs ([`DICT_BYTES`]).
pub(crate) fn normalize_within(data: &[u8], mut left: usize) -> Result<Normalized, Fault> {
    let p = parse_within(data, &mut left)?;
    let entries = &p.entries;
    let matrix = match matrix_of(entries) {
        None => DEFAULT_MATRIX,
        Some(Some(m)) => m,
        Some(None) => return Err(Fault::Broken("CFF: broken FontMatrix")),
    };
    let cid = entries.iter().any(|e| e.op == ROS);

    let mut has_charstrings = false;
    let mut has_fd_array = false;
    let mut glyphs = 0;
    // The glyphs by the offset of a CharStrings INDEX: the last operator counts, each is checked.
    let mut counts: BTreeMap<usize, usize> = BTreeMap::new();
    for e in entries {
        if shifts(e)? {
            check_offset(single(e)?, p.header_end, data.len())?;
        }
        match e.op {
            CHARSTRINGS => {
                let at = single(e)?;
                glyphs = match counts.get(&at) {
                    Some(&known) => known,
                    None => {
                        let count = read_index(data, at)?.items.len();
                        counts.insert(at, count);
                        count
                    }
                };
                has_charstrings = true;
            }
            FD_ARRAY => has_fd_array = true,
            _ => {}
        }
    }
    let fd_dicts = font_dicts(
        data,
        entries.iter().filter(|e| e.op == FD_ARRAY).map(single),
        &mut left,
        |at| check_offset(at, p.header_end, data.len()),
        |dict| check_private(dict, p.header_end, data.len()),
    )?;
    if !has_charstrings {
        return Err(Fault::Broken("CFF: no CharStrings"));
    }
    check_private(entries, p.header_end, data.len())?;

    // The length of the new Top DICT does not depend on the offset values (all are 5 bytes).
    let mut probe = rewrite(data, entries, 0, 0, true)?;
    probe.extend_from_slice(&IDENTITY);
    let old_len = p.top.end - p.name.end;
    let new_len = build_index(&[probe]).len();
    let delta = new_len as isize - old_len as isize;
    let fd_array_at = data.len() as isize + delta;
    let mut top_dict = rewrite(data, entries, delta, fd_array_at, true)?;
    top_dict.extend_from_slice(&IDENTITY);
    let top_index = build_index(&[top_dict]);

    let mut out = Vec::with_capacity(data.len() + new_len + 64);
    out.extend_from_slice(slice(data, 0, p.name.end).ok_or(BAD_INDEX)?);
    out.extend_from_slice(&top_index);
    out.extend_from_slice(data.get(p.top.end..).ok_or(BAD_INDEX)?);
    if has_fd_array {
        let mut items = Vec::with_capacity(fd_dicts.len());
        for dict in &fd_dicts {
            let written = rewrite(data, dict, delta, 0, false)?;
            take(&mut left, written.len())?;
            items.push(written);
        }
        out.extend_from_slice(&build_index(&items));
    }
    let widths = cid_matrices(data, entries, &fd_dicts, glyphs);
    let advances = fd_advances(data, entries, &fd_dicts, glyphs);
    let matrix = match fd_scaled(entries, &fd_dicts) {
        true => [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        false => matrix,
    };
    Ok(Normalized {
        bytes: out,
        matrix,
        cid,
        widths,
        advances,
        clause: fd_clause(entries, &fd_dicts),
    })
}

/// The Font DICTs of a CID-keyed CFF whose top dictionary has no FontMatrix: which of them have
/// one; empty for any other program.
fn fd_only(entries: &[Entry], fd_dicts: &[Vec<Entry>]) -> Vec<bool> {
    if matrix_of(entries).is_some() || !entries.iter().any(|e| e.op == ROS) {
        return Vec::new();
    }
    fd_dicts
        .iter()
        .map(|fd| matches!(matrix_of(fd), Some(Some(_))))
        .collect()
}

/// Whether every FD has a FontMatrix and the top dictionary none: the FontMatrix of the program is
/// then the identity, M = FD, otherwise that of the top dictionary or its default. The glyphs take
/// theirs by [`CidMatrices`].
fn fd_scaled(entries: &[Entry], fd_dicts: &[Vec<Entry>]) -> bool {
    let fds = fd_only(entries, fd_dicts);
    !fds.is_empty() && fds.iter().all(|&own| own)
}

/// [`FD_MATRIX_CLAUSE`] for an FD without a matrix after one with it.
fn fd_clause(entries: &[Entry], fd_dicts: &[Vec<Entry>]) -> Option<&'static str> {
    fd_only(entries, fd_dicts)
        .iter()
        .skip_while(|&&own| !own)
        .any(|&own| !own)
        .then_some(FD_MATRIX_CLAUSE)
}

/// The FontMatrix of the top dictionary and the FDs: whether there is a ROS, the top one, per FD
/// (`None` — no entry, `Some(None)` — broken). For a dry run of the corpus
/// ([`crate::probe::font_matrices`]).
pub(crate) type Matrices = (
    bool,
    Option<Option<[f64; 6]>>,
    Vec<Option<Option<[f64; 6]>>>,
);

pub(crate) fn font_matrices(data: &[u8]) -> Result<Matrices, Fault> {
    let mut left = DICT_BYTES;
    let p = parse_within(data, &mut left)?;
    let first = p.entries.iter().find(|e| e.op == FD_ARRAY).map(single);
    let fds = font_dicts(data, first.into_iter(), &mut left, |_| Ok(()), |_| Ok(()))?;
    Ok((
        p.entries.iter().any(|e| e.op == ROS),
        matrix_of(&p.entries),
        fds.iter().map(|fd| matrix_of(fd)).collect(),
    ))
}

/// A string by SID: standard (0–390) — `None`, own — from the String INDEX.
#[cfg(test)]
fn string(data: &[u8], p: &Parsed, sid: usize) -> Option<Vec<u8>> {
    let (s, t) = *p.strings.items.get(sid.checked_sub(391)?)?;
    slice(data, s, t).map(<[u8]>::to_vec)
}

/// The font names (Name INDEX, FullName/FamilyName/CIDFontName by SID) — for the Reserved Font Name
/// test (R15).
#[cfg(test)]
pub(crate) fn names(data: &[u8]) -> Result<Vec<Vec<u8>>, Fault> {
    let p = parse(data)?;
    let mut out = Vec::new();
    for &(s, t) in &p.name.items {
        out.push(slice(data, s, t).ok_or(BAD_INDEX)?.to_vec());
    }
    for e in &p.entries {
        if matches!(e.op, FONT_NAME_SID | FAMILY_NAME_SID | CID_FONT_NAME)
            && let Some(name) = string(data, &p, single(e)?)
        {
            out.push(name);
        }
    }
    if let Some(fd) = p.entries.iter().find(|e| e.op == FD_ARRAY) {
        for &(s, t) in &read_index(data, single(fd)?)?.items {
            for e in parse_dict(data, s, t, &mut { DICT_BYTES })? {
                if e.op == CID_FONT_NAME
                    && let Some(name) = string(data, &p, single(&e)?)
                {
                    out.push(name);
                }
            }
        }
    }
    Ok(out)
}

/// The CIDs by the charset of a CID-keyed CFF (formats 0–2), without CID 0; not CID-keyed — empty.
/// For the A5 comparison on the programs of the corpus.
pub(crate) fn cids(data: &[u8]) -> Result<Vec<u32>, Fault> {
    let p = parse(data)?;
    if !p.entries.iter().any(|e| e.op == ROS) {
        return Ok(Vec::new());
    }
    let cs = p
        .entries
        .iter()
        .find(|e| e.op == CHARSTRINGS)
        .ok_or(BAD_DICT)?;
    let glyphs = read_index(data, single(cs)?)?.items.len();
    charset_cids(data, &p.entries, glyphs)
}

/// The CIDs of the charset of a CID-keyed CFF that FreeType can load, ascending.
pub(crate) fn sorted_cids(data: &[u8]) -> Result<std::sync::Arc<[u16]>, Fault> {
    let mut list: Vec<u16> = cids(data)?
        .into_iter()
        .filter_map(|cid| u16::try_from(cid).ok())
        .collect();
    list.sort_unstable();
    list.dedup();
    Ok(list.into())
}

/// The CIDs of glyphs 1… by the charset (formats 0–2) of the Top DICT `entries`.
fn charset_cids(data: &[u8], entries: &[Entry], glyphs: usize) -> Result<Vec<u32>, Fault> {
    let Some(charset) = entries.iter().find(|e| e.op == CHARSET) else {
        return Ok((1..glyphs as u32).collect());
    };
    let at = single(charset)?;
    if at <= 2 {
        return Ok((1..glyphs as u32).collect());
    }
    let mut out = Vec::new();
    let format = byte(data, at).ok_or(BAD_INDEX)?;
    let mut pos = at + 1;
    while out.len() + 1 < glyphs {
        let first = be(data, pos, 2).ok_or(BAD_INDEX)? as u32;
        let left = match format {
            0 => {
                out.push(first);
                pos += 2;
                continue;
            }
            1 => {
                let n = u32::from(byte(data, pos + 2).ok_or(BAD_INDEX)?);
                pos += 3;
                n
            }
            2 => {
                let n = be(data, pos + 2, 2).ok_or(BAD_INDEX)? as u32;
                pos += 4;
                n
            }
            _ => return Err(Fault::Broken("CFF: charset format")),
        };
        out.extend((first..=first.saturating_add(left)).take(glyphs - 1 - out.len()));
    }
    Ok(out)
}

#[cfg(test)]
mod widths_tests {
    use super::*;

    /// A DICT entry with operands `values` (the raw ranges are not needed by the rule).
    fn entry(op: u16, values: &[f64]) -> Entry {
        Entry {
            op,
            operands: values
                .iter()
                .map(|&value| Operand { value, raw: (0, 0) })
                .collect(),
            op_raw: (0, 0),
        }
    }

    fn diag(k: f64) -> Entry {
        entry(FONT_MATRIX, &[k, 0.0, 0.0, k, 0.0, 0.0])
    }

    //
    //
    //
    fn bare(masters: bool) -> Vec<u8> {
        let name = build_index(&[b"Bare".to_vec()]);
        let empty = build_index(&[]);
        let chars = build_index(&[vec![14], vec![239, 239, 21, 14]]);
        let private = [139u8, 20];
        let top = |cs: usize, pr: usize| {
            let mut t = Vec::new();
            if masters {
                t.extend_from_slice(&[141, 140, 139, 139, 12, 24]);
            }
            t.extend(int5(cs as isize).unwrap());
            t.push(17);
            t.extend(int5(private.len() as isize).unwrap());
            t.extend(int5(pr as isize).unwrap());
            t.push(18);
            t
        };
        let at_chars = 4 + name.len() + build_index(&[top(0, 0)]).len() + 2 * empty.len();
        let at_private = at_chars + chars.len();
        let mut out = vec![1, 0, 4, 4];
        out.extend(name);
        out.extend(build_index(&[top(at_chars, at_private)]));
        out.extend(&empty);
        out.extend(&empty);
        out.extend(chars);
        out.extend_from_slice(&private);
        out
    }

    /// gs draws a CFF whose Top DICT holds the operator (12, 24) as the same program without it,
    /// so the program normalizes to the one without it, byte for byte.
    ///
    #[test]
    fn multiple_master_operator_dropped() {
        let with = normalize(&bare(true)).unwrap();
        let without = normalize(&bare(false)).unwrap();
        assert_eq!(with.bytes, without.bytes);
        assert_eq!(with.matrix, without.matrix);
    }

    /// M = f32(FD × top); the defaults — [0.001 …] and the identity; absent in the top one, present
    /// in the FD — FD × 1000; without a ROS — the FontMatrix of the program. The numbers — the rule
    /// of the description from the input (experiments e19).
    #[test]
    fn fd_matrix_by_rule() {
        let ros = entry(ROS, &[391.0, 392.0, 0.0]);
        let m = |top: Option<f64>, fd: Option<f64>| {
            let mut entries = vec![ros.clone()];
            entries.extend(top.map(diag));
            let fds = vec![fd.map(diag).into_iter().collect::<Vec<_>>()];
            cid_matrices(&[], &entries, &fds, 10)
                .unwrap()
                .of_cid(5)
                .unwrap()[0]
        };
        assert_eq!(m(Some(1.0), Some(0.001)), 0.001f32);
        assert_eq!(
            m(None, Some(0.001)),
            (1000.0 * f64::from(0.001f32)) as f32 * 0.001f32
        );
        assert_eq!(m(Some(0.0005), None), 0.0005f32);
        assert_eq!(
            m(Some(0.003), Some(1.0 / 3.0)),
            (f64::from((1.0f64 / 3.0) as f32) * f64::from(0.003f32)) as f32
        );
        assert_eq!(m(None, None), 0.001f32);
        // Without a ROS — the FontMatrix of the program, the FDs do not count.
        let plain = cid_matrices(&[], &[diag(1.0 / 2048.0)], &[], 10).unwrap();
        assert_eq!(
            plain.of_cid(7),
            Some([(1.0f64 / 2048.0) as f32, 0.0, 0.0, (1.0f64 / 2048.0) as f32])
        );
    }

    /// The glyph matrix of a CID-keyed CFF: without a FontMatrix in the top dictionary and with a
    /// FontMatrix in every FD — the identity (M = FD, §25.2); present in the top one, absent in some
    /// FDs or no ROS — the FontMatrix of the program. An FD without a matrix after one with it has
    /// the clause.
    #[test]
    fn fd_scaled_by_rule() {
        let ros = entry(ROS, &[391.0, 392.0, 0.0]);
        let with = |top: Option<f64>, fds: &[Option<f64>]| {
            let mut entries = vec![ros.clone()];
            entries.extend(top.map(diag));
            let fds: Vec<Vec<Entry>> = fds
                .iter()
                .map(|m| m.map(diag).into_iter().collect())
                .collect();
            (
                fd_scaled(&entries, &fds),
                fd_clause(&entries, &fds).is_some(),
            )
        };
        assert_eq!(with(None, &[Some(0.001)]), (true, false));
        assert_eq!(with(None, &[Some(0.001), Some(0.0005)]), (true, false));
        assert_eq!(with(Some(1.0), &[Some(0.001)]), (false, false));
        assert_eq!(with(Some(1.0), &[Some(0.001), None]), (false, false));
        assert_eq!(with(None, &[None, None]), (false, false));
        assert_eq!(with(None, &[]), (false, false));
        assert_eq!(with(None, &[Some(0.001), None]), (false, true));
        assert_eq!(with(None, &[None, Some(0.001)]), (false, false));
        // Without a ROS the FDs do not count.
        assert!(!fd_scaled(&[], &[vec![diag(0.001)]]));
    }

    /// The order of the product FD × top (a skew in the FD under unequal scales at the top); the FD
    /// without a matrix at the default, whatever its place; a CID twice in the charset has the FD
    /// of its lowest GID, not the lowest FD.
    #[test]
    fn matrix_of_a_glyph() {
        // The charset of format 0 at 3: CID 5, 6, 5 at GID 1, 2, 3; the FDSelect of format 0 at 9:
        // FD 0, 1, 0, 0.
        let data = [0, 0, 0, 0, 0, 5, 0, 6, 0, 5, 0, 0, 1, 0, 0];
        let of = |top: Option<[f64; 6]>, fds: [Option<[f64; 6]>; 2]| {
            let mut entries = vec![
                entry(ROS, &[391.0, 392.0, 0.0]),
                entry(CHARSET, &[3.0]),
                entry(FD_SELECT, &[10.0]),
            ];
            entries.extend(top.map(|m| entry(FONT_MATRIX, &m)));
            let fds = fds.map(|m| m.iter().map(|m| entry(FONT_MATRIX, m)).collect());
            let w = cid_matrices(&data, &entries, &fds, 4).unwrap();
            [5, 6].map(|cid| w.of_cid(cid).unwrap())
        };
        let near = |got: [f32; 4], want: [f64; 4]| {
            for (g, w) in got.into_iter().zip(want) {
                assert!((f64::from(g) - w).abs() < 1e-9, "{got:?}, {want:?}");
            }
        };
        let skew = [1.0, 0.0, 0.5, 1.0, 0.0, 0.0];
        let top = [0.002, 0.0, 0.0, 0.001, 0.0, 0.0];
        let [first, second] = of(Some(top), [None, Some(skew)]);
        // GID 1 of CID 5 is of FD 1, GID 3 of FD 0.
        near(first, [0.002, 0.0, 0.001, 0.001]);
        near(second, [0.002, 0.0, 0.0, 0.001]);
        let small = [0.0006, 0.0, 0.0, 0.0006, 0.0, 0.0];
        for (fds, want) in [
            ([Some(small), None], [0.001, 0.0006]),
            ([None, Some(small)], [0.0006, 0.001]),
        ] {
            let [first, second] = of(None, fds);
            near(first, [want[0], 0.0, 0.0, want[0]]);
            near(second, [want[1], 0.0, 0.0, want[1]]);
        }
    }

    /// FDSelect of formats 3 and 0 and charset of format 2: the FD of a glyph — by CID (CID ≠ GID);
    /// a CID outside the charset — the FD of glyph 0; a broken FDSelect (an FD number beyond the
    /// FDArray) — `None`.
    #[test]
    fn fd_by_cid() {
        // A charset of format 2 with 3 (0–2 are built-in): CID 100…108 at GID 1…9; FDSelect of
        // format 3 with 10: GID 0…4 — FD 1, 5…9 — FD 0.
        let mut data = vec![0u8; 3];
        data.extend_from_slice(&[2, 0, 100, 0, 8]);
        while data.len() < 10 {
            data.push(0);
        }
        data.extend_from_slice(&[3, 0, 2, 0, 0, 1, 0, 5, 0, 0, 10]);
        let entries = vec![
            entry(ROS, &[391.0, 392.0, 0.0]),
            entry(CHARSET, &[3.0]),
            entry(FD_SELECT, &[10.0]),
        ];
        let fds = vec![vec![diag(0.001)], vec![diag(0.0005)]];
        let w = cid_matrices(&data, &entries, &fds, 10).unwrap();
        let fd = |cid| w.of_cid(cid).unwrap()[0];
        assert_eq!(
            fd(103),
            (f64::from(1000.0 * 0.0005f32) * 0.001) as f32,
            "GID 4"
        );
        assert_eq!(fd(104), 0.001f32, "GID 5");
        assert_eq!(fd(108), 0.001f32, "GID 9");
        assert_eq!(fd(50), fd(103), "outside the charset — FD of glyph 0");
        // An FD number beyond the FDArray — the FDSelect is not readable.
        let mut broken = data.clone();
        broken[15] = 2;
        assert_eq!(cid_matrices(&broken, &entries, &fds, 10), None);
        // FDSelect of format 0: an FD for each GID 0…9.
        let mut zero = data[..10].to_vec();
        zero.extend_from_slice(&[0, 1, 0, 1, 0, 0, 0, 0, 0, 1, 0]);
        let entries = vec![
            entry(ROS, &[391.0, 392.0, 0.0]),
            entry(CHARSET, &[3.0]),
            entry(FD_SELECT, &[10.0]),
        ];
        let w = cid_matrices(&zero, &entries, &fds, 10).unwrap();
        let fd = |cid| w.of_cid(cid).unwrap()[0];
        let half = (f64::from(1000.0 * 0.0005f32) * 0.001) as f32;
        assert_eq!(fd(100), 0.001f32, "GID 1");
        assert_eq!(fd(101), half, "GID 2");
        assert_eq!(fd(102), 0.001f32, "GID 3");
        assert_eq!(fd(107), half, "GID 8");
        assert_eq!(fd(108), 0.001f32, "GID 9");
        assert_eq!(fd(50), half, "outside the charset — FD of glyph 0");
        // Shorter than the glyph count — not readable.
        assert_eq!(cid_matrices(&zero[..20], &entries, &fds, 10), None);
    }
}
