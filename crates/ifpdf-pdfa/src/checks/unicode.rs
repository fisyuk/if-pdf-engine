//! Unicode of shown text, levels A and U: `ToUnicode` maps every shown code (6.2.11.7.2-1;
//! part 1: 6.3.8-1, D4), its values are useful (6.2.11.7.2-2, D5), a code mapped into a
//! Private Use Area has an `/ActualText` (6.2.11.7.3-1, level A, D6), and the `/Lang` of
//! marked-content property lists (6.7.4-1; part 1: 6.8.4-1).
//!
//! The pass keeps the codes of every shown string with their byte length in every render
//! mode (`Shown::raw`) and, at level A, those shown outside an `/ActualText`
//! (`Shown::bare`). The `ToUnicode` CMap is read by an own reader (`bfchar`, `bfrange`;
//! ISO 32000-1, 9.10.3) with the maps `/UseCMap` bases it on: one step per entry, each map once
//! per document, and one step per map asked for a code.
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::OnceLock;

use ifpdf_conform::Cause;
use ifpdf_content::FontKind;
use ifpdf_cos::{Dict, ObjId, Object, Stream};

use super::content::Pass;
use super::fonts::cmap::{Token, next};
use super::fonts::{Shown, describe, pay, program_limits, readable, show_place, unread};
use super::objects::no_value;
use super::{Ctx, Got, Stop};
use crate::parts::Conformance;

/// The Adobe Glyph List (`data/SOURCES.md`).
const AGL: &str = include_str!("../../data/glyphlist.txt");
/// Glyph names of ISO 32000-1, D.2 and D.5 (`data/SOURCES.md`).
const LATIN: &str = include_str!("../../data/latin.txt");
const SYMBOL: &str = include_str!("../../data/symbol.txt");

/// Rule tails of part `number`.
struct Tails {
    mapped: &'static str,
    values: Option<&'static str>,
    pua: Option<&'static str>,
    lang: &'static str,
}

fn tails(number: u8) -> Tails {
    if number == 1 {
        Tails {
            mapped: "6.3.8-1",
            values: None,
            pua: None,
            lang: "6.8.4-1",
        }
    } else {
        Tails {
            mapped: "6.2.11.7.2-1",
            values: Some("6.2.11.7.2-2"),
            pua: Some("6.2.11.7.3-1"),
            lang: "6.7.4-1",
        }
    }
}

/// Content rules of the level of part `number` (none at level B; part 1 has no level U).
pub(crate) fn rules(number: u8, level: Conformance) -> Vec<&'static str> {
    let tails = tails(number);
    match level {
        Conformance::B => Vec::new(),
        Conformance::U if number == 1 => Vec::new(),
        Conformance::U => [Some(tails.mapped), tails.values]
            .into_iter()
            .flatten()
            .collect(),
        Conformance::A => [
            Some(tails.mapped),
            tails.values,
            tails.pua,
            Some(tails.lang),
        ]
        .into_iter()
        .flatten()
        .collect(),
    }
}

pub(crate) fn run(cx: &mut Ctx<'_>, pass: &Pass) {
    let wanted = rules(cx.number, cx.level);
    if !wanted
        .iter()
        .any(|tail| cx.id(tail).is_some_and(|id| cx.out.wants(id)))
    {
        return;
    }
    let tails = tails(cx.number);
    if cx.level == Conformance::A {
        lang(cx, pass, tails.lang);
    }
    let pua = tails.pua.filter(|_| cx.level == Conformance::A);
    // A cut marked-content pass leaves property lists and owners unread.
    if let Some(reason) = &pass.marked.cut
        && cx.level == Conformance::A
    {
        for rule in pua.into_iter().chain([tails.lang]) {
            cx.unchecked(rule, reason.clone(), Cause::Engine);
        }
    }
    let mut all = vec![tails.mapped];
    all.extend(tails.values);
    all.extend(pua);
    unread(cx, pass, &all);
    // Glyph names of an embedded Type 1 program (its built-in encoding), as `fonts::run`.
    let limits = program_limits(cx);
    let library = ifpdf_font::Library::new(&limits.freetype);
    let mut fonts = match &library {
        Ok(library) => ifpdf_font::Fonts::new(cx.doc, library, &limits).ok(),
        Err(_) => None,
    };
    let mut paid = 0;
    let mut known = Known::new();
    for shown in pass.fonts.shown.values() {
        if !pay(cx, &fonts, &mut paid, &all) {
            return;
        }
        let Some(raw) = &shown.raw else {
            continue;
        };
        let Some(dict) = shown.font.value.dict().cloned() else {
            continue;
        };
        let place = show_place(cx, pass, &shown.first);
        let what = describe(&place);
        let maps = match to_unicode(cx, &dict, &all, &mut known) {
            Ok(maps) => maps,
            Err(stop) => {
                for rule in &all {
                    cx.unchecked(
                        rule,
                        format!("{what}: ToUnicode: {}", stop.reason),
                        stop.cause,
                    );
                }
                continue;
            }
        };
        let names = glyph_names(cx, &dict, shown, &all, &mut fonts);
        if !exempt(cx, &dict, shown, names.as_ref(), &all) {
            let Some(unmapped) = count(cx, &raw.pairs(), &all, |code, len| {
                let (value, asked) = look(&maps, code, len);
                (value.is_none(), asked)
            }) else {
                return;
            };
            if unmapped > 0 {
                let how = if maps.is_empty() {
                    "it has no ToUnicode CMap and is not exempt; unmapped"
                } else {
                    "its ToUnicode CMap does not map"
                };
                cx.fail(
                    tails.mapped,
                    place.clone(),
                    format!("{what}: {how} {unmapped} shown code(s)"),
                );
            }
        }
        // The values of a base are values of the map (T145).
        if let Some(rule) = tails.values
            && let Some(bad) = maps.iter().find_map(|one| one.bad_value())
        {
            cx.fail(
                rule,
                place.clone(),
                format!("{what}: ToUnicode maps a code to {bad}"),
            );
        }
        if let (Some(rule), Some(bare)) = (pua, &shown.bare) {
            let Some(private) = count(cx, &bare.pairs(), &all, |code, len| {
                let (value, asked) = look(&maps, code, len);
                let value = value.or_else(|| {
                    let name = names.as_ref()?.get(&code)?;
                    name_value(name)
                });
                let private =
                    value.is_some_and(|value| value.iter().any(|&point| private_use(point)));
                (private, asked)
            }) else {
                return;
            };
            if private > 0 {
                cx.fail(
                    rule,
                    place,
                    format!(
                        "{what}: {private} shown code(s) map into a Private Use Area without \
                         an /ActualText"
                    ),
                );
            }
        }
    }
    pay(cx, &fonts, &mut paid, &[]);
}

/// `/Lang` of marked-content property lists (the pass facts).
fn lang(cx: &mut Ctx<'_>, pass: &Pass, rule: &str) {
    let Some((first, value)) = &pass.marked.lang else {
        return;
    };
    let place = show_place(cx, pass, first);
    cx.fail(
        rule,
        place,
        format!(
            "a marked-content property list has /Lang {value}, not a language identifier; \
             such lists: {}",
            pass.marked.lang_count
        ),
    );
}

/// Codes of `pairs` for which `hit` holds; `hit` also gives the maps it asked, one step each and at
/// least one per code. `None` when the budget runs out.
fn count(
    cx: &mut Ctx<'_>,
    pairs: &[(u32, u8)],
    rules: &[&str],
    mut hit: impl FnMut(u32, u8) -> (bool, u64),
) -> Option<u64> {
    let mut found = 0u64;
    for &(code, len) in pairs {
        let (hit, steps) = hit(code, len);
        if !cx.spend(steps.max(1)) {
            cx.exhausted(rules, "fonts: Unicode of shown codes");
            return None;
        }
        found += u64::from(hit);
    }
    Some(found)
}

/// U+E000–U+F8FF, planes 15 and 16 (The Unicode Standard, Private Use Areas).
fn private_use(point: u32) -> bool {
    (0xE000..=0xF8FF).contains(&point) || (0xF_0000..=0x10_FFFF).contains(&point)
}

/// The font is exempt from a `ToUnicode` CMap (ISO 19005-2, 6.2.11.7.2, four categories;
/// ISO 19005-1, 6.3.8 as amended by Cor.2, three).
fn exempt(
    cx: &mut Ctx<'_>,
    dict: &Dict,
    shown: &Shown,
    names: Option<&HashMap<u32, String>>,
    rules: &[&str],
) -> bool {
    const PREDEFINED: [&[u8]; 3] = [
        b"MacRomanEncoding",
        b"MacExpertEncoding",
        b"WinAnsiEncoding",
    ];
    let one = cx.number == 1;
    let encoding = cx.value(dict, b"Encoding", rules);
    let predefined = match encoding.as_ref() {
        Some(got) => match (got.name(), got.dict()) {
            (Some(name), _) => PREDEFINED.contains(&name),
            (None, Some(table)) => {
                let differences = table.get(b"Differences");
                differences.is_none_or(|value| no_value(cx.doc, value))
                    && cx
                        .value(table, b"BaseEncoding", rules)
                        .and_then(|base| base.name().map(|name| PREDEFINED.contains(&name)))
                        .unwrap_or(false)
            }
            _ => false,
        },
        None => false,
    };
    if predefined {
        return true;
    }
    match shown.font.kind {
        FontKind::Type0 => collection(cx, dict, rules),
        FontKind::Type1 | FontKind::MMType1 => names.is_some_and(|names| {
            names
                .values()
                .all(|name| if one { latin(name) } else { agl(name).is_some() } || symbol(name))
        }),
        FontKind::Type3 if !one => names.is_some_and(|names| {
            names
                .values()
                .all(|name| agl(name).is_some() || symbol(name))
        }),
        FontKind::TrueType if !one => {
            let flags = cx
                .value(dict, b"FontDescriptor", rules)
                .and_then(|descriptor| descriptor.dict().cloned())
                .and_then(|descriptor| {
                    cx.value(&descriptor, b"Flags", rules)
                        .and_then(|flags| flags.int())
                });
            flags.is_some_and(|flags| flags & 4 == 0)
        }
        _ => false,
    }
}

/// Type 0 whose descendant uses Adobe-GB1, -CNS1, -Japan1 or -Korea1.
fn collection(cx: &mut Ctx<'_>, dict: &Dict, rules: &[&str]) -> bool {
    let descendant = cx
        .value(dict, b"DescendantFonts", rules)
        .and_then(|fonts| fonts.array().and_then(|fonts| fonts.first().cloned()))
        .and_then(|first| cx.read(&first, rules).and_then(|got| got.dict().cloned()));
    let Some(info) = descendant
        .and_then(|descendant| {
            cx.value(&descendant, b"CIDSystemInfo", rules)
                .map(|got| got.dict().cloned())
        })
        .flatten()
    else {
        return false;
    };
    let registry = cx
        .value(&info, b"Registry", rules)
        .and_then(|got| got.string().map(<[u8]>::to_vec));
    let ordering = cx
        .value(&info, b"Ordering", rules)
        .and_then(|got| got.string().map(<[u8]>::to_vec));
    registry.as_deref() == Some(b"Adobe")
        && matches!(
            ordering.as_deref(),
            Some(b"GB1" | b"CNS1" | b"Japan1" | b"Korea1")
        )
}

/// Glyph names of the shown codes of a simple Type 1 or Type 3 font: `/Differences`, then
/// the base encoding named by `/Encoding` or `/BaseEncoding`, else the implicit base of ISO
/// 32000-1, Table 114 (`StandardEncoding` for a font without a program and not symbolic;
/// `SymbolEncoding` for `Symbol`; the built-in encoding of an embedded program: the name of
/// the glyph `ifpdf_font` picks for the code). `None` — some shown code has no known name.
fn glyph_names(
    cx: &mut Ctx<'_>,
    dict: &Dict,
    shown: &Shown,
    rules: &[&str],
    fonts: &mut Option<ifpdf_font::Fonts<'_, '_>>,
) -> Option<HashMap<u32, String>> {
    if !matches!(
        shown.font.kind,
        FontKind::Type1 | FontKind::MMType1 | FontKind::Type3
    ) {
        return None;
    }
    let encoding = cx.value(dict, b"Encoding", rules);
    let (base, differences): (Option<Vec<u8>>, Option<Vec<Object>>) = match encoding.as_ref() {
        Some(got) => match (got.name(), got.dict()) {
            (Some(name), _) => (Some(name.to_vec()), None),
            (None, Some(table)) => {
                let table = table.clone();
                let base = cx
                    .value(&table, b"BaseEncoding", rules)
                    .and_then(|got| got.name().map(<[u8]>::to_vec));
                let differences = cx
                    .value(&table, b"Differences", rules)
                    .and_then(|got| got.array().map(<[Object]>::to_vec));
                (base, differences)
            }
            _ => (None, None),
        },
        None => (None, None),
    };
    let base = base.or_else(|| implicit_base(cx, dict, shown, rules));
    let table = base.as_deref().and_then(ifpdf_content::encoding_names);
    let mut named: HashMap<u32, String> = HashMap::new();
    let mut code = 0u32;
    for item in differences.iter().flatten() {
        match item {
            Object::Int(start) => code = u32::try_from(*start).unwrap_or(u32::MAX),
            Object::Name(name) => {
                named
                    .entry(code)
                    .or_insert_with(|| String::from_utf8_lossy(name.as_bytes()).into_owned());
                code = code.saturating_add(1);
            }
            _ => {}
        }
    }
    let mut names = HashMap::new();
    let program = shown.font.embedded && shown.font.kind != FontKind::Type3;
    for (code, _) in shown.raw.as_ref()?.pairs() {
        let name = named
            .get(&code)
            .cloned()
            .or_else(|| {
                table
                    .as_ref()
                    .and_then(|table| table.get(usize::try_from(code).ok()?).copied().flatten())
                    .map(str::to_owned)
            })
            .or_else(|| {
                let fonts = fonts.as_mut().filter(|_| program)?;
                readable(fonts, &shown.font).ok()?;
                let pick = fonts.pick_glyph(&shown.font, code).ok()?;
                fonts.glyph_name(&shown.font, pick.gid)
            })?;
        names.insert(code, name);
    }
    Some(names)
}

/// The implicit base encoding of a Type 1 font without one in the dictionary.
fn implicit_base(cx: &mut Ctx<'_>, dict: &Dict, shown: &Shown, rules: &[&str]) -> Option<Vec<u8>> {
    if shown.font.kind == FontKind::Type3 || shown.font.embedded {
        return None;
    }
    let base_font = cx
        .value(dict, b"BaseFont", rules)
        .and_then(|got| got.name().map(<[u8]>::to_vec))
        .unwrap_or_default();
    let plain = match base_font.get(6) {
        Some(b'+')
            if base_font
                .get(..6)
                .is_some_and(|tag| tag.iter().all(u8::is_ascii_uppercase)) =>
        {
            base_font.get(7..).unwrap_or_default()
        }
        _ => base_font.as_slice(),
    };
    match plain {
        b"Symbol" => Some(b"SymbolEncoding".to_vec()),
        b"ZapfDingbats" => None,
        _ => {
            let flags = cx
                .value(dict, b"FontDescriptor", rules)
                .and_then(|descriptor| descriptor.dict().cloned())
                .and_then(|descriptor| {
                    cx.value(&descriptor, b"Flags", rules)
                        .and_then(|flags| flags.int())
                });
            (flags.unwrap_or(0) & 4 == 0).then(|| b"StandardEncoding".to_vec())
        }
    }
}

fn names(text: &'static str) -> HashSet<&'static str> {
    text.lines().filter(|line| !line.is_empty()).collect()
}

fn latin(name: &str) -> bool {
    static SET: OnceLock<HashSet<&str>> = OnceLock::new();
    SET.get_or_init(|| names(LATIN)).contains(name)
}

fn symbol(name: &str) -> bool {
    static SET: OnceLock<HashSet<&str>> = OnceLock::new();
    SET.get_or_init(|| names(SYMBOL)).contains(name)
}

/// The code points of an Adobe Glyph List name.
fn agl(name: &str) -> Option<&'static [u32]> {
    static LIST: OnceLock<HashMap<&str, Vec<u32>>> = OnceLock::new();
    LIST.get_or_init(|| {
        AGL.lines()
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| {
                let (name, points) = line.split_once(';')?;
                let points = points
                    .split(' ')
                    .map(|point| u32::from_str_radix(point.trim(), 16).ok())
                    .collect::<Option<Vec<u32>>>()?;
                Some((name, points))
            })
            .collect()
    })
    .get(name)
    .map(Vec::as_slice)
}

/// Unicode value of a glyph name: the Adobe Glyph List, else `uniXXXX…` or `uXXXX[XX]`
/// (Adobe Glyph List Specification, the naming conventions); `None` — unknown.
fn name_value(name: &str) -> Option<Vec<u32>> {
    let base = name.split('.').next().unwrap_or_default();
    if let Some(points) = agl(base) {
        return Some(points.to_vec());
    }
    let hex = |digits: &str| u32::from_str_radix(digits, 16).ok();
    if let Some(digits) = base.strip_prefix("uni")
        && !digits.is_empty()
        && digits.len() % 4 == 0
    {
        return (0..digits.len() / 4)
            .map(|at| digits.get(at * 4..at * 4 + 4).and_then(hex))
            .collect();
    }
    if let Some(digits) = base.strip_prefix('u')
        && (4..=6).contains(&digits.len())
    {
        return hex(digits).map(|point| vec![point]);
    }
    None
}

/// The most maps one `ToUnicode` CMap is read with: the limit of `ifpdf_content::tounicode_chain`.
const MAPS: usize = 128;

/// A `ToUnicode` CMap a check has read.
#[derive(Debug)]
struct Read {
    map: ToUnicode,
    /// [`ToUnicode::bad_value`], judged once however many fonts and maps name the stream.
    bad: OnceCell<Option<String>>,
    /// The stream at `/UseCMap`; a name leads to CIDs and gives no Unicode.
    base: Option<ObjId>,
}

impl Read {
    fn bad_value(&self) -> Option<&str> {
        self.bad.get_or_init(|| self.map.bad_value()).as_deref()
    }
}

/// The CMaps read, by object: why one does not read stays with it too.
type Known = HashMap<ObjId, Result<Rc<Read>, (String, Cause)>>;

/// The `ToUnicode` CMap of `dict` and the maps `/UseCMap` bases it on, in that order (ISO 32000-2,
/// 9.10.3); empty without one (or not a stream). The chain ends at a map already in it, at what is no
/// stream and after [`MAPS`].
fn to_unicode(
    cx: &mut Ctx<'_>,
    dict: &Dict,
    rules: &[&str],
    known: &mut Known,
) -> Result<Vec<Rc<Read>>, Stop> {
    let mut maps: Vec<Rc<Read>> = Vec::new();
    let mut seen = HashSet::new();
    let mut next = dict.get(b"ToUnicode").and_then(Object::as_ref_id);
    while maps.len() < MAPS
        && let Some(id) = next
        && let Some((id, parsed)) = cx.reach(id, rules)
        && seen.insert(id)
    {
        let read = match known.get(&id) {
            Some(read) => read.clone(),
            None => {
                let got = Got::Held(parsed);
                let Some(stream) = got.stream() else {
                    break;
                };
                let read = read_map(cx, id, stream).map_err(|stop| (stop.reason, stop.cause));
                known.insert(id, read.clone());
                read
            }
        };
        let read = read.map_err(|(reason, cause)| Stop { reason, cause })?;
        next = read.base;
        maps.push(read);
    }
    Ok(maps)
}

/// The map of the stream `id`, its entries charged.
fn read_map(cx: &mut Ctx<'_>, id: ObjId, stream: &Stream) -> Result<Rc<Read>, Stop> {
    let bytes = cx.unpack(id, stream, usize::MAX)?;
    let map = ToUnicode::read(&bytes);
    if !cx.spend(map.entries) {
        return Err(Stop {
            reason: "over the step budget".to_owned(),
            cause: Cause::Engine,
        });
    }
    Ok(Rc::new(Read {
        map,
        bad: OnceCell::new(),
        base: stream.dict.get(b"UseCMap").and_then(Object::as_ref_id),
    }))
}

/// The value of a code in the first of `maps` that gives it one, and how many were asked.
fn look(maps: &[Rc<Read>], code: u32, len: u8) -> (Option<Vec<u32>>, u64) {
    let mut asked = 0;
    let value = maps.iter().find_map(|read| {
        asked += 1;
        read.map.get(code, len)
    });
    (value, asked)
}

/// A `ToUnicode` CMap (ISO 32000-1, 9.10.3): destinations as UTF-16BE bytes.
#[derive(Debug, Default)]
pub(crate) struct ToUnicode {
    chars: HashMap<(u32, u8), Vec<u8>>,
    /// `bfrange` entries sorted by length and low code.
    ranges: Vec<Range>,
    /// Disjoint spans over [`Self::ranges`], sorted by length and low code: one binary
    /// search per code.
    spans: Vec<Span>,
    /// Entries read (steps).
    pub entries: u64,
}

#[derive(Debug)]
struct Range {
    len: u8,
    low: u32,
    high: u32,
    to: To,
}

/// Codes `low..=high` of `len` bytes that map through `ranges[range]`.
#[derive(Debug)]
struct Span {
    len: u8,
    low: u32,
    high: u32,
    range: usize,
}

#[derive(Debug)]
enum To {
    /// The destination of `low`; the last byte grows with the code.
    Start(Vec<u8>),
    /// One destination per code.
    List(Vec<Vec<u8>>),
}

/// A source code of a CMap: value and length (at most four bytes).
fn source(bytes: &[u8]) -> Option<(u32, u8)> {
    if bytes.is_empty() || bytes.len() > 4 {
        return None;
    }
    let value = bytes
        .iter()
        .fold(0u32, |value, &byte| value << 8 | u32::from(byte));
    Some((value, u8::try_from(bytes.len()).ok()?))
}

/// `start` with `offset` added to its last two bytes (big-endian).
fn advance(start: &[u8], offset: u32) -> Vec<u8> {
    let mut out = start.to_vec();
    let split = out.len().saturating_sub(2);
    let tail = out.get(split..).unwrap_or_default();
    let last = tail
        .iter()
        .fold(0u32, |value, &byte| value << 8 | u32::from(byte));
    let grown = last.wrapping_add(offset);
    let width = tail.len();
    for (index, byte) in out.iter_mut().skip(split).enumerate() {
        let shift = 8 * (width - 1 - index);
        *byte = u8::try_from(grown >> shift & 0xFF).unwrap_or(0);
    }
    out
}

/// Code points of UTF-16BE bytes; an odd last byte counts as one unit.
fn points(bytes: &[u8]) -> Vec<u32> {
    char::decode_utf16(units(bytes))
        .map(|unit| unit.map_or(0xFFFD, u32::from))
        .collect()
}

impl ToUnicode {
    pub(crate) fn read(data: &[u8]) -> Self {
        #[derive(Clone, Copy, PartialEq)]
        enum Block {
            None,
            Char,
            Range,
        }
        let mut map = Self::default();
        let mut at = 0;
        let mut block = Block::None;
        let mut operands: Vec<Token<'_>> = Vec::new();
        let mut list: Option<Vec<Vec<u8>>> = None;
        while let Some(token) = next(data, &mut at) {
            match (&token, block) {
                (Token::Op(b"beginbfchar"), _) => {
                    block = Block::Char;
                    operands.clear();
                }
                (Token::Op(b"beginbfrange"), _) => {
                    block = Block::Range;
                    operands.clear();
                }
                (Token::Op(b"endbfchar" | b"endbfrange"), _) => block = Block::None,
                (_, Block::None) => {}
                (Token::Open, Block::Range) => list = Some(Vec::new()),
                (Token::Hex(bytes), Block::Range) if list.is_some() => {
                    if let Some(list) = list.as_mut() {
                        list.push(bytes.clone());
                    }
                }
                (Token::Close, Block::Range) => {
                    if let (Some(items), [Token::Hex(low), Token::Hex(high)]) =
                        (list.take(), operands.as_slice())
                    {
                        map.range(low, high, To::List(items));
                    }
                    operands.clear();
                }
                (_, Block::Range) => {
                    operands.push(token.clone());
                    if let [Token::Hex(low), Token::Hex(high), third] = operands.as_slice() {
                        if let Token::Hex(start) = third {
                            map.range(low, high, To::Start(start.clone()));
                        }
                        operands.clear();
                    }
                }
                (_, Block::Char) => {
                    operands.push(token.clone());
                    if let [Token::Hex(code), to] = operands.as_slice() {
                        if let (Token::Hex(to), Some(code)) = (to, source(code)) {
                            map.chars.entry(code).or_insert_with(|| to.clone());
                        }
                        map.entries += 1;
                        operands.clear();
                    } else if operands.len() >= 2 {
                        operands.clear();
                    }
                }
            }
        }
        map.ranges.sort_by_key(|range| (range.len, range.low));
        map.spans = spans(&map.ranges);
        map
    }

    fn range(&mut self, low: &[u8], high: &[u8], to: To) {
        self.entries += 1;
        let (Some((low, len)), Some((high, _))) = (source(low), source(high)) else {
            return;
        };
        if high < low {
            return;
        }
        if let To::List(items) = &to {
            self.entries = self
                .entries
                .saturating_add(u64::try_from(items.len()).unwrap_or(u64::MAX));
        }
        self.ranges.push(Range { len, low, high, to });
    }

    /// The code points `code` of `len` bytes maps to; `None` — not mapped.
    pub(crate) fn get(&self, code: u32, len: u8) -> Option<Vec<u32>> {
        if let Some(to) = self.chars.get(&(code, len)) {
            return Some(points(to));
        }
        let end = self
            .spans
            .partition_point(|span| (span.len, span.low) <= (len, code));
        let span = self.spans.get(end.checked_sub(1)?)?;
        if span.len != len || span.high < code {
            return None;
        }
        let range = self.ranges.get(span.range)?;
        let offset = code.checked_sub(range.low)?;
        match &range.to {
            To::Start(start) => {
                // ISO 32000-1, 9.10.3: the last byte of the destination grows with the code
                // and shall not pass 255; past it the mapping is undefined: not mapped.
                if u32::from(*start.last()?).saturating_add(offset) > 255 {
                    return None;
                }
                Some(points(&advance(start, offset)))
            }
            To::List(items) => items
                .get(usize::try_from(offset).ok()?)
                .map(|item| points(item)),
        }
    }

    /// A destination value that is zero, U+FEFF or U+FFFE (ISO 19005-2, 6.2.11.7.2), for a
    /// message; every entry is judged, used or not (D5).
    pub(crate) fn bad_value(&self) -> Option<String> {
        let bad = |point: u32| matches!(point, 0 | 0xFEFF | 0xFFFE);
        let show = |point: u32| format!("U+{point:04X}");
        for to in self.chars.values() {
            if let Some(&point) = points(to).iter().find(|&&point| bad(point)) {
                return Some(show(point));
            }
        }
        for range in &self.ranges {
            match &range.to {
                To::List(items) => {
                    for item in items {
                        if let Some(&point) = points(item).iter().find(|&&point| bad(point)) {
                            return Some(show(point));
                        }
                    }
                }
                To::Start(start) => {
                    let split = start.len().saturating_sub(2);
                    let head = start.get(..split).unwrap_or_default();
                    let head_points = points(head);
                    if let Some(&point) = head_points.iter().find(|&&point| bad(point)) {
                        return Some(show(point));
                    }
                    // The last unit completes a surrogate pair: a supplementary point.
                    if units(head)
                        .last()
                        .is_some_and(|unit| (0xD800..0xDC00).contains(unit))
                    {
                        continue;
                    }
                    let last = points(start.get(split..).unwrap_or_default());
                    let Some(&first) = last.first() else {
                        continue;
                    };
                    // Codes past the last-byte limit map to nothing (`get`).
                    let room = 255 - u32::from(start.last().copied().unwrap_or(0xFF));
                    let span = (range.high - range.low).min(room);
                    let top = first.saturating_add(span).min(0xFFFF);
                    if let Some(point) = [0, 0xFEFF, 0xFFFE]
                        .into_iter()
                        .find(|point| (first..=top).contains(point))
                    {
                        return Some(show(point));
                    }
                }
            }
        }
        None
    }
}

/// Disjoint spans over `ranges` (sorted by length and low code): a code maps through the
/// range with the greatest low code that holds it, the later of equal ones, as the scan of
/// all ranges did; O(n) after the sort (a stack of the ranges still open).
fn spans(ranges: &[Range]) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut base = 0;
    for group in ranges.chunk_by(|a, b| a.len == b.len) {
        let mut open: Vec<usize> = Vec::new();
        let mut at = 0u64;
        let ends = group
            .iter()
            .map(|range| u64::from(range.low))
            .chain([u64::MAX]);
        for (index, until) in ends.enumerate() {
            // Codes `at..until` go to the latest open range that holds them.
            while at < until
                && let Some(&top) = open.last()
            {
                let Some(range) = group.get(top) else {
                    break;
                };
                let high = u64::from(range.high);
                if high < at {
                    open.pop();
                    continue;
                }
                let end = high.min(until - 1);
                if let (Ok(low), Ok(top_code)) = (u32::try_from(at), u32::try_from(end)) {
                    spans.push(Span {
                        len: range.len,
                        low,
                        high: top_code,
                        range: base + top,
                    });
                }
                at = end + 1;
                if end == high {
                    open.pop();
                }
            }
            if index < group.len() {
                at = at.max(until);
                open.push(index);
            }
        }
        base += group.len();
    }
    spans
}

/// UTF-16 units of big-endian bytes.
fn units(bytes: &[u8]) -> Vec<u16> {
    bytes
        .chunks(2)
        .map(|pair| match pair {
            [high, low] => u16::from_be_bytes([*high, *low]),
            [only] => u16::from(*only),
            _ => 0,
        })
        .collect()
}
