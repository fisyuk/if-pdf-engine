//! Glyph choice.

use std::sync::Arc;

use ifpdf_content::{agl, cmap::ToUnicode};
use ifpdf_freetype::Face;

use crate::Refusal;
use crate::cidtable::Lists;
use crate::encodings::{MAC_EXPERT, MAC_ROMAN, STANDARD, WIN_ANSI};
use crate::info::{EncodingSpec, Info};

/// FreeType `FT_ENCODING_*` of the built-in encodings of Type 1 and CFF
/// (`include/freetype/freetype.h`): ADOB, ADBE, ADBC, lat1.
const BUILTIN: [u32; 4] = [
    u32::from_be_bytes(*b"ADOB"),
    u32::from_be_bytes(*b"ADBE"),
    u32::from_be_bytes(*b"ADBC"),
    u32::from_be_bytes(*b"lat1"),
];

/// Symbolic fonts by `/BaseFont` name (without the subset prefix, §12.2 item 3).
pub(crate) const SYMBOLIC_NAMES: [&[u8]; 4] =
    [b"Symbol", b"Wingdings2", b"Wingdings", b"ZapfDingbats"];

/// The glyph of a code: the GID and whether it is drawn (the empty glyph 0 of a nonsymbolic
/// TrueType).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Pick {
    /// The glyph as FreeType loads it: for a CID-keyed CFF a CID of its charset. 0 for a CID that
    /// the program does not have.
    pub gid: u32,
    pub draw: bool,
}

/// The encoding table by name.
fn table(name: &[u8]) -> Option<&'static [&'static str; 256]> {
    match name {
        b"WinAnsiEncoding" => Some(&WIN_ANSI),
        b"MacRomanEncoding" => Some(&MAC_ROMAN),
        b"MacExpertEncoding" => Some(&MAC_EXPERT),
        b"StandardEncoding" => Some(&STANDARD),
        _ => None,
    }
}

fn names_of(t: &[&str; 256]) -> Vec<Option<Vec<u8>>> {
    t.iter()
        .map(|n| (!n.is_empty()).then(|| n.as_bytes().to_vec()))
        .collect()
}

/// Symbolic by `/BaseFont` name — the whole name: with a subset prefix (`ABCDEF+Symbol`) gs does
/// not make a font symbolic, for TrueType or Type 1 (measurement).
///
pub(crate) fn symbolic_name(info: &Info) -> bool {
    SYMBOLIC_NAMES.contains(&info.base_font.as_slice())
}

/// The table's code: a name or the program's built-in encoding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Slot {
    Name(Vec<u8>),
    Builtin,
}

/// The font choice rules, built once from the dictionary and the faces.
#[derive(Clone, Debug)]
pub(crate) enum Selector {
    TrueType {
        symbolic: bool,
        /// The chosen cmap (platform, encoding); `None` — FreeType's choice.
        cmap: Option<(u16, u16)>,
        names: Vec<Option<Vec<u8>>>,
        /// The ISO 32000-1 §9.6.6.4 rules prescribe the choice unambiguously (flags by Table 123,
        /// the paragraphs of §9.6.6.4 do not conflict): Mac OS Roman of Table 115 on the path 'name
        /// → code → (1,0)', a `.notdef` from `post` is drawn, (3,0) — all four ranges. Otherwise —
        /// gs's reading.
        standard: bool,
    },
    Simple {
        slots: Vec<Slot>,
        builtin: Option<u32>,
        /// The name is not in the program — a name of the same Unicode by AGL (gs's
        /// reading); by the standard — `.notdef` (§9.6.6.2).
        agl: bool,
    },
    CidTrueType {
        map: Option<Arc<[u8]>>,
    },
    /// A CFF or Type 1 program of a CIDFontType0. `cids` — the CIDs of the charset beside CID 0,
    /// ascending, where the program is CID-keyed; without them the CID is the GID (ISO 32000-2
    /// 9.7.4.2).
    CidCff {
        cids: Option<Arc<[u16]>>,
    },
    /// A non-embedded CID font — PDFE CJK Sans (gs's rule by measurement): the code's
    /// `/ToUnicode` → the CID Unicode lists by the descendant's ROS ([`crate::cidtable`]) →
    /// GID = CID.
    CidSubst {
        lists: Option<Arc<Lists>>,
        tounicode: Option<Arc<ToUnicode>>,
    },
}

/// The string code for a CID font's glyph choice: the value and length of the code before the CMap
/// and the CMap's notdef entry for it. No code (`None`) — choice by CID.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Hint {
    pub raw: Option<(u64, u8)>,
    pub notdef: Option<u32>,
}

/// The standard's clause for a CID without a glyph in the CIDFont (R2): the standard — the glyph of
/// the code's notdef entry, otherwise CID 0; gs draws glyph 0, and even with notdef-CID 0 not the
/// way it draws its own glyph of CID 0 (the edge differs by a pixel at 72–300 ppi). In a
/// CIDFontType0 gs draws the glyph of CID 0, so the clause is given for another notdef glyph alone.
///
pub(crate) const CID_NOTDEF_CLAUSE: &str = "CID without a glyph in the CIDFont is the notdef entry of the code, otherwise CID 0 (ISO 32000-1 §9.7.6.3)";

/// The GID of a CID by `CIDToGIDMap` (no map or the CID beyond the map — the CID itself, Table
/// 117).
fn mapped_gid(map: Option<&[u8]>, cid: u32) -> u32 {
    match map {
        Some(m) => {
            let at = 2 * cid as usize;
            match (m.get(at), m.get(at + 1)) {
                (Some(&hi), Some(&lo)) => u32::from(u16::from_be_bytes([hi, lo])),
                _ => cid,
            }
        }
        None => cid,
    }
}

/// The glyph of Unicode `u` in the face's cmap (Unicode chosen); none — 0.
fn unicode_gid(face: &mut Face<'_>, u: u32) -> Result<u32, Refusal> {
    found(face.char_index(u))
}

/// TrueType encoding names after the rules of §12.2 (except the drop case of symbolic).
fn tt_names(spec: &EncodingSpec) -> Vec<Option<Vec<u8>>> {
    let mut names = names_of(&WIN_ANSI);
    match spec {
        EncodingSpec::None => {}
        EncodingSpec::Name(n) => {
            if let Some(t) = table(n) {
                names = names_of(t);
            }
        }
        EncodingSpec::Dict { base, differences } => {
            names = match base.as_deref().and_then(table) {
                Some(t) => names_of(t),
                None => names_of(&STANDARD),
            };
            for (code, name) in differences.iter().flat_map(|d| d.iter()) {
                if let Some(slot) = names.get_mut(usize::from(*code)) {
                    *slot = Some(name.clone());
                }
            }
        }
    }
    names
}

impl Selector {
    /// Rules by dictionary and face; chooses the face's cmap. `cmaps` — the file's subtables
    /// ([`crate::sfnt::cmap_records`]): for TrueType the §12.2 rules take only them, without the
    /// Unicode table FreeType synthesizes from `post` (gs does not see it, measurement of family K:
    /// `K-mac-currency`, `K-sym-10-winansi`).
    ///
    /// `gs` — gs's reading rules where the standard's rule differs: the gs choice is needed only to
    /// learn where the glyph by the standard is not the gs one (`pdf.by_standard`).
    ///
    ///
    /// `cids` — the CIDs of a CID-keyed CFF ([`Selector::CidCff`]).
    pub(crate) fn new(
        info: &Info,
        face: &mut Face<'_>,
        truetype: bool,
        cff2: bool,
        cmaps: Option<&[(u16, u16)]>,
        gs: bool,
        cids: Option<Arc<[u16]>>,
    ) -> Selector {
        if let Some(cid) = &info.cid {
            if info.program.is_none() {
                return Selector::CidSubst {
                    lists: cid.ordering.as_deref().and_then(crate::cidtable::lists),
                    tounicode: info.tounicode.clone(),
                };
            }
            return if cid.truetype || cff2 {
                Selector::CidTrueType {
                    map: cid.cid_to_gid.clone(),
                }
            } else {
                Selector::CidCff { cids }
            };
        }
        let maps: Vec<(u16, u16)> = face
            .charmaps()
            .iter()
            .map(|c| (c.platform_id, c.encoding_id))
            .filter(|m| !truetype || cmaps.is_none_or(|file| file.contains(m)))
            .collect();
        if truetype {
            let flag_sym = info.flags & 4 != 0;
            let flag_non = info.flags & 32 != 0;
            // Exactly one of flags 4 and 32 (ISO 32000-1, Table 123): otherwise the input violates
            // the standard, and the flags are read as gs does.
            let well_formed = flag_sym != flag_non;
            let named = matches!(&info.encoding, EncodingSpec::Name(n)
                if n == b"WinAnsiEncoding" || n == b"MacRomanEncoding");
            // A non-embedded font under `/Type1`: codes → names by the Type 1 rules (the built-in
            // encoding of the map's fonts is StandardEncoding, ISO 32000-1 Table 111 and Annex D),
            // name → substitution glyph — as for a nonsymbolic TrueType.
            let substitute1 = info.type1 && info.program.is_none();
            let mut symbolic = flag_sym;
            if substitute1 {
                symbolic = false;
            } else if !well_formed || gs {
                // gs reads the flags this way with any flags.
                if info.encoding.present() && flag_non {
                    symbolic = false;
                }
                if symbolic_name(info) {
                    symbolic = true;
                }
            }
            // §9.6.6.4: the first paragraph (the name table) — with `/MacRomanEncoding`,
            // `/WinAnsiEncoding` or the Nonsymbolic flag; the second (the code itself through (3,0)
            // or (1,0)) — without `/Encoding` or with the Symbolic flag. Exactly one is prescribed
            // — the standard's rule; both (nonsymbolic without `/Encoding`, symbolic with an
            // encoding name) — the standard contradicts itself, the gs rule.
            let first = named || !symbolic;
            let second = !info.encoding.present() || symbolic;
            let standard = !gs && !substitute1 && well_formed && first != second;
            // A non-embedded font under `/Type1` without `/Encoding`: by the standard the built-in
            // one — in gs, WinAnsi (`tt_names`).
            let mut names = if substitute1 && !info.encoding.present() && !gs {
                names_of(&STANDARD)
            } else {
                tt_names(&info.encoding)
            };
            // §9.6.6.4: for an `/Encoding` dictionary the empty places after `/BaseEncoding` and
            // `/Differences` come from StandardEncoding ('Finally, any undefined entries in the
            // table shall be filled using StandardEncoding'): 12 MacRoman codes, 34 MacExpert. gs
            // does not fill them (measurement `K-fill-*`). A broken `/Differences` (`None`) is
            // input outside the standard: as gs, without filling.
            //
            let filled = matches!(
                info.encoding,
                EncodingSpec::Dict {
                    differences: Some(_),
                    ..
                }
            );
            if standard && !symbolic && filled {
                for (slot, fill) in names.iter_mut().zip(names_of(&STANDARD)) {
                    if slot.is_none() {
                        *slot = fill;
                    }
                }
            }
            // Symbolic without (3,0) with `/Encoding`: by the standard `/Encoding` has no effect
            // and the code goes through (1,0); without (1,0) the standard leaves the choice to the
            // reader — as gs: nonsymbolic, WinAnsi or MacRoman, `/Differences` dropped (§12.2 item
            // 4).
            let raw10 = standard && maps.contains(&(1, 0));
            if symbolic && !maps.contains(&(3, 0)) && info.encoding.present() && !raw10 {
                symbolic = false;
                names = names_of(if maps.contains(&(3, 1)) {
                    &WIN_ANSI
                } else {
                    &MAC_ROMAN
                });
            }
            let order: [(u16, u16); 4] = if symbolic {
                [(3, 0), (1, 0), (3, 0), (3, 10)]
            } else {
                [(3, 1), (1, 0), (3, 0), (3, 10)]
            };
            let cmap = order.into_iter().find(|p| maps.contains(p));
            let sel = Selector::TrueType {
                symbolic,
                cmap,
                names,
                standard,
            };
            sel.apply(face);
            return sel;
        }
        let builtin = face
            .charmaps()
            .iter()
            .find(|c| BUILTIN.contains(&c.encoding))
            .map(|c| c.encoding);
        // The program is embedded (a non-embedded one goes through the map — TrueType). ISO
        // 32000-1: an encoding name replaces the built-in one for any font (Table 111, §9.6.6.1;
        // for Symbol); a dictionary without `/BaseEncoding` for an embedded font — differences from
        // the built-in one (Table 114; for nonsymbolic gs takes StandardEncoding). gs: an encoding
        // name for a symbolic font by `/BaseFont` — the built-in one; a dictionary without
        // `/BaseEncoding` for nonsymbolic — StandardEncoding (flags 4 and 32 together — as
        // symbolic: to measure).
        //
        let symbolic = info.flags & 4 != 0 || symbolic_name(info);
        let slots: Vec<Slot> = match &info.encoding {
            EncodingSpec::None => vec![Slot::Builtin; 256],
            EncodingSpec::Name(_) if gs && symbolic_name(info) => vec![Slot::Builtin; 256],
            EncodingSpec::Name(n) => match table(n) {
                Some(t) => names_of(t)
                    .into_iter()
                    .map(|n| n.map_or(Slot::Builtin, Slot::Name))
                    .collect(),
                None => vec![Slot::Builtin; 256],
            },
            EncodingSpec::Dict {
                differences: None, ..
            } => vec![Slot::Builtin; 256],
            EncodingSpec::Dict {
                base,
                differences: Some(diff),
            } => {
                let mut base = base.as_deref().and_then(table);
                if gs && base.is_none() && !symbolic {
                    base = Some(&STANDARD);
                }
                let mut slots: Vec<Slot> = match base {
                    Some(t) => names_of(t)
                        .into_iter()
                        .map(|n| n.map_or(Slot::Name(b".notdef".to_vec()), Slot::Name))
                        .collect(),
                    None => vec![Slot::Builtin; 256],
                };
                for (code, name) in diff.iter() {
                    if let Some(slot) = slots.get_mut(usize::from(*code)) {
                        *slot = Slot::Name(name.clone());
                    }
                }
                slots
            }
        };
        let sel = Selector::Simple {
            slots,
            builtin,
            agl: gs,
        };
        sel.apply(face);
        sel
    }

    /// The rules' bytes: the code table entries and the names (for CID the map is in the data
    /// count).
    pub(crate) fn weight(&self) -> usize {
        let names = |n: &Option<Vec<u8>>| n.as_ref().map_or(0, Vec::len);
        match self {
            Selector::TrueType { names: list, .. } => {
                list.len() * std::mem::size_of::<Option<Vec<u8>>>()
                    + list.iter().map(names).sum::<usize>()
            }
            Selector::Simple { slots, .. } => {
                slots.len() * std::mem::size_of::<Slot>()
                    + slots
                        .iter()
                        .map(|s| match s {
                            Slot::Name(n) => n.len(),
                            Slot::Builtin => 0,
                        })
                        .sum::<usize>()
            }
            Selector::CidCff { cids } => cids
                .as_ref()
                .map_or(0, |cids| std::mem::size_of_val(&cids[..])),
            Selector::CidTrueType { .. } | Selector::CidSubst { .. } => 0,
        }
    }

    //
    pub(crate) fn drop_cid_table(&mut self) {
        if let Selector::CidSubst { lists, .. } = self {
            *lists = None;
        }
    }

    /// Whether the rules read a simple TrueType as nonsymbolic: gs then draws a GID at or past
    /// `maxp.numGlyphs` that `loca` holds.
    pub(crate) fn nonsymbolic(&self) -> bool {
        matches!(
            self,
            Selector::TrueType {
                symbolic: false,
                ..
            }
        )
    }

    /// Choose the cmap on the face (after the face is reopened).
    pub(crate) fn apply(&self, face: &mut Face<'_>) {
        let maps = face.charmaps();
        let index = match self {
            Selector::TrueType {
                cmap: Some((p, e)), ..
            } => maps
                .iter()
                .position(|c| c.platform_id == *p && c.encoding_id == *e),
            Selector::Simple {
                builtin: Some(enc), ..
            } => maps.iter().position(|c| c.encoding == *enc),
            _ => None,
        };
        if let Some(i) = index {
            let _ = face.select_charmap(i);
        }
    }

    /// The glyph of a code. `GsOnly` — the GID of a simple TrueType ≥ `num_glyphs` (R6): a guard,
    /// FreeType's lookups return 0 past it. The second — the glyph by the standard is not the gs
    /// one (a CID without a glyph, [`CID_NOTDEF_CLAUSE`]). `said` — the glyph count of the
    /// program before its repair ([`crate::GLYPHS_RAISED`]): the bound of symbolic rules, as gs
    /// (measure `p3f`, `f1_sy`).
    pub(crate) fn pick(
        &self,
        face: &mut Face<'_>,
        code: u32,
        hint: Hint,
        said: Option<u32>,
    ) -> Result<(Pick, bool), Refusal> {
        let pick = match self {
            Selector::TrueType {
                symbolic,
                cmap,
                names,
                standard,
            } => {
                let bound = if *symbolic { said } else { None };
                let (gid, by_post) = tt_gid(face, *symbolic, *cmap, names, code, *standard, bound)?;
                // gs draws glyph 0 of a nonsymbolic font empty; a `.notdef` found in `post` falls
                // under ISO 32000-1 §9.6.6.4 — 'associated glyph description shall be used'.
                Pick {
                    gid,
                    draw: *symbolic || gid != 0 || (*standard && by_post),
                }
            }
            Selector::Simple {
                slots,
                builtin,
                agl,
            } => {
                let slot = usize::try_from(code)
                    .ok()
                    .and_then(|c| slots.get(c))
                    .cloned()
                    .unwrap_or(Slot::Builtin);
                ps_pick(face, slot, builtin.is_some(), code, *agl)?
            }
            Selector::CidTrueType { map } => {
                let n = face.num_glyphs();
                let gid = mapped_gid(map.as_deref(), code);
                if gid >= n {
                    // A CID without a glyph (§9.7.6.3, para 1): the code's notdef entry, otherwise
                    // CID 0; gs draws glyph 0 differently from its own CID 0 (step 3.5): the 'by
                    // the standard' entry — always.
                    let gid = [hint.notdef, Some(0)]
                        .into_iter()
                        .flatten()
                        .map(|cid| mapped_gid(map.as_deref(), cid))
                        .find(|&g| g < n)
                        .unwrap_or(0);
                    return Ok((Pick { gid, draw: true }, true));
                }
                Pick { gid, draw: true }
            }
            Selector::CidCff { cids } => {
                let n = face.num_glyphs();
                let has = |cid: u32| match cids {
                    Some(cids) => {
                        cid == 0
                            || u16::try_from(cid).is_ok_and(|cid| cids.binary_search(&cid).is_ok())
                    }
                    None => cid < n,
                };
                if !has(code) {
                    // As above (§9.7.6.3); gs draws the glyph of CID 0.
                    let gid = hint.notdef.filter(|&cid| has(cid)).unwrap_or(0);
                    return Ok((Pick { gid, draw: true }, gid != 0));
                }
                Pick {
                    gid: code,
                    draw: true,
                }
            }
            Selector::CidSubst { lists, tounicode } => {
                let n = face.num_glyphs();
                let told = match (hint.raw, tounicode) {
                    (Some((raw, len)), Some(t)) => t.get(usize::from(len), raw),
                    _ => None,
                };
                let gid = match told {
                    // A destination longer than two bytes — gs finds no glyph (measurement, 'Step
                    // 3.2').
                    Some(Some(u)) => unicode_gid(face, u)?,
                    Some(None) => 0,
                    None => match lists.as_ref().and_then(|l| l.get(code)) {
                        Some(list) => {
                            let mut gid = 0;
                            for &u in list {
                                gid = unicode_gid(face, u)?;
                                if gid != 0 {
                                    break;
                                }
                            }
                            gid
                        }
                        None if code < n => code,
                        None => 0,
                    },
                };
                // gs does not draw the substitution's `.notdef` (R7, measurement 4).
                Pick {
                    gid,
                    draw: gid != 0,
                }
            }
        };
        if matches!(self, Selector::TrueType { .. }) && pick.gid >= face.num_glyphs() {
            return Err(Refusal::GsOnly("GID past num_glyphs"));
        }
        Ok((pick, false))
    }
}

/// FreeType lookup: a refusal of the memory budget — `Limit`.
fn found<T>(result: Result<T, ifpdf_freetype::Error>) -> Result<T, Refusal> {
    result.map_err(|e| crate::face_error(&e))
}

/// A name in the program: `FT_Get_Name_Index` with a check (0 — not found, except `.notdef`).
fn by_name(face: &mut Face<'_>, name: &[u8]) -> Result<Option<u32>, Refusal> {
    let Ok(text) = std::str::from_utf8(name) else {
        return Ok(None);
    };
    let gid = found(face.name_index(text))?;
    Ok((gid != 0 || text == ".notdef").then_some(gid))
}

/// A name in the `post` of a TrueType: as [`by_name`], but `.notdef` counts as found only if the
/// face has glyph names. Without names (`post` 3.0, the face flag `GLYPH_NAMES` cleared)
/// `FT_Get_Name_Index` gives 0 for any name; gs then goes on, to the code itself (measurement
/// `K-notdef-post3`: the glyph of code 0x41).
fn post_name(face: &mut Face<'_>, name: &[u8]) -> Result<Option<u32>, Refusal> {
    if name == b".notdef" && !face.has_glyph_names() {
        return Ok(None);
    }
    by_name(face, name)
}

/// A code in Mac OS Roman (ISO 32000-1 §9.6.6.4, Table 115): the MacRomanEncoding of Annex D,
/// `currency` replaced by `Euro` (219), plus 15 codes of Table 115.
fn mac_os_roman(name: &[u8]) -> Option<u32> {
    const EXTRA: [(&str, u32); 16] = [
        ("notequal", 173),
        ("infinity", 176),
        ("lessequal", 178),
        ("greaterequal", 179),
        ("partialdiff", 182),
        ("summation", 183),
        ("product", 184),
        ("pi", 185),
        ("integral", 186),
        ("Omega", 189),
        ("radical", 195),
        ("approxequal", 197),
        ("Delta", 198),
        ("lozenge", 215),
        ("Euro", 219),
        ("apple", 240),
    ];
    if let Some(&(_, code)) = EXTRA.iter().find(|(n, _)| n.as_bytes() == name) {
        return Some(code);
    }
    if name == b"currency" {
        return None;
    }
    MAC_ROMAN
        .iter()
        .position(|n| n.as_bytes() == name)
        .and_then(|c| u32::try_from(c).ok())
}

/// The code's GID and whether it was found by name in `post`.
fn tt_gid(
    face: &mut Face<'_>,
    symbolic: bool,
    cmap: Option<(u16, u16)>,
    names: &[Option<Vec<u8>>],
    code: u32,
    standard: bool,
    bound: Option<u32>,
) -> Result<(u32, bool), Refusal> {
    let raw = |face: &mut Face<'_>| found(face.char_index(code)).map(|gid| (gid, false));
    // Symbolic rules keep the program's own count: a GID at or past it is not found, as FreeType
    // gives without the repair. Only gs's reading of a font the standard reads as nonsymbolic
    // comes here with a bound.
    let look = |face: &mut Face<'_>, code: u32| -> Result<u32, Refusal> {
        let gid = found(face.char_index(code))?;
        Ok(if bound.is_some_and(|n| gid >= n) {
            0
        } else {
            gid
        })
    };
    if symbolic {
        let gid = look(face, code)?;
        if gid == 0 && cmap == Some((3, 0)) {
            // gs: only 0x00 and 0xF0; ISO 32000-1 §9.6.6.4 — also 0xF1 and 0xF2.
            let highs: &[u32] = if standard {
                &[0xF000, 0xF100, 0xF200]
            } else {
                &[0xF000]
            };
            for high in highs {
                let gid = look(face, code | high)?;
                if gid != 0 {
                    return Ok((gid, false));
                }
            }
            return Ok((0, false));
        }
        return Ok((gid, false));
    }
    let name = usize::try_from(code)
        .ok()
        .and_then(|c| names.get(c))
        .cloned()
        .flatten();
    match (cmap, name) {
        (Some((3, 1) | (3, 10)), Some(name)) => {
            if let Some(u) = agl::unicode(&name) {
                let gid = found(face.char_index(u))?;
                if gid != 0 {
                    return Ok((gid, false));
                }
            }
            if agl::uni(&name).is_some() {
                // `uniXXXX` not in cmap: gs — glyph 0, without `post` and without the code itself
                // (measurement `K-agl-uniE000`). ISO 32000-1 §9.6.6.4 tells to look for the name
                // in `post`; further the reader's choice — as gs.
                if standard && let Some(gid) = post_name(face, &name)? {
                    return Ok((gid, true));
                }
                return Ok((0, false));
            }
            if let Some(gid) = post_name(face, &name)? {
                return Ok((gid, true));
            }
            raw(face)
        }
        (Some((1, 0)), Some(name)) => {
            // Name → code: by the standard Mac OS Roman (Table 115), in gs — the MacRomanEncoding
            // of Annex D (`K-mac-currency`: gs — Euro of code 0xDB, the standard — `post`).
            let mac = if standard {
                mac_os_roman(&name)
            } else {
                MAC_ROMAN
                    .iter()
                    .position(|n| n.as_bytes() == name)
                    .and_then(|c| u32::try_from(c).ok())
            };
            if let Some(mac) = mac {
                let gid = found(face.char_index(mac))?;
                if gid != 0 {
                    return Ok((gid, false));
                }
            }
            if let Some(gid) = post_name(face, &name)? {
                return Ok((gid, true));
            }
            // Not in `post` either — the code itself through the cmap, as for (3,1): measurement of
            // family K (`K-mac-dagger`: the name is neither in the face's MacRoman code nor in
            // `post` — gs draws the glyph of code 0x41); ISO 32000-1 §9.6.6.4 leaves the choice to
            // the reader here.
            raw(face)
        }
        _ => raw(face),
    }
}

fn ps_pick(
    face: &mut Face<'_>,
    slot: Slot,
    has_builtin: bool,
    code: u32,
    agl: bool,
) -> Result<Pick, Refusal> {
    let notdef = |face: &mut Face<'_>| {
        Ok(match by_name(face, b".notdef")? {
            Some(gid) => Pick { gid, draw: true },
            None => Pick {
                gid: 0,
                draw: false,
            },
        })
    };
    let name = match slot {
        Slot::Builtin => {
            if has_builtin {
                let gid = found(face.char_index(code))?;
                if gid != 0 {
                    return Ok(Pick { gid, draw: true });
                }
            }
            return notdef(face);
        }
        Slot::Name(name) => name,
    };
    if let Some(gid) = by_name(face, &name)? {
        return Ok(Pick { gid, draw: true });
    }
    // The name is not in the program — `.notdef` (ISO 32000-1 §9.6.6.2: 'the .notdef glyph shall be
    // substituted').
    //
    if agl && let Some(u) = agl::unicode(&name) {
        let upper = format!("uni{u:04X}");
        let lower = format!("uni{u:04x}");
        let names = agl::names(u).iter().copied();
        for other in names.chain([upper.as_str(), lower.as_str()]) {
            if other.as_bytes() != name.as_slice()
                && let Some(gid) = by_name(face, other.as_bytes())?
            {
                return Ok(Pick { gid, draw: true });
            }
        }
    }
    notdef(face)
}
