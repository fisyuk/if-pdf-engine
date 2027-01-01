//! CID fonts: the glyph set of a Type0 with a non-embedded descendant that the render draws by
//! substitution with PDFE CJK Sans (`Substitute::Cjk`; T2, T4, T6, T9).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_content::{CMapKind, Font};
use ifpdf_freetype::{Face, Library};
use ifpdf_model::{Document, ObjId};

use super::scan::{Raw, Seen};
use super::sfnt::Slot;
use super::{Error, Lent, Reason, refusal_error};
use crate::info::Memo;
use crate::select::Selector;
use crate::{Fonts, Pick, cidtable, cjk, key_of};

/// The glyph set of a CID target.
pub(crate) struct Glyphs {
    /// CID → what is written (in ascending CID order): the codes of the pass and CID 0 (T9).
    pub entries: Vec<(u32, Slot)>,
    /// Used CIDs without a substitution glyph — an empty glyph (T2).
    pub empty: Vec<u32>,
    /// `ToUnicode` (uncompressed), if there was none and there is at least one entry (T6).
    pub tounicode: Option<Vec<u8>>,
}

/// A render refusal: a limit and a model refusal — an error, anything else — the reason to leave it
/// non-embedded.
fn refused(r: &crate::Refusal, id: Option<ObjId>) -> Result<Reason, Error> {
    match refusal_error(r, id) {
        Some(e) => Err(e),
        None => Ok(Reason::Refusal(r.to_string())),
    }
}

/// The glyphs of a CID target by the render's choice. The render holds the CID glyph by the first
/// code of the string on the page (`Fonts::cid_code`): each such code is checked on a fresh
/// `Fonts` (a round — one code per CID); the glyph is a function of the CID, otherwise
/// `Reason::Cmap`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn glyphs(
    doc: &Document,
    library: &Library,
    limits: &crate::Limits,
    id: Option<ObjId>,
    font: &Arc<Font>,
    seen: &Seen,
    source: &Arc<[u8]>,
    upem: f64,
    memo: &mut Memo,
) -> Result<Result<Glyphs, Reason>, Error> {
    // The CID limit (`dict::CID_MAX`): above it — not embedded, before choosing the glyphs and
    // before allocating `CIDToGIDMap` and `CIDSet`.
    if let Some(&last) = seen.codes.last()
        && last > super::dict::CID_MAX
    {
        return Ok(Err(Reason::Subset(format!(
            "CID {last} is greater than {}",
            super::dict::CID_MAX
        ))));
    }
    let mut cids: BTreeSet<u32> = seen.codes.clone();
    cids.insert(0);
    // Round `n` has the CIDs with a first code of that number, ascending; the first round has all.
    let mut rounds: Vec<Vec<(u32, Option<Raw>)>> = vec![Vec::new()];
    let mut later: BTreeMap<u32, usize> = BTreeMap::new();
    for (&(cid, raw), _) in seen.raws.iter().filter(|(_, first)| **first) {
        let round = later.entry(cid).or_insert(0);
        if rounds.len() == *round {
            rounds.push(Vec::new());
        }
        if let Some(list) = rounds.get_mut(*round) {
            list.push((cid, Some(raw)));
        }
        *round += 1;
    }
    if let Some(first) = rounds.first_mut() {
        let more = cids.iter().filter(|cid| !later.contains_key(cid));
        first.extend(more.map(|&cid| (cid, None)));
        first.sort_unstable();
    }
    let mut picks: BTreeMap<u32, Pick> = BTreeMap::new();
    let mut fonts = Lent::new(doc, library, limits, memo, id)?;
    for (round, list) in rounds.into_iter().enumerate() {
        if round > 0 {
            fonts.renew(id)?;
        }
        for (cid, hint) in list {
            #[cfg(test)]
            crate::steps::add(crate::steps::Step::Owners, 1);
            if let Some((raw, len)) = hint
                && let Err(r) = fonts.cid_code(font, cid, raw, len)
            {
                return refused(&r, id).map(Err);
            }
            let pick = match fonts.pick_glyph(font, cid) {
                Ok(p) => p,
                Err(r) => return refused(&r, id).map(Err),
            };
            if *picks.entry(cid).or_insert(pick) != pick {
                return Ok(Err(Reason::Cmap));
            }
        }
    }
    // The widths are those with which the render places the next glyph: `/W`, `/DW` (T4).
    let mut entries = Vec::with_capacity(picks.len());
    let mut empty = Vec::new();
    for (&cid, pick) in &picks {
        let w = match font.width(cid) {
            Some(w) => w * 1000.0,
            None => match fonts.metrics(font, cid) {
                Ok(m) => m.advance,
                Err(r) => return refused(&r, id).map(Err),
            },
        };
        let aw = (w * upem / 1000.0).round().clamp(0.0, 65535.0) as u16;
        // The empty glyphs 1…PAD of the substitution draw nothing — as `draw == false` (T2).
        let slot = if !pick.draw || (1..=cjk::PAD).contains(&pick.gid) {
            if seen.codes.contains(&cid) {
                empty.push(cid);
            }
            Slot::Empty { aw }
        } else if pick.gid == 0 {
            Slot::Notdef
        } else {
            match u16::try_from(pick.gid) {
                Ok(gid) => Slot::Glyph { gid, aw },
                Err(_) => return Ok(Err(Reason::Subset("GID is greater than 65535".into()))),
            }
        };
        entries.push((cid, slot));
    }
    let had = font
        .value
        .dict()
        .is_some_and(|d| d.contains_key(b"ToUnicode"));
    let tounicode = if had {
        None
    } else {
        to_unicode(&fonts, font, library, source, seen, &picks)
    };
    Ok(Ok(Glyphs {
        entries,
        empty,
        tounicode,
    }))
}

/// The code spaces of the font's CMap, if all are two-byte: `ToUnicode` is written only with them —
/// its space is consistent with the font's encoding (ISO 32000-2 §9.10.3, 'shall'). `Identity-H/V`
/// — `<0000> <FFFF>`; a predefined one — by its text in `ifpdf-content` ([`predefined_two_byte`]);
/// mixed lengths and a CMap stream (`ifpdf-content` does not give out its spaces) — `None`,
/// `ToUnicode` is not written.
fn two_byte_spaces(kind: Option<&CMapKind>) -> Option<Vec<(u64, u64)>> {
    match kind {
        Some(CMapKind::IdentityH | CMapKind::IdentityV) => Some(vec![(0, 0xFFFF)]),
        Some(CMapKind::Predefined(name)) => {
            predefined_two_byte(std::str::from_utf8(name.as_bytes()).ok()?)
        }
        _ => None,
    }
}

/// The spaces of a predefined CMap `name` (with the base `usecmap`), if all are two bytes.
pub(crate) fn predefined_two_byte(name: &str) -> Option<Vec<(u64, u64)>> {
    let spaces = predefined_spaces(name, 0)?;
    (!spaces.is_empty() && spaces.iter().all(|(len, ..)| *len == 2))
        .then(|| spaces.into_iter().map(|(_, lo, hi)| (lo, hi)).collect())
}

/// The spaces (length, lower, upper) of a predefined CMap by its text; `None` — no text or it is
/// not parsed.
fn predefined_spaces(name: &str, depth: usize) -> Option<Vec<(usize, u64, u64)>> {
    if depth > 4 {
        return None;
    }
    let blob = ifpdf_content::cmap::blob().ok()?;
    let (_, at, len, _) = ifpdf_content::cmap::index().find(|e| e.0 == name)?;
    let text = String::from_utf8_lossy(blob.get(at..at.checked_add(len)?)?);
    let mut out = Vec::new();
    if let Some(i) = text.find("usecmap") {
        let slash = text[..i].rfind('/')?;
        out.extend(predefined_spaces(text[slash + 1..i].trim(), depth + 1)?);
    }
    let hex = |t: &str| -> Option<(usize, u64)> {
        let h = t.strip_prefix('<')?.strip_suffix('>')?;
        (h.len() % 2 == 0 && (2..=16).contains(&h.len()))
            .then(|| u64::from_str_radix(h, 16).ok().map(|v| (h.len() / 2, v)))?
    };
    let mut rest = &text[..];
    while let Some(b) = rest.find("begincodespacerange") {
        let after = &rest[b + "begincodespacerange".len()..];
        let e = after.find("endcodespacerange")?;
        let tokens: Vec<&str> = after[..e].split_whitespace().collect();
        for pair in tokens.chunks(2) {
            let (n, lo) = hex(pair.first()?)?;
            let (m, hi) = hex(pair.get(1)?)?;
            if n != m {
                return None;
            }
            out.push((n, lo, hi));
        }
        rest = &after[e..];
    }
    Some(out)
}

/// `ToUnicode` of the CIDs whose glyph the selector found through the CID list (T6), for all the
/// string codes of the CID: its text (`cidtable::text`) where that is one character, so that the
/// written file says what the source does; else the Unicode of the list that gave the glyph. Only
/// for a CMap with two-byte spaces ([`two_byte_spaces`]).
fn to_unicode(
    fonts: &Fonts<'_, '_>,
    font: &Arc<Font>,
    library: &Library,
    source: &Arc<[u8]>,
    seen: &Seen,
    picks: &BTreeMap<u32, Pick>,
) -> Option<Vec<u8>> {
    let spaces = two_byte_spaces(font.cmap.as_ref())?;
    let state = fonts.states.get(&key_of(font))?;
    let Some(Selector::CidSubst {
        lists: Some(lists), ..
    }) = state.selector.as_ref()
    else {
        return None;
    };
    let ordering = state.info.as_ref()?.cid.as_ref()?.ordering.as_deref()?;
    let mut face = Face::new(library, Arc::clone(source)).ok()?;
    let mut map: BTreeMap<u64, u32> = BTreeMap::new();
    let mut lens: BTreeSet<u8> = BTreeSet::new();
    for cid in &seen.codes {
        let Some(pick) = picks.get(cid).filter(|p| p.draw && p.gid != 0) else {
            continue;
        };
        let Some(list) = lists.get(*cid) else {
            continue;
        };
        let found = list
            .iter()
            .map(|&u| (u, face.char_index(u).unwrap_or(0)))
            .find(|(_, gid)| *gid != 0);
        let Some((u, _)) = found.filter(|(_, gid)| *gid == pick.gid) else {
            continue;
        };
        let mut text = cidtable::text(ordering, *cid).unwrap_or_default().chars();
        let u = match (text.next(), text.next()) {
            (Some(c), None) => u32::from(c),
            _ => u,
        };
        for (raw, len) in seen.raws_of(*cid) {
            lens.insert(len);
            map.insert(raw, u);
        }
    }
    match (lens.len(), lens.first()) {
        (1, Some(&len)) if !map.is_empty() => Some(super::dict::to_unicode_n(len, &spaces, &map)),
        _ => None,
    }
}
