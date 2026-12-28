//! Editing the dictionaries (T1, T3, T5–T7): the font, the descriptor (in place), `ToUnicode`.
//!

use std::collections::BTreeMap;

use ifpdf_model::{Dict, Name, Object, Real};

use super::sfnt::Facts;

fn name(text: &[u8]) -> Object {
    Object::Name(Name::new(text.to_vec()))
}

/// A number: an integer — `Int`, otherwise a real in the shortest notation (`Real::new`, T3).
pub(crate) fn number(v: f64) -> Object {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        Object::Int(v as i64)
    } else {
        Real::new(v).map_or(Object::Int(v.round() as i64), Object::Real)
    }
}

/// The form of an embedded program.
#[derive(Clone, Debug)]
pub(crate) enum Form {
    /// `FontFile2`.
    TrueType,
    /// `FontFile`: its `/Length1`–`/Length3` and, for a subset, its `/CharSet`.
    Type1 {
        lengths: [usize; 3],
        charset: Option<Vec<u8>>,
    },
}

impl Form {
    /// The key of the program in the descriptor (ISO 32000-2, Table 124).
    pub fn key(&self) -> &'static [u8] {
        match self {
            Form::TrueType => b"FontFile2",
            Form::Type1 { .. } => b"FontFile",
        }
    }

    /// The entries of the program stream of `len` bytes (Table 125).
    pub fn lengths(&self, len: usize) -> Vec<(Name, Object)> {
        let lengths = match self {
            Form::TrueType => &[len][..],
            Form::Type1 { lengths, .. } => lengths,
        };
        [b"Length1", b"Length2", b"Length3"]
            .iter()
            .zip(lengths)
            .map(|(key, len)| (Name::new(key.to_vec()), Object::Int(*len as i64)))
            .collect()
    }
}

/// The font dictionary after embedding (without `/FontDescriptor` and `/ToUnicode` — the write sets
/// them): `TrueType` or `Type1` by the program, `BaseFont`, no `/Encoding` (the program's own one
/// counts, ISO 32000-2, Table 109), `/Widths` by T3.
pub(crate) fn font(source: &Dict, base: &[u8], form: &Form, widths: Option<&[f64; 256]>) -> Dict {
    let subtype: &[u8] = match form {
        Form::TrueType => b"TrueType",
        Form::Type1 { .. } => b"Type1",
    };
    let mut d = source.clone();
    d.insert(Name::new(b"Subtype".to_vec()), name(subtype));
    d.insert(Name::new(b"BaseFont".to_vec()), name(base));
    d.remove(b"Encoding");
    if let Some(widths) = widths {
        d.insert(Name::new(b"FirstChar".to_vec()), Object::Int(0));
        d.insert(Name::new(b"LastChar".to_vec()), Object::Int(255));
        d.insert(
            Name::new(b"Widths".to_vec()),
            Object::Array(widths.iter().map(|w| number(*w)).collect()),
        );
    }
    d
}

/// The descriptor flags: Symbolic is set, Nonsymbolic is not, the other bits as they were (T1).
pub(crate) fn flags(old: i64) -> i64 {
    (old | 4) & !32
}

/// The descriptor: an edit of `source` (in place or a copy) or a new one (`source` — `None`).
/// `flags` — the previous `/Flags` (the value by reference, the integer part of a fraction); none —
/// by the name of the substitution file (T7). The keys of programs are removed, the one of `form` is
/// set by the write. In a Type 1 `/CharSet` has a meaning: the input's one goes, a subset gets its
/// own (19005-1 §6.3.5, 19005-2 §6.2.11.4.2), a whole program none.
pub(crate) fn descriptor(
    source: Option<&Dict>,
    flags_in: Option<i64>,
    base: &[u8],
    facts: &Facts,
    file: &str,
    form: &Form,
) -> Dict {
    let scale = 1000.0 / f64::from(facts.upem);
    let mut d = source.cloned().unwrap_or_default();
    let put_missing = |d: &mut Dict, key: &[u8], value: Object| {
        if !d.contains_key(key) {
            d.insert(Name::new(key.to_vec()), value);
        }
    };
    put_missing(&mut d, b"Type", name(b"FontDescriptor"));
    // One program (ISO 32000-2 §9.8.1: at most one of the three keys).
    for key in [b"FontFile".as_slice(), b"FontFile2", b"FontFile3"] {
        if key != form.key() {
            d.remove(key);
        }
    }
    if let Form::Type1 { charset, .. } = form {
        d.remove(b"CharSet");
        if let Some(names) = charset {
            let names = Object::Str(names.clone());
            d.insert(Name::new(b"CharSet".to_vec()), names);
        }
    }
    let base_flags = flags_in.unwrap_or_else(|| {
        let mut f = 0;
        if file.contains("Mono") || facts.fixed {
            f |= 1;
        }
        if file.contains("Serif") {
            f |= 2;
        }
        if file.contains("Italic") || facts.italic != 0.0 {
            f |= 64;
        }
        f
    });
    d.insert(Name::new(b"Flags".to_vec()), Object::Int(flags(base_flags)));
    d.insert(Name::new(b"FontName".to_vec()), name(base));
    let bbox: Vec<Object> = facts
        .bbox
        .iter()
        .map(|v| number((f64::from(*v) * scale).round()))
        .collect();
    put_missing(&mut d, b"FontBBox", Object::Array(bbox));
    put_missing(&mut d, b"ItalicAngle", number(facts.italic));
    let ascent = f64::from(facts.ascent) * scale;
    put_missing(&mut d, b"Ascent", number(ascent.round()));
    put_missing(
        &mut d,
        b"Descent",
        number((f64::from(facts.descent) * scale).round()),
    );
    // Table 120 asks for `CapHeight` in fonts with Latin characters: the two of Type 1 have none.
    if matches!(form, Form::TrueType) {
        let cap = facts.cap.map_or(ascent, |c| f64::from(c) * scale);
        put_missing(&mut d, b"CapHeight", number(cap.round()));
    }
    let stem = facts.stem.unwrap_or_else(|| {
        facts
            .weight
            .map_or(80.0, |w| 10.0 + 0.244 * (f64::from(w) - 50.0))
    });
    put_missing(&mut d, b"StemV", number(stem.round()));
    d
}

/// A `ToUnicode` CMap of one-byte codes (§9.10.3): code → UTF-16BE.
pub(crate) fn to_unicode(map: &BTreeMap<u8, u32>) -> Vec<u8> {
    let wide: BTreeMap<u64, u32> = map.iter().map(|(c, u)| (u64::from(*c), *u)).collect();
    to_unicode_n(1, &[], &wide)
}

/// A `ToUnicode` CMap of codes of `len` bytes (§9.10.3; for CID — the string codes before the
/// font's CMap): the code spaces — `spaces` (empty — all codes of this length), code → UTF-16BE;
/// codes outside the spaces are not written.
pub(crate) fn to_unicode_n(len: u8, spaces: &[(u64, u64)], map: &BTreeMap<u64, u32>) -> Vec<u8> {
    let width = 2 * usize::from(len);
    let full = [(0, u64::MAX >> (64 - 8 * u32::from(len.clamp(1, 8))))];
    let spaces = if spaces.is_empty() { &full[..] } else { spaces };
    let mut out = format!(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
         /CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n\
         {} begincodespacerange\n",
        spaces.len()
    );
    for (lo, hi) in spaces {
        out.push_str(&format!("<{lo:0width$X}> <{hi:0width$X}>\n"));
    }
    out.push_str("endcodespacerange\n");
    let entries: Vec<(&u64, char)> = map
        .iter()
        .filter(|(c, _)| spaces.iter().any(|(lo, hi)| (lo..=hi).contains(c)))
        .filter_map(|(c, u)| Some((c, char::from_u32(*u)?)))
        .collect();
    for block in entries.chunks(100) {
        out.push_str(&format!("{} beginbfchar\n", block.len()));
        for (code, ch) in block {
            let mut units = [0u16; 2];
            let hex: String = ch
                .encode_utf16(&mut units)
                .iter()
                .map(|u| format!("{u:04X}"))
                .collect();
            out.push_str(&format!("<{code:0width$X}> <{hex}>\n"));
        }
        out.push_str("endbfchar\n");
    }
    out.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    out.into_bytes()
}

/// Type0 after embedding (T13): `BaseFont` — the same as the descendant's (§9.7.6); `/Encoding`
/// (CMap) — as it was; `DescendantFonts` and `ToUnicode` are set by the write.
pub(crate) fn type0(source: &Dict, base: &[u8]) -> Dict {
    let mut d = source.clone();
    d.insert(Name::new(b"BaseFont".to_vec()), name(base));
    d
}

/// CIDFont after embedding (T13): `CIDFontType2`, `BaseFont`; `/W`, `/DW`, `/W2`, `/DW2`,
/// `CIDSystemInfo` — as they were; `FontDescriptor` and `CIDToGIDMap` are set by the write.
pub(crate) fn cid_font(source: &Dict, base: &[u8]) -> Dict {
    let mut d = source.clone();
    d.insert(Name::new(b"Subtype".to_vec()), name(b"CIDFontType2"));
    d.insert(Name::new(b"BaseFont".to_vec()), name(base));
    d.remove(b"CIDToGIDMap");
    d
}

/// The largest CID that is written (`CIDToGIDMap` — 2 bytes per CID, GID 16 bit, §9.7.4, Table 115;
/// ISO 32000-2, Annex C.2: the formerly recommended limit of the CID value — 65,535). A higher CID
/// — the font is not embedded (`cid::glyphs`), so the streams below are at most 128 KiB.
pub(crate) const CID_MAX: u32 = 0xFFFF;

/// The largest CID of the map; above [`CID_MAX`] there is none (`cid::glyphs`), but even then — not
/// more.
fn last_cid(map: &BTreeMap<u32, u16>) -> usize {
    map.keys()
        .next_back()
        .map_or(0, |c| (*c).min(CID_MAX) as usize)
}

/// The bytes of the `CIDToGIDMap` and `CIDSet` streams of a map with the largest CID `last` — into
/// the count of `Limits::bytes`; `None` — overflow.
pub(crate) fn cid_bytes(last: u32) -> Option<u64> {
    let n = u64::from(last).checked_add(1)?;
    n.checked_mul(2)?.checked_add(n.div_ceil(8))
}

/// The `CIDToGIDMap` stream (§9.7.4, Table 115): 2 bytes per CID 0…the largest, the glyph
/// big-endian; a CID outside the map — 0.
pub(crate) fn gid_map(map: &BTreeMap<u32, u16>) -> Vec<u8> {
    let last = last_cid(map);
    let mut out = vec![0u8; 2 * (last + 1)];
    for (cid, gid) in map {
        let at = 2 * (*cid as usize);
        if let Some(pair) = out.get_mut(at..at + 2) {
            pair.copy_from_slice(&gid.to_be_bytes());
        }
    }
    out
}

/// The `CIDSet` stream (§9.8.2, Table 122; the high bit of the first byte — CID 0): all CIDs 0…N, N
/// — the largest CID of the `CIDToGIDMap`. ISO 19005-2 §6.2.11.4.2: `CIDSet` lists all the CIDs
/// present in the program; through `CIDToGIDMap` each CID 0…N leads to a glyph (unused ones — to
/// GID 0).
///
pub(crate) fn cid_set(map: &BTreeMap<u32, u16>) -> Vec<u8> {
    let last = last_cid(map);
    let mut out = vec![0xFFu8; last / 8 + 1];
    if let Some(byte) = out.last_mut() {
        *byte = 0xFF << (7 - last % 8);
    }
    out
}
