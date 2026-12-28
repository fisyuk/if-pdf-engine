//! Assembly of the program of an embedded substitution (T1, T2, T4, T17): a `subsetter` 0.2.6
//! subset in ascending source numbers, glyph copies on a width conflict, an empty glyph for codes
//! without drawing, `hmtx` by render widths, an own `cmap` (3,0) of format 4 (0xF000 + code), the
//! `OS/2` and `gasp` of the source, table sums.

use std::collections::{BTreeMap, BTreeSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use ifpdf_freetype::{Face, Library, LoadFlags};
use subsetter::GlyphRemapper;

/// `USE_MY_METRICS` of a composite glyph's component (OpenType `glyf`).
const USE_MY_METRICS: u16 = 0x0200;
/// The name of the empty glyph in `post`.
pub(crate) const EMPTY_NAME: &[u8] = b"pdfe.empty";

/// What is written for a code (T2): a substitution glyph with its width in program units, an empty
/// glyph (`draw == false`), or nothing (the render's visible `.notdef` — a code outside the
/// `cmap`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Slot {
    Glyph { gid: u16, aw: u16 },
    Empty { aw: u16 },
    Notdef,
}

/// The assembled program.
#[derive(Clone, Debug)]
pub(crate) struct Built {
    pub bytes: Vec<u8>,
    pub glyphs: usize,
}

/// Source data for the descriptor.
#[derive(Clone, Debug)]
pub(crate) struct Facts {
    pub upem: u16,
    pub bbox: [i16; 4],
    pub ascent: i16,
    pub descent: i16,
    pub cap: Option<i16>,
    pub weight: Option<u16>,
    /// `StemV`, where the program gives it (Type 1).
    pub stem: Option<f64>,
    pub italic: f64,
    pub fixed: bool,
    /// The PostScript name (`name` ID 6).
    pub postscript: Option<Vec<u8>>,
}

fn u16_at(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*d.get(at)?, *d.get(at + 1)?]))
}

fn i16_at(d: &[u8], at: usize) -> Option<i16> {
    u16_at(d, at).map(|v| v as i16)
}

fn u32_at(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes([
        *d.get(at)?,
        *d.get(at + 1)?,
        *d.get(at + 2)?,
        *d.get(at + 3)?,
    ]))
}

fn put16(d: &mut [u8], at: usize, v: u16) -> Option<()> {
    d.get_mut(at..at + 2)?.copy_from_slice(&v.to_be_bytes());
    Some(())
}

fn put32(d: &mut [u8], at: usize, v: u32) -> Option<()> {
    d.get_mut(at..at + 4)?.copy_from_slice(&v.to_be_bytes());
    Some(())
}

/// sfnt tables: tag → bytes.
pub(crate) fn tables(data: &[u8]) -> Option<BTreeMap<[u8; 4], &[u8]>> {
    let n = usize::from(u16_at(data, 4)?);
    let mut out = BTreeMap::new();
    for i in 0..n {
        let rec = 12 + 16 * i;
        let tag: [u8; 4] = data.get(rec..rec + 4)?.try_into().ok()?;
        let off = u32_at(data, rec + 8)? as usize;
        let len = u32_at(data, rec + 12)? as usize;
        out.insert(tag, data.get(off..off.checked_add(len)?)?);
    }
    Some(out)
}

/// Components of a composite glyph: (offset of the flags in the glyph data, flags, glyph).
pub(crate) fn components(glyph: &[u8]) -> Option<Vec<(usize, u16, u16)>> {
    if glyph.is_empty() || i16_at(glyph, 0)? >= 0 {
        return Some(Vec::new());
    }
    let (mut at, mut out) = (10, Vec::new());
    loop {
        let flags = u16_at(glyph, at)?;
        let gid = u16_at(glyph, at + 2)?;
        out.push((at, flags, gid));
        at += 4 + if flags & 1 != 0 { 4 } else { 2 };
        at += if flags & 8 != 0 {
            2
        } else if flags & 0x40 != 0 {
            4
        } else if flags & 0x80 != 0 {
            8
        } else {
            0
        };
        if flags & 0x20 == 0 || out.len() > 0xFFFF {
            return Some(out);
        }
    }
}

/// `glyf` glyphs by `loca`.
fn glyphs<'a>(t: &BTreeMap<[u8; 4], &'a [u8]>) -> Option<Vec<&'a [u8]>> {
    let head = t.get(b"head")?;
    let long = i16_at(head, 50)? == 1;
    let n = usize::from(u16_at(t.get(b"maxp")?, 4)?);
    let (loca, glyf) = (t.get(b"loca")?, t.get(b"glyf")?);
    let at = |i: usize| -> Option<usize> {
        if long {
            u32_at(loca, 4 * i).map(|v| v as usize)
        } else {
            u16_at(loca, 2 * i).map(|v| 2 * usize::from(v))
        }
    };
    (0..n)
        .map(|i| {
            let (a, b) = (at(i)?, at(i + 1)?);
            if b < a {
                return None;
            }
            glyf.get(a..b)
        })
        .collect()
}

/// `hmtx`: (aw, lsb) of each glyph (past `numberOfHMetrics`, the last width).
fn metrics(t: &BTreeMap<[u8; 4], &[u8]>, n: usize) -> Option<Vec<(u16, i16)>> {
    let long = usize::from(u16_at(t.get(b"hhea")?, 34)?);
    let hmtx = t.get(b"hmtx")?;
    let mut last = 0;
    (0..n)
        .map(|i| {
            if i < long {
                last = u16_at(hmtx, 4 * i)?;
                Some((last, i16_at(hmtx, 4 * i + 2)?))
            } else {
                Some((last, i16_at(hmtx, 4 * long + 2 * (i - long)).unwrap_or(0)))
            }
        })
        .collect()
}

/// The PostScript name (`name` ID 6): platform 3 (UTF-16BE, ASCII) or 1 (bytes).
fn postscript(name: &[u8]) -> Option<Vec<u8>> {
    let count = usize::from(u16_at(name, 2)?);
    let strings = usize::from(u16_at(name, 4)?);
    let mut best: Option<Vec<u8>> = None;
    for i in 0..count {
        let rec = 6 + 12 * i;
        let (platform, id) = (u16_at(name, rec)?, u16_at(name, rec + 6)?);
        let len = usize::from(u16_at(name, rec + 8)?);
        let at = strings + usize::from(u16_at(name, rec + 10)?);
        if id != 6 {
            continue;
        }
        let raw = name.get(at..at + len)?;
        let text: Vec<u8> = match platform {
            3 | 0 => raw
                .chunks(2)
                .filter_map(|c| match c {
                    [0, b] => Some(*b),
                    _ => None,
                })
                .collect(),
            1 => raw.to_vec(),
            _ => continue,
        };
        if !text.is_empty() && text.iter().all(|b| b.is_ascii_graphic()) {
            if platform == 3 {
                return Some(text);
            }
            best.get_or_insert(text);
        }
    }
    best
}

/// Source data for the descriptor.
pub(crate) fn facts(data: &[u8]) -> Option<Facts> {
    let t = tables(data)?;
    let head = t.get(b"head")?;
    let hhea = t.get(b"hhea")?;
    let os2 = t.get(b"OS/2");
    let post = t.get(b"post");
    let bbox = [
        i16_at(head, 36)?,
        i16_at(head, 38)?,
        i16_at(head, 40)?,
        i16_at(head, 42)?,
    ];
    let (ascent, descent) = match os2 {
        Some(os2) => (i16_at(os2, 68)?, i16_at(os2, 70)?),
        None => (i16_at(hhea, 4)?, i16_at(hhea, 6)?),
    };
    let cap = os2
        .filter(|os2| u16_at(os2, 0).is_some_and(|v| v >= 2))
        .and_then(|os2| i16_at(os2, 88));
    let italic = post
        .and_then(|p| u32_at(p, 4))
        .map_or(0.0, |v| f64::from(v as i32) / 65536.0);
    Some(Facts {
        upem: u16_at(head, 18)?.max(1),
        bbox,
        ascent,
        descent,
        cap,
        weight: os2.and_then(|os2| u16_at(os2, 4)),
        stem: None,
        italic,
        fixed: post.and_then(|p| u32_at(p, 12)).is_some_and(|v| v != 0),
        postscript: t.get(b"name").and_then(|n| postscript(n)),
    })
}

/// The output glyph name in `post`: the index of the source name or an own string.
#[derive(Clone, Debug)]
enum PostName {
    Index(u16),
    Custom(&'static [u8]),
}

struct OutGlyph {
    data: Vec<u8>,
    aw: u16,
    lsb: i16,
    name: PostName,
}

/// A `post` table of version 2: name indices and strings (`None` — not version 2).
fn post_names(post: &[u8]) -> Option<(Vec<u16>, Vec<Vec<u8>>)> {
    if u32_at(post, 0)? != 0x0002_0000 {
        return None;
    }
    let n = usize::from(u16_at(post, 32)?);
    let indices: Vec<u16> = (0..n)
        .map(|i| u16_at(post, 34 + 2 * i))
        .collect::<Option<_>>()?;
    let mut strings = Vec::new();
    let mut at = 34 + 2 * n;
    while let Some(&len) = post.get(at) {
        let s = post.get(at + 1..at + 1 + usize::from(len))?;
        strings.push(s.to_vec());
        at += 1 + usize::from(len);
    }
    Some((indices, strings))
}

/// A `cmap` with one (3,0) subtable of format 4: a segment per code, ending at 0xFFFF.
fn cmap30(map: &BTreeMap<u16, u16>) -> Vec<u8> {
    let mut segs: Vec<(u16, Option<u16>)> = map.iter().map(|(&c, &g)| (c, Some(g))).collect();
    segs.push((0xFFFF, None));
    let n = segs.len() as u16;
    let mut p = 1u16;
    while p * 2 <= n {
        p *= 2;
    }
    let range = 2 * p;
    let selector = p.trailing_zeros() as u16;
    let mut body = Vec::new();
    for (c, _) in &segs {
        body.extend(c.to_be_bytes());
    }
    body.extend([0, 0]);
    for (c, _) in &segs {
        body.extend(c.to_be_bytes());
    }
    for (c, g) in &segs {
        let delta = g.map_or(1, |g| g.wrapping_sub(*c));
        body.extend(delta.to_be_bytes());
    }
    for _ in &segs {
        body.extend([0, 0]);
    }
    let length = (14 + body.len()) as u16;
    let mut out = Vec::new();
    for v in [0u16, 1, 3, 0] {
        out.extend(v.to_be_bytes());
    }
    out.extend(12u32.to_be_bytes());
    for v in [4, length, 0, 2 * n, range, selector, 2 * n - range] {
        out.extend(v.to_be_bytes());
    }
    out.extend(body);
    out
}

fn checksum(data: &[u8]) -> u32 {
    data.chunks(4).fold(0u32, |sum, c| {
        let mut w = [0u8; 4];
        for (d, s) in w.iter_mut().zip(c) {
            *d = *s;
        }
        sum.wrapping_add(u32::from_be_bytes(w))
    })
}

/// An sfnt file from tables (tags ascending), table sums and `checkSumAdjustment`.
fn assemble(tables: &BTreeMap<[u8; 4], Vec<u8>>) -> Option<Vec<u8>> {
    let n = tables.len() as u16;
    let mut p = 1u16;
    while p * 2 <= n {
        p *= 2;
    }
    let mut out = Vec::new();
    out.extend(0x0001_0000u32.to_be_bytes());
    for v in [n, 16 * p, p.trailing_zeros() as u16, 16 * n - 16 * p] {
        out.extend(v.to_be_bytes());
    }
    let mut offset = 12 + 16 * usize::from(n);
    let mut head_at = None;
    let mut blobs = Vec::new();
    for (tag, data) in tables {
        out.extend(tag);
        out.extend(checksum(data).to_be_bytes());
        out.extend((offset as u32).to_be_bytes());
        out.extend((data.len() as u32).to_be_bytes());
        if tag == b"head" {
            head_at = Some(offset);
        }
        blobs.extend(data);
        let pad = (4 - data.len() % 4) % 4;
        blobs.extend(std::iter::repeat_n(0u8, pad));
        offset += data.len() + pad;
    }
    out.extend(blobs);
    let adjust = 0xB1B0_AFBAu32.wrapping_sub(checksum(&out));
    put32(&mut out, head_at? + 8, adjust)?;
    Some(out)
}

/// The program of a simple font: the subset of the `source` by the codes of `slots` (T1, T2, T4,
/// T17). `keep_hmtx` is the lever of test (a) '`hmtx` of the source'.
///
pub(crate) fn build(
    source: &[u8],
    slots: &[Slot; 256],
    keep_hmtx: bool,
    whole: bool,
    library: &Library,
) -> Result<Built, String> {
    let entries: Vec<(u32, Slot)> = (0u32..).zip(slots.iter().copied()).collect();
    build_with(
        source,
        &entries,
        keep_hmtx,
        library,
        Shape::Simple { whole },
    )
    .map(|(built, _)| built)
}

/// The program of a CID font: a subset by the CID `entries` (ascending), no `cmap` — CIDFontType2
/// picks a glyph through `CIDToGIDMap` (§9.7.4); `OS/2` and `gasp` from the source. The result:
/// the program and the map CID → output glyph.
pub(crate) fn build_cid(
    source: &[u8],
    entries: &[(u32, Slot)],
    keep_hmtx: bool,
    library: &Library,
) -> Result<(Built, BTreeMap<u32, u16>), String> {
    build_with(source, entries, keep_hmtx, library, Shape::Cid)
}

/// What the common assembly makes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// A `cmap` (3,0) by codes 0xF000 + c and an `OS/2` fix (T1, T17); `whole` — all glyphs under
    /// their numbers and widths, what a code needs beside them at the end.
    Simple {
        whole: bool,
    },
    Cid,
}

/// The widths of the glyphs of a program (`hmtx`); empty for a broken one.
pub(crate) fn advances(source: &[u8]) -> Vec<u16> {
    tables(source)
        .and_then(|t| metrics(&t, glyphs(&t)?.len()))
        .map(|list| list.iter().map(|m| m.0).collect())
        .unwrap_or_default()
}

/// The common assembly.
fn build_with(
    source: &[u8],
    entries: &[(u32, Slot)],
    keep_hmtx: bool,
    library: &Library,
    shape: Shape,
) -> Result<(Built, BTreeMap<u32, u16>), String> {
    let bad = || "broken substitution source".to_string();
    let simple = shape != Shape::Cid;
    let whole = shape == Shape::Simple { whole: true };
    let t = tables(source).ok_or_else(bad)?;
    let src_glyphs = glyphs(&t).ok_or_else(bad)?;
    let src_metrics = metrics(&t, src_glyphs.len()).ok_or_else(bad)?;
    // The closure over composites comes before `subsetter`, so that the numbers go in ascending
    // source order.
    let mut set: BTreeSet<u16> = BTreeSet::from([0]);
    if whole {
        set.extend((0u16..).take(src_glyphs.len()));
    }
    let mut stack: Vec<u16> = entries
        .iter()
        .filter_map(|(_, s)| match s {
            Slot::Glyph { gid, .. } => Some(*gid),
            _ => None,
        })
        .collect();
    while let Some(g) = stack.pop() {
        if !set.insert(g) && g != 0 {
            continue;
        }
        let data = src_glyphs.get(usize::from(g)).ok_or_else(bad)?;
        for (_, _, c) in components(data).ok_or_else(bad)? {
            if !set.contains(&c) {
                stack.push(c);
            }
        }
    }
    let order: Vec<u16> = set.iter().copied().collect();
    let remapper = GlyphRemapper::new_from_glyphs_sorted(&order);
    let subset = match catch_unwind(AssertUnwindSafe(|| subsetter::subset(source, 0, &remapper))) {
        Err(_) => return Err("subsetter panics".into()),
        Ok(Err(e)) => return Err(format!("subsetter: {e}")),
        Ok(Ok(s)) => s,
    };
    let st = tables(&subset).ok_or("broken subset")?;
    let sub_glyphs = glyphs(&st).ok_or("broken subset: glyf")?;
    if sub_glyphs.len() != order.len() {
        return Err(format!(
            "the subset has {} glyphs, expected {}",
            sub_glyphs.len(),
            order.len()
        ));
    }
    let sub_metrics = metrics(&st, sub_glyphs.len()).ok_or("broken subset: hmtx")?;
    let names = st.get(b"post").and_then(|p| post_names(p));
    let mut out: Vec<OutGlyph> = sub_glyphs
        .iter()
        .zip(&sub_metrics)
        .enumerate()
        .map(|(i, (data, (aw, lsb)))| OutGlyph {
            data: data.to_vec(),
            aw: *aw,
            lsb: *lsb,
            name: PostName::Index(
                names
                    .as_ref()
                    .and_then(|(idx, _)| idx.get(i).copied())
                    .unwrap_or(0),
            ),
        })
        .collect();
    let new_of = |old: u16| remapper.get(old);
    // Codes → output glyphs: the first code of a glyph is the glyph itself, another width is a copy
    // (T4).
    let mut owners: BTreeMap<u16, Vec<(u16, u16)>> = BTreeMap::new();
    let mut empties: Vec<(u16, u16)> = Vec::new();
    let mut cmap: BTreeMap<u32, u16> = BTreeMap::new();
    for &(code, slot) in entries {
        let target = match slot {
            Slot::Notdef => continue,
            Slot::Glyph { gid, aw } => {
                let aw = if keep_hmtx {
                    src_metrics.get(usize::from(gid)).map_or(aw, |m| m.0)
                } else {
                    aw
                };
                let base = new_of(gid).ok_or("glyph outside the subset")?;
                let list = owners.entry(base).or_default();
                if whole && list.is_empty() {
                    let own = out.get(usize::from(base)).ok_or("no glyph")?;
                    list.push((own.aw, base));
                }
                match list.iter().find(|(w, _)| *w == aw) {
                    Some(&(_, g)) => g,
                    None if list.is_empty() => {
                        if let Some(glyph) = out.get_mut(usize::from(base)) {
                            glyph.aw = aw;
                        }
                        list.push((aw, base));
                        base
                    }
                    None => {
                        let copy = out.get(usize::from(base)).ok_or("no glyph")?;
                        let glyph = OutGlyph {
                            data: copy.data.clone(),
                            aw,
                            lsb: copy.lsb,
                            name: match copy.name {
                                PostName::Index(i) => PostName::Index(i),
                                PostName::Custom(s) => PostName::Custom(s),
                            },
                        };
                        let g = u16::try_from(out.len()).map_err(|_| "more than 65535 glyphs")?;
                        out.push(glyph);
                        list.push((aw, g));
                        g
                    }
                }
            }
            Slot::Empty { aw } => match empties.iter().find(|(w, _)| *w == aw) {
                Some(&(_, g)) => g,
                None => {
                    let g = u16::try_from(out.len()).map_err(|_| "more than 65535 glyphs")?;
                    out.push(OutGlyph {
                        data: Vec::new(),
                        aw,
                        lsb: 0,
                        name: PostName::Custom(EMPTY_NAME),
                    });
                    empties.push((aw, g));
                    g
                }
            },
        };
        cmap.insert(code, target);
    }
    // `USE_MY_METRICS`: the composite's width is the component's width; if they differ, the flag is
    // cleared (T4).
    for i in 0..out.len() {
        let Some(glyph) = out.get(i) else { continue };
        let comps = components(&glyph.data).ok_or("broken composite glyph")?;
        let aw = glyph.aw;
        let clear: Vec<usize> = comps
            .iter()
            .filter(|(_, flags, c)| {
                flags & USE_MY_METRICS != 0
                    && out.get(usize::from(*c)).is_some_and(|comp| comp.aw != aw)
            })
            .map(|(at, _, _)| *at)
            .collect();
        if let Some(glyph) = out.get_mut(i) {
            for at in clear {
                let flags = u16_at(&glyph.data, at).ok_or("broken composite glyph")?;
                put16(&mut glyph.data, at, flags & !USE_MY_METRICS).ok_or("broken glyph")?;
            }
        }
    }
    let n = u16::try_from(out.len()).map_err(|_| "more than 65535 glyphs")?;
    let mut tables_out: BTreeMap<[u8; 4], Vec<u8>> = BTreeMap::new();
    for tag in [b"name", b"cvt ", b"fpgm", b"prep"] {
        if let Some(d) = st.get(tag) {
            tables_out.insert(*tag, d.to_vec());
        }
    }
    for tag in [b"OS/2", b"gasp"] {
        if let Some(d) = t.get(tag) {
            tables_out.insert(*tag, d.to_vec());
        }
    }
    // glyf and loca (long).
    let (mut glyf, mut loca) = (Vec::new(), Vec::new());
    for g in &out {
        loca.extend((glyf.len() as u32).to_be_bytes());
        glyf.extend(&g.data);
        glyf.extend(std::iter::repeat_n(0u8, (4 - g.data.len() % 4) % 4));
    }
    loca.extend((glyf.len() as u32).to_be_bytes());
    let mut head = st.get(b"head").ok_or("no head")?.to_vec();
    put16(&mut head, 50, 1).ok_or("broken head")?;
    put32(&mut head, 8, 0).ok_or("broken head")?;
    let mut hhea = st.get(b"hhea").ok_or("no hhea")?.to_vec();
    put16(&mut hhea, 34, n).ok_or("broken hhea")?;
    put16(&mut hhea, 10, out.iter().map(|g| g.aw).max().unwrap_or(0)).ok_or("broken hhea")?;
    let mut hmtx = Vec::new();
    for g in &out {
        hmtx.extend(g.aw.to_be_bytes());
        hmtx.extend(g.lsb.to_be_bytes());
    }
    let mut maxp = st.get(b"maxp").ok_or("no maxp")?.to_vec();
    put16(&mut maxp, 4, n).ok_or("broken maxp")?;
    if let Some(post) = st.get(b"post") {
        match names {
            Some((_, mut strings)) => {
                let mut p = post.get(..32).ok_or("broken post")?.to_vec();
                p.extend(n.to_be_bytes());
                let mut extra = Vec::new();
                for g in &out {
                    let index = match g.name {
                        PostName::Index(i) => i,
                        PostName::Custom(s) => {
                            let at = match strings.iter().position(|x| x == s) {
                                Some(at) => at,
                                None => {
                                    strings.push(s.to_vec());
                                    extra.push(s);
                                    strings.len() - 1
                                }
                            };
                            u16::try_from(258 + at).map_err(|_| "more than 65535 post names")?
                        }
                    };
                    p.extend(index.to_be_bytes());
                }
                let original = post_names(post).map_or(0, |(_, s)| s.len());
                for s in strings.iter().take(original) {
                    p.push(s.len() as u8);
                    p.extend(s);
                }
                for s in extra {
                    p.push(s.len() as u8);
                    p.extend(s);
                }
                tables_out.insert(*b"post", p);
            }
            None => {
                tables_out.insert(*b"post", post.to_vec());
            }
        }
    }
    // Codes of a simple font are 0xF000 + c (T1).
    let codes: BTreeMap<u16, u16> = cmap
        .iter()
        .filter_map(|(&c, &g)| Some((0xF000 + u16::try_from(c).ok().filter(|c| *c < 256)?, g)))
        .collect();
    if simple && let Some(os2) = tables_out.get_mut(b"OS/2") {
        let codes = codes.keys().copied();
        let (first, last) = (codes.clone().min(), codes.max());
        put16(os2, 64, first.unwrap_or(0xFFFF)).ok_or("broken OS/2")?;
        put16(os2, 66, last.unwrap_or(0xFFFF)).ok_or("broken OS/2")?;
        if u16_at(os2, 0).is_some_and(|v| v >= 1) {
            let range = u32_at(os2, 78).ok_or("broken OS/2")?;
            put32(os2, 78, range | 1 << 31).ok_or("broken OS/2")?;
        }
    }
    if simple {
        tables_out.insert(*b"cmap", cmap30(&codes));
    }
    tables_out.insert(*b"glyf", glyf);
    tables_out.insert(*b"loca", loca);
    tables_out.insert(*b"head", head);
    tables_out.insert(*b"hhea", hhea);
    tables_out.insert(*b"hmtx", hmtx);
    tables_out.insert(*b"maxp", maxp);
    let bytes = assemble(&tables_out).ok_or("sfnt assembly")?;
    // Loading through FreeType before writing: every glyph (step 3).
    let shared: Arc<[u8]> = Arc::from(bytes.as_slice());
    let mut face = Face::new(library, shared).map_err(|e| format!("font rasteriser: {e}"))?;
    if face.num_glyphs() != u32::from(n) {
        return Err(format!(
            "the font rasteriser sees {} glyphs of {n}",
            face.num_glyphs()
        ));
    }
    for gid in 0..u32::from(n) {
        face.load(gid, LoadFlags::NO_SCALE)
            .map_err(|e| format!("font rasteriser, glyph {gid}: {e}"))?;
    }
    Ok((
        Built {
            bytes,
            glyphs: out.len(),
        },
        cmap,
    ))
}
