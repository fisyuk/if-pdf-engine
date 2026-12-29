//! The unpacked content stream and the places in it.
//!
//! The `/Contents` parts are one stream (Table 30, §7.7.3.3): the parts are joined by one LF byte,
//! so a part boundary is a token separator (O1: a number torn by a boundary is two tokens, class
//! 2). A place is translated back into 'part, offset'.
use std::sync::Arc;

use ifpdf_cos::lexer::{Lexer, Token, TokenKind, whitespace};
use ifpdf_model::{Dict, Object};

use crate::events::{Pos, Span, StreamRef};

/// The stream for execution: the bytes and the starts of the parts.
#[derive(Debug)]
pub(crate) struct Content {
    pub(crate) bytes: Arc<[u8]>,
    /// The start of each part in `bytes` and its stream; for a form and the others, one part with
    /// 0.
    parts: Vec<(usize, StreamRef)>,
    /// The stream for places when there are no parts (an empty `/Contents`).
    fallback: StreamRef,
}

impl Content {
    /// One stream of an object.
    pub(crate) fn single(bytes: Arc<[u8]>, stream: StreamRef) -> Content {
        Content {
            bytes,
            parts: vec![(0, stream)],
            fallback: stream,
        }
    }

    /// The `/Contents` parts joined by LF.
    pub(crate) fn joined(parts: Vec<(Arc<[u8]>, StreamRef)>, fallback: StreamRef) -> Content {
        if parts.len() == 1 {
            let mut parts = parts;
            if let Some((bytes, stream)) = parts.pop() {
                return Content::single(bytes, stream);
            }
            return Content::single(Arc::from(&b""[..]), fallback);
        }
        let total = parts
            .iter()
            .map(|(bytes, _)| bytes.len() + 1)
            .sum::<usize>();
        let mut joined = Vec::with_capacity(total);
        let mut starts = Vec::with_capacity(parts.len());
        for (index, (bytes, stream)) in parts.iter().enumerate() {
            if index > 0 {
                joined.push(b'\n');
            }
            starts.push((joined.len(), *stream));
            joined.extend_from_slice(bytes);
        }
        Content {
            bytes: joined.into(),
            parts: starts,
            fallback,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.bytes.len()
    }

    /// The number of the part where `offset` lies.
    fn part(&self, offset: usize) -> Option<usize> {
        let at = self.parts.partition_point(|(start, _)| *start <= offset);
        at.checked_sub(1)
    }

    /// The place of byte `offset` of the joined stream.
    pub(crate) fn pos(&self, offset: usize) -> Pos {
        match self.part(offset).and_then(|index| self.parts.get(index)) {
            Some((start, stream)) => Pos {
                stream: *stream,
                offset: (offset - start) as u64,
            },
            None => Pos {
                stream: self.fallback,
                offset: offset as u64,
            },
        }
    }

    pub(crate) fn span(&self, from: usize, to: usize) -> Span {
        Span {
            from: self.pos(from),
            to: self.pos(to),
        }
    }

    /// Whether `from` and the last byte `to - 1` lie in different parts: the token is torn by a
    /// part boundary.
    pub(crate) fn crosses(&self, from: usize, to: usize) -> bool {
        to > from + 1 && self.part(from) != self.part(to - 1)
    }

    /// Whether `offset` stands in the last part (or there are no parts).
    pub(crate) fn in_last_part(&self, offset: usize) -> bool {
        match self.part(offset) {
            Some(index) => index + 1 >= self.parts.len(),
            None => true,
        }
    }
}

/// How an inline image ends. ISO 32000-2 §8.9.7: `L` or `Length` is the length of the data
/// between `ID` and `EI`, and those bytes are stream data; §7.3.8.2: too much or too little of
/// them is an error. The rows are tried in this order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Row {
    /// `EI` follows the data: the W·H bytes of an unfiltered image whatever `/L` says, or the
    /// bytes of a filtered image or one of unknown length up to the place its `/L` names where
    /// that holds ([`length_place`]), else before the first `EI`.
    Whole,
    /// `EI` after the W·H bytes is glued to an operator without operands, the span of that
    /// operator (gs reads `EIQ` as `EI Q`).
    Glued { from: usize, to: usize },
    /// `/L` holds (`EI` after optional white-space at its end) and is less than W·H: the data are
    /// those bytes, drawn as short data.
    Short,
    /// This many bytes between the W·H bytes and `EI`, no `BI` among them unless `/L` holds: they
    /// are data and not run as operators, as gs does.
    Excess(usize),
    /// The first `EI` comes before the W·H bytes: they are taken past it, or up to the end of the
    /// stream.
    PastEi,
    /// No `EI` before the next `BI` or before the end of a stream that goes on: the content is
    /// read on right after the W·H bytes, as gs.
    NoEi,
    /// No `EI` to the end of the stream (class 2 for full data).
    Missing,
    /// W·H is over the address space: the image ends at the first `EI` and is not drawn.
    Unsized,
}

/// The end of an inline image.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct InlineEnd {
    /// The data are `data_start..data_end`.
    pub(crate) data_end: usize,
    /// Where the content goes on.
    pub(crate) next: usize,
    pub(crate) row: Row,
    /// A boundary of the `/Contents` parts lies inside the data, right after `ID` or in a string
    /// of the dictionary ([`inline_id`]): the image is not drawn. One between two tokens, up to
    /// `ID` or between the data and `EI`, is legal (Table 31).
    pub(crate) cut: bool,
}

/// A white-space run of this many bytes and more is looked up, not walked ([`EndSearch`]).
const LONG_RUN: usize = 64;

/// What the ends of the earlier inline images of one stream have already told: the images of a
/// hostile stream do not scan the same far bytes once each.
#[derive(Debug, Default)]
pub(crate) struct EndSearch {
    /// The last search for `EI`: its start and what it found. The place answers every start up to
    /// it, "none" every later start.
    ei: Option<(usize, Option<usize>)>,
    /// The white-space runs of [`LONG_RUN`] bytes and more in order, built at the first walk that
    /// is longer.
    runs: Option<Vec<(usize, usize)>>,
    /// The bytes looked at, for the test of the linear search.
    #[cfg(test)]
    looked: usize,
}

impl EndSearch {
    fn look(&mut self, count: usize) {
        #[cfg(test)]
        {
            self.looked += count;
        }
        #[cfg(not(test))]
        let _ = count;
    }

    /// The first byte at or after `at` that is not white-space, or the end of the stream.
    fn skip_white(&mut self, bytes: &[u8], at: usize) -> usize {
        let near = bytes
            .get(at..)
            .unwrap_or_default()
            .iter()
            .take(LONG_RUN)
            .take_while(|byte| whitespace(**byte))
            .count();
        self.look(near + 1);
        if near < LONG_RUN {
            return at + near;
        }
        if self.runs.is_none() {
            self.look(bytes.len());
        }
        let runs = self.runs.get_or_insert_with(|| long_runs(bytes));
        let index = runs.partition_point(|(_, end)| *end <= at);
        runs.get(index).map_or(at + near, |(_, end)| *end)
    }

    /// The place after `EI` as a token after optional white-space at `at`.
    fn ei_at(&mut self, bytes: &[u8], at: usize) -> Option<usize> {
        let start = self.skip_white(bytes, at);
        ei_token(bytes, start).then_some(start + 2)
    }

    /// The first `EI` from `start`: at `start` itself or after white-space, then a token boundary.
    fn ei(&mut self, bytes: &[u8], start: usize) -> Option<usize> {
        if ei_token(bytes, start) {
            return Some(start);
        }
        if let Some((from, at)) = self.ei
            && start >= from
            && at.is_none_or(|at| start <= at)
        {
            return at;
        }
        let mut index = start;
        let mut found = None;
        while let Some(offset) = bytes
            .get(index..)
            .and_then(|rest| rest.windows(2).position(|pair| pair == b"EI"))
        {
            let at = index + offset;
            let before = at.checked_sub(1).and_then(|prior| bytes.get(prior));
            if before.copied().is_some_and(whitespace) && ei_token(bytes, at) {
                found = Some(at);
                break;
            }
            index = at + 1;
        }
        self.look(found.unwrap_or(bytes.len()).saturating_sub(start));
        self.ei = Some((start, found));
        found
    }

    /// Whether the token `BI` stands in `from..to`.
    fn bi(&mut self, bytes: &[u8], from: usize, to: usize) -> bool {
        let boundary = |byte: Option<&u8>| byte.is_none_or(|b| ifpdf_cos::lexer::boundary(*b));
        let mut index = from;
        while let Some(offset) = bytes
            .get(index..to)
            .and_then(|rest| rest.windows(2).position(|pair| pair == b"BI"))
        {
            let at = index + offset;
            let starts = at == from || boundary(at.checked_sub(1).and_then(|p| bytes.get(p)));
            if starts && boundary(bytes.get(at + 2)) {
                self.look(at - from);
                return true;
            }
            index = at + 1;
        }
        self.look(to.saturating_sub(from));
        false
    }
}

/// The white-space runs of [`LONG_RUN`] bytes and more.
fn long_runs(bytes: &[u8]) -> Vec<(usize, usize)> {
    let mut runs = Vec::new();
    let mut start = 0;
    for run in bytes.chunk_by(|a, b| whitespace(*a) == whitespace(*b)) {
        let end = start + run.len();
        if run.len() >= LONG_RUN && run.first().copied().is_some_and(whitespace) {
            runs.push((start, end));
        }
        start = end;
    }
    runs
}

/// `EI` at `at`, then white-space, a delimiter or the end.
fn ei_token(bytes: &[u8], at: usize) -> bool {
    bytes.get(at..at + 2) == Some(b"EI")
        && bytes
            .get(at + 2)
            .is_none_or(|byte| ifpdf_cos::lexer::boundary(*byte))
}

/// The operator without operands glued to `EI` that ends at `from`: the place after it.
fn glued_operator(bytes: &[u8], from: usize) -> Option<usize> {
    // The longest such operator has three bytes.
    let near = bytes.get(from..bytes.len().min(from + 4))?;
    let length = near
        .iter()
        .position(|byte| ifpdf_cos::lexer::boundary(*byte))
        .unwrap_or(near.len());
    near.get(..length)
        .is_some_and(crate::ops::no_operands)
        .then_some(from + length)
}

/// The `ID` token of the inline image whose dictionary starts at `from` (after `BI`), and the
/// place from which a boundary of the `/Contents` parts refuses the image. The parts are divided
/// only between lexical tokens (ISO 32000-2 Table 31), so a boundary between two tokens up to `ID`
/// is legal; one inside a string would change its bytes by the line feed of the join, and one right
/// after `ID` is left to the reader, where gs draws no image. The place is the start of the first
/// string a boundary crosses, else the first byte of `ID`.
pub(crate) fn inline_id(content: &Content, from: usize) -> Option<(Token, usize)> {
    let bytes: &[u8] = &content.bytes;
    let mut lexer = Lexer::new(bytes, from);
    let mut torn = None;
    loop {
        let token = lexer.next().ok()??;
        if token.is_word(bytes, b"ID") {
            let refuses = torn.unwrap_or(token.span.start);
            return Some((token, refuses));
        }
        if torn.is_none()
            && matches!(token.kind, TokenKind::LiteralString | TokenKind::HexString)
            && content.crosses(token.span.start, token.span.end)
        {
            torn = Some(token.span.start);
        }
    }
}

/// The place where `L` or `Length` of an inline image ends its data from `data_start` (§8.9.7):
/// anything but an integer from 0 up is no length. With ASCIIHexDecode or ASCII85Decode as the
/// first filter of the array, by the full name or the abbreviation, the length counts from the
/// first byte that is not white-space. This is an interpretation: NOTE 2 of 8.9.7, informative,
/// says "the final or only filter", the last one applied in encoding, which is the first name in
/// `/Filter`, the coding of the bytes in the file. Read as the last name, it would skip a data byte
/// of `[/RL /AHx]` that equals white-space.
pub(crate) fn length_place(bytes: &[u8], dict: &Dict, data_start: usize) -> Option<usize> {
    let length = match dict.get(b"L").or_else(|| dict.get(b"Length")) {
        Some(Object::Int(length)) => usize::try_from(*length).ok()?,
        _ => return None,
    };
    let filter = match dict.get(b"F").or_else(|| dict.get(b"Filter")) {
        Some(Object::Array(items)) => items.first(),
        filter => filter,
    };
    let ascii = matches!(filter, Some(Object::Name(name)) if matches!(
        name.as_bytes(),
        b"AHx" | b"ASCIIHexDecode" | b"A85" | b"ASCII85Decode"
    ));
    let skipped = if ascii {
        let data = bytes.get(data_start..).unwrap_or_default();
        data.iter().take_while(|byte| whitespace(**byte)).count()
    } else {
        0
    };
    data_start.checked_add(skipped)?.checked_add(length)
}

/// The end of the inline image with its data from `data_start`; a boundary of the `/Contents`
/// parts between `refuses` ([`inline_id`]) and the end of the data cuts it. `expected` is the
/// length without a filter (`H · ⌈W · components · BPC / 8⌉`), `None` with a filter or an unknown
/// length; `stop` is [`length_place`]; `glued` admits [`Row::Glued`] (the gs reading). The
/// interpreter (`ops.rs`) and the edit scanner (`edit/scan.rs`) both go on at `next`, so an edit
/// never reads image bytes as operators.
pub(crate) fn inline_end(
    content: &Content,
    search: &mut EndSearch,
    refuses: usize,
    data_start: usize,
    expected: Option<u128>,
    stop: Option<usize>,
    glued: bool,
) -> InlineEnd {
    let bytes: &[u8] = &content.bytes;
    let ends = |data_end: usize, next: usize, row: Row| InlineEnd {
        data_end,
        next,
        row,
        cut: content.crosses(refuses, data_end),
    };
    // The search strips one byte of white-space before `EI`.
    let before = |ei: usize| ei.saturating_sub(1).max(data_start);
    let Some(expected) = expected else {
        let held = stop.and_then(|stop| Some((stop, search.ei_at(bytes, stop)?)));
        let mut end = match held {
            Some((stop, next)) => ends(stop, next, Row::Whole),
            None => match search.ei(bytes, data_start) {
                Some(ei) => ends(before(ei), ei + 2, Row::Whole),
                None => ends(bytes.len(), bytes.len(), Row::Missing),
            },
        };
        if end.cut {
            // The white-space before `EI` is not data of a filter.
            let data = bytes.get(data_start..end.data_end).unwrap_or_default();
            let last = data.iter().rposition(|byte| !whitespace(*byte));
            end.cut = content.crosses(refuses, data_start + last.map_or(0, |last| last + 1));
        }
        return end;
    };
    let Some(whole) = usize::try_from(expected)
        .ok()
        .and_then(|length| data_start.checked_add(length))
    else {
        return match search.ei(bytes, data_start) {
            Some(ei) => ends(before(ei), ei + 2, Row::Unsized),
            None => ends(bytes.len(), bytes.len(), Row::Missing),
        };
    };
    // The first byte after the W·H bytes that is not white-space.
    let after = search.skip_white(bytes, whole);
    if ei_token(bytes, after) {
        return ends(whole, after + 2, Row::Whole);
    }
    if glued
        && bytes.get(after..).is_some_and(|b| b.starts_with(b"EI"))
        && let Some(to) = glued_operator(bytes, after + 2)
    {
        let from = after + 2;
        return ends(whole, from, Row::Glued { from, to });
    }
    if let Some(stop) = stop
        && let Some(next) = search.ei_at(bytes, stop)
    {
        return if stop < whole {
            ends(stop, next, Row::Short)
        } else {
            ends(whole, next, Row::Excess(stop - whole))
        };
    }
    match search.ei(bytes, data_start) {
        Some(ei) if ei < whole => {
            let whole = whole.min(bytes.len());
            let end = ends(whole, whole, Row::PastEi);
            // An image that is not drawn ends at its `EI`.
            let next = if end.cut { ei + 2 } else { whole };
            InlineEnd { next, ..end }
        }
        Some(ei) if !search.bi(bytes, whole, ei) => {
            ends(whole, ei + 2, Row::Excess(before(ei) - whole))
        }
        None if after >= bytes.len() => ends(bytes.len(), bytes.len(), Row::Missing),
        _ => ends(whole, whole, Row::NoEi),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ifpdf_model::ObjId;

    fn stream(n: u32) -> StreamRef {
        StreamRef::Object(ObjId::new(n, 0))
    }

    #[test]
    fn joined_parts_map_back_to_their_streams() {
        let content = Content::joined(
            vec![
                (Arc::from(&b"1 0 0"[..]), stream(4)),
                (Arc::from(&b"0 k"[..]), stream(5)),
            ],
            stream(3),
        );
        assert_eq!(&*content.bytes, b"1 0 0\n0 k");
        assert_eq!(content.pos(4).stream, stream(4));
        assert_eq!(content.pos(5).offset, 5);
        assert_eq!(
            content.pos(6),
            Pos {
                stream: stream(5),
                offset: 0
            }
        );
        assert!(content.crosses(4, 7));
        assert!(!content.crosses(6, 9));
        assert!(content.in_last_part(7));
        assert!(!content.in_last_part(2));
    }

    /// The dictionary of the image whose `BI` is at byte 0.
    fn dict(bytes: &[u8], id: &Token) -> Dict {
        let region = bytes.get(2..id.span.start).unwrap_or_default();
        let source = [b"<<", region, b">>"].concat();
        let mut lexer = Lexer::new(&source, 0);
        let open = lexer.next().unwrap().unwrap();
        match ifpdf_cos::operand(&mut lexer, open, &ifpdf_model::Limits::default()) {
            Ok((Object::Dict(dict), _)) => dict,
            other => panic!("{other:?}"),
        }
    }

    /// The parts of a page whose image starts at byte 0, W·H, and how the image ends: the data and
    /// the rest of the content, of the joined stream. `/L` stands in the dictionary.
    type Shape = (
        &'static [&'static [u8]],
        Option<u128>,
        &'static [u8],
        &'static [u8],
        Row,
    );

    /// One line for each row of [`Row`], and the places of a boundary of the parts.
    #[test]
    fn inline_end_by_length_and_by_search() {
        let glued = Row::Glued { from: 12, to: 13 };
        let whole: &[Shape] = &[
            // `EI` follows the W·H bytes; an `EI` and an `/L` that holds inside them say nothing.
            (&[b"BI ID abcd EI Q"], Some(4), b"abcd", b" Q", Row::Whole),
            (
                &[b"BI /L 1 ID a EI EI Q"],
                Some(4),
                b"a EI",
                b" Q",
                Row::Whole,
            ),
            // Glued to an operator without operands; not to another word.
            (&[b"BI ID abcdEIQ 1 g"], Some(4), b"abcd", b"Q 1 g", glued),
            (
                &[b"BI ID abcdEIrg 1"],
                Some(4),
                b"abcd",
                b"EIrg 1",
                Row::NoEi,
            ),
            // `/L` holds: less than W·H, more than W·H (`BI` is data then).
            (&[b"BI /L 2 ID ab EI Q"], Some(4), b"ab", b" Q", Row::Short),
            (
                &[b"BI /L 7 ID abcd BI EI Q"],
                Some(4),
                b"abcd",
                b" Q",
                Row::Excess(3),
            ),
            // `/L` does not hold.
            (
                &[b"BI /L 5 ID abcdxy EI Q"],
                Some(4),
                b"abcd",
                b" Q",
                Row::Excess(2),
            ),
            // The first `EI` before the end of the W·H bytes, which may be past the stream.
            (&[b"BI ID a EI/x y"], Some(4), b"a EI", b"/x y", Row::PastEi),
            (&[b"BI ID a EI"], Some(9), b"a EI", b"", Row::PastEi),
            // The first `EI` after more bytes: `BI` as a part of a word, as a token.
            (
                &[b"BI ID abcdxBI EI Q"],
                Some(4),
                b"abcd",
                b" Q",
                Row::Excess(3),
            ),
            (
                &[b"BI ID abcdx BI z EI"],
                Some(4),
                b"abcd",
                b"x BI z EI",
                Row::NoEi,
            ),
            // No `EI`.
            (&[b"BI ID abcdx Q"], Some(4), b"abcd", b"x Q", Row::NoEi),
            (&[b"BI ID abcd \n"], Some(4), b"abcd \n", b"", Row::Missing),
            (&[b"BI ID ab"], Some(4), b"ab", b"", Row::Missing),
            // W·H over the address space.
            (
                &[b"BI /L 2 ID ab EI Q"],
                Some(u128::MAX),
                b"ab",
                b" Q",
                Row::Unsized,
            ),
            // A filter: `/L` holds over an inner `EI`, does not hold.
            (
                &[b"BI /F/RL/L 7 ID ab EI c EI Q"],
                None,
                b"ab EI c",
                b" Q",
                Row::Whole,
            ),
            (
                &[b"BI /F/RL/L 6 ID ab EI c EI Q"],
                None,
                b"ab",
                b" c EI Q",
                Row::Whole,
            ),
            // An ASCII filter, first in the array: `/L` counts from the first byte that is not
            // white-space; from the first byte with the filter last, though its `EI` is another.
            (
                &[b"BI /F[/AHx/RL]/L 7 ID  \n41 EI 2 EI Q"],
                None,
                b" \n41 EI 2",
                b" Q",
                Row::Whole,
            ),
            (
                &[b"BI /F[/RL/AHx]/L 5 ID  \n41 EI 2 EI Q"],
                None,
                b" \n41 ",
                b" 2 EI Q",
                Row::Whole,
            ),
            // A boundary between two tokens of the dictionary, also in an array, and before `ID`.
            (
                &[b"BI /CS[/I/G 1", b"(ab)]", b"ID abcd EI Q"],
                Some(4),
                b"abcd",
                b" Q",
                Row::Whole,
            ),
            // A boundary between the data and `EI`, and in the bytes after the W·H bytes.
            (
                &[b"BI ID abcd", b"EI Q"],
                Some(4),
                b"abcd",
                b" Q",
                Row::Whole,
            ),
            (
                &[b"BI ID abcdx", b"y EI Q"],
                Some(4),
                b"abcd",
                b" Q",
                Row::Excess(3),
            ),
            (
                &[b"BI ID ab", b"\r\nEI Q"],
                None,
                b"ab\n\r",
                b" Q",
                Row::Whole,
            ),
        ];
        // A boundary inside the data, right after `ID` or in a string of the dictionary; the image that is not drawn ends at its `EI`.
        let glued = Row::Glued { from: 13, to: 14 };
        let cut: &[Shape] = &[
            (
                &[b"BI ID ab", b"cd EI Q"],
                Some(5),
                b"ab\ncd",
                b" Q",
                Row::Whole,
            ),
            (&[b"BI ID ab", b"cdEIQ"], Some(5), b"ab\ncd", b"Q", glued),
            (
                &[b"BI ID a EI", b"bc Q"],
                Some(6),
                b"a EI\nb",
                b"\nbc Q",
                Row::PastEi,
            ),
            (
                &[b"BI ID ab", b"cd EI Q"],
                None,
                b"ab\ncd",
                b" Q",
                Row::Whole,
            ),
            (
                &[b"BI ID", b"abcd EI Q"],
                Some(4),
                b"abcd",
                b" Q",
                Row::Whole,
            ),
            (
                &[b"BI /CS[/I/G 1(a", b"b)]ID abcd EI Q"],
                Some(4),
                b"abcd",
                b" Q",
                Row::Whole,
            ),
            (
                &[b"BI /F/RL/CS[/I/G 1<61", b"62>]ID abcd EI Q"],
                None,
                b"abcd",
                b" Q",
                Row::Whole,
            ),
        ];
        for (rows, cut) in [(whole, false), (cut, true)] {
            for (parts, expected, data, rest, row) in rows {
                let parts = parts.iter().map(|part| (Arc::from(*part), stream(4)));
                let content = Content::joined(parts.collect(), stream(3));
                let bytes: &[u8] = &content.bytes;
                let name = String::from_utf8_lossy(bytes);
                let (id, refuses) = inline_id(&content, 2).unwrap();
                let start = id.span.end + 1;
                let stop = length_place(bytes, &dict(bytes, &id), start);
                let mut search = EndSearch::default();
                let end = inline_end(&content, &mut search, refuses, start, *expected, stop, true);
                assert_eq!((end.row, end.cut), (*row, cut), "{name}");
                assert_eq!(bytes.get(start..end.data_end), Some(*data), "{name}");
                assert_eq!(bytes.get(end.next..), Some(*rest), "{name}");
            }
        }
        // Outside the gs reading nothing is glued.
        let content = Content::single(Arc::from(&b"BI ID abcdEIQ"[..]), stream(4));
        let mut search = EndSearch::default();
        let end = inline_end(&content, &mut search, 3, 6, Some(4), None, false);
        assert_eq!((end.row, end.next), (Row::NoEi, 10));
    }

    /// The images of a hostile stream look at its bytes a fixed number of times, not once each:
    /// for `EI`, and over far white-space that ends their `/L` or their W·H bytes.
    #[test]
    fn inline_ends_are_searched_once() {
        const IMAGES: usize = 20_000;
        let looked = |tail: &[u8], image: &[u8], ends: &dyn Fn(usize, usize) -> (u128, usize)| {
            let head = image.len() * IMAGES;
            let mut bytes = image.repeat(IMAGES);
            bytes.extend_from_slice(tail);
            let content = Content::single(bytes.into(), stream(4));
            let mut search = EndSearch::default();
            let mut rows = Vec::new();
            for index in 0..IMAGES {
                let bi = index * image.len();
                let (expected, length) = ends(index, head - bi - 6);
                let end = inline_end(
                    &content,
                    &mut search,
                    bi + 3,
                    bi + 6,
                    Some(expected),
                    Some(bi + 6 + length),
                    true,
                );
                if !rows.contains(&end.row) {
                    rows.push(end.row);
                }
            }
            (rows, search.looked, content.len())
        };
        // No `EI` at all.
        let (rows, count, len) = looked(b"Q", b"BI ID ab x\n", &|_, _| (2, 0));
        assert_eq!(rows, [Row::NoEi]);
        assert!(count <= 2 * len, "{count} of {len}");
        // An `EI` of their own; in turn `/L` ends in one far run of white-space, and `/L` holds
        // and the W·H bytes end in another.
        let run = 100_000;
        let mut tail = vec![b' '; run];
        tail.push(b'x');
        tail.extend(vec![b' '; run]);
        tail.push(b'x');
        let (rows, count, len) = looked(&tail, b"BI ID abcd EI\n", &|index, far| {
            if index % 2 == 0 {
                (2, far)
            } else {
                ((far + run + 1) as u128, 4)
            }
        });
        assert_eq!(rows, [Row::Excess(2), Row::Short]);
        assert!(count <= 4 * len, "{count} of {len}");
    }

    /// A search that starts at the `EI` an earlier one found: the data are empty, not from the
    /// byte before.
    #[test]
    fn inline_end_at_the_ei_already_found() {
        let content = Content::single(Arc::from(&b"BI ID ab BI ID EI Q"[..]), stream(4));
        let mut search = EndSearch::default();
        let first = inline_end(&content, &mut search, 3, 6, Some(2), None, true);
        assert_eq!((first.row, first.next), (Row::NoEi, 8));
        let second = inline_end(&content, &mut search, 12, 15, None, None, true);
        assert_eq!((second.data_end, second.next), (15, 17));
    }
}
