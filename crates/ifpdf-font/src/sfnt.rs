//! sfnt (TrueType, OpenType): the bounds before FreeType and a bare CFF from OpenType.
//!
//!
//! FreeType opens a truncated TrueType, so the table directory and the table records that
//! FreeType reads for this format are checked here. FreeType accepts `hmtx`/`vmtx` truncated and
//! skips extra records past the end (`src/sfnt/ttload.c`, `ttmtx.c`) — their bounds are not
//! checked.

use crate::bytes::{be, byte, slice};
use crate::program::Fault;

const BAD_DIR: Fault = Fault::Broken("sfnt: table directory past the end of the program");

/// The tables FreeType reads when opening a face and loading a TrueType glyph (`src/sfnt/sfobjs.c`,
/// `src/truetype/ttobjs.c`, `ttgload.c`).
const READ_TT: [&[u8; 4]; 12] = [
    b"head", b"hhea", b"maxp", b"cmap", b"name", b"OS/2", b"post", b"loca", b"glyf", b"cvt ",
    b"fpgm", b"prep",
];

/// The tables FreeType reads when opening a face and loading a CFF2 OpenType glyph.
const READ_CFF2: [&[u8; 4]; 9] = [
    b"head", b"hhea", b"hmtx", b"maxp", b"cmap", b"name", b"OS/2", b"post", b"CFF2",
];

/// The start of the table directory: for `ttcf`, the first font of the collection.
fn directory(data: &[u8]) -> Result<usize, Fault> {
    match slice(data, 0, 4) {
        Some(b"ttcf") => be(data, 12, 4).ok_or(BAD_DIR),
        Some(_) => Ok(0),
        None => Err(BAD_DIR),
    }
}

/// Directory records: (tag, offset, length).
fn tables(data: &[u8]) -> Result<Vec<([u8; 4], usize, usize)>, Fault> {
    let dir = directory(data)?;
    let num = be(data, dir + 4, 2).ok_or(BAD_DIR)?;
    let end = dir + 12 + 16 * num;
    if end > data.len() {
        return Err(BAD_DIR);
    }
    let mut out = Vec::with_capacity(num);
    for i in 0..num {
        let rec = dir + 12 + 16 * i;
        let tag: [u8; 4] = slice(data, rec, rec + 4)
            .and_then(|t| t.try_into().ok())
            .ok_or(BAD_DIR)?;
        let off = be(data, rec + 8, 4).ok_or(BAD_DIR)?;
        let len = be(data, rec + 12, 4).ok_or(BAD_DIR)?;
        out.push((tag, off, len));
    }
    Ok(out)
}

/// A table by tag: (offset, length); the directory is checked.
pub(crate) fn table(data: &[u8], tag: &[u8; 4]) -> Result<Option<(usize, usize)>, Fault> {
    Ok(tables(data)?
        .into_iter()
        .find(|(t, _, _)| t == tag)
        .map(|(_, off, len)| (off, len)))
}

/// TrueType bounds: the directory and the tables FreeType reads, within the program.
pub(crate) fn check_truetype(data: &[u8]) -> Result<(), Fault> {
    if data.is_empty() {
        return Err(Fault::Broken("empty font program"));
    }
    for (tag, off, len) in tables(data)? {
        if READ_TT.contains(&&tag) && off.checked_add(len).is_none_or(|end| end > data.len()) {
            return Err(Fault::Broken("sfnt: table past the end of the program"));
        }
    }
    Ok(())
}

/// A TrueType program whose `loca` holds more glyphs than `maxp.numGlyphs` says: the count to
/// raise.
pub(crate) struct Raise {
    /// The place of `numGlyphs` in the program.
    at: usize,
    /// The glyph count of `loca`, at most 65535.
    held: u16,
    /// The count the program says.
    pub said: u32,
}

impl Raise {
    /// `numGlyphs` of the program `data` raised to the glyph count of `loca`.
    pub(crate) fn apply(&self, data: &mut [u8]) {
        if let Some(count) = data.get_mut(self.at..self.at + 2) {
            count.copy_from_slice(&self.held.to_be_bytes());
        }
    }
}

/// The [`Raise`] of a TrueType program. `None` — `loca` holds no more glyphs than `maxp` says, or
/// `head`, `maxp` or `loca` is missing or too short.
///
/// gs draws such a glyph for a nonsymbolic font (measure `p3f`, `f1_tt`); FreeType bounds every
/// lookup by `numGlyphs` (`FT_Get_Char_Index`, `FT_Get_Name_Index`), so the count is raised before
/// it opens the program. The bounds are checked by [`check_truetype`].
pub(crate) fn glyph_count(data: &[u8]) -> Option<Raise> {
    let (head, head_len) = table(data, b"head").ok()??;
    let (maxp, maxp_len) = table(data, b"maxp").ok()??;
    let (_, loca_len) = table(data, b"loca").ok()??;
    if head_len < 54 || maxp_len < 6 {
        return None;
    }
    // `head.indexToLocFormat`: 0 — 2-byte `loca` entries, else 4-byte ones; `loca` holds one
    // entry more than there are glyphs.
    let entry = if be(data, head + 50, 2)? == 0 { 2 } else { 4 };
    let held = (loca_len / entry)
        .checked_sub(1)?
        .min(usize::from(u16::MAX));
    let said = be(data, maxp + 4, 2)?;
    (held > said).then_some(Raise {
        at: maxp + 4,
        held: u16::try_from(held).ok()?,
        said: u32::try_from(said).ok()?,
    })
}

/// The program's `cmap` subtables: (platform, encoding) of the records in file order. `Some(empty)`
/// — no table; `None` — the header is unreadable (then the choice rules take the face's list as
/// is).
///
/// Needed to tell the file's subtables from the Unicode table FreeType synthesizes from `post`
/// names if the file has no Unicode of its own (`sfnt_load_face`, `src/sfnt/sfobjs.c` 2.15.0,
/// `FT_CONFIG_OPTION_POSTSCRIPT_NAMES`): gs does not see it.
///
pub(crate) fn cmap_records(data: &[u8]) -> Option<Vec<(u16, u16)>> {
    let Ok(found) = table(data, b"cmap") else {
        return None;
    };
    let Some((off, _)) = found else {
        return Some(Vec::new());
    };
    let count = be(data, off.checked_add(2)?, 2)?;
    let mut out = Vec::with_capacity(count.min(64));
    for i in 0..count {
        let rec = off.checked_add(4 + 8 * i)?;
        let platform = u16::try_from(be(data, rec, 2)?).ok()?;
        let encoding = u16::try_from(be(data, rec + 2, 2)?).ok()?;
        out.push((platform, encoding));
    }
    Some(out)
}

/// Whether there is a `glyf` table (an OpenType with `glyf` is like TrueType, R5).
pub(crate) fn has_glyf(data: &[u8]) -> Result<bool, Fault> {
    Ok(table(data, b"glyf")?.is_some())
}

/// Bitmap-strike sfnt tables stripped when FreeType marks a TrueType face with `glyf` non-scalable
/// (Row 10a: `tt_check_single_notdef` on `.notdef`-only outline fonts).
const STRIKE_TABLES: [&[u8; 4]; 7] = [
    b"EBLC", b"EBDT", b"CBLC", b"CBDT", b"bloc", b"bdat", b"sbix",
];

/// Strip bitmap-strike tables from a single-font sfnt (not `ttcf`) that holds `glyf` and at least
/// one strike table. Returns `None` if not applicable or if kept tables are out of bounds or
/// overlap past `data.len()` (prevents memory amplification).
pub(crate) fn strip_bitmap_strikes(data: &[u8]) -> Option<Vec<u8>> {
    if slice(data, 0, 4) == Some(b"ttcf") {
        return None;
    }
    let recs = tables(data).ok()?;
    let has_glyf = recs.iter().any(|(t, _, _)| t == b"glyf");
    let has_strike = recs.iter().any(|(t, _, _)| STRIKE_TABLES.contains(&t));
    if !has_glyf || !has_strike {
        return None;
    }
    let mut kept: Vec<([u8; 4], usize, usize)> = recs
        .into_iter()
        .filter(|(t, _, _)| !STRIKE_TABLES.contains(&t))
        .collect();
    if kept.is_empty() {
        return None;
    }
    let mut total = 0usize;
    for &(_, off, len) in &kept {
        if off.checked_add(len).is_none_or(|end| end > data.len()) {
            return None;
        }
        total = total.checked_add(len)?;
        if total > data.len() {
            return None;
        }
    }
    kept.sort_by_key(|(t, _, _)| *t);
    let num = u16::try_from(kept.len()).ok()?;
    let es = (u16::BITS - 1 - num.leading_zeros()) as u16;
    let sr = (1u16 << es).checked_mul(16)?;
    let rs = num.checked_mul(16)?.checked_sub(sr)?;
    let mut offset = 12usize.checked_add(16usize.checked_mul(kept.len())?)?;
    let mut out = Vec::with_capacity(offset.saturating_add(total));
    out.extend_from_slice(slice(data, 0, 4)?);
    out.extend_from_slice(&num.to_be_bytes());
    out.extend_from_slice(&sr.to_be_bytes());
    out.extend_from_slice(&es.to_be_bytes());
    out.extend_from_slice(&rs.to_be_bytes());
    let mut body = Vec::with_capacity(total);
    for (tag, off, len) in kept {
        let bytes = slice(data, off, off + len)?;
        let pad = (4 - (len % 4)) % 4;
        let mut csum = 0u32;
        for chunk in bytes.chunks(4) {
            let mut word = [0u8; 4];
            for (dst, &b) in word.iter_mut().zip(chunk) {
                *dst = b;
            }
            csum = csum.wrapping_add(u32::from_be_bytes(word));
        }
        out.extend_from_slice(&tag);
        out.extend_from_slice(&csum.to_be_bytes());
        out.extend_from_slice(&u32::try_from(offset).ok()?.to_be_bytes());
        out.extend_from_slice(&u32::try_from(len).ok()?.to_be_bytes());
        body.extend_from_slice(bytes);
        body.resize(body.len() + pad, 0);
        offset = offset.checked_add(len.checked_add(pad)?)?;
    }
    out.extend_from_slice(&body);
    Some(out)
}

/// Whether there is a `CFF2` table (OpenType CFF2, ISO 32000-2 Table 125).
pub(crate) fn has_cff2(data: &[u8]) -> Result<bool, Fault> {
    Ok(table(data, b"CFF2")?.is_some())
}

/// OpenType `CFF2` bounds: the directory, the sfnt tables FreeType reads, and the 5-byte `CFF2`
/// header within the `CFF2` table.
pub(crate) fn check_cff2(data: &[u8]) -> Result<(), Fault> {
    if data.is_empty() {
        return Err(Fault::Broken("empty font program"));
    }
    let mut cff2 = None;
    for (tag, off, len) in tables(data)? {
        if READ_CFF2.contains(&&tag) && off.checked_add(len).is_none_or(|end| end > data.len()) {
            return Err(Fault::Broken("sfnt: table past the end of the program"));
        }
        if &tag == b"CFF2" && cff2.is_none() {
            cff2 = Some((off, len));
        }
    }
    let (off, len) = cff2.ok_or(Fault::Broken("OpenType: no CFF2 table"))?;
    if len < 5 {
        return Err(Fault::Broken("OpenType: CFF2 header past the end"));
    }
    let major = byte(data, off);
    let minor = byte(data, off + 1);
    let header_size = byte(data, off + 2).map(usize::from);
    let top_len = be(data, off + 3, 2);
    match (major, minor, header_size, top_len) {
        (Some(2), Some(0), Some(hdr), Some(top))
            if hdr >= 5 && hdr.checked_add(top).is_some_and(|end| end <= len) =>
        {
            Ok(())
        }
        _ => Err(Fault::Broken("OpenType: broken CFF2 header")),
    }
}

/// A bare CFF from OpenType (`CFF `).
pub(crate) fn extract_cff(data: &[u8]) -> Result<Vec<u8>, Fault> {
    let (off, len) = table(data, b"CFF ")?.ok_or(Fault::Broken("OpenType: no CFF table"))?;
    let end = off
        .checked_add(len)
        .ok_or(Fault::Broken("OpenType: CFF table past the end"))?;
    slice(data, off, end)
        .map(<[u8]>::to_vec)
        .ok_or(Fault::Broken("OpenType: CFF table past the end"))
}

/// The Top DICT operator `ROS` (12 30) of a CID-keyed CFF (Adobe Technical Note 5176, table 10).
const CFF_ROS: u16 = 1230;

/// What an OpenType font program holds, by its tables (ISO 32000-2, Table 124).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenType {
    /// TrueType outlines (`glyf`).
    Glyf,
    /// A `CFF ` table: its bytes, a bare CFF program; `cid`: its Top DICT has `ROS`.
    Cff { table: Vec<u8>, cid: bool },
    /// A `CFF2` table: no program of an earlier PDF version holds it.
    Cff2,
}

/// The tables of the OpenType program `data`, in the order the engine draws by them: `glyf`, then
/// `CFF2`, then `CFF `. `Err`: the program cannot be read, with the reason.
pub fn open_type(data: &[u8]) -> Result<OpenType, &'static str> {
    let read = || {
        if slice(data, 0, 4) == Some(b"ttcf") {
            return Err(Fault::Broken("a font collection"));
        }
        if has_glyf(data)? {
            check_truetype(data)?;
            return Ok(OpenType::Glyf);
        }
        if has_cff2(data)? {
            return Ok(OpenType::Cff2);
        }
        let table = extract_cff(data)?;
        let top = crate::cff::parse(&table)?.entries;
        let cid = top.iter().any(|entry| entry.op == CFF_ROS);
        Ok(OpenType::Cff { table, cid })
    };
    read().map_err(|fault: Fault| match fault {
        Fault::Broken(text) | Fault::Later(text) | Fault::GsOnly(text) => text,
    })
}

/// The `name` table strings except ID 0, 7, 13, 14 (the Reserved Font Name test, R15): (ID, bytes
/// as is).
#[cfg(test)]
pub(crate) fn names(data: &[u8]) -> Result<Vec<(u16, Vec<u8>)>, Fault> {
    let Some((off, _)) = table(data, b"name")? else {
        return Ok(Vec::new());
    };
    let bad = Fault::Broken("sfnt: broken name table");
    let count = be(data, off + 2, 2).ok_or(bad)?;
    let strings = off + be(data, off + 4, 2).ok_or(bad)?;
    let mut out = Vec::new();
    for i in 0..count {
        let rec = off + 6 + 12 * i;
        let id = be(data, rec + 6, 2).ok_or(bad)? as u16;
        let len = be(data, rec + 8, 2).ok_or(bad)?;
        let at = strings + be(data, rec + 10, 2).ok_or(bad)?;
        if matches!(id, 0 | 7 | 13 | 14) {
            continue;
        }
        out.push((id, slice(data, at, at + len).ok_or(bad)?.to_vec()));
    }
    Ok(out)
}
