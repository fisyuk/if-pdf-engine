//! An indirect object (§7.3.10) and a stream frame (§7.3.8): the boundaries on open, the value on
//! read.
//!
//! On open only the boundaries are checked: `N G obj`, the balance of parentheses and closed
//! strings, the stream frame by `/Length`, `endobj`. From the stream dictionary only `/Length` is
//! needed: a tolerant parse takes it out — the first occurrence, as Ghostscript does.
use std::ops::Range;

use crate::bytes::Bytes;
use crate::error::{Error, ErrorKind, Limits, Warning, malformed};
use crate::lexer::{self, Lexer, Token, TokenKind, boundary, whitespace};
use crate::object::{Body, Dict, ObjId, Object, Parsed, Stream, Values};
use crate::repair::{Repair, RepairKind};

/// `/Length` of a stream: a direct integer or a reference that the caller resolves.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Length {
    Direct(usize),
    Ref(ObjId),
    /// `/Length` is missing or is neither an integer nor a reference: a frame error, with the kind
    /// `length` the boundary is by `endstream` (R4).
    Missing,
}

/// Repairs of the body boundary and the stream frame enabled by the set.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Fix {
    pub(crate) length: bool,
    pub(crate) truncated: bool,
    pub(crate) endobj: bool,
    pub(crate) keyword: bool,
    pub(crate) generation: bool,
}

impl Fix {
    pub(crate) fn of(repair: Repair) -> Self {
        Self {
            length: repair.contains(RepairKind::Length),
            truncated: repair.contains(RepairKind::Truncated),
            endobj: repair.contains(RepairKind::Endobj),
            keyword: repair.contains(RepairKind::StreamKeyword),
            generation: repair.contains(RepairKind::Generation),
        }
    }

    fn frame(self) -> bool {
        self.length || self.truncated || self.endobj || self.keyword
    }
}

fn repaired(kind: RepairKind, what: &str, id: Option<ObjId>, at: usize) -> Warning {
    Warning::new(kind.code(), what).at(id, at)
}

/// The header and the value boundary of an indirect object.
#[derive(Clone, Debug)]
pub(crate) struct Head {
    pub(crate) id: ObjId,
    /// The first digit of N.
    pub(crate) start: usize,
    /// The tokens of the value: from `obj` to `endobj` or `stream`.
    pub(crate) value: Range<usize>,
    pub(crate) kind: HeadKind,
}

#[derive(Clone, Debug)]
pub(crate) enum HeadKind {
    /// The end `endobj`.
    Plain { end: usize },
    /// The stream dictionary and the end of the word `stream`.
    Stream {
        dict: Range<usize>,
        keyword: usize,
        length: Length,
    },
}

/// The stream frame: exactly `/Length` bytes of data and the end of the object.
#[derive(Clone, Debug)]
pub(crate) struct Frame {
    pub(crate) data: Range<usize>,
    pub(crate) end: usize,
    pub(crate) warnings: Vec<Warning>,
}

/// The end-of-body word whose positions are collected by one search (R8).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Word {
    Endstream,
    Endobj,
}

/// How the stream ends.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Closing {
    /// `endobj` is required.
    Endobj,
    /// An xref stream section: without `endobj` — `pdf.endobj`.
    Section,
}

fn bad_header() -> Error {
    malformed("unreadable object header N G obj")
}

/// The header and the value boundary of the object at `offset` with its warnings, apart because
/// few bodies have any; bytes beyond `limit` are not read.
/// `lenient` allows white space and comments before `N` (`pdf.xref_offset`).
pub(crate) fn scan(
    bytes: &[u8],
    offset: usize,
    limit: usize,
    expected: Option<ObjId>,
    lenient: bool,
) -> Result<(Head, Vec<Warning>), Error> {
    scan_with(bytes, offset, limit, expected, lenient, Fix::default())
}

/// [`scan`] with the repairs of the set: the kind `generation` — the generation of the header may
/// differ from the expected one (the number may not); the kind `endobj` — a value without `endobj`
/// ends before the header of the next body, `endstream` or the boundary `limit`
/// (`pdf.repair_endobj`).
pub(crate) fn scan_with(
    bytes: &[u8],
    offset: usize,
    limit: usize,
    expected: Option<ObjId>,
    lenient: bool,
    fix: Fix,
) -> Result<(Head, Vec<Warning>), Error> {
    let source = bytes.get(..limit.min(bytes.len())).unwrap_or_default();
    let mut lexer = Lexer::new(source, offset);
    let mut warnings = Vec::new();
    if !source.get(offset).is_some_and(u8::is_ascii_digit) {
        lexer.skip_trivia();
        if !lenient
            || lexer.position() == offset
            || !source.get(lexer.position()).is_some_and(u8::is_ascii_digit)
        {
            return Err(bad_header().at(expected, offset));
        }
        warnings.push(
            Warning::new(
                "pdf.xref_offset",
                "xref offset points to white-space or a comment before the object",
            )
            .at(expected, offset),
        );
    }
    let start = lexer.position();
    let header = |lexer: &mut Lexer<'_>| -> Option<(u32, u16)> {
        let number = lexer.next().ok()??;
        let generation = lexer.next().ok()??;
        let keyword = lexer.next().ok()??;
        if !number.is_unsigned(source)
            || !generation.is_unsigned(source)
            || !keyword.is_word(source, b"obj")
        {
            return None;
        }
        let number = u32::try_from(lexer::integer(number.bytes(source)).ok()?).ok()?;
        let generation = u16::try_from(lexer::integer(generation.bytes(source)).ok()?).ok()?;
        Some((number, generation))
    };
    let (number, generation) = header(&mut lexer)
        .filter(|(number, _)| *number != 0)
        .ok_or_else(|| bad_header().at(expected, start))?;
    let id = ObjId::new(number, generation);
    let other_gen = expected.is_some_and(|expected| {
        fix.generation && expected.num == id.num && expected.r#gen != id.r#gen
    });
    if !other_gen && expected.is_some_and(|expected| expected != id) {
        return Err(
            malformed("xref points to an object with a different number or generation")
                .at(expected, start),
        );
    }
    let value_start = lexer.position();
    let fail = |error: Error, at: usize| error.at(Some(id), at);

    // The balance of parentheses; a keyword at depth zero ends the value.
    let mut stack: Vec<TokenKind> = Vec::new();
    // The first top-level token and the number of values at that level.
    let mut top: (Option<Token>, usize) = (None, 0);
    let note = |top: &mut (Option<Token>, usize), token: Token| {
        top.1 += 1;
        if top.0.is_none() {
            top.0 = Some(token);
        }
    };
    if other_gen {
        warnings.push(repaired(
            RepairKind::Generation,
            "generation in the object body header does not match the xref entry",
            expected,
            start,
        ));
    }
    // The starts of the last two top-level tokens: `N G` before a foreign `obj` (the kind
    // `endobj`).
    let mut last_two: [Option<usize>; 2] = [None, None];
    let unclosed = |value_end: usize, mut warnings: Vec<Warning>| {
        warnings.push(repaired(
            RepairKind::Endobj,
            "object has no endobj",
            Some(id),
            value_end,
        ));
        let head = Head {
            id,
            start,
            value: value_start..value_end,
            kind: HeadKind::Plain { end: value_end },
        };
        (head, warnings)
    };
    loop {
        let position = lexer.position();
        let token = match lexer.next().map_err(|error| fail(error, position))? {
            Some(token) => token,
            None if fix.endobj && stack.is_empty() => {
                return Ok(unclosed(position, warnings));
            }
            None => return Err(fail(malformed("object has no endobj"), position)),
        };
        let at = token.span.start;
        if stack.is_empty() {
            last_two = [last_two[1], Some(at)];
        }
        match token.kind {
            TokenKind::DictOpen | TokenKind::ArrayOpen => {
                if stack.is_empty() {
                    note(&mut top, token.clone());
                }
                stack.push(token.kind);
                continue;
            }
            TokenKind::DictClose | TokenKind::ArrayClose => {
                let open = if token.kind == TokenKind::DictClose {
                    TokenKind::DictOpen
                } else {
                    TokenKind::ArrayOpen
                };
                if stack.pop() != Some(open) {
                    return Err(fail(malformed("unbalanced brackets in the object"), at));
                }
                continue;
            }
            TokenKind::Word => {}
            _ => {
                if stack.is_empty() {
                    note(&mut top, token);
                }
                continue;
            }
        }
        let word = token.bytes(source);
        let keyword = matches!(word, b"endobj" | b"stream" | b"obj" | b"endstream");
        if !keyword {
            if stack.is_empty() {
                note(&mut top, token);
            }
            continue;
        }
        if fix.endobj && stack.is_empty() && matches!(word, b"obj" | b"endstream") {
            // `obj` is a foreign header: the value ends before its `N G`.
            let end = match (word, last_two) {
                (b"obj", [Some(number), Some(_)]) => number,
                _ => at,
            };
            return Ok(unclosed(end.max(value_start), warnings));
        }
        if !stack.is_empty() || matches!(word, b"obj" | b"endstream") {
            return Err(fail(malformed("object has no endobj"), at));
        }
        let value = value_start..at;
        if word == b"endobj" {
            let head = Head {
                id,
                start,
                value,
                kind: HeadKind::Plain {
                    end: token.span.end,
                },
            };
            return Ok((head, warnings));
        }
        // `stream`: the value is exactly one dictionary.
        let dict = match &top {
            (Some(open), 1) if open.kind == TokenKind::DictOpen => open.span.start..at,
            _ => return Err(fail(malformed("stream dictionary is missing"), at)),
        };
        // A `/Length` error is at the frame (`Length::Missing`): with the kind `length` the
        // boundary is by `endstream` (R4).
        let length = stream_length(source, dict.clone()).unwrap_or(Length::Missing);
        let head = Head {
            id,
            start,
            value,
            kind: HeadKind::Stream {
                dict,
                keyword: token.span.end,
                length,
            },
        };
        return Ok((head, warnings));
    }
}

/// A tolerant parse of `/Length` of the stream dictionary: the first occurrence of the key at the
/// top level, a direct integer ≥ 0 or a reference. The other values of the dictionary are checked
/// by `get`.
fn stream_length(source: &[u8], dict: Range<usize>) -> Result<Length, Error> {
    let missing = || malformed("missing or invalid /Length of the stream");
    let mut lexer = Lexer::new(source.get(..dict.end).unwrap_or_default(), dict.start);
    lexer.next()?; // `<<`
    let mut key = true;
    while let Some(token) = lexer.next()? {
        if token.kind == TokenKind::DictClose {
            break;
        }
        if !key {
            skip_item(&mut lexer, &token)?;
            key = true;
            continue;
        }
        if token.kind != TokenKind::Name {
            skip_item(&mut lexer, &token)?;
            continue;
        }
        key = false;
        let raw = token.bytes(source).get(1..).unwrap_or_default();
        if lexer::name(raw).ok().as_deref() != Some(b"Length") {
            continue;
        }
        let value = lexer.next()?.ok_or_else(missing)?;
        if !value.is_integer(source) {
            return Err(missing());
        }
        if let Some((number, generation)) =
            reference_after(&mut lexer, &value).map_err(|_| missing())?
        {
            return Ok(Length::Ref(ObjId::new(number, generation)));
        }
        let length = lexer::integer(value.bytes(source)).map_err(|_| missing())?;
        return usize::try_from(length)
            .map(Length::Direct)
            .map_err(|_| missing());
    }
    Err(missing())
}

/// If `G R` follows the integer `first`, move the lexer past them and return the reference.
fn reference_after(lexer: &mut Lexer<'_>, first: &Token) -> Result<Option<(u32, u16)>, Error> {
    let source = lexer.source();
    let mut ahead = lexer.clone();
    let (Some(second), Some(third)) = (ahead.next().ok().flatten(), ahead.next().ok().flatten())
    else {
        return Ok(None);
    };
    if !second.is_integer(source) || !third.is_word(source, b"R") {
        return Ok(None);
    }
    *lexer = ahead;
    let number = first
        .is_unsigned(source)
        .then(|| lexer::integer(first.bytes(source)).ok())
        .flatten()
        .and_then(|value| u32::try_from(value).ok());
    let generation = second
        .is_unsigned(source)
        .then(|| lexer::integer(second.bytes(source)).ok())
        .flatten()
        .and_then(|value| u16::try_from(value).ok());
    match (number, generation) {
        (Some(number), Some(generation)) => Ok(Some((number, generation))),
        _ => Err(malformed("invalid reference N G R")),
    }
}

/// Skip a value that starts with the token `token`.
fn skip_item(lexer: &mut Lexer<'_>, token: &Token) -> Result<(), Error> {
    match token.kind {
        TokenKind::DictOpen | TokenKind::ArrayOpen => {
            let mut depth = 1usize;
            while depth > 0 {
                let Some(token) = lexer.next()? else {
                    return Ok(());
                };
                match token.kind {
                    TokenKind::DictOpen | TokenKind::ArrayOpen => depth += 1,
                    TokenKind::DictClose | TokenKind::ArrayClose => depth -= 1,
                    _ => {}
                }
            }
        }
        _ if token.is_integer(lexer.source()) => {
            let _ = reference_after(lexer, token);
        }
        _ => {}
    }
    Ok(())
}

/// The stream frame after the word `stream` (§7.3.8.1, Table 5):
/// - `stream`, then CRLF or LF; spaces before the EOL — `pdf.stream_keyword`;
/// - the data is exactly `length` bytes;
/// - an optional EOL and `endstream`; more white space — `pdf.stream_end`;
/// - white space and comments (§7.2.4), then `endobj`.
pub(crate) fn frame(
    bytes: &[u8],
    head: &Head,
    keyword: usize,
    length: usize,
    limit: usize,
    closing: Closing,
) -> Result<Frame, Error> {
    let id = Some(head.id);
    let source = bytes.get(..limit.min(bytes.len())).unwrap_or_default();
    let mut warnings = Vec::new();
    let spaces = source
        .get(keyword..)
        .unwrap_or_default()
        .iter()
        .take_while(|byte| **byte == b' ')
        .count();
    let eol = keyword + spaces;
    let rest = source.get(eol..).unwrap_or_default();
    let start = if rest.starts_with(b"\r\n") {
        eol + 2
    } else if rest.starts_with(b"\n") {
        eol + 1
    } else {
        return Err(malformed("missing end-of-line after stream").at(id, keyword));
    };
    if spaces > 0 {
        warnings.push(
            Warning::new(
                "pdf.stream_keyword",
                "spaces between stream and end-of-line",
            )
            .at(id, keyword),
        );
    }
    let end = start
        .checked_add(length)
        .filter(|end| *end <= source.len())
        .ok_or_else(|| malformed("/Length is beyond the stream boundary").at(id, start))?;
    let padding = source
        .get(end..)
        .unwrap_or_default()
        .iter()
        .take_while(|byte| whitespace(**byte))
        .count();
    let after = end + padding;
    if !keyword_at(source, after, b"endstream") {
        return Err(malformed("/Length does not match the endstream boundary").at(id, end));
    }
    let eol = source.get(end..after).unwrap_or_default();
    if !matches!(eol, b"" | b"\r" | b"\n" | b"\r\n") {
        warnings.push(
            Warning::new(
                "pdf.stream_end",
                "white-space before endstream beyond one EOL",
            )
            .at(id, end),
        );
    }
    let closed = after + b"endstream".len();
    // A comment is a white-space character (§7.2.4).
    let mut gap = 0;
    loop {
        let rest = source.get(closed + gap..).unwrap_or_default();
        let spaces = rest.iter().take_while(|byte| whitespace(**byte)).count();
        gap += spaces;
        if rest.get(spaces) != Some(&b'%') {
            break;
        }
        gap += rest
            .get(spaces..)
            .unwrap_or_default()
            .iter()
            .take_while(|byte| **byte != b'\r' && **byte != b'\n')
            .count();
    }
    let object_end = if keyword_at(source, closed + gap, b"endobj") {
        closed + gap + b"endobj".len()
    } else if closing == Closing::Section {
        warnings.push(Warning::new("pdf.endobj", "xref stream has no endobj").at(id, closed));
        closed
    } else {
        return Err(malformed("stream has no endobj after endstream").at(id, closed));
    };
    Ok(Frame {
        data: start..end,
        end: object_end,
        warnings,
    })
}

/// A frame error at `Length::Missing`: as before on open.
pub(crate) fn missing_length(head: &Head) -> Error {
    let at = match &head.kind {
        HeadKind::Stream { dict, .. } => dict.start,
        HeadKind::Plain { .. } => head.start,
    };
    malformed("missing or invalid /Length of the stream").at(Some(head.id), at)
}

/// How far the frame of a body may reach ([`frame_fixed`]).
pub(crate) enum Reach<'a> {
    /// The body was read by an entry of a readable table, and `limit` is the next table offset or
    /// the start of a section: not past `limit`.
    Table,
    /// The body was found by a scan, and `limit` is the next header, which may lie inside the data:
    /// past it as far as the room the bodies of the file share ([`room`]) pays.
    Scan(&'a mut usize),
}

/// The bytes the scanned bodies of a file of `len` bytes may take past the next header of the scan,
/// all together: 4 lengths, so an uncompressed file inside a file, each level of which takes at
/// most one, is read whole four levels deep, and a file whose streams all reach over the others
/// gives no more than 5 lengths of raw bytes.
pub(crate) fn room(len: usize) -> usize {
    len.saturating_mul(4)
}

/// The stream frame with the repairs of the set (R4). First by the standard ([`frame`]); if that
/// fails — by the kinds:
/// - `stream_keyword`: one CR after `stream` — the data starts at the byte after it;
/// - a correct `/Length` (EOL and `endstream` after the data) is taken; no `endobj` — the kind
///   `endobj`;
/// - `length`: a correct `/Length`, no `endstream`, there is `endobj` — the data by `/Length`;
///   otherwise up to the first `endstream` after `stream`, without one EOL before it;
/// - `truncated`: no `endstream` up to the end of the file — the data is empty, the body runs to
///   the end of the file.
///
/// With [`Reach::Table`] an `endstream` beyond `limit` is foreign. Then with the kind `truncated` for
/// a stream without `endstream`:
/// - there is `endobj` before `limit` — the data up to it, without one EOL (so does gs);
/// - no `endobj` — the data up to `limit`, without one EOL; but a whole `/Length` and neither
///   `endstream` nor `endobj` to the end of the file — the data is empty (so gs reads:
///   `tt_last_noendobj_*`).
///
/// With [`Reach::Scan`] the body pays for what it takes past `limit` from the room: its data, by
/// whatever rule their end was found, and the white space and comments looked at after the end by
/// `/Length` and after the closing keyword, also when that reading is then not taken. The look stops
/// with the room. A body without room is refused, not read by another rule, and pays only for that
/// look.
///
/// `find(word, at)` is the first word not earlier than `at` (the positions are collected by one
/// search, R8); its error (a limit) is a frame error.
#[allow(clippy::too_many_arguments)]
pub(crate) fn frame_fixed(
    bytes: &[u8],
    head: &Head,
    keyword: usize,
    length: Result<usize, Error>,
    limit: usize,
    mut reach: Reach<'_>,
    fix: Fix,
    find: &mut dyn FnMut(Word, usize) -> Result<Option<usize>, Error>,
) -> Result<Frame, Error> {
    let standard = length
        .clone()
        .and_then(|length| frame(bytes, head, keyword, length, limit, Closing::Endobj));
    let error = match standard {
        Ok(frame) => return Ok(frame),
        Err(error) => error,
    };
    if error.kind != ErrorKind::Malformed
        || !fix.frame()
        || length
            .as_ref()
            .is_err_and(|error| error.kind != ErrorKind::Malformed)
    {
        return Err(error);
    }
    let id = Some(head.id);
    let mut warnings = Vec::new();
    let table = matches!(reach, Reach::Table);
    let bytes = if table {
        bytes.get(..limit).unwrap_or(bytes)
    } else {
        bytes
    };
    let no_room = || {
        malformed(
            "the stream reaches over the bodies of other objects, by /Length or to its endstream, \
             further than the 4 lengths of the file that all streams may take together",
        )
        .at(id, head.start)
    };
    let spaces = bytes
        .get(keyword..)
        .unwrap_or_default()
        .iter()
        .take_while(|byte| **byte == b' ')
        .count();
    let eol = keyword + spaces;
    let rest = bytes.get(eol..).unwrap_or_default();
    let start = if rest.starts_with(b"\r\n") {
        eol + 2
    } else if rest.starts_with(b"\n") {
        eol + 1
    } else if rest.starts_with(b"\r") && fix.keyword {
        warnings.push(repaired(
            RepairKind::StreamKeyword,
            "single CR after stream",
            id,
            keyword,
        ));
        eol + 1
    } else {
        return Err(error);
    };
    if spaces > 0 {
        warnings.push(
            Warning::new(
                "pdf.stream_keyword",
                "white-space between stream and end-of-line",
            )
            .at(id, keyword),
        );
    }
    let integer = length.is_ok();
    let by_length = length
        .ok()
        .and_then(|length| start.checked_add(length))
        .filter(|end| *end <= bytes.len());
    // One EOL before the data boundary is not part of the data (V-0.3).
    let before = |end: usize| {
        let eol = match bytes.get(start..end) {
            Some([.., b'\r', b'\n']) => 2,
            Some([.., b'\r' | b'\n']) => 1,
            _ => 0,
        };
        end - eol
    };
    // The word is entirely inside the body: with a table, a word beyond `limit` is foreign.
    let inside = |found: Option<usize>, word: &[u8]| {
        found.filter(|at| {
            at.checked_add(word.len())
                .is_some_and(|end| end <= bytes.len())
        })
    };
    let endstream_after = |end: usize| {
        let eol = match bytes.get(end..) {
            Some([b'\r', b'\n', ..]) => 2,
            Some([b'\r' | b'\n', ..]) => 1,
            _ => 0,
        };
        keyword_at(bytes, end + eol, b"endstream").then_some(end + eol + b"endstream".len())
    };
    let by_endstream = by_length.and_then(|end| Some((end, endstream_after(end)?)));
    // The end by `/Length` with `endobj` after white space and comments, and the place of `endobj`.
    let by_endobj = match by_length {
        Some(end) if by_endstream.is_none() => {
            let gap = look(bytes, end, limit, &mut reach).ok_or_else(no_room)?;
            keyword_at(bytes, gap, b"endobj").then_some((end, gap))
        }
        _ => None,
    };
    let (data_end, closed, fixed) = match by_endstream {
        Some((end, closed)) => (end, closed, false),
        None if fix.length
            && let Some((end, _)) = by_endobj =>
        {
            (end, end, true)
        }
        // A correct `/Length` without `endstream` but with `endobj` — only the kind `length`.
        None if by_endobj.is_some() => return Err(error),
        None => match inside(find(Word::Endstream, start)?, b"endstream") {
            Some(found) if fix.length => (before(found), found + b"endstream".len(), true),
            None if fix.truncated && table => {
                let (data_end, end, what) = match inside(find(Word::Endobj, start)?, b"endobj") {
                    Some(found) => (
                        before(found),
                        found + b"endobj".len(),
                        "stream has no endstream: data up to endobj",
                    ),
                    None if integer
                        && find(Word::Endstream, start)?.is_none()
                        && find(Word::Endobj, start)?.is_none() =>
                    {
                        (
                            start,
                            bytes.len(),
                            "stream cut off by the end of the file: data is empty",
                        )
                    }
                    None => (
                        before(bytes.len()),
                        bytes.len(),
                        "stream has no endstream: data up to the next object of the table",
                    ),
                };
                warnings.push(repaired(RepairKind::Truncated, what, id, start));
                return Ok(Frame {
                    data: start..data_end,
                    end,
                    warnings,
                });
            }
            None if fix.truncated => {
                warnings.push(repaired(
                    RepairKind::Truncated,
                    "stream cut off by the end of the file: data is empty",
                    id,
                    start,
                ));
                return Ok(Frame {
                    data: start..start,
                    end: bytes.len(),
                    warnings,
                });
            }
            _ => return Err(error),
        },
    };
    if fixed {
        warnings.push(repaired(
            RepairKind::Length,
            "stream boundary by endstream, not by /Length",
            id,
            start,
        ));
    }
    let past = data_end.saturating_sub(limit.max(start));
    if let Reach::Scan(left) = &mut reach {
        **left = left.checked_sub(past).ok_or_else(no_room)?;
    }
    let gap = match by_endobj {
        // The same white space is not paid twice.
        Some((end, gap)) if end == closed => gap,
        _ => match look(bytes, closed, limit, &mut reach) {
            Some(gap) => gap,
            None => {
                if let Reach::Scan(left) = &mut reach {
                    **left += past;
                }
                return Err(no_room());
            }
        },
    };
    let end = if keyword_at(bytes, gap, b"endobj") {
        gap + b"endobj".len()
    } else if fix.endobj {
        warnings.push(repaired(
            RepairKind::Endobj,
            "stream has no endobj",
            id,
            closed,
        ));
        closed
    } else {
        return Err(malformed("stream has no endobj after endstream").at(id, closed));
    };
    Ok(Frame {
        data: start..data_end,
        end,
        warnings,
    })
}

/// The end of the white space and comments (§7.2.4) from `at`. What lies past `limit` is paid from
/// the room of `reach`; `None`: the room ended before them.
fn look(source: &[u8], at: usize, limit: usize, reach: &mut Reach<'_>) -> Option<usize> {
    let Reach::Scan(left) = reach else {
        return skip_gap(source, at, source.len());
    };
    let free = at.max(limit);
    let gap = skip_gap(source, at, free.saturating_add(**left));
    match gap {
        Some(gap) => **left -= gap.saturating_sub(free),
        None => **left = 0,
    }
    gap
}

/// The end of the white space and comments (§7.2.4) from `at`; bytes from `bound` on are not
/// skipped, and `None` says that some stand there.
fn skip_gap(source: &[u8], at: usize, bound: usize) -> Option<usize> {
    let within = source.get(..bound).unwrap_or(source);
    let mut at = at;
    loop {
        let rest = within.get(at..).unwrap_or_default();
        at += rest.iter().take_while(|byte| whitespace(**byte)).count();
        match source.get(at) {
            Some(byte) if at >= bound && (whitespace(*byte) || *byte == b'%') => return None,
            Some(b'%') => {}
            _ => return Some(at),
        }
        let rest = within.get(at..).unwrap_or_default();
        at += rest
            .iter()
            .take_while(|byte| **byte != b'\r' && **byte != b'\n')
            .count();
        // A comment goes on at the bound.
        if at >= bound && at < source.len() {
            return None;
        }
    }
}

/// The keyword `word` at `at`, followed by a token boundary or the end.
fn keyword_at(source: &[u8], at: usize, word: &[u8]) -> bool {
    source.get(at..).is_some_and(|rest| rest.starts_with(word))
        && source
            .get(at + word.len())
            .is_none_or(|byte| boundary(*byte))
}

/// The value of a direct object by the boundary checked on open; its own limit
/// `Limits::value_items`.
#[cfg(test)]
pub(crate) fn parse(
    bytes: &Bytes,
    head: &Head,
    data: Option<Range<usize>>,
    limits: &Limits,
) -> Result<Parsed, Error> {
    parse_counted(
        bytes,
        head,
        data,
        limits,
        &mut limits.value_items.clone(),
        false,
    )
}

/// The same counted in `items_left` — the remainder of the items of a value or of the shared open
/// counter; `numbers` — the set holds `RepairKind::Number`.
pub(crate) fn parse_counted(
    bytes: &Bytes,
    head: &Head,
    data: Option<Range<usize>>,
    limits: &Limits,
    items_left: &mut usize,
    numbers: bool,
) -> Result<Parsed, Error> {
    let id = Some(head.id);
    match (&head.kind, data) {
        (HeadKind::Plain { .. }, _) => {
            let source = bytes.get(..head.value.end).unwrap_or_default();
            let mut values = Values::new(Lexer::new(source, head.value.start), id, limits, |at| at)
                .sharing(*items_left)
                .numbers(numbers);
            let object = values.single();
            *items_left = values.items_left;
            Ok(Parsed {
                body: Body::Object(object?),
                warnings: values.warnings,
                items: 1,
            })
        }
        (HeadKind::Stream { dict, .. }, Some(data)) => {
            let source = bytes.get(..dict.end).unwrap_or_default();
            let mut values = Values::new(Lexer::new(source, dict.start), id, limits, |at| at)
                .sharing(*items_left)
                .numbers(numbers);
            let parsed = values.single();
            *items_left = values.items_left;
            let Object::Dict(dict) = parsed? else {
                return Err(malformed("stream dictionary is missing").at(id, dict.start));
            };
            Ok(Parsed {
                body: Body::Stream(Stream {
                    dict,
                    data: bytes.slice(data),
                }),
                warnings: values.warnings,
                items: 1,
            })
        }
        (HeadKind::Stream { dict, .. }, None) => {
            Err(malformed("no stream frame").at(id, dict.start))
        }
    }
}

/// A dictionary entirely on `range`: structural dictionaries are parsed on open, counted in the
/// shared counter of items `items_left`.
pub(crate) fn dictionary(
    bytes: &[u8],
    range: Range<usize>,
    object: Option<ObjId>,
    limits: &Limits,
    items_left: &mut usize,
) -> Result<(Dict, Vec<Warning>), Error> {
    let source = bytes.get(..range.end).unwrap_or_default();
    let mut values =
        Values::new(Lexer::new(source, range.start), object, limits, |at| at).sharing(*items_left);
    let parsed = values.single();
    *items_left = values.items_left;
    match parsed? {
        Object::Dict(dict) => Ok((dict, values.warnings)),
        _ => Err(malformed("PDF dictionary expected").at(object, range.start)),
    }
}

#[cfg(test)]
mod tests;
