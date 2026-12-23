//! Font programs of the P3b cases (`pdfa_p3b.rs`): fixtures of `ifpdf-font` (Liberation Sans
//! derivatives, SIL OFL 1.1 — `crates/ifpdf-font/tests/fixtures/ OFL.txt`) and the facts the
//! builders need to make a satisfying file: advance widths, glyph ids of the `cmap`, `cmap`
//! subtables (OpenType `cmap`, `hmtx`, `hhea`, `head`:
//! https://learn.microsoft.com/en-us/typography/opentype/spec/), and PFB segments (Adobe Technical
//! Note 5040, "Supporting Downloadable PostScript Language Fonts", 3.3).

/// Subset of Liberation Sans with `cmap` (3,1).
pub const SANS: &[u8] = include_bytes!("../../../ifpdf-font/tests/fixtures/pdfetest-sans.ttf");
/// Only `cmap` (3,0): F020…F07E.
pub const SANS30: &[u8] = include_bytes!("../../../ifpdf-font/tests/fixtures/lib30.ttf");
/// Only `cmap` (1,0).
pub const SANS10: &[u8] = include_bytes!("../../../ifpdf-font/tests/fixtures/lib10.ttf");
/// No `cmap` table.
pub const NOCMAP: &[u8] = include_bytes!("../../../ifpdf-font/tests/fixtures/nocmap.ttf");
/// Type 1: built-in encoding 65 → B, glyphs `Zhe` and `uni00c0`.
pub const T1: &[u8] = include_bytes!("../../../ifpdf-font/tests/fixtures/t1.pfb");
/// Type 1C with FontMatrix 1/2048.
pub const T1C: &[u8] = include_bytes!("../../../ifpdf-font/tests/fixtures/type1c-2048.cff");
/// CID-keyed CFF with an FDArray (SIL OFL 1.1, `OFL.txt` beside it).
pub const CIDCFF: &[u8] = include_bytes!("../../../ifpdf-font/tests/fixtures/cid-fdarray.cff");

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

/// Table `tag` of an sfnt.
pub fn table<'a>(data: &'a [u8], tag: &[u8; 4]) -> Option<&'a [u8]> {
    let count = usize::from(u16_at(data, 4)?);
    (0..count).find_map(|index| {
        let record = 12 + index * 16;
        if data.get(record..record + 4)? != tag {
            return None;
        }
        let offset = usize::try_from(u32_at(data, record + 8)?).ok()?;
        let length = usize::try_from(u32_at(data, record + 12)?).ok()?;
        data.get(offset..offset.checked_add(length)?)
    })
}

/// `cmap` subtables: (platform, encoding).
pub fn cmaps(data: &[u8]) -> Vec<(u16, u16)> {
    let Some(cmap) = table(data, b"cmap") else {
        return Vec::new();
    };
    let count = usize::from(u16_at(cmap, 2).unwrap_or(0));
    (0..count)
        .filter_map(|index| Some((u16_at(cmap, 4 + index * 8)?, u16_at(cmap, 6 + index * 8)?)))
        .collect()
}

/// Glyph id of `code` in the format 0, 4 or 6 subtable (`platform`, `encoding`).
pub fn gid(data: &[u8], platform: u16, encoding: u16, code: u16) -> Option<u16> {
    let cmap = table(data, b"cmap")?;
    let count = usize::from(u16_at(cmap, 2)?);
    let offset = (0..count).find_map(|index| {
        let at = 4 + index * 8;
        (u16_at(cmap, at)? == platform && u16_at(cmap, at + 2)? == encoding)
            .then(|| u32_at(cmap, at + 4))
            .flatten()
    })?;
    let sub = cmap.get(usize::try_from(offset).ok()?..)?;
    match u16_at(sub, 0)? {
        0 => return Some(u16::from(*sub.get(6 + usize::from(code))?)),
        6 => {
            let first = u16_at(sub, 6)?;
            let count = u16_at(sub, 8)?;
            let index = code.checked_sub(first).filter(|index| *index < count);
            return index.map_or(Some(0), |index| u16_at(sub, 10 + usize::from(index) * 2));
        }
        4 => {}
        _ => return None,
    }
    let segments = usize::from(u16_at(sub, 6)? / 2);
    let ends = 14;
    let starts = ends + segments * 2 + 2;
    let deltas = starts + segments * 2;
    let ranges = deltas + segments * 2;
    for index in 0..segments {
        let end = u16_at(sub, ends + index * 2)?;
        if code > end {
            continue;
        }
        let start = u16_at(sub, starts + index * 2)?;
        if code < start {
            return Some(0);
        }
        let delta = u16_at(sub, deltas + index * 2)?;
        let range = u16_at(sub, ranges + index * 2)?;
        if range == 0 {
            return Some(code.wrapping_add(delta));
        }
        let at = ranges + index * 2 + usize::from(range) + usize::from(code - start) * 2;
        let glyph = u16_at(sub, at)?;
        return Some(if glyph == 0 {
            0
        } else {
            glyph.wrapping_add(delta)
        });
    }
    Some(0)
}

/// Advance width of glyph `gid` in 1/1000 em: `hmtx` advance · 1000 / `unitsPerEm`,
/// rounded.
pub fn width(data: &[u8], gid: u16) -> Option<i64> {
    let units = u16_at(table(data, b"head")?, 18)?;
    let metrics = u16_at(table(data, b"hhea")?, 34)?;
    let hmtx = table(data, b"hmtx")?;
    let index = usize::from(gid.min(metrics.checked_sub(1)?));
    let advance = u16_at(hmtx, index * 4)?;
    Some((i64::from(advance) * 1000 + i64::from(units) / 2) / i64::from(units))
}

/// Width of the character `code` of the (3,1) subtable in 1/1000 em.
pub fn char_width(data: &[u8], code: u8) -> i64 {
    let glyph = gid(data, 3, 1, u16::from(code)).expect("cmap (3,1)");
    width(data, glyph).expect("hmtx")
}

/// PFB segments as a `FontFile` stream body: the bytes and `Length1`, `Length2`, `Length3`.
pub fn pfb(data: &[u8]) -> (Vec<u8>, [usize; 3]) {
    let mut out = Vec::new();
    let mut lengths = [0usize; 3];
    let mut at = 0;
    let mut index = 0;
    while let Some(&[0x80, kind]) = data.get(at..at + 2) {
        if kind == 3 {
            break;
        }
        let size = u32::from_le_bytes(data[at + 2..at + 6].try_into().expect("4 bytes"));
        let size = usize::try_from(size).expect("size");
        out.extend_from_slice(&data[at + 6..at + 6 + size]);
        lengths[index.min(2)] += size;
        index += 1;
        at += 6 + size;
    }
    (out, lengths)
}
