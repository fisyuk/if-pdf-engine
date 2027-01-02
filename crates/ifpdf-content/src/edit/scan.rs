//! The operator scanner: one pass over the unpacked stream with the `ifpdf-cos` lexer, the
//! operators and their places, inline images by length or `inline_end`. The scanner does not read
//! fonts and other resources: the caller gives the components of the named inline image space.
//!
use std::cell::RefCell;
use std::collections::BTreeSet;

use ifpdf_cos::lexer::{Lexer, NUMBER_DROPPED, REFERENCE_BEYOND, TokenKind, whitespace};
use ifpdf_model::{Category, Dict, Error, Name, Object};

use super::{Held, name_weight};
use crate::content::{Content, EndSearch, Row, inline_dict, inline_end, inline_get, inline_id};
use crate::events::Span;
use crate::inline_end::inline_length;

/// The names that a foreign buffer takes from its resources ([`super::buffer_names`]).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct BufferNames {
    /// A truncated token, or an inline image without an end.
    pub broken: bool,
    /// Each name once by its first use as an operand, and once as the space of an inline image, in
    /// the order of the content.
    pub names: Vec<NameUse>,
}

/// A resource name and the place of its first operator (from the first operand to the end of the
/// operator; for the space of an inline image, from `BI` to `ID`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NameUse {
    pub category: Category,
    pub name: Name,
    pub span: Span,
}

/// The result of a pass (R10).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Scan {
    /// The `q` depth at the end; an extra `Q` does not reduce it (as in the interpreter).
    pub depth: usize,
    /// The smallest `q` depth along the way: −1 means there was an extra `Q`.
    pub lowest: i64,
    /// `BT` is open at the end.
    pub text: bool,
    /// `BT` inside `BT` or `ET` without `BT`.
    pub text_unbalanced: bool,
    /// The `BMC`/`BDC` depth at the end.
    pub marks: usize,
    /// The smallest `BMC`/`BDC` depth: −1 means there was an extra `EMC`.
    pub lowest_marks: i64,
    /// The `BX` depth at the end.
    pub compat: usize,
    /// There was an extra `EX`.
    pub extra_ex: bool,
    /// A path is built and not painted at the end.
    pub path: bool,
    /// Operands without an operator at the end.
    pub operands: bool,
    /// A truncated token (a string, an array, a dictionary) or an inline image without an end.
    pub broken: bool,
    /// The stream touches the graphics state at the top level (an operator of [`TOUCH`] at `q`
    /// depth = 0, also inside `BT`).
    pub touches: bool,
    /// The resource names in the order of the content: each distinct name of a category once by its
    /// first place as an operand, and once as the space of an inline image. Later uses are not
    /// listed: [`super::operators`] gives every operator.
    pub names: Vec<NameUse>,
    /// The unknown operators outside `BX … EX`: the first 1,024 of them.
    pub unknown: Vec<Span>,
    /// The stream ends with a comment without an end-of-line (ISO 32000-2, 7.2.4): for a page, the
    /// last part of `/Contents` (the parts are joined with LF). The test stand counts such pages
    /// (the tail and the call part start with LF).
    pub comment: bool,
}

/// A stream operator for editing: the name, the operands and the place from the first operand to
/// the end of the operator. Extra `]`, `>>`, `{`, `}` are entries too (as in the scanner). `BI` is
/// the whole inline image `BI … EI` as one place (the tokens count it as one token), `operands` is
/// empty, the dictionary and the tail are in [`Inline`].
#[derive(Clone, Debug, PartialEq)]
pub struct OpRecord {
    pub name: Vec<u8>,
    pub operands: Vec<Object>,
    pub span: Span,
    pub inline: Option<Inline>,
}

/// An inline image: the dictionary (the tokens between `BI` and `ID`, without the null entries,
/// which are absent ones, ISO 32000-2 7.3.7; `None` if not parsed) and the tail, the bytes from
/// `ID` to the end of `EI` as in the stream.
#[derive(Clone, Debug, PartialEq)]
pub struct Inline {
    pub dict: Option<Dict>,
    pub tail: Vec<u8>,
}

/// Operators that change the graphics state after themselves (R10).
pub(crate) const TOUCH: [&[u8]; 32] = [
    b"cm", b"w", b"J", b"j", b"M", b"d", b"ri", b"i", b"gs", b"CS", b"cs", b"SC", b"SCN", b"sc",
    b"scn", b"G", b"g", b"RG", b"rg", b"K", b"k", b"Tc", b"Tw", b"Tz", b"TL", b"Tf", b"Tr", b"Ts",
    b"TD", b"\"", b"W", b"W*",
];

/// Content operators (ISO 32000-1, Annex A, Table A.1).
const KNOWN: [&[u8]; 73] = [
    b"b", b"B", b"b*", b"B*", b"BDC", b"BI", b"BMC", b"BT", b"BX", b"c", b"cm", b"CS", b"cs", b"d",
    b"d0", b"d1", b"Do", b"DP", b"EI", b"EMC", b"ET", b"EX", b"f", b"F", b"f*", b"G", b"g", b"gs",
    b"h", b"i", b"ID", b"j", b"J", b"K", b"k", b"l", b"m", b"M", b"MP", b"n", b"q", b"Q", b"re",
    b"RG", b"rg", b"ri", b"s", b"S", b"SC", b"sc", b"SCN", b"scn", b"sh", b"T*", b"Tc", b"Td",
    b"TD", b"Tf", b"Tj", b"TJ", b"TL", b"Tm", b"Tr", b"Ts", b"Tw", b"Tz", b"v", b"w", b"W", b"W*",
    b"y", b"'", b"\"",
];

/// At most as many places in [`Scan::unknown`].
pub(crate) const UNKNOWN: usize = 1024;

const CONSTRUCT: [&[u8]; 7] = [b"m", b"l", b"c", b"v", b"y", b"h", b"re"];
const PAINT: [&[u8]; 10] = [
    b"S", b"s", b"f", b"F", b"f*", b"B", b"B*", b"b", b"b*", b"n",
];

/// At most as many operands on the stack as in the interpreter.
const OPERANDS: usize = 128;

/// The operator flags in [`flags`].
const IS_KNOWN: u8 = 1;
const IS_TOUCH: u8 = 2;
const IS_CONSTRUCT: u8 = 4;
const IS_PAINT: u8 = 8;

/// The operator flags by the tables [`KNOWN`], [`TOUCH`], [`CONSTRUCT`], [`PAINT`]: one lookup in
/// an ordered dictionary instead of linear searches for every operator.
fn flags(word: &[u8]) -> u8 {
    static TABLE: std::sync::OnceLock<std::collections::BTreeMap<&'static [u8], u8>> =
        std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut table = std::collections::BTreeMap::new();
        for (list, flag) in [
            (&KNOWN[..], IS_KNOWN),
            (&TOUCH[..], IS_TOUCH),
            (&CONSTRUCT[..], IS_CONSTRUCT),
            (&PAINT[..], IS_PAINT),
        ] {
            for word in list {
                *table.entry(*word).or_insert(0) |= flag;
            }
        }
        table
    });
    table.get(word).copied().unwrap_or(0)
}

struct Pass<'c> {
    content: &'c Content,
    limits: &'c ifpdf_model::Limits,
    space: &'c dyn Fn(&Object) -> Option<usize>,
    scan: Scan,
    /// The searches for the end of the inline images of `content`.
    ends: EndSearch,
    operands: Vec<Object>,
    first: Option<usize>,
    /// The operator recording mode ([`records`]): a record is handed out at once, without a
    /// vector; `false` stops the pass.
    records: Option<&'c mut dyn FnMut(OpRecord) -> bool>,
    /// Takes each resource name and unknown operator as it is met; an error ends the pass. Records
    /// and tokens take none.
    keep: Option<&'c mut Keep<'c>>,
    failed: Option<Error>,
    /// The record receiver stopped the pass, or `keep` refused.
    stopped: bool,
}

/// What a pass hands to its receiver, with its place in the content.
enum Found {
    /// A use of a resource name: an operand, or the space of an inline image.
    Name {
        category: Category,
        name: Name,
        inline: bool,
        range: (usize, usize),
    },
    /// An operator that is not in [`KNOWN`], outside `BX … EX`.
    Unknown { range: (usize, usize) },
}

type Keep<'c> = dyn FnMut(Found) -> Result<(), Error> + 'c;

impl<'c> Pass<'c> {
    fn new(
        content: &'c Content,
        limits: &'c ifpdf_model::Limits,
        space: &'c dyn Fn(&Object) -> Option<usize>,
    ) -> Pass<'c> {
        Pass {
            content,
            limits,
            space,
            scan: Scan::default(),
            ends: EndSearch::default(),
            operands: Vec::new(),
            first: None,
            records: None,
            keep: None,
            failed: None,
            stopped: false,
        }
    }
}

/// A pass over `content` for the edits of the engine: the balance, and the distinct names without
/// their places; `Scan::names` and `Scan::unknown` stay empty. `space` is the components of the
/// inline image space by the `/CS` value that is neither a device name nor an array of a known
/// family (the name of a resource of this stream, `ICCBased`); `None` means unknown, the data end is
/// looked up by `EI`. Each name is kept once and charged to `held` before; what the set weighs is
/// given back at the end, as the caller charges what it keeps.
pub(crate) fn scan_content(
    content: &Content,
    limits: &ifpdf_model::Limits,
    space: &dyn Fn(&Object) -> Option<usize>,
    held: &RefCell<&mut Held>,
) -> Result<(Scan, BTreeSet<(Category, Name)>), Error> {
    let mut names = BTreeSet::new();
    let mut weight = 0;
    let mut keep = |found: Found| {
        let Found::Name { category, name, .. } = found else {
            return Ok(());
        };
        let size = name_weight(name.as_bytes().len());
        let used = (category, name);
        if !names.contains(&used) {
            held.borrow_mut().charge(size, None)?;
            weight += size;
            names.insert(used);
        }
        Ok(())
    };
    let (scan, failure) = keep_pass(content, limits, space, &mut keep);
    held.borrow_mut().release(weight);
    match failure {
        Some(failure) => Err(failure),
        None => Ok((scan, names)),
    }
}

/// The scan of `content` with its lists ([`super::scan`], [`super::scan_buffer`]): the names with
/// their first places and at most `unknown` unknown operators, all charged to `held` before they are
/// kept. A refused charge ends the pass: the scan is of what stands before it and is `broken`.
pub(crate) fn listed(
    content: &Content,
    limits: &ifpdf_model::Limits,
    space: &dyn Fn(&Object) -> Option<usize>,
    unknown: usize,
    held: &mut Held,
) -> (Scan, Option<Error>) {
    let mut seen = BTreeSet::new();
    let mut names = Vec::new();
    let mut places = Vec::new();
    let mut keep = |found: Found| {
        match found {
            Found::Name {
                category,
                name,
                inline,
                range: (from, to),
            } => {
                let key = (category, name.clone(), inline);
                if !seen.contains(&key) {
                    let size = name_weight(name.as_bytes().len()) + size_of::<NameUse>();
                    held.charge(size, None)?;
                    seen.insert(key);
                    names.push(NameUse {
                        category,
                        name,
                        span: content.span(from, to),
                    });
                }
            }
            Found::Unknown { range: (from, to) } => {
                if places.len() < unknown {
                    held.charge(size_of::<Span>(), None)?;
                    places.push(content.span(from, to));
                }
            }
        }
        Ok(())
    };
    let (scan, failure) = keep_pass(content, limits, space, &mut keep);
    let scan = Scan {
        names,
        unknown: places,
        broken: scan.broken || failure.is_some(),
        ..scan
    };
    (scan, failure)
}

/// The pass of a scan, which hands each name and each unknown operator to `keep`; the error of
/// `keep` that ended it, if any.
fn keep_pass(
    content: &Content,
    limits: &ifpdf_model::Limits,
    space: &dyn Fn(&Object) -> Option<usize>,
    keep: &mut Keep<'_>,
) -> (Scan, Option<Error>) {
    let mut each = |found: Found| keep(found);
    let mut pass = Pass {
        keep: Some(&mut each),
        ..Pass::new(content, limits, space)
    };
    pass.run();
    pass.scan.operands = !pass.operands.is_empty();
    (pass.scan, pass.failed)
}

/// The operators of a stream in order: the same pass as the scanner's: the same tokens and ends of
/// inline images. Each record is handed to `visit` at once (the pass memory does not grow with the
/// number of operators); if `visit` returned `false`, the pass is stopped. The result is (whether
/// the stream is truncated, whether the pass is stopped): a truncated stream gives the records up
/// to the place of the truncation.
pub(crate) fn records<'c>(
    content: &'c Content,
    limits: &'c ifpdf_model::Limits,
    space: &'c dyn Fn(&Object) -> Option<usize>,
    visit: &'c mut dyn FnMut(OpRecord) -> bool,
) -> (bool, bool) {
    let mut pass = Pass {
        records: Some(visit),
        ..Pass::new(content, limits, space)
    };
    pass.run();
    (pass.scan.broken, pass.stopped)
}

/// The tokens of a stream for the by-span edit (R14): the places `[start, end)` of the lexer tokens
/// in order; an inline image `BI … EI` is one token (the data end as in the scanner). Each is given
/// once and none is kept.
pub(crate) struct Lexemes<'c> {
    pass: Pass<'c>,
    at: usize,
}

/// A token or an inline image without an end.
#[derive(Debug)]
pub(crate) struct Truncated;

pub(crate) fn lexemes<'c>(
    content: &'c Content,
    limits: &'c ifpdf_model::Limits,
    space: &'c dyn Fn(&Object) -> Option<usize>,
) -> Lexemes<'c> {
    Lexemes {
        pass: Pass::new(content, limits, space),
        at: 0,
    }
}

impl Lexemes<'_> {
    /// The next token; `None` at the end. After an error nothing more is to be asked.
    pub(crate) fn next(&mut self) -> Result<Option<(usize, usize)>, Truncated> {
        let bytes: &[u8] = &self.pass.content.bytes;
        let Some(token) = Lexer::new(bytes, self.at).next().map_err(|_| Truncated)? else {
            return Ok(None);
        };
        let (start, mut end) = (token.span.start, token.span.end);
        if token.kind == TokenKind::Word && token.bytes(bytes) == b"BI" {
            end = self.pass.inline_image(start, end).ok_or(Truncated)?;
        }
        self.at = end;
        Ok(Some((start, end)))
    }
}

/// The tail of the stream after the last token (white-space and comments) ends with a comment
/// without a line end (ISO 32000-2, 7.2.4: a comment runs to CR or LF).
fn open_comment(rest: &[u8]) -> bool {
    let mut inside = false;
    for &byte in rest {
        match byte {
            b'\r' | b'\n' => inside = false,
            b'%' => inside = true,
            _ => {}
        }
    }
    inside
}

impl Pass<'_> {
    fn run(&mut self) {
        let bytes: &[u8] = &self.content.bytes;
        let mut at = 0usize;
        loop {
            if self.stopped {
                return;
            }
            let mut lexer = Lexer::new(bytes, at);
            let token = match lexer.next() {
                Ok(Some(token)) => token,
                Ok(None) => {
                    self.scan.comment = open_comment(bytes.get(at..).unwrap_or_default());
                    return;
                }
                Err(_) => {
                    // An unclosed string runs to the end of the stream.
                    self.scan.broken = true;
                    return;
                }
            };
            match token.kind {
                TokenKind::Word => {
                    let word = token.bytes(bytes);
                    match word {
                        b"true" | b"false" | b"null" => {
                            at = self.operand(lexer, token);
                        }
                        b"BI" => match self.inline_image(token.span.start, token.span.end) {
                            Some(next) => at = next,
                            None => return,
                        },
                        _ => {
                            at = token.span.end;
                            self.operator(word, token.span.start, token.span.end);
                        }
                    }
                }
                TokenKind::Number
                | TokenKind::Name
                | TokenKind::LiteralString
                | TokenKind::HexString
                | TokenKind::ArrayOpen
                | TokenKind::DictOpen => {
                    at = self.operand(lexer, token);
                    if self.scan.broken {
                        return;
                    }
                }
                TokenKind::ArrayClose
                | TokenKind::DictClose
                | TokenKind::BraceOpen
                | TokenKind::BraceClose => {
                    at = token.span.end;
                    let word = token.bytes(bytes);
                    self.operator(word, token.span.start, token.span.end);
                }
            }
        }
    }

    /// An operand onto the stack; the position after it. A truncated array or dictionary is the
    /// end. A number is read as the interpreter reads it under the gs reading (an integer beyond 64
    /// bits is a real), but where that drops operands the scan ends: its list would not be the
    /// interpreter's.
    fn operand(&mut self, mut lexer: Lexer<'_>, token: ifpdf_cos::lexer::Token) -> usize {
        let start = token.span.start;
        let read = if token.kind == TokenKind::Number {
            Object::operand_gs(&mut lexer, token, self.limits)
        } else {
            ifpdf_cos::operand(&mut lexer, token, self.limits)
        };
        let dropped = |warnings: &[ifpdf_model::Warning]| {
            warnings.iter().any(|warning| {
                warning.code == crate::run::GS_REPAIR
                    && (warning.text.ends_with(NUMBER_DROPPED)
                        || warning.text.ends_with(REFERENCE_BEYOND))
            })
        };
        match read {
            Ok((object, warnings)) if !dropped(&warnings) => {
                if self.first.is_none() {
                    self.first = Some(start);
                }
                if self.operands.len() >= OPERANDS {
                    self.operands.remove(0);
                }
                self.operands.push(object);
                lexer.position()
            }
            _ => {
                self.scan.broken = true;
                self.content.bytes.len()
            }
        }
    }

    fn operator(&mut self, word: &[u8], start: usize, end: usize) {
        let from = self.first.take().unwrap_or(start);
        let content = self.content;
        let operands = &self.operands;
        let scan = &mut self.scan;
        let flags = flags(word);
        if scan.depth == 0 && flags & IS_TOUCH != 0 {
            scan.touches = true;
        }
        match word {
            b"q" => scan.depth += 1,
            b"Q" => {
                if scan.depth == 0 {
                    scan.lowest = -1;
                } else {
                    scan.depth -= 1;
                }
            }
            b"BT" => {
                if scan.text {
                    scan.text_unbalanced = true;
                }
                scan.text = true;
            }
            b"ET" => {
                if !scan.text {
                    scan.text_unbalanced = true;
                }
                scan.text = false;
            }
            b"BMC" | b"BDC" => scan.marks += 1,
            b"EMC" => {
                if scan.marks == 0 {
                    scan.lowest_marks = -1;
                } else {
                    scan.marks -= 1;
                }
            }
            b"BX" => scan.compat += 1,
            b"EX" => {
                if scan.compat == 0 {
                    scan.extra_ex = true;
                } else {
                    scan.compat -= 1;
                }
            }
            _ => {}
        }
        if flags & IS_CONSTRUCT != 0 {
            scan.path = true;
        } else if flags & IS_PAINT != 0 {
            scan.path = false;
        }
        let stray = scan.compat == 0 && flags & IS_KNOWN == 0;
        let name_at = |index: usize| match operands.get(index) {
            Some(Object::Name(name)) => Some(name.clone()),
            _ => None,
        };
        let last = operands.len().checked_sub(1);
        let used = match word {
            b"Tf" => operands
                .len()
                .checked_sub(2)
                .and_then(name_at)
                .map(|name| (Category::Font, name)),
            b"Do" => last.and_then(name_at).map(|name| (Category::XObject, name)),
            b"gs" => last
                .and_then(name_at)
                .map(|name| (Category::ExtGState, name)),
            b"sh" => last.and_then(name_at).map(|name| (Category::Shading, name)),
            b"cs" | b"CS" => last
                .and_then(name_at)
                .filter(|name| {
                    !matches!(
                        name.as_bytes(),
                        b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK" | b"Pattern"
                    )
                })
                .map(|name| (Category::ColorSpace, name)),
            b"scn" | b"SCN" => last.and_then(name_at).map(|name| (Category::Pattern, name)),
            b"BDC" | b"DP" if operands.len() >= 2 => last
                .and_then(name_at)
                .map(|name| (Category::Properties, name)),
            _ => None,
        };
        let range = (from, end);
        let found = match used {
            Some((category, name)) => Some(Found::Name {
                category,
                name,
                inline: false,
                range,
            }),
            None => stray.then_some(Found::Unknown { range }),
        };
        if let Some(found) = found
            && let Some(keep) = &mut self.keep
            && let Err(failure) = keep(found)
        {
            self.failed = Some(failure);
            self.stopped = true;
        }
        match &mut self.records {
            Some(visit) => {
                let record = OpRecord {
                    name: word.to_vec(),
                    operands: std::mem::take(&mut self.operands),
                    span: content.span(from, end),
                    inline: None,
                };
                if !visit(record) {
                    self.stopped = true;
                }
            }
            None => self.operands.clear(),
        }
    }

    /// `BI … ID data EI`: the position after `EI`; no end gives `None` (truncated). The dictionary,
    /// the space and the data length are as in the interpreter (`ops.rs`, `inline_image`): the
    /// dictionary is the tokens up to `ID` as one `<< … >>` under the gs reading
    /// (`content::inline_dict`), the length is after `check_dict`.
    fn inline_image(&mut self, bi: usize, after_bi: usize) -> Option<usize> {
        let bytes: &[u8] = &self.content.bytes;
        // The operands before `BI` do not go to the operator (as in the interpreter).
        self.operands.clear();
        self.first = None;
        let Some((id_token, refuses)) = inline_id(self.content, after_bi) else {
            self.scan.broken = true;
            return None;
        };
        let region = bytes.get(after_bi..id_token.span.start).unwrap_or_default();
        let parsed = inline_dict(region, self.limits);
        let id_end = id_token.span.end;
        let data_start = if bytes.get(id_end).copied().is_some_and(whitespace) {
            id_end + 1
        } else {
            id_end
        };
        let expected = match &parsed {
            Some(dict) => {
                if let Some(Object::Name(name)) = inline_get(dict, b"CS", b"ColorSpace")
                    && crate::space::device(name.as_bytes(), true).is_none()
                    && !matches!(name.as_bytes(), b"I" | b"Indexed")
                    && let Some(keep) = &mut self.keep
                    && let Err(failure) = keep(Found::Name {
                        category: Category::ColorSpace,
                        name: name.clone(),
                        inline: true,
                        range: (bi, id_end),
                    })
                {
                    self.failed = Some(failure);
                    return None;
                }
                inline_length(dict, self.space)
            }
            None => None,
        };
        // The interpreter's end, so no image byte is read as an operator.
        let end = inline_end(
            self.content,
            &mut self.ends,
            refuses,
            data_start,
            parsed.as_ref(),
            expected,
        );
        // An operator glued to `EI` stands after the span of the image and is the next record.
        if end.row == Row::Missing {
            self.scan.broken = true;
            return None;
        }
        let next = end.next;
        if let Some(visit) = &mut self.records {
            let record = OpRecord {
                name: b"BI".to_vec(),
                operands: Vec::new(),
                span: self.content.span(bi, next),
                inline: Some(Inline {
                    dict: parsed,
                    tail: bytes
                        .get(id_token.span.start..next)
                        .unwrap_or_default()
                        .to_vec(),
                }),
            };
            if !visit(record) {
                self.stopped = true;
            }
        }
        Some(next)
    }
}
