//! Font facts of the content pass and the font rules of P3b.
//!
//! The pass (`content`) gathers, per font object, whether it is shown in a text render mode other
//! than 3, the set of codes shown and the first place; referenced fonts are the `Font` entries of
//! the used set (`Tf` names of every stream of the list, T53). The judges run after the pass, like
//! `color`.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use ifpdf_conform::{Cause, Place};
use ifpdf_content::{CMapKind, Font, FontKind, Glyph, Span};
use ifpdf_cos::{Body, Dict, ObjId, Object, Stream};
use ifpdf_model::{Category, filter::Work};

use super::content::{Halt, Key, Pass, Site, Skipped, Target};
use super::objects::text;
use super::{Ctx, Got, Stop};

mod cff;
pub(crate) mod cmap;
pub(crate) mod sfnt;

/// Type0 codes kept in a hash set up to this count; above it the two-byte codes move to a
/// 65 536-bit set (memory grows with the codes shown, not with the font objects).
///
const FEW: usize = 4096;

/// Words of the bit set of a simple font: 256 codes.
const BYTE_WORDS: usize = 4;

/// Words of the bit set of two-byte Type0 codes: 65 536 codes.
const WIDE_WORDS: usize = 1024;

/// Rule tails of P3b of part `number` (rows 11 CID, 28–33, 35 of `requirements.md`).
pub(crate) fn rules(number: u8) -> &'static [&'static str] {
    if number == 1 {
        &[
            "6.1.12-10",
            "6.3.2-1",
            "6.3.2-2",
            "6.3.2-3",
            "6.3.2-4",
            "6.3.2-5",
            "6.3.2-6",
            "6.3.2-7",
            "6.3.3.1-1",
            "6.3.3.2-1",
            "6.3.3.3-1",
            "6.3.3.3-2",
            "6.3.4-1",
            "6.3.4-2",
            "6.3.5-1",
            "6.3.5-2",
            "6.3.5-3",
            "6.3.6-1",
            "6.3.7-1",
            "6.3.7-2",
            "6.3.7-3",
        ]
    } else {
        &[
            "6.1.13-10",
            "6.2.11.2-1",
            "6.2.11.2-2",
            "6.2.11.2-3",
            "6.2.11.2-4",
            "6.2.11.2-5",
            "6.2.11.2-6",
            "6.2.11.2-7",
            "6.2.11.3.1-1",
            "6.2.11.3.2-1",
            "6.2.11.3.3-1",
            "6.2.11.3.3-2",
            "6.2.11.3.3-3",
            "6.2.11.4.1-1",
            "6.2.11.4.1-2",
            "6.2.11.4.1-3",
            "6.2.11.4.2-1",
            "6.2.11.4.2-2",
            "6.2.11.5-1",
            "6.2.11.6-1",
            "6.2.11.6-2",
            "6.2.11.6-3",
            "6.2.11.6-4",
            "6.2.11.8-1",
        ]
    }
}

/// Codes shown with one font: a bit set of 256 codes for a simple font; for Type0 a hash
/// set, switched to a 65 536-bit set above [`FEW`] codes (codes above `0xFFFF` stay in the
/// hash set). Insertion is O(1).
#[derive(Debug, Default)]
pub(crate) struct Codes {
    wide: bool,
    few: HashSet<u32>,
    bits: Option<Box<[u64]>>,
}

impl Codes {
    fn new(wide: bool) -> Self {
        Self {
            wide,
            ..Self::default()
        }
    }

    /// Add `code`; the change of [`Codes::bytes`] is returned.
    fn insert(&mut self, code: u32) -> isize {
        let before = self.bytes();
        if !self.wide {
            let bits = self
                .bits
                .get_or_insert_with(|| vec![0; BYTE_WORDS].into_boxed_slice());
            set(bits, code);
        } else if let (Some(bits), true) = (self.bits.as_mut(), code <= 0xFFFF) {
            set(bits, code);
        } else {
            self.few.insert(code);
            if self.bits.is_none() && self.few.len() > FEW {
                let mut bits = vec![0u64; WIDE_WORDS].into_boxed_slice();
                for &code in self.few.iter().filter(|&&code| code <= 0xFFFF) {
                    set(&mut bits, code);
                }
                self.few.retain(|&code| code > 0xFFFF);
                self.few.shrink_to_fit();
                self.bits = Some(bits);
            }
        }
        to_isize(self.bytes()) - to_isize(before)
    }

    /// Bytes held by the sets (K6 counter).
    pub(crate) fn bytes(&self) -> usize {
        self.bits.as_ref().map_or(0, |bits| bits.len() * 8)
            + self.few.capacity() * std::mem::size_of::<u32>()
    }

    /// The codes in ascending order.
    pub(crate) fn sorted(&self) -> Vec<u32> {
        let mut out: Vec<u32> = self
            .bits
            .iter()
            .flat_map(|bits| bits.iter().enumerate())
            .flat_map(|(index, &word)| {
                (0..64u32)
                    .filter(move |bit| word & (1 << bit) != 0)
                    .map(move |bit| (index as u32) * 64 + bit)
            })
            .collect();
        out.extend(self.few.iter().copied());
        out.sort_unstable();
        out.dedup();
        out
    }
}

/// Set the bit of `code`; a code past the set is not kept.
fn set(bits: &mut [u64], code: u32) {
    if let Some(word) = usize::try_from(code / 64)
        .ok()
        .and_then(|index| bits.get_mut(index))
    {
        *word |= 1 << (code % 64);
    }
}

fn to_isize(value: usize) -> isize {
    isize::try_from(value).unwrap_or(isize::MAX)
}

/// First show of a font: page, stream and operator span.
#[derive(Clone, Copy, Debug)]
pub(crate) struct First {
    pub page: usize,
    pub target: Target,
    pub span: Span,
}

/// How a batch of glyphs is shown.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Show {
    /// The text render mode.
    pub render: u8,
    /// The text is inside a marked-content sequence with an `/ActualText`.
    pub covered: bool,
    /// The glyphs go into [`Shown::count`]: not in the second census of a page, which meets the
    /// visible text again.
    pub counted: bool,
}

/// Shows of one font object in the pass.
#[derive(Debug)]
pub(crate) struct Shown {
    /// The font the interpreter built: its facts are asked of `ifpdf_font` by this `Arc`.
    pub font: Arc<Font>,
    /// Codes shown in a render mode other than 3 (embedding, glyph present, widths).
    pub drawn: Codes,
    /// Codes shown in render mode 3 (`.notdef` judges every mode, T103).
    pub hidden: Codes,
    /// Glyph shows of the font (every mode).
    pub count: u64,
    pub first: First,
    /// First show in a mode other than 3.
    pub first_drawn: Option<First>,
    /// A string shown in a mode other than 3 ended inside a two-byte code of an
    /// `Identity-*` CMap: the interpreter reports it as CID 0.
    pub cut: bool,
    /// Codes of the string with their byte length, every mode (levels A and U).
    pub raw: Option<Box<Raw>>,
    /// Those of them shown outside any `/ActualText` (level A).
    pub bare: Option<Box<Raw>>,
}

/// Codes of the strings by byte length 1 to 4: the `ToUnicode` CMap maps bytes, so
/// `<41>` and `<0041>` are two codes.
#[derive(Debug)]
pub(crate) struct Raw([Codes; 4]);

impl Raw {
    fn new() -> Box<Self> {
        Box::new(Self([
            Codes::new(false),
            Codes::new(true),
            Codes::new(true),
            Codes::new(true),
        ]))
    }

    fn insert(&mut self, raw: u64, len: u8) -> isize {
        let index = usize::from(len.clamp(1, 4) - 1);
        self.0.get_mut(index).map_or(0, |codes| {
            codes.insert(u32::try_from(raw).unwrap_or(u32::MAX))
        })
    }

    /// Codes and their lengths, by length, then code.
    pub(crate) fn pairs(&self) -> Vec<(u32, u8)> {
        (1u8..=4)
            .zip(&self.0)
            .flat_map(|(len, codes)| codes.sorted().into_iter().map(move |code| (code, len)))
            .collect()
    }
}

/// Font facts of the pass.
#[derive(Debug, Default)]
pub(crate) struct FontFacts {
    /// Shown fonts by key of the used set.
    pub shown: BTreeMap<Key, Shown>,
    /// Bytes of all code sets (K6 counter).
    pub code_bytes: usize,
    /// Keep [`Shown::raw`] (a level A or U part).
    pub keep_raw: bool,
    /// Keep [`Shown::bare`] (a level A part).
    pub keep_bare: bool,
}

impl FontFacts {
    /// A batch of glyphs shown with `font`; O(1) per glyph.
    pub(crate) fn show(&mut self, font: &Arc<Font>, glyphs: &[Glyph], first: First, how: Show) {
        // The font of a `Tf` whose name is not found is no font of the document.
        if glyphs.is_empty() || font.stands_in() {
            return;
        }
        let key = Key::of(&font.value);
        let wide = font.kind == FontKind::Type0;
        let shown = self.shown.entry(key).or_insert_with(|| Shown {
            font: font.clone(),
            drawn: Codes::new(wide),
            hidden: Codes::new(wide),
            count: 0,
            first,
            first_drawn: None,
            cut: false,
            raw: None,
            bare: None,
        });
        if how.counted {
            shown.count = shown
                .count
                .saturating_add(u64::try_from(glyphs.len()).unwrap_or(u64::MAX));
        }
        let mut change = 0isize;
        if self.keep_raw {
            let raw = shown.raw.get_or_insert_with(Raw::new);
            for glyph in glyphs {
                change += raw.insert(glyph.raw, glyph.len);
            }
        }
        if self.keep_bare && !how.covered {
            let bare = shown.bare.get_or_insert_with(Raw::new);
            for glyph in glyphs {
                change += bare.insert(glyph.raw, glyph.len);
            }
        }
        if how.render == 3 {
            for glyph in glyphs {
                change += shown.hidden.insert(glyph.code);
            }
        } else {
            shown.first_drawn.get_or_insert(first);
            let two_byte =
                wide && matches!(font.cmap, Some(CMapKind::IdentityH | CMapKind::IdentityV));
            for glyph in glyphs {
                change += shown.drawn.insert(glyph.code);
                shown.cut |= two_byte && glyph.len < 2;
            }
        }
        self.code_bytes = self.code_bytes.saturating_add_signed(change);
    }
}

/// Dictionary rules (6.2.11.2-1…-7; part 1 — 6.3.2-1…-7): tails of part `number`.
fn dictionary_rules(number: u8) -> [&'static str; 7] {
    if number == 1 {
        [
            "6.3.2-1", "6.3.2-2", "6.3.2-3", "6.3.2-4", "6.3.2-5", "6.3.2-6", "6.3.2-7",
        ]
    } else {
        [
            "6.2.11.2-1",
            "6.2.11.2-2",
            "6.2.11.2-3",
            "6.2.11.2-4",
            "6.2.11.2-5",
            "6.2.11.2-6",
            "6.2.11.2-7",
        ]
    }
}

/// Font subtypes of ISO 32000-1, 9.6 and 9.7 (Tables 111, 112, 117, 121).
const SUBTYPES: [&[u8]; 7] = [
    b"Type1",
    b"MMType1",
    b"TrueType",
    b"Type3",
    b"Type0",
    b"CIDFontType0",
    b"CIDFontType2",
];

/// Standard 14 fonts (ISO 32000-1, 9.6.2.2).
const STANDARD: [&[u8]; 14] = [
    b"Times-Roman",
    b"Times-Bold",
    b"Times-Italic",
    b"Times-BoldItalic",
    b"Helvetica",
    b"Helvetica-Bold",
    b"Helvetica-Oblique",
    b"Helvetica-BoldOblique",
    b"Courier",
    b"Courier-Bold",
    b"Courier-Oblique",
    b"Courier-BoldOblique",
    b"Symbol",
    b"ZapfDingbats",
];

/// CID and CMap rules (rows 11 CID and 29 of `requirements.md`) of part `number`: the
/// `CIDSystemInfo` agreement, `CIDToGIDMap`, CMaps embedded, `WMode`, CMaps referenced by
/// a CMap (parts 2/3 only) and the CID limit.
struct CidRules {
    system: &'static str,
    cid_to_gid: &'static str,
    embedded: &'static str,
    wmode: &'static str,
    reference: Option<&'static str>,
    limit: &'static str,
}

impl CidRules {
    fn of(number: u8) -> Self {
        if number == 1 {
            Self {
                system: "6.3.3.1-1",
                cid_to_gid: "6.3.3.2-1",
                embedded: "6.3.3.3-1",
                wmode: "6.3.3.3-2",
                reference: None,
                limit: "6.1.12-10",
            }
        } else {
            Self {
                system: "6.2.11.3.1-1",
                cid_to_gid: "6.2.11.3.2-1",
                embedded: "6.2.11.3.3-1",
                wmode: "6.2.11.3.3-2",
                reference: Some("6.2.11.3.3-3"),
                limit: "6.1.13-10",
            }
        }
    }

    fn all(&self) -> Vec<&'static str> {
        let mut all = vec![
            self.system,
            self.cid_to_gid,
            self.embedded,
            self.wmode,
            self.limit,
        ];
        all.extend(self.reference);
        all
    }
}

/// The text of the finding of a font shown without a program, after its name.
pub(crate) const NO_PROGRAM: &str = "shown, its program is not embedded";

/// The TrueType encoding rules of part `number`.
pub(crate) fn encoding_rules(number: u8) -> Vec<&'static str> {
    TrueTypeRules::of(number).all()
}

/// Decoding budget of one CMap stream (its own call budget, as the ICC header).
pub(crate) const CMAP_BUDGET: usize = 1 << 22;

/// Facts of embedded CMaps read once per object; `None` — not read (its rules were made
/// `unchecked` at the first read).
#[derive(Default)]
struct CMaps {
    embedded: HashMap<ObjId, Option<Arc<Embedded>>>,
    /// Facts of the predefined CMaps by their names.
    predefined: HashMap<Vec<u8>, Arc<cmap::Facts>>,
}

/// An embedded CMap and the names it uses that the rules find fault with: `/UseCMap` of the
/// dictionary comes before `usecmap` of the program.
struct Embedded {
    facts: cmap::Facts,
    /// The first name of a CMap neither predefined nor embedded.
    foreign: Option<Vec<u8>>,
    /// The first name outside Table 118 of ISO 32000-1, that of an embedded `/UseCMap` included.
    outside: Option<Vec<u8>>,
}

fn wanted(cx: &Ctx<'_>, tails: &[&'static str]) -> bool {
    tails
        .iter()
        .any(|tail| cx.id(tail).is_some_and(|id| cx.out.wants(id)))
}

/// The rules `rules` are `unchecked` where the pass did not read a page to its end: what it saw there
/// proves nothing about the rest.
pub(crate) fn unread(cx: &mut Ctx<'_>, pass: &Pass, rules: &[&'static str]) {
    let mut skipped = Skipped::default();
    for (page, reason, cause) in &pass.cut {
        for rule in rules {
            skipped.add(rule, || format!("{reason} (page {page})"), *cause);
        }
    }
    for (target, lexis) in &pass.lexis {
        let (reason, cause) = match &lexis.halt {
            None => continue,
            Some(Halt::Unpack(stop) | Halt::Failed(stop)) => (stop.reason.clone(), stop.cause),
            Some(Halt::Budget) => (
                "lexis of content streams: over the step cap".to_owned(),
                Cause::Engine,
            ),
            Some(Halt::Broken) => (
                format!(
                    "content stream {}: truncated token or operand",
                    super::content::describe(*target)
                ),
                Cause::File,
            ),
        };
        for rule in rules {
            skipped.add(rule, || reason.clone(), cause);
        }
    }
    skipped.emit(cx);
}

/// The limits of the fonts of one check: its programs share what is left of the decompression budget of
/// the check, one program has [`PROGRAM_BUDGET`] at most.
pub(crate) fn program_limits(cx: &Ctx<'_>) -> ifpdf_font::Limits {
    let mut limits = ifpdf_font::Limits {
        programs: u64::try_from(cx.work.left()).unwrap_or(u64::MAX),
        ..ifpdf_font::Limits::default()
    };
    limits.freetype.program_bytes = limits.freetype.program_bytes.min(PROGRAM_BUDGET);
    limits
}

/// Charge the decompression budget of the check for the programs `fonts` decoded since `paid`, after
/// each font: the judges spend the same budget in the same loop. `false` — it ran out, and `rules` are
/// `unchecked`.
pub(crate) fn pay(
    cx: &mut Ctx<'_>,
    fonts: &Option<ifpdf_font::Fonts<'_, '_>>,
    paid: &mut u64,
    rules: &[&str],
) -> bool {
    let spent = fonts.as_ref().map_or(0, |fonts| fonts.spent().programs);
    let cost = usize::try_from(spent - *paid).unwrap_or(usize::MAX);
    *paid = spent;
    match cx.work.left().checked_sub(cost) {
        Some(_) if cost == 0 => true,
        Some(left) if left > 0 => {
            cx.work = Work::new(left);
            true
        }
        _ => {
            cx.work = Work::new(0);
            for rule in rules {
                let reason = "fonts: the decompression budget of the check ran out";
                cx.unchecked(rule, reason, Cause::Engine);
            }
            false
        }
    }
}

/// Font judges after the pass; the number of program streams decoded is returned
/// (K6 counter).
pub(crate) fn run(cx: &mut Ctx<'_>, pass: &Pass) -> u64 {
    let mut rules = dictionary_rules(cx.number).to_vec();
    rules.extend(CidRules::of(cx.number).all());
    rules.extend(TrueTypeRules::of(cx.number).all());
    let sets = SetRules::of(cx.number);
    rules.extend([sets.char_set, sets.cid_set]);
    rules.extend(GlyphRules::of(cx.number).all());
    unread(cx, pass, &rules);
    if !pass
        .used
        .keys()
        .any(|(category, _)| *category == Category::Font)
    {
        return 0;
    }
    // One `ifpdf_font::Fonts` per check.
    let limits = program_limits(cx);
    let library = ifpdf_font::Library::new(&limits.freetype);
    let mut fonts = match &library {
        Ok(library) => ifpdf_font::Fonts::new(cx.doc, library, &limits).ok(),
        Err(_) => None,
    };
    let mut programs = Programs::default();
    referenced(cx, pass, &mut fonts, &mut programs);
    shown(cx, pass, &mut fonts, &mut programs);
    // The last font; the rules are judged.
    pay(cx, &fonts, &mut programs.paid, &[]);
    programs.reads
}

/// Judges of every referenced font of the used set (T103): dictionary, CID and CMap.
fn referenced(
    cx: &mut Ctx<'_>,
    pass: &Pass,
    fonts: &mut Option<ifpdf_font::Fonts<'_, '_>>,
    programs: &mut Programs,
) {
    let rules = dictionary_rules(cx.number);
    let cid = CidRules::of(cx.number);
    let sets = SetRules::of(cx.number);
    let encodings = TrueTypeRules::of(cx.number);
    let dictionaries = wanted(cx, &rules);
    let composites = wanted(cx, &cid.all());
    let subsets = wanted(cx, &[sets.char_set, sets.cid_set]);
    let truetypes = wanted(cx, &encodings.all());
    if !dictionaries && !composites && !subsets && !truetypes {
        return;
    }
    let mut all = rules.to_vec();
    all.extend(cid.all());
    let mut cmaps = CMaps::default();
    for ((category, key), used) in &pass.used {
        if *category != Category::Font {
            continue;
        }
        if !pay(cx, fonts, &mut programs.paid, &all) {
            return;
        }
        if !cx.spend(1) {
            cx.exhausted(&all, "fonts");
            return;
        }
        let Some(dict) = used.value.dict() else {
            continue;
        };
        let site = Site::of(key, Some(used.page));
        if dictionaries {
            dictionary(cx, dict, &site, &rules);
        }
        // A Type0 font: its descendant CIDFont too.
        let descendant = cx
            .value(dict, b"DescendantFonts", &all)
            .and_then(|got| got.array().and_then(|items| items.first().cloned()));
        let mut child = None;
        if let Some(object) = descendant
            && let Some((id, got)) = cx.open(&object, &all)
            && let Some(found) = got.dict()
        {
            let found = found.clone();
            let site = site.numbered(id);
            if dictionaries {
                dictionary(cx, &found, &site, &rules);
            }
            child = Some(found);
        }
        let type0 = cx
            .value(dict, b"Subtype", &all)
            .is_some_and(|got| got.name() == Some(b"Type0".as_slice()));
        if composites && type0 {
            let rendered = pass
                .fonts
                .shown
                .get(key)
                .is_some_and(|shown| shown.first_drawn.is_some());
            composite(cx, dict, child.as_ref(), &site, &cid, &mut cmaps, rendered);
        }
        if truetypes {
            truetype(cx, dict, &site, &encodings, programs);
        }
        if subsets {
            let shown = pass.fonts.shown.get(key);
            match (&child, type0) {
                (Some(child), true) => cid_set(cx, child, &site, &sets, programs),
                (_, false) => char_set(cx, dict, shown, fonts, &site, &sets),
                _ => {}
            }
        }
    }
}

/// TrueType encoding rules of part `number` (row 33 of `requirements.md`): parts 2/3 —
/// non-symbolic `cmap`, non-symbolic `/Encoding`, symbolic without `/Encoding`, symbolic
/// `cmap`; part 1 has no rule of the non-symbolic `cmap`.
struct TrueTypeRules {
    plain_cmap: Option<&'static str>,
    plain_encoding: &'static str,
    symbol_encoding: &'static str,
    symbol_cmap: &'static str,
}

impl TrueTypeRules {
    fn of(number: u8) -> Self {
        if number == 1 {
            Self {
                plain_cmap: None,
                plain_encoding: "6.3.7-1",
                symbol_encoding: "6.3.7-2",
                symbol_cmap: "6.3.7-3",
            }
        } else {
            Self {
                plain_cmap: Some("6.2.11.6-1"),
                plain_encoding: "6.2.11.6-2",
                symbol_encoding: "6.2.11.6-3",
                symbol_cmap: "6.2.11.6-4",
            }
        }
    }

    fn all(&self) -> Vec<&'static str> {
        let mut all = vec![self.plain_encoding, self.symbol_encoding, self.symbol_cmap];
        all.extend(self.plain_cmap);
        all
    }
}

/// Names of the Adobe Glyph List (`crates/ifpdf-pdfa/data/glyphlist.txt`, lines
/// `name;code`).
fn agl() -> &'static HashSet<&'static str> {
    static NAMES: std::sync::OnceLock<HashSet<&'static str>> = std::sync::OnceLock::new();
    NAMES.get_or_init(|| {
        include_str!("../../data/glyphlist.txt")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| line.split(';').next())
            .filter(|name| !name.is_empty())
            .collect()
    })
}

/// TrueType encodings and `cmap` (ISO 19005-2, 6.2.11.6; part 1 — ISO 19005-1, 6.3.7) on
/// a referenced TrueType font (T103). Symbolic — bit 3 of the descriptor `/Flags`
/// (ISO 32000-1, 9.8.2, Table 123).
fn truetype(
    cx: &mut Ctx<'_>,
    dict: &Dict,
    site: &Site<'_>,
    rules: &TrueTypeRules,
    programs: &mut Programs,
) {
    let all = rules.all();
    let what = site;
    let truetype = cx
        .value(dict, b"Subtype", &all)
        .is_some_and(|got| got.name() == Some(b"TrueType".as_slice()));
    if !truetype {
        return;
    }
    let descriptor = cx
        .value(dict, b"FontDescriptor", &all)
        .and_then(|got| got.dict().cloned());
    let flags = descriptor
        .as_ref()
        .and_then(|descriptor| {
            cx.value(descriptor, b"Flags", &all)
                .and_then(|got| got.int())
        })
        .unwrap_or(0);
    let symbolic = flags & 4 != 0;
    let cmaps = match descriptor
        .as_ref()
        .and_then(|descriptor| descriptor.get(b"FontFile2").cloned())
    {
        Some(object) => {
            sfnt_of(cx, &object, programs, &all).map(|facts| facts.cmaps.unwrap_or_default())
        }
        None => None,
    };
    let encoding = cx.value(dict, b"Encoding", &all);
    if symbolic {
        if encoding.is_some() {
            cx.fail(
                rules.symbol_encoding,
                site.place(),
                format!("{what}: symbolic TrueType with /Encoding"),
            );
        }
        if let Some(cmaps) = &cmaps {
            let one = cmaps.len() == 1;
            // Parts 2/3 also accept a (3,0) subtable among several.
            if !one && (cx.number == 1 || !cmaps.contains(&(3, 0))) {
                cx.fail(
                    rules.symbol_cmap,
                    site.place(),
                    format!(
                        "{what}: symbolic TrueType whose cmap holds {} subtables",
                        cmaps.len()
                    ),
                );
            }
        }
        return;
    }
    if let (Some(rule), Some(cmaps)) = (rules.plain_cmap, &cmaps)
        && !cmaps.iter().any(|subtable| *subtable != (3, 0))
    {
        cx.fail(
            rule,
            site.place(),
            format!("{what}: non-symbolic TrueType without a non-symbolic cmap subtable"),
        );
    }
    let standard =
        |name: Option<&[u8]>| matches!(name, Some(b"MacRomanEncoding" | b"WinAnsiEncoding"));
    let named = encoding
        .as_ref()
        .and_then(|got| got.name().map(<[u8]>::to_vec));
    let table = encoding.as_ref().and_then(|got| got.dict().cloned());
    let ok = if named.is_some() {
        standard(named.as_deref())
    } else if let (Some(table), false) = (&table, cx.number == 1) {
        let base = cx
            .value(table, b"BaseEncoding", &all)
            .and_then(|got| got.name().map(<[u8]>::to_vec));
        let differences = cx
            .value(table, b"Differences", &all)
            .and_then(|got| got.array().map(<[Object]>::to_vec))
            .unwrap_or_default();
        let unicode = cmaps.as_ref().is_some_and(|cmaps| cmaps.contains(&(3, 1)));
        let mut names_ok = true;
        for item in &differences {
            if !cx.spend(1) {
                cx.exhausted(&[rules.plain_encoding], "fonts: /Differences");
                return;
            }
            if let Some(name) = cx.name_of(Some(item), &[rules.plain_encoding]) {
                names_ok &= std::str::from_utf8(&name).is_ok_and(|name| agl().contains(name));
            }
        }
        standard(base.as_deref()) && (differences.is_empty() || (names_ok && unicode))
    } else {
        false
    };
    if !ok {
        cx.fail(
            rules.plain_encoding,
            site.place(),
            format!(
                "{what}: non-symbolic TrueType without MacRomanEncoding or WinAnsiEncoding, \
                 or with /Differences outside the Adobe Glyph List or without a (3,1) cmap"
            ),
        );
    }
}

/// `CharSet` and `CIDSet` rules of part `number` (row 31 of `requirements.md`).
struct SetRules {
    char_set: &'static str,
    cid_set: &'static str,
}

impl SetRules {
    fn of(number: u8) -> Self {
        if number == 1 {
            Self {
                char_set: "6.3.5-2",
                cid_set: "6.3.5-3",
            }
        } else {
            Self {
                char_set: "6.2.11.4.2-1",
                cid_set: "6.2.11.4.2-2",
            }
        }
    }
}

/// A subset font name: six capital letters and `+` (ISO 32000-1, 9.6.4).
fn subset_name(name: &[u8]) -> bool {
    name.get(..6)
        .is_some_and(|tag| tag.iter().all(u8::is_ascii_uppercase))
        && name.get(6) == Some(&b'+')
}

/// Whether the set key must be checked: part 1 — on subsets, where it must be present
/// (ISO 19005-1, 6.3.5); parts 2/3 — wherever it is present (ISO 19005-2, 6.2.11.4.2;
/// T103). `Some(true)`: judge it, `Some(false)`: it is missing where required.
fn set_needed(cx: &Ctx<'_>, base: Option<&[u8]>, present: bool) -> Option<bool> {
    let subset = base.is_some_and(subset_name);
    match (cx.number == 1, subset, present) {
        (true, false, _) | (false, _, false) => None,
        (true, true, false) => Some(false),
        _ => Some(true),
    }
}

/// `CharSet` of an embedded Type 1 font (Type1C too): it lists every glyph name of the
/// program but `.notdef` (ISO 19005-2, 6.2.11.4.2; part 1 — 6.3.5). Glyph names come
/// from `ifpdf_font` for a shown font; a font only selected is `unchecked` (`Engine`).
fn char_set(
    cx: &mut Ctx<'_>,
    dict: &Dict,
    shown: Option<&Shown>,
    fonts: &mut Option<ifpdf_font::Fonts<'_, '_>>,
    site: &Site<'_>,
    rules: &SetRules,
) {
    let rule = rules.char_set;
    let what = site;
    let subtype = cx
        .value(dict, b"Subtype", &[rule])
        .and_then(|got| got.name().map(<[u8]>::to_vec));
    if !matches!(subtype.as_deref(), Some(b"Type1" | b"MMType1")) {
        return;
    }
    if program_of(cx, dict, &[rule]).is_none() {
        return;
    }
    let base = cx
        .value(dict, b"BaseFont", &[rule])
        .and_then(|got| got.name().map(<[u8]>::to_vec));
    let listed = cx
        .value(dict, b"FontDescriptor", &[rule])
        .and_then(|got| got.dict().cloned())
        .and_then(|descriptor| {
            cx.value(&descriptor, b"CharSet", &[rule])
                .and_then(|got| got.string().map(<[u8]>::to_vec))
        });
    match set_needed(cx, base.as_deref(), listed.is_some()) {
        None => return,
        Some(false) => {
            cx.fail(
                rule,
                site.place(),
                format!("{what}: a subset without /CharSet"),
            );
            return;
        }
        Some(true) => {}
    }
    let listed = listed.unwrap_or_default();
    let names: HashSet<&[u8]> = listed
        .split(|byte| *byte == b'/' || byte.is_ascii_whitespace())
        .filter(|name| !name.is_empty())
        .collect();
    let (Some(shown), Some(fonts)) = (shown, fonts.as_mut()) else {
        cx.unchecked(
            rule,
            format!("{what}: glyph names are read through a shown font"),
            Cause::Engine,
        );
        return;
    };
    if let Err(refusal) = readable(fonts, &shown.font) {
        cx.unchecked(rule, format!("{what}: {refusal}"), Cause::Engine);
        return;
    }
    let mut missing = 0u64;
    let mut first: Option<String> = None;
    for gid in 0..=u32::from(u16::MAX) {
        if !cx.spend(1) {
            cx.exhausted(&[rule], "fonts: glyph names");
            return;
        }
        let Some(name) = fonts.glyph_name(&shown.font, gid) else {
            if gid == 0 {
                cx.unchecked(
                    rule,
                    format!("{what}: the program gives no glyph names"),
                    Cause::Engine,
                );
                return;
            }
            break;
        };
        if name != ".notdef" && !names.contains(name.as_bytes()) {
            missing += 1;
            first.get_or_insert(name);
        }
    }
    if let Some(first) = first {
        cx.fail(
            rule,
            site.place(),
            format!(
                "{what}: /CharSet lacks {missing} glyph name(s) of the program, /{first} first"
            ),
        );
    }
}

/// The program of a shown font as the rules read it (`Fonts::program`). An embedded program of a
/// measured broken shape that `ifpdf_font` reads as not embedded, drawing the substitute as gs
/// does (`Program::unread`), is refused as before that rule: the glyphs, names and widths
/// `ifpdf_font` gives for it are the substitute's, not those of the file.
pub(crate) fn readable(
    fonts: &mut ifpdf_font::Fonts<'_, '_>,
    font: &Arc<Font>,
) -> Result<ifpdf_font::Program, ifpdf_font::Refusal> {
    let program = fonts.program(font)?;
    match program.unread {
        Some(why) => Err(ifpdf_font::Refusal::Broken(why)),
        None => Ok(program),
    }
}

/// Decoding budget of a `CIDSet` or `CIDToGIDMap` stream: 65 536 CIDs.
const MAP_BUDGET: usize = 1 << 17;

/// `CIDSet` of an embedded CIDFont: it identifies every CID of the program but 0
/// (ISO 19005-2, 6.2.11.4.2; part 1 — 6.3.5). CIDs: CIDFontType2 — CIDs whose
/// `CIDToGIDMap` glyph is below `maxp` `numGlyphs`; CID CFF — `ifpdf_font::probe::cids`.
fn cid_set(
    cx: &mut Ctx<'_>,
    cidfont: &Dict,
    site: &Site<'_>,
    rules: &SetRules,
    programs: &mut Programs,
) {
    let rule = rules.cid_set;
    let what = site;
    let Some((key, object)) = program_of(cx, cidfont, &[rule]) else {
        return;
    };
    let base = cx
        .value(cidfont, b"BaseFont", &[rule])
        .and_then(|got| got.name().map(<[u8]>::to_vec));
    let set = cx
        .value(cidfont, b"FontDescriptor", &[rule])
        .and_then(|got| got.dict().cloned())
        .and_then(|descriptor| descriptor.get(b"CIDSet").cloned());
    match set_needed(cx, base.as_deref(), set.is_some()) {
        None => return,
        Some(false) => {
            cx.fail(
                rule,
                site.place(),
                format!("{what}: a subset without /CIDSet"),
            );
            return;
        }
        Some(true) => {}
    }
    let Some(bits) = set.and_then(|set| stream_bytes(cx, &set, MAP_BUDGET, rule)) else {
        return;
    };
    let cids: Vec<u32> = if key == b"FontFile2".as_slice() {
        let Some(glyphs) = sfnt_of(cx, &object, programs, &[rule]).and_then(|facts| facts.glyphs)
        else {
            return;
        };
        let map = cx.value(cidfont, b"CIDToGIDMap", &[rule]);
        let stream = map.as_ref().is_some_and(|got| got.stream().is_some());
        if stream {
            let Some(map) = cidfont
                .get(b"CIDToGIDMap")
                .cloned()
                .and_then(|map| stream_bytes(cx, &map, MAP_BUDGET, rule))
            else {
                return;
            };
            let (pairs, _) = map.as_chunks::<2>();
            pairs
                .iter()
                .enumerate()
                .filter(|(_, pair)| {
                    let gid = u16::from_be_bytes(**pair);
                    gid != 0 && gid < glyphs
                })
                .filter_map(|(cid, _)| u32::try_from(cid).ok())
                .filter(|cid| *cid != 0)
                .collect()
        } else {
            (1..u32::from(glyphs)).collect()
        }
    } else {
        let Some(cids) = cff_cids(cx, &object, programs, rule) else {
            return;
        };
        cids
    };
    let mut missing = 0u64;
    let mut first = None;
    for cid in cids {
        if !cx.spend(1) {
            cx.exhausted(&[rule], "fonts: CIDs");
            return;
        }
        let byte = usize::try_from(cid / 8).ok().and_then(|at| bits.get(at));
        if !byte.is_some_and(|byte| byte & (0x80 >> (cid % 8)) != 0) {
            missing += 1;
            first.get_or_insert(cid);
        }
    }
    if let Some(first) = first {
        cx.fail(
            rule,
            site.place(),
            format!("{what}: /CIDSet lacks {missing} CID(s) of the program, CID {first} first"),
        );
    }
}

/// Decoded bytes of the stream `object` under the call budget `cap`; failure —
/// `unchecked` of `rule`.
fn stream_bytes(cx: &mut Ctx<'_>, object: &Object, cap: usize, rule: &str) -> Option<Vec<u8>> {
    let (id, got) = cx.open(object, &[rule])?;
    let stream = got.stream()?.clone();
    match cx.unpack(id?, &stream, cap) {
        Ok(bytes) => Some(bytes),
        Err(stop) => {
            cx.unchecked(rule, stop.reason, stop.cause);
            None
        }
    }
}

/// A CID-keyed CFF program decoded once per object: its CIDs (`ifpdf_font::probe::cids`,
/// in ascending order) and whether it is CID-keyed.
struct Cff {
    cids: Vec<u32>,
    cid: bool,
}

/// Outcome of a CFF program read, kept so that every rule asking again learns a failure.
#[derive(Clone)]
enum CffRead {
    /// No stream behind the reference.
    Absent,
    Failed(String, Cause),
    Read(Arc<Cff>),
}

/// The CFF program `id` (`FontFile3`), decoded once per object under its own call budget;
/// a failure makes `rule` `unchecked` at every call.
fn cff_of(cx: &mut Ctx<'_>, id: ObjId, programs: &mut Programs, rule: &str) -> Option<Arc<Cff>> {
    let read = if let Some(known) = programs.cff.get(&id) {
        known.clone()
    } else {
        programs.reads += 1;
        let read = match cx.doc.get(id) {
            Ok(Some(parsed)) => match &parsed.body {
                Body::Stream(stream) => match cx.unpack(id, stream, PROGRAM_BUDGET) {
                    Ok(data) => {
                        if cx.spend(1) {
                            let mut cids = ifpdf_font::probe::cids(&data);
                            cids.sort_unstable();
                            let cid = cff::cid_keyed(&data);
                            CffRead::Read(Arc::new(Cff { cids, cid }))
                        } else {
                            CffRead::Failed(
                                format!(
                                    "font program {} {}: over the step ceiling",
                                    id.num, id.r#gen
                                ),
                                Cause::Engine,
                            )
                        }
                    }
                    Err(stop) => CffRead::Failed(stop.reason, stop.cause),
                },
                Body::Object(_) => CffRead::Absent,
            },
            Ok(None) => CffRead::Absent,
            Err(error) => CffRead::Failed(
                format!(
                    "object {} {}: {} ({error})",
                    id.num,
                    id.r#gen,
                    error.kind.code()
                ),
                Cause::File,
            ),
        };
        programs.cff.insert(id, read.clone());
        read
    };
    match read {
        CffRead::Read(cff) => Some(cff),
        CffRead::Failed(reason, cause) => {
            cx.unchecked(rule, reason, cause);
            None
        }
        CffRead::Absent => None,
    }
}

/// CIDs of a CID-keyed CFF program (`FontFile3`). No CID besides 0 is read as a program
/// `ifpdf_font` cannot read (a broken charset gives none): `rule` is `unchecked`
/// (`Engine`).
fn cff_cids(
    cx: &mut Ctx<'_>,
    object: &Object,
    programs: &mut Programs,
    rule: &str,
) -> Option<Vec<u32>> {
    let Object::Ref(id) = object else {
        return None;
    };
    let cff = cff_of(cx, *id, programs, rule)?;
    if cff.cids.is_empty() {
        cx.unchecked(
            rule,
            format!(
                "font program {} {}: the charset gives no CID",
                id.num, id.r#gen
            ),
            Cause::Engine,
        );
        return None;
    }
    Some(cff.cids.clone())
}

/// Glyph names of `/Differences` of a simple font's encoding dictionary, code → name
/// (ISO 32000-1, 9.6.6.1, Table 114; a later entry for a code wins).
#[derive(Default)]
struct Differences {
    names: HashMap<u32, Box<[u8]>>,
}

/// `/Differences` of the font `dict`, parsed once per `ObjId` of the encoding dictionary
/// (else of the array), borrowed from the read values and charged before its pass
/// (`Ctx::charge`). `None` — the step budget ran out (`rules` are exhausted).
fn differences(
    cx: &mut Ctx<'_>,
    cache: &mut HashMap<ObjId, Arc<Differences>>,
    dict: &Dict,
    rules: &[&str],
) -> Option<Arc<Differences>> {
    let Some(encoding) = cx.value(dict, b"Encoding", rules) else {
        return Some(Arc::default());
    };
    let Some(table) = encoding.dict() else {
        return Some(Arc::default());
    };
    let id = match (dict.get(b"Encoding"), table.get(b"Differences")) {
        (Some(Object::Ref(id)), _) | (_, Some(Object::Ref(id))) => Some(*id),
        _ => None,
    };
    if let Some(known) = id.and_then(|id| cache.get(&id)) {
        return Some(Arc::clone(known));
    }
    if !cx.charge(&encoding, rules, "fonts: /Encoding") {
        return None;
    }
    let mut parsed = Differences::default();
    if let Some(array) = cx.value(table, b"Differences", rules) {
        if !cx.charge(&array, rules, "fonts: /Differences") {
            return None;
        }
        let mut at: Option<u32> = None;
        for item in array.array().unwrap_or_default() {
            if !cx.spend(1) {
                cx.exhausted(rules, "fonts: /Differences");
                return None;
            }
            let Some(item) = cx.read(item, rules) else {
                continue;
            };
            if let Some(number) = item.int() {
                at = u32::try_from(number).ok();
            } else if let (Some(name), Some(code)) = (item.name(), at) {
                parsed.names.insert(code, name.into());
                at = code.checked_add(1);
            }
        }
    }
    let parsed = Arc::new(parsed);
    if let Some(id) = id {
        cache.insert(id, Arc::clone(&parsed));
    }
    Some(parsed)
}

/// `Registry`, `Ordering`, `Supplement` of a `CIDSystemInfo` dictionary.
#[derive(Default)]
struct System {
    registry: Option<Vec<u8>>,
    ordering: Option<Vec<u8>>,
    supplement: Option<i64>,
}

impl System {
    fn of(cx: &mut Ctx<'_>, dict: &Dict, rules: &[&str]) -> Self {
        let Some(info) = cx
            .value(dict, b"CIDSystemInfo", rules)
            .and_then(|got| got.dict().cloned())
        else {
            return Self::default();
        };
        let mut text = |key: &[u8]| {
            cx.value(&info, key, rules)
                .and_then(|got| got.string().map(<[u8]>::to_vec))
        };
        let registry = text(b"Registry");
        let ordering = text(b"Ordering");
        let supplement = cx
            .value(&info, b"Supplement", rules)
            .and_then(|got| got.int());
        Self {
            registry,
            ordering,
            supplement,
        }
    }

    fn from_facts(facts: &cmap::Facts) -> Self {
        Self {
            registry: facts.registry.clone(),
            ordering: facts.ordering.clone(),
            supplement: facts.supplement,
        }
    }

    /// ISO 19005-2, 6.2.11.3.1: equal `Registry` and `Ordering`, the `Supplement` of the
    /// CIDFont not less than that of the CMap; part 1 (ISO 19005-1, 6.3.3.1) — `Registry`
    /// and `Ordering` only.
    fn agrees(&self, cmap: &Self, number: u8) -> bool {
        let same = |a: &Option<Vec<u8>>, b: &Option<Vec<u8>>| a.is_some() && a == b;
        same(&self.registry, &cmap.registry)
            && same(&self.ordering, &cmap.ordering)
            && (number == 1
                || matches!((self.supplement, cmap.supplement), (Some(font), Some(cmap)) if font >= cmap))
    }
}

/// A CMap name that needs no embedding: part 1 — `Identity-H`, `Identity-V` (ISO 19005-1,
/// 6.3.3.3); parts 2/3 — Table 118 of ISO 32000-1 (ISO 19005-2, 6.2.11.3.3).
fn predefined(name: &[u8], number: u8) -> bool {
    cmap::identity(name) || (number != 1 && cmap::TABLE_118.contains(&name))
}

/// The embedded CMap `id`, read once. The number of its entries and names is paid for.
fn embedded_cmap(
    cx: &mut Ctx<'_>,
    id: ObjId,
    stream: &Stream,
    cmaps: &mut CMaps,
    rules: &[&'static str],
) -> Option<Arc<Embedded>> {
    if let Some(known) = cmaps.embedded.get(&id) {
        return known.clone();
    }
    // `/UseCMap` of the dictionary: a name or an embedded stream.
    let mut own: Option<(Vec<u8>, bool)> = None;
    if let Some(got) = cx.value(&stream.dict, b"UseCMap", rules) {
        if let Some(name) = got.name() {
            own = Some((name.to_vec(), false));
        } else if let Some(base) = got.stream() {
            let name = cx.name_of(base.dict.get(b"CMapName"), rules);
            own = Some((name.unwrap_or_default(), true));
        }
    }
    let read = cx.unpack(id, stream, CMAP_BUDGET).and_then(|data| {
        let facts = cmap::read(&data);
        let names = u64::try_from(facts.usecmap.len()).unwrap_or(u64::MAX);
        if cx.spend(facts.entries.saturating_add(names)) {
            Ok(facts)
        } else {
            Err(Stop {
                reason: format!("CMap {} {}: over the step ceiling", id.num, id.r#gen),
                cause: Cause::Engine,
            })
        }
    });
    let read = match read {
        Ok(facts) => Some(Arc::new(Embedded::of(facts, own, cx.number))),
        Err(stop) => {
            for rule in rules {
                cx.unchecked(rule, stop.reason.clone(), stop.cause);
            }
            None
        }
    };
    cmaps.embedded.insert(id, read.clone());
    read
}

impl Embedded {
    /// `own` is the name in `/UseCMap` and whether that CMap is embedded.
    fn of(facts: cmap::Facts, own: Option<(Vec<u8>, bool)>, number: u8) -> Self {
        let (mut foreign, mut outside) = (None, None);
        let program = facts.usecmap.iter().filter(|name| {
            // The same CMap as in the dictionary.
            own.as_ref().is_none_or(|(known, _)| known != *name)
        });
        let program = program.map(|name| (name, false));
        for (name, embedded) in own.iter().map(|(name, held)| (name, *held)).chain(program) {
            if foreign.is_some() && outside.is_some() {
                break;
            }
            crate::tally::add("usecmap", 1);
            if foreign.is_none() && !embedded && !predefined(name, number) {
                foreign = Some(name.clone());
            }
            let listed = cmap::identity(name) || cmap::TABLE_118.contains(&name.as_slice());
            if outside.is_none() && !listed {
                outside = Some(name.clone());
            }
        }
        Self {
            facts,
            foreign,
            outside,
        }
    }
}

/// CID and CMap rules on a Type0 font `font` with its CIDFont `cidfont` (ISO 19005-2,
/// 6.2.11.3 and 6.1.13; part 1 — ISO 19005-1, 6.3.3 and 6.1.12).
fn composite(
    cx: &mut Ctx<'_>,
    font: &Dict,
    cidfont: Option<&Dict>,
    site: &Site<'_>,
    rules: &CidRules,
    cmaps: &mut CMaps,
    rendered: bool,
) {
    let all = rules.all();
    let what = site;
    let number = cx.number;
    if let Some(cidfont) = cidfont {
        let subtype = cx
            .value(cidfont, b"Subtype", &all)
            .and_then(|got| got.name().map(<[u8]>::to_vec));
        if subtype.as_deref() == Some(b"CIDFontType2".as_slice()) {
            let map = cx.value(cidfont, b"CIDToGIDMap", &all);
            let valid = map.as_ref().is_some_and(|got| {
                got.stream().is_some() || got.name() == Some(b"Identity".as_slice())
            });
            // Embedded CIDFonts only (ISO 19005-2, 6.2.11.3.2); part 1 — embedded and
            // used for rendering, i.e. shown in a mode other than 3 (ISO 19005-1, 6.3.3.2
            // as replaced by Cor.2:2011: "embedded Type 2 CIDFonts that are used for
            // rendering").
            let embedded = cx
                .value(cidfont, b"FontDescriptor", &all)
                .and_then(|got| got.dict().cloned())
                .is_some_and(|descriptor| font_file(cx, &descriptor).is_some());
            if !valid && embedded && (number != 1 || rendered) {
                cx.fail(
                    rules.cid_to_gid,
                    site.place(),
                    format!("{what}: Type 2 CIDFont without a stream or /Identity in /CIDToGIDMap"),
                );
            }
        }
    }
    let Some(encoding) = font.get(b"Encoding") else {
        return;
    };
    // The CMap: a name (direct or behind a reference) or an embedded stream.
    let (id, got) = cx.open(encoding, &all).unzip();
    let name = got.as_ref().and_then(Got::name);
    let stream = got.as_ref().and_then(Got::stream);
    let mut system = System::default();
    if let Some(name) = name {
        if !predefined(name, number) {
            cx.fail(
                rules.embedded,
                site.place(),
                format!(
                    "{what}: CMap /{} is neither predefined nor embedded",
                    text(name)
                ),
            );
        }
        let known = cmaps.predefined.get(name).cloned().or_else(|| {
            let facts = Arc::new(cmap::predefined(name)?);
            cmaps.predefined.insert(name.to_vec(), Arc::clone(&facts));
            Some(facts)
        });
        if let Some(facts) = known {
            system = System::from_facts(&facts);
        }
    } else if let (Some(stream), Some(id)) = (stream, id.flatten()) {
        system = System::of(cx, &stream.dict, &all);
        embedded_rules(cx, id, stream, site, rules, cmaps);
    }
    let identity = name.is_some_and(cmap::identity);
    if !identity {
        let font_system =
            cidfont.map_or_else(System::default, |cidfont| System::of(cx, cidfont, &all));
        if !font_system.agrees(&system, number) {
            cx.fail(
                rules.system,
                site.place(),
                format!("{what}: CIDSystemInfo of the CIDFont and the CMap differ"),
            );
        }
    }
}

/// Rules on an embedded CMap stream `id`: `WMode`, the CMaps it uses, the CID limit.
fn embedded_rules(
    cx: &mut Ctx<'_>,
    id: ObjId,
    stream: &Stream,
    site: &Site<'_>,
    rules: &CidRules,
    cmaps: &mut CMaps,
) {
    let what = site;

    let program = [rules.wmode, rules.limit, rules.embedded]
        .into_iter()
        .chain(rules.reference)
        .collect::<Vec<_>>();
    let Some(cmap) = embedded_cmap(cx, id, stream, cmaps, &program) else {
        return;
    };
    let facts = &cmap.facts;
    let dict_wmode = cx
        .value(&stream.dict, b"WMode", &program)
        .and_then(|got| got.int())
        .unwrap_or(0);
    if facts.wmode.unwrap_or(0) != dict_wmode {
        cx.fail(
            rules.wmode,
            site.place(),
            format!("{what}: /WMode of the CMap dictionary and of its program differ"),
        );
    }
    if let Some(max) = facts.max_cid.filter(|max| *max > 65_535) {
        cx.fail(
            rules.limit,
            site.place(),
            format!("{what}: the CMap maps to CID {max}, above 65535"),
        );
    }
    if let Some(name) = &cmap.foreign {
        cx.fail(
            rules.embedded,
            site.place(),
            format!(
                "{what}: the CMap uses /{}, neither predefined nor embedded",
                text(name)
            ),
        );
    }
    if let (Some(reference), Some(name)) = (rules.reference, &cmap.outside) {
        cx.fail(
            reference,
            site.place(),
            format!(
                "{what}: the CMap references /{}, not a CMap of ISO 32000-1, Table 118",
                text(name)
            ),
        );
    }
}

/// Embedding, legal embedding (T100), glyph present and `.notdef` rules of part
/// `number` (rows 30, 31, 35 of `requirements.md`).
struct GlyphRules {
    embedded: &'static str,
    legal: &'static str,
    present: &'static str,
    width: &'static str,
    notdef: Option<&'static str>,
}

impl GlyphRules {
    fn of(number: u8) -> Self {
        if number == 1 {
            Self {
                embedded: "6.3.4-1",
                legal: "6.3.4-2",
                present: "6.3.5-1",
                width: "6.3.6-1",
                notdef: None,
            }
        } else {
            Self {
                embedded: "6.2.11.4.1-1",
                legal: "6.2.11.4.1-3",
                present: "6.2.11.4.1-2",
                width: "6.2.11.5-1",
                notdef: Some("6.2.11.8-1"),
            }
        }
    }

    fn all(&self) -> Vec<&'static str> {
        let mut all = vec![self.embedded, self.legal, self.present, self.width];
        all.extend(self.notdef);
        all
    }

    /// Rules judged through `ifpdf_font`.
    fn picked(&self) -> Vec<&'static str> {
        let mut picked = vec![self.present, self.width];
        picked.extend(self.notdef);
        picked
    }
}

/// Decoding budget of one font program (its own call budget; K6 Flate bomb).
pub(crate) const PROGRAM_BUDGET: usize = 1 << 25;

/// Program facts read once per object; `None` — not of the kind or not read (its rules
/// were made `unchecked` at the first read).
#[derive(Default)]
struct Programs {
    sfnt: HashMap<ObjId, Option<sfnt::Facts>>,
    cff: HashMap<ObjId, CffRead>,
    /// Parsed `/Differences` by the `ObjId` of the encoding dictionary, else of the
    /// array: a shared encoding is parsed once.
    differences: HashMap<ObjId, Arc<Differences>>,
    /// Program streams decoded (K6 counter).
    reads: u64,
    /// What `ifpdf_font` decoded and the check has paid for ([`pay`]).
    paid: u64,
}

/// The font dictionary that holds the program: the font itself, for Type0 its CIDFont.
fn holder(cx: &mut Ctx<'_>, dict: &Dict, rules: &[&str]) -> Option<Dict> {
    let type0 = cx
        .value(dict, b"Subtype", rules)
        .is_some_and(|got| got.name() == Some(b"Type0".as_slice()));
    if !type0 {
        return Some(dict.clone());
    }
    let first = cx
        .value(dict, b"DescendantFonts", rules)
        .and_then(|got| got.array().and_then(|items| items.first().cloned()))?;
    cx.read(&first, rules).and_then(|got| got.dict().cloned())
}

/// Program key and value of a font dictionary's descriptor; a reference is the one to the object at
/// the end of its chain, the key of [`Programs`].
fn program_of(cx: &mut Ctx<'_>, font: &Dict, rules: &[&str]) -> Option<(&'static [u8], Object)> {
    let descriptor = cx
        .value(font, b"FontDescriptor", rules)
        .and_then(|got| got.dict().cloned())?;
    let (key, object) = font_file(cx, &descriptor)?;
    let end = cx.end_of(&object).map(Object::Ref);
    Some((key, end.unwrap_or(object)))
}

/// The font program of a descriptor: the first `/FontFile*` key that does not lead to null (ISO
/// 32000-1, 7.3.9, 7.3.10: a null value and a reference to an undefined object are no entry). A
/// program that is there and cannot be read stays the program.
fn font_file(cx: &Ctx<'_>, descriptor: &Dict) -> Option<(&'static [u8], Object)> {
    [b"FontFile".as_slice(), b"FontFile2", b"FontFile3"]
        .into_iter()
        .find_map(|key| {
            let object = descriptor.get(key)?;
            let absent = match object {
                Object::Null => true,
                Object::Ref(id) => match crate::chain::get(cx.doc, *id) {
                    Ok(Some((_, parsed))) => matches!(parsed.body, Body::Object(Object::Null)),
                    Ok(None) => true,
                    Err(_) => false,
                },
                _ => false,
            };
            (!absent).then(|| (key, object.clone()))
        })
}

/// Facts of the sfnt program `object` (`FontFile2`, `FontFile3` `/OpenType`), read once.
fn sfnt_of(
    cx: &mut Ctx<'_>,
    object: &Object,
    programs: &mut Programs,
    rules: &[&'static str],
) -> Option<sfnt::Facts> {
    let Object::Ref(id) = object else {
        return None;
    };
    if let Some(known) = programs.sfnt.get(id) {
        return known.clone();
    }
    programs.reads += 1;
    let got = cx.load(*id, rules)?;
    let stream = got.stream()?.clone();
    let read = cx.unpack(*id, &stream, PROGRAM_BUDGET).and_then(|data| {
        let facts = sfnt::read(&data);
        let tables = facts.as_ref().map_or(0, |facts| facts.tables);
        if cx.spend(tables) {
            Ok(facts)
        } else {
            Err(Stop {
                reason: format!(
                    "font program {} {}: over the step ceiling",
                    id.num, id.r#gen
                ),
                cause: Cause::Engine,
            })
        }
    });
    let read = match read {
        Ok(facts) => facts,
        Err(stop) => {
            for rule in rules {
                cx.unchecked(rule, stop.reason.clone(), stop.cause);
            }
            None
        }
    };
    programs.sfnt.insert(*id, read.clone());
    read
}

/// Place of a show: its stream and operator span (`content::place`).
pub(crate) fn show_place(cx: &Ctx<'_>, pass: &Pass, first: &First) -> Place {
    let bases = pass
        .lexis
        .get(&first.target)
        .map(|lexis| lexis.bases.as_slice())
        .unwrap_or_default();
    super::content::place(cx.doc, first.target, first.page, bases, first.span)
}

/// Judges of shown fonts (T103): embedding, legal embedding and glyph present for shows
/// in a mode other than 3; `.notdef` for shows of every mode.
fn shown(
    cx: &mut Ctx<'_>,
    pass: &Pass,
    fonts: &mut Option<ifpdf_font::Fonts<'_, '_>>,
    programs: &mut Programs,
) {
    let rules = GlyphRules::of(cx.number);
    let all = rules.all();
    if !wanted(cx, &all) || pass.fonts.shown.is_empty() {
        return;
    }
    for (key, shown) in &pass.fonts.shown {
        if !cx.spend(1) {
            cx.exhausted(&all, "fonts");
            return;
        }
        if !pay(cx, fonts, &mut programs.paid, &all) {
            return;
        }
        let Some(dict) = shown.font.value.dict() else {
            continue;
        };
        let what = Site::of(key, None);
        let type3 = cx
            .value(dict, b"Subtype", &all)
            .is_some_and(|got| got.name() == Some(b"Type3".as_slice()));
        if type3 {
            if let Some(first) = &shown.first_drawn {
                type3_glyphs(cx, pass, programs, dict, shown, first, &what, rules.present);
            }
            continue;
        }
        let program = holder(cx, dict, &all).and_then(|font| program_of(cx, &font, &all));
        if let Some(first) = &shown.first_drawn {
            match &program {
                None => cx.fail(
                    rules.embedded,
                    show_place(cx, pass, first),
                    format!("{what}: {NO_PROGRAM}"),
                ),
                Some((key, object)) => {
                    let sfnt = *key == b"FontFile2".as_slice()
                        || (*key == b"FontFile3".as_slice()
                            && cx
                                .read(object, &all)
                                .and_then(|got| {
                                    got.stream()
                                        .and_then(|stream| stream.dict.get(b"Subtype").cloned())
                                })
                                .and_then(|kind| cx.name_of(Some(&kind), &all))
                                .is_some_and(|kind| kind == b"OpenType"));
                    if sfnt
                        && let Some(facts) = sfnt_of(cx, object, programs, &[rules.legal])
                        && sfnt::restricted(&facts)
                    {
                        cx.fail(
                            rules.legal,
                            show_place(cx, pass, first),
                            format!(
                                "{what}: the program is not legally embeddable (OS/2 fsType {:#06x})",
                                facts.fs_type.unwrap_or_default()
                            ),
                        );
                    }
                }
            }
        }
        if program.is_none() {
            continue;
        }
        let Some(fonts) = fonts.as_mut() else {
            for rule in rules.picked() {
                cx.unchecked(
                    rule,
                    "fonts: the font rasteriser did not start",
                    Cause::Engine,
                );
            }
            continue;
        };
        let widths = program.is_some();
        let charset = program
            .as_ref()
            .filter(|_| shown.font.kind == FontKind::Type0)
            .and_then(|program| charset_of(cx, program, programs, rules.present));
        glyphs(
            cx,
            pass,
            fonts,
            programs,
            shown,
            &what,
            &rules,
            widths,
            charset.as_deref(),
        );
    }
}

/// The CID-keyed bare CFF program (`FontFile3 /CIDFontType0C` with `ROS` in its Top DICT)
/// of a Type0 font, for the charset judge of [`glyphs`]; `None` — another program kind or
/// a program not read, judged by `ifpdf_font` alone.
fn charset_of(
    cx: &mut Ctx<'_>,
    program: &(&'static [u8], Object),
    programs: &mut Programs,
    rule: &str,
) -> Option<Arc<Cff>> {
    let (key, Object::Ref(id)) = program else {
        return None;
    };
    if *key != b"FontFile3".as_slice() {
        return None;
    }
    let bare = cx.load(*id, &[rule]).is_some_and(|got| {
        cx.name_of(
            got.stream().and_then(|stream| stream.dict.get(b"Subtype")),
            &[rule],
        )
        .is_some_and(|kind| kind == b"CIDFontType0C")
    });
    if !bare {
        return None;
    }
    cff_of(cx, *id, programs, rule).filter(|cff| cff.cid)
}

/// Glyph present and widths (codes shown in a mode other than 3) and `.notdef` (every
/// mode) of one embedded font (T102): the glyph `ifpdf_font` selects for a code is absent
/// when its GID is 0, but for CID 0 of a CIDFont (a Type0 code here is the CID) and a
/// code the encoding names `.notdef` (T121); the width of the dictionary (`Font::width`) and of the program
/// (`Fonts::metrics`) differ by more than 1/1000 em (ISO 19005-2, 6.2.11.5; part 1 —
/// 6.3.6). One finding per rule and font: first place and count of codes.
///
/// `charset` — the CID-keyed CFF program of a Type0 font: a CID other than 0 the charset
/// lacks has no glyph (ISO 32000-1, 9.7.4.2: the charset table gives the GID), whatever
/// `ifpdf_font` picks; its width is judged against the advance of CID 0, the glyph drawn
/// for it. A program whose charset gives no CID is one `ifpdf_font` cannot read (as for
/// `CIDSet`): glyph present and `.notdef` are `unchecked`. An incomplete code of an
/// `Identity-*` CMap (`Shown::cut`) matches no codespace range (9.7.6.3): the glyph of CID
/// 0 is a substitute, the code has no glyph (T135).
#[allow(clippy::too_many_arguments)]
fn glyphs(
    cx: &mut Ctx<'_>,
    pass: &Pass,
    fonts: &mut ifpdf_font::Fonts<'_, '_>,
    programs: &mut Programs,
    shown: &Shown,
    what: &Site<'_>,
    rules: &GlyphRules,
    mut widths: bool,
    charset: Option<&Cff>,
) {
    let drawn = shown.drawn.sorted();
    let hidden = shown.hidden.sorted();
    if let Some(cff) = charset
        && cff.cids.is_empty()
        && drawn.iter().chain(&hidden).any(|code| *code != 0)
    {
        for rule in [Some(rules.present), rules.notdef].into_iter().flatten() {
            cx.unchecked(
                rule,
                format!("{what}: the charset of the program gives no CID"),
                Cause::Engine,
            );
        }
        return;
    }
    let mut missing = 0u64;
    let mut notdef = 0u64;
    let mut wrong = 0u64;
    let mut first_notdef: Option<First> = None;
    let mut named: Option<Arc<Differences>> = None;
    let codes = drawn.iter().map(|code| (*code, true)).chain(
        hidden
            .iter()
            .filter(|code| drawn.binary_search(code).is_err())
            .map(|code| (*code, false)),
    );
    for (code, drawing) in codes {
        if !cx.spend(1) {
            cx.exhausted(&rules.picked(), "fonts: glyphs");
            return;
        }
        // A CID the charset of a CID-keyed CFF lacks has no glyph.
        let lacking =
            charset.is_some_and(|cff| code != 0 && cff.cids.binary_search(&code).is_err());
        let picked = if lacking {
            Ok(true)
        } else {
            readable(fonts, &shown.font)
                .and_then(|_| fonts.pick_glyph(&shown.font, code))
                .map(|pick| pick.gid == 0)
        };
        match picked {
            Ok(true) => {
                // CID 0 of a CIDFont and a code the encoding names `.notdef` select the
                // `.notdef` glyph the program defines, so the glyph is present; only
                // `.notdef` judges it.
                let notdef_named = if drawing && shown.font.kind != FontKind::Type0 {
                    if named.is_none() {
                        named = match shown.font.value.dict() {
                            Some(dict) => {
                                differences(cx, &mut programs.differences, dict, &rules.picked())
                            }
                            None => Some(Arc::default()),
                        };
                        if named.is_none() {
                            return;
                        }
                    }
                    named.as_ref().is_some_and(|named| {
                        named
                            .names
                            .get(&code)
                            .is_some_and(|name| &**name == b".notdef")
                    })
                } else {
                    false
                };
                // With an incomplete code shown, CID 0 stands for a code without a
                // glyph too.
                let defined =
                    notdef_named || (shown.font.kind == FontKind::Type0 && code == 0 && !shown.cut);
                if drawing && !defined {
                    missing += 1;
                }
                notdef += 1;
                first_notdef.get_or_insert(if drawing {
                    shown.first_drawn.unwrap_or(shown.first)
                } else {
                    shown.first
                });
            }
            Ok(false) => {}
            Err(refusal) => {
                for rule in rules.picked() {
                    cx.unchecked(rule, format!("{what}: {refusal}"), Cause::Engine);
                }
                return;
            }
        }
        if drawing && widths {
            let listed = shown.font.width(code).map(|width| width * 1000.0);
            // A CID the program lacks is drawn with the glyph of CID 0 (ISO 32000-1,
            // 9.7.6.3), so its width is compared with that advance, as a simple font's
            // code reaching GID 0 is (T102).
            let glyph = if lacking { 0 } else { code };
            match readable(fonts, &shown.font).and_then(|_| fonts.metrics(&shown.font, glyph)) {
                Ok(metrics) => {
                    if listed.is_some_and(|listed| (metrics.advance - listed).abs() > 1.0) {
                        wrong += 1;
                    }
                }
                Err(refusal) => {
                    cx.unchecked(rules.width, format!("{what}: {refusal}"), Cause::Engine);
                    widths = false;
                }
            }
        }
    }
    if wrong > 0
        && let Some(first) = &shown.first_drawn
    {
        cx.fail(
            rules.width,
            show_place(cx, pass, first),
            format!(
                "{what}: {wrong} code(s) shown with a width other than the program's (over 1/1000 em)"
            ),
        );
    }
    if missing > 0
        && let Some(first) = &shown.first_drawn
    {
        cx.fail(
            rules.present,
            show_place(cx, pass, first),
            format!("{what}: {missing} code(s) shown reach no glyph of the program (GID 0)"),
        );
    }
    if let (Some(rule), Some(first)) = (rules.notdef, first_notdef) {
        cx.fail(
            rule,
            show_place(cx, pass, &first),
            format!("{what}: {notdef} code(s) shown reference .notdef"),
        );
    }
}

/// Glyph present of a Type 3 font: a code shown in a mode other than 3 whose glyph name
/// (`/Differences`, else `/BaseEncoding`) has no `/CharProcs` entry is a glyph the font
/// does not define (ISO 19005-2, 6.2.11.4.1; part 1 — 6.3.5).
#[allow(clippy::too_many_arguments)]
fn type3_glyphs(
    cx: &mut Ctx<'_>,
    pass: &Pass,
    programs: &mut Programs,
    dict: &Dict,
    shown: &Shown,
    first: &First,
    what: &Site<'_>,
    rule: &'static str,
) {
    let Some(differences) = differences(cx, &mut programs.differences, dict, &[rule]) else {
        return;
    };
    let procs = cx.value(dict, b"CharProcs", &[rule]);
    let procs = procs.as_ref().and_then(Got::dict);
    let encoding = cx.value(dict, b"Encoding", &[rule]);
    let base = match encoding.as_ref().and_then(Got::dict) {
        Some(table) => cx
            .value(table, b"BaseEncoding", &[rule])
            .and_then(|got| got.name().and_then(ifpdf_content::encoding_names)),
        None => None,
    };
    let mut missing = 0u64;
    for code in shown.drawn.sorted() {
        if !cx.spend(1) {
            cx.exhausted(&[rule], "fonts: glyphs");
            return;
        }
        let name = differences
            .names
            .get(&code)
            .map(|name| &**name)
            .or_else(|| {
                let index = usize::try_from(code).ok()?;
                base.as_ref()?
                    .get(index)
                    .copied()
                    .flatten()
                    .map(str::as_bytes)
            });
        if !name.is_some_and(|name| procs.is_some_and(|procs| procs.get(name).is_some())) {
            missing += 1;
        }
    }
    if missing > 0 {
        cx.fail(
            rule,
            show_place(cx, pass, first),
            format!("{what}: {missing} code(s) shown have no glyph procedure in /CharProcs"),
        );
    }
}

/// The font at the site ([`describe`]), written only for a finding.
impl std::fmt::Display for Site<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&describe(&self.place()))
    }
}

pub(crate) fn describe(place: &Place) -> String {
    match (&place.object, &place.key) {
        (Some(id), None) => format!("font {} {} R", id.num, id.r#gen),
        (Some(id), Some(name)) => format!("font /{name} of {} {} R", id.num, id.r#gen),
        _ => "font".to_owned(),
    }
}

/// Rules 6.2.11.2-1…-7 (part 1 — 6.3.2-1…-7) on one font dictionary (ISO 32000-1, 9.6,
/// 9.7; Tables 111, 112, 117, 126).
fn dictionary(cx: &mut Ctx<'_>, dict: &Dict, site: &Site<'_>, rules: &[&'static str; 7]) {
    let what = site;
    let name = |cx: &mut Ctx<'_>, key: &[u8]| {
        cx.value(dict, key, rules)
            .and_then(|got| got.name().map(<[u8]>::to_vec))
    };
    if name(cx, b"Type").as_deref() != Some(b"Font".as_slice()) {
        cx.fail(
            rules[0],
            site.place(),
            format!("{what}: /Type is not /Font"),
        );
    }
    let subtype = name(cx, b"Subtype");
    if !subtype
        .as_deref()
        .is_some_and(|subtype| SUBTYPES.contains(&subtype))
    {
        cx.fail(
            rules[1],
            site.place(),
            format!("{what}: /Subtype is not a font type"),
        );
    }
    let base = name(cx, b"BaseFont");
    let type3 = subtype.as_deref() == Some(b"Type3".as_slice());
    if base.is_none() && !type3 {
        cx.fail(rules[2], site.place(), format!("{what}: no /BaseFont"));
    }
    let descriptor = cx
        .value(dict, b"FontDescriptor", rules)
        .and_then(|got| got.dict().cloned());
    let program = descriptor
        .as_ref()
        .and_then(|descriptor| font_file(cx, descriptor));
    let simple = subtype.as_deref().is_some_and(|subtype| {
        [b"Type1".as_slice(), b"MMType1", b"TrueType", b"Type3"].contains(&subtype)
    });
    let standard =
        program.is_none() && !type3 && base.as_deref().is_some_and(|base| STANDARD.contains(&base));
    if simple && !standard {
        let first = cx
            .value(dict, b"FirstChar", rules)
            .and_then(|got| got.int());
        let last = cx.value(dict, b"LastChar", rules).and_then(|got| got.int());
        let widths = cx
            .value(dict, b"Widths", rules)
            .and_then(|got| got.array().map(<[Object]>::len));
        if first.is_none() {
            cx.fail(rules[3], site.place(), format!("{what}: no /FirstChar"));
        }
        if last.is_none() {
            cx.fail(rules[4], site.place(), format!("{what}: no /LastChar"));
        }
        let agrees = match (first, last, widths) {
            (Some(first), Some(last), Some(widths)) => {
                i64::try_from(widths).ok() == last.checked_sub(first).and_then(|n| n.checked_add(1))
            }
            _ => false,
        };
        if !agrees {
            cx.fail(
                rules[5],
                site.place(),
                format!("{what}: /Widths does not hold LastChar − FirstChar + 1 widths"),
            );
        }
    }
    if let Some((b"FontFile3", object)) = program.as_ref().map(|(key, object)| (*key, object)) {
        let kind = cx
            .read(object, rules)
            .and_then(|got| got.stream().map(|stream| stream.dict.clone()))
            .and_then(|stream| cx.name_of(stream.get(b"Subtype"), rules));
        let allowed: &[&[u8]] = if cx.number == 1 {
            &[b"Type1C", b"CIDFontType0C"]
        } else {
            &[b"Type1C", b"CIDFontType0C", b"OpenType"]
        };
        if !kind.as_deref().is_some_and(|kind| allowed.contains(&kind)) {
            cx.fail(
                rules[6],
                site.place(),
                format!("{what}: /Subtype of /FontFile3 is not allowed"),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Type0 codes: the set gives back exactly the codes put in, before and after the
    /// switch to the bit set; a simple font holds 256 bits.
    #[test]
    fn codes_give_back_what_was_shown() {
        let mut wide = Codes::new(true);
        let mut expected: Vec<u32> = (0..=FEW as u32).map(|code| code * 13 % 65_536).collect();
        expected.extend([0x1_0000, 0xFFFF_FFFF]);
        let mut bytes = 0isize;
        for &code in expected.iter().chain(&expected) {
            bytes += wide.insert(code);
        }
        expected.sort_unstable();
        expected.dedup();
        assert_eq!(wide.sorted(), expected);
        assert!(wide.bits.is_some());
        assert_eq!(usize::try_from(bytes).unwrap(), wide.bytes());

        let mut narrow = Codes::new(false);
        assert!(narrow.sorted().is_empty());
        for code in [0, 255, 7] {
            narrow.insert(code);
        }
        assert_eq!(narrow.sorted(), vec![0, 7, 255]);
        assert_eq!(narrow.bytes(), BYTE_WORDS * 8);
    }
}
