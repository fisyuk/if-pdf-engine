//! The unpacked content stream and the places in it.
//!
//! The `/Contents` parts are one stream (Table 30, §7.7.3.3): the parts are joined by one LF byte,
//! so a part boundary is a token separator (O1: a number torn by a boundary is two tokens, class
//! 2). A place is translated back into 'part, offset'.
use std::sync::Arc;

use ifpdf_cos::lexer::{Lexer, Token, TokenKind, whitespace};
use ifpdf_model::{Dict, Limits, Object};

use crate::events::{Pos, Span, StreamRef};
use crate::inline_end::{Coding, WALKS, is_image};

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

    /// The bytes `from..to` of each part, without the LF that joins it to the next one.
    pub(crate) fn part_bounds(&self) -> impl Iterator<Item = (usize, usize)> {
        let starts = self.parts.iter().map(|(start, _)| *start);
        let ends = self.parts.iter().skip(1).map(|(start, _)| start - 1);
        starts.zip(ends.chain([self.len()]))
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
    /// `EI` follows the data: the W·H bytes of an unfiltered image whatever `/L` says, or the coded
    /// data of a filtered one up to their end-of-data code; where that is not found, and for an
    /// image of unknown length, the bytes up to the place its `/L` names where that holds
    /// ([`length_place`]), else before the first `EI`.
    Whole,
    /// `EI` after the data is glued to an operator without operands, `from..to`. `EIQ` is one
    /// other token by ISO 32000-2 8.9.7; the form is read whatever the reading, so the interpreter
    /// and the edit scanner go on at one place, `from`. `skipped`: the bytes between the
    /// end-of-data code and this `EI`, as [`Row::Excess`] counts them.
    ///
    Glued {
        from: usize,
        to: usize,
        skipped: usize,
    },
    /// `/L` holds (`EI` after optional white-space at its end) and is less than W·H: the data are
    /// those bytes, drawn as short data.
    Short,
    /// This many bytes between the W·H bytes and `EI`, no `BI` among them unless `/L` holds: they
    /// are data and not run as operators, as gs does. With a filter, this many bytes between the
    /// end-of-data code and the first `EI`, for the codings whose decoder refuses them.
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
#[derive(Debug)]
pub(crate) struct EndSearch {
    /// The last search for `EI`: its start and what it found. The place answers every start up to
    /// it, "none" every later start.
    ei: Option<(usize, Option<usize>)>,
    /// The white-space runs of [`LONG_RUN`] bytes and more in order, built at the first walk that
    /// is longer.
    runs: Option<Vec<(usize, usize)>>,
    /// The last search for a `BI` that begins an image, as `ei`.
    bi: Option<(usize, Option<usize>)>,
    /// The first two `EI` from the start of their search on, whatever byte stands before them,
    /// those glued to an operator included.
    pairs: Option<(usize, Option<usize>, Option<usize>)>,
    /// What is left of [`WALKS`].
    work: usize,
    /// The bytes looked at, for the test of the linear search.
    #[cfg(test)]
    looked: usize,
}

impl Default for EndSearch {
    fn default() -> Self {
        Self {
            ei: None,
            runs: None,
            bi: None,
            pairs: None,
            work: WALKS,
            #[cfg(test)]
            looked: 0,
        }
    }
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

    /// The place after `EI` at `at` after optional white-space, a token or glued to an operator, and
    /// its row.
    fn end_at(&mut self, bytes: &[u8], at: usize) -> Option<(usize, Row)> {
        let start = self.skip_white(bytes, at);
        ei_row(bytes, start, 0).map(|row| (start + 2, row))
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
        let found = loop {
            match next_ei(bytes, index) {
                Some(at) if !ei_after_white(bytes, at) => index = at + 1,
                found => break found,
            }
        };
        self.look(found.unwrap_or(bytes.len()).saturating_sub(start));
        self.ei = Some((start, found));
        found
    }

    /// What the walks of this stream have read and inflated ([`Self::coded`]).
    pub(crate) fn walked(&self) -> usize {
        WALKS.saturating_sub(self.work)
    }

    /// The first `BI` from `start` on that begins an image, or the end of the stream.
    fn limit(&mut self, bytes: &[u8], start: usize) -> usize {
        if let Some((from, at)) = self.bi
            && start >= from
            && at.is_none_or(|at| start <= at)
        {
            return at.unwrap_or(bytes.len());
        }
        let mut index = start;
        let found = loop {
            match next_pair(bytes, index, *b"BI") {
                Some(at) if !is_image(bytes, at) => index = at + 1,
                found => break found,
            }
        };
        self.look(found.unwrap_or(bytes.len()).saturating_sub(start));
        self.bi = Some((start, found));
        found.unwrap_or(bytes.len())
    }

    /// Whether the first `EI` is not the end of the coded data `start..limit` for certain: another
    /// one follows it, no white-space stands before it, or it is glued to an operator.
    fn doubtful(&mut self, bytes: &[u8], start: usize, limit: usize) -> bool {
        let (first, second) = match self.pairs {
            Some((from, first, second))
                if start >= from && first.is_none_or(|first| start <= first) =>
            {
                (first, second)
            }
            known => {
                let first = match known {
                    Some((from, _, second))
                        if start >= from && second.is_none_or(|second| start <= second) =>
                    {
                        second
                    }
                    _ => next_end(bytes, start),
                };
                let second = first.and_then(|first| next_end(bytes, first + 1));
                let seen = |found: Option<usize>| found.unwrap_or(bytes.len());
                self.look(seen(second).saturating_sub(start));
                self.pairs = Some((start, first, second));
                (first, second)
            }
        };
        match first.filter(|first| *first < limit) {
            Some(first) => {
                second.is_some_and(|second| second < limit)
                    || !ei_token(bytes, first)
                    || (first != start && !ei_after_white(bytes, first))
            }
            None => false,
        }
    }

    /// The end of the coded data from `data_start` of an image with the dictionary `dict`, where the
    /// walk of its first filter gives one: the end of the data, the place after `EI`, the row.
    /// `None`: [`inline_end`] goes by `/L` and the first `EI`.
    fn coded(
        &mut self,
        bytes: &[u8],
        dict: &Dict,
        data_start: usize,
    ) -> Option<(usize, usize, Row)> {
        let coding = Coding::of(dict)?;
        // The data of this image end before the next one: without an end-of-data code they would
        // take that of a later one.
        let limit = self.limit(bytes, data_start);
        if !coding.is_bytewise() && !self.doubtful(bytes, data_start, limit) {
            return None;
        }
        let data = bytes.get(data_start..limit)?;
        let mut work = self.work;
        let end = coding.end(dict, data, &mut work, |end| {
            self.end_at(bytes, data_start + end).is_some()
        });
        self.look(self.work - work);
        self.work = work;
        let end = data_start + end?;
        if let Some((next, row)) = self.end_at(bytes, end) {
            return Some((end, next, row));
        }
        // The bytes up to `EI` are looked at as those of the walk: behind a `BI` that `limit` does not
        // see the images share them.
        let to = limit.min(end.saturating_add(self.work));
        let mut index = end;
        let ei = loop {
            match next_end(bytes, index).filter(|at| *at < to) {
                Some(at) if !ei_after_white(bytes, at) => index = at + 1,
                found => break found,
            }
        };
        let seen = ei.unwrap_or(to) - end;
        self.look(seen);
        self.work -= seen;
        let ei = ei?;
        // One byte of white-space before `EI` is not data.
        let more = ei - 1 - end;
        let (data_end, skipped) = match coding.is_bytewise() {
            true => (end, more),
            false => (ei - 1, 0),
        };
        let row = match ei_row(bytes, ei, skipped)? {
            Row::Whole if coding.is_bytewise() => Row::Excess(skipped),
            row => row,
        };
        Some((data_end, ei + 2, row))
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

/// The first `pair` at or after `start`. A stretch without it is passed over 64 places at a time,
/// which the compiler does with vector instructions.
fn next_pair(bytes: &[u8], start: usize, pair: [u8; 2]) -> Option<usize> {
    let rest = bytes.get(start..)?;
    let [first, second] = pair;
    let (places, _) = rest.as_chunks::<64>();
    let (after, _) = rest.get(1..)?.as_chunks::<64>();
    let without = (places.iter().zip(after))
        .take_while(|(places, after)| {
            let pairs = places.iter().zip(*after);
            !pairs.fold(false, |found, (a, b)| {
                found | ((*a == first) & (*b == second))
            })
        })
        .count()
        * 64;
    let mut near = rest.get(without..)?.windows(2);
    Some(start + without + near.position(|near| near == pair)?)
}

/// The first `EI` at or after `start` that `ends` accepts.
fn next_where(bytes: &[u8], start: usize, ends: impl Fn(usize) -> bool) -> Option<usize> {
    let mut index = start;
    loop {
        index = next_pair(bytes, index, *b"EI")?;
        if ends(index) {
            return Some(index);
        }
        index += 1;
    }
}

/// The first `EI` at or after `start` before a token boundary.
fn next_ei(bytes: &[u8], start: usize) -> Option<usize> {
    next_where(bytes, start, |at| ei_token(bytes, at))
}

/// The first `EI` at or after `start` before a token boundary or glued to an operator.
fn next_end(bytes: &[u8], start: usize) -> Option<usize> {
    next_where(bytes, start, |at| ei_row(bytes, at, 0).is_some())
}

/// How `EI` at `at` ends an image: a token, or glued to an operator without operands behind
/// `skipped` bytes; `None`: no such `EI`.
fn ei_row(bytes: &[u8], at: usize, skipped: usize) -> Option<Row> {
    if ei_token(bytes, at) {
        return Some(Row::Whole);
    }
    if bytes.get(at..at + 2) != Some(b"EI") {
        return None;
    }
    let from = at + 2;
    glued_operator(bytes, from).map(|to| Row::Glued { from, to, skipped })
}

/// Whether white-space stands before `at`.
fn ei_after_white(bytes: &[u8], at: usize) -> bool {
    let before = at.checked_sub(1).and_then(|prior| bytes.get(prior));
    before.copied().is_some_and(whitespace)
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

/// The dictionary of an inline image from the bytes between `BI` and `ID` under the gs reading, without
/// its null entries; `None`: it does not parse. The editor and the interpreter find the end of the
/// image by it ([`inline_end`]), however the interpreter reads the image to draw.
pub(crate) fn inline_dict(region: &[u8], limits: &Limits) -> Option<Dict> {
    let source = [b"<<", region, b" >>"].concat();
    let mut lexer = Lexer::new(&source, 0);
    let open = lexer.next().ok()??;
    if open.kind != TokenKind::DictOpen {
        return None;
    }
    match Object::inline_dict_gs(&mut lexer, open, limits) {
        Ok((Object::Dict(dict), _)) if lexer.position() == source.len() => {
            Some(without_nulls(dict))
        }
        _ => None,
    }
}

/// The entries that are not null: a null entry "shall be treated the same as if the entry does not
/// exist" (ISO 32000-2 7.3.7), so the other name of its key speaks. Every reader of the dictionary of
/// an inline image gets this one.
pub(crate) fn without_nulls(dict: Dict) -> Dict {
    if !dict.iter().any(|(_, value)| matches!(value, Object::Null)) {
        return dict;
    }
    let kept = dict
        .iter()
        .filter(|(_, value)| !matches!(value, Object::Null));
    let kept = kept.map(|(key, value)| (key.clone(), value.clone()));
    Dict::from_pairs(kept.collect()).unwrap_or(dict)
}

/// An inline image key: the abbreviation and the full name (Table 91).
pub(crate) fn inline_get<'o>(dict: &'o Dict, short: &[u8], long: &[u8]) -> Option<&'o Object> {
    dict.get(short).or_else(|| dict.get(long))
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
/// parts between `refuses` ([`inline_id`]) and the end of the data cuts it. `dict` is that of
/// [`inline_dict`], for the filter and `/L`; `expected` is the length without a filter
/// (`H · ⌈W · components · BPC / 8⌉`), `None` with a filter or an unknown length. With a filter the
/// coded data end where the first filter ends them ([`EndSearch::coded`]), else by `/L` where it
/// holds and by the first `EI`. The end does not depend on the reading: the interpreter (`ops.rs`)
/// and the edit scanner (`edit/scan.rs`) both go on at `next`, right after `EI`, so an edit never
/// reads image bytes as operators. An operator glued to `EI` ([`Row::Glued`]) is read after the end
/// of the data, after `/L` that holds and after the W·H bytes; not by the search for the first `EI`,
/// where no place in the data is certain.
pub(crate) fn inline_end(
    content: &Content,
    search: &mut EndSearch,
    refuses: usize,
    data_start: usize,
    dict: Option<&Dict>,
    expected: Option<u128>,
) -> InlineEnd {
    let bytes: &[u8] = &content.bytes;
    let stop = dict.and_then(|dict| length_place(bytes, dict, data_start));
    let ends = |data_end: usize, next: usize, row: Row| InlineEnd {
        data_end,
        next,
        row,
        cut: content.crosses(refuses, data_end),
    };
    // The search strips one byte of white-space before `EI`.
    let before = |ei: usize| ei.saturating_sub(1).max(data_start);
    let Some(expected) = expected else {
        let coded = dict.and_then(|dict| search.coded(bytes, dict, data_start));
        let mut held = || {
            let stop = stop?;
            search
                .end_at(bytes, stop)
                .map(|(next, row)| (stop, next, row))
        };
        let mut end = match coded.or_else(&mut held) {
            Some((data_end, next, row)) => ends(data_end, next, row),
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
    if let Some(row) = ei_row(bytes, after, 0) {
        return ends(whole, after + 2, row);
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
        inline_dict(region, &Limits::default()).unwrap()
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

    /// Whole coded data with ` EI ` inside, for each coding a walk reads: a comment segment for
    /// DCTDecode, eight rows of ITU-T T.6 for CCITTFaxDecode, a stored block for FlateDecode.
    const CODED: [(&str, &[u8]); 7] = [
        ("/F/RL", b"\x04a EI \x80"),
        ("/F/LZW", b"\x80 EI \x09\x04\x82A \xc0@"),
        ("/F/A85", b"ab EI c~>"),
        ("/F[/A85/Fl]", b"ab EI c~>"),
        ("/F/Fl", b"x\x01\x01\x06\x00\xf9\xffa EI b\x05}\x01\x92"),
        ("/F/DCT", b"\xff\xd8\xff\xfe\x00\x08a EI b\xff\xd9"),
        (
            "/F/CCF/DP<</K -1/Columns 128>>/H 8",
            b"38\xc9Q\x1e#\xc5 EI \xe2\x223\xf4f\x8e\x00 \x02",
        ),
    ];

    /// The end of the image `BI <keys> ID <data><tail>` with a filter: the length of its data, the
    /// row, the content after it.
    fn coded(keys: &str, data: &[u8], tail: &[u8]) -> (usize, Row, String) {
        let bytes = [b"BI ", keys.as_bytes(), b" ID ", data, tail].concat();
        let content = Content::single(bytes.into(), stream(4));
        let bytes: &[u8] = &content.bytes;
        let (id, refuses) = inline_id(&content, 2).unwrap();
        let start = id.span.end + 1;
        let dict = dict(bytes, &id);
        let mut search = EndSearch::default();
        let end = inline_end(&content, &mut search, refuses, start, Some(&dict), None);
        let rest = bytes.get(end.next..).unwrap();
        let rest = String::from_utf8_lossy(rest).into_owned();
        (end.data_end - start, end.row, rest)
    }

    /// One line for each row of [`Row`], and the places of a boundary of the parts.
    #[test]
    fn inline_end_by_length_and_by_search() {
        let glued = Row::Glued {
            from: 12,
            to: 13,
            skipped: 0,
        };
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
        let glued = Row::Glued {
            from: 13,
            to: 14,
            skipped: 0,
        };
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
                let dict = dict(bytes, &id);
                let mut search = EndSearch::default();
                let end = inline_end(
                    &content,
                    &mut search,
                    refuses,
                    start,
                    Some(&dict),
                    *expected,
                );
                assert_eq!((end.row, end.cut), (*row, cut), "{name}");
                assert_eq!(bytes.get(start..end.data_end), Some(*data), "{name}");
                assert_eq!(bytes.get(end.next..), Some(*rest), "{name}");
            }
        }
        // The coded data end where their first filter ends them, whatever `/L` and an inner `EI` say.
        for (keys, data) in &CODED {
            let inner = data.windows(4).position(|bytes| bytes == b" EI ").unwrap();
            for keys in [keys.to_string(), format!("{keys}/L {inner}")] {
                let end = coded(&keys, data, b" EI Q");
                assert_eq!(end, (data.len(), Row::Whole, " Q".into()), "{keys}");
            }
        }
        // `EI` right after them, last in the stream and before a second image.
        let flate: &[u8] = b"x\x01\x01\x02\x00\xfd\xffab\x01&\x00\xc4";
        for (keys, data) in [
            ("/F/RL", &b"\x01ab\x80"[..]),
            ("/F/A85", b"ab~>"),
            ("/F/Fl", flate),
        ] {
            let second = [b" BI ", keys.as_bytes(), b" ID ", data, b"\nEI Q"].concat();
            for rest in [&b""[..], &second] {
                let end = coded(keys, data, &[b"EI", rest].concat());
                let rest = String::from_utf8_lossy(rest).into_owned();
                assert_eq!(end, (data.len(), Row::Whole, rest), "{keys}");
            }
        }
        // Bytes between them and `EI`: skipped, or left to the decoder of FlateDecode.
        let end = coded("/F/RL", b"\x01ab\x80", b"xyz EI Q");
        assert_eq!(end, (4, Row::Excess(3), " Q".into()));
        let end = coded("/F/Fl", flate, b"xyz EI Q");
        assert_eq!(end, (flate.len() + 3, Row::Whole, " Q".into()));
        // Glued to an operator (gs reads `EI Q` in each of these, measure `glued`): right after the
        // data with an ` EI ` inside, after white-space, after other bytes.
        for (keys, data) in &CODED {
            let bytewise = !matches!(*keys, "/F/Fl" | "/F/DCT") && !keys.starts_with("/F/CCF");
            for (gap, junk) in [("", 0), ("\r\n ", 0), ("xyz ", 3)] {
                let tail = format!("{gap}EIQ 1 g");
                let from = "BI  ID EI".len() + keys.len() + data.len() + gap.len();
                let glued = |skipped| Row::Glued {
                    from,
                    to: from + 1,
                    skipped,
                };
                let (more, skipped) = if bytewise { (0, junk) } else { (junk, 0) };
                let end = coded(keys, data, tail.as_bytes());
                let expected = (data.len() + more, glued(skipped), "Q 1 g".into());
                assert_eq!(end, expected, "{keys} {gap:?}");
            }
        }
        // Not to an operator with operands: the next `EI`. Without an end-of-data code by `/L` that
        // holds only: else no place in the data is certain.
        let end = coded("/F/RL", b"\x01ab\x80", b" EIrg EI Q");
        assert_eq!(end, (4, Row::Excess(5), " Q".into()));
        let end = coded("/F/RL/L 3", b"\x01ab", b" EIQ");
        let glued = Row::Glued {
            from: 22,
            to: 23,
            skipped: 0,
        };
        assert_eq!(end, (3, glued, "Q".into()));
        let end = coded("/F/RL", b"\x01ab", b" EIQ EI Q");
        assert_eq!(end, (7, Row::Whole, " Q".into()));
        // Without their end-of-data code they take no later image: the space before `EI`, read as
        // the length of a run, leads to the code of the next one.
        let more = b" EI BI/W 7/F/RL ID \x0dabcdefghijklmn\x80\nEI".repeat(4);
        assert_eq!(more.get(usize::from(b' ') + 2), Some(&0x80));
        let end = coded("/F/RL", b"\x01ab", &more);
        let rest = String::from_utf8_lossy(more.get(3..).unwrap()).into_owned();
        assert_eq!(end, (3, Row::Whole, rest));
    }

    /// The images of a hostile stream look at its bytes a fixed number of times, not once each:
    /// for `EI`, over far white-space that ends their `/L` or their W·H bytes, and in the walks of
    /// coded data without an end-of-data code; behind a `BI` that the walks do not see as the next
    /// image, within the bound of the walks.
    #[test]
    fn inline_ends_are_searched_once() {
        const IMAGES: usize = 20_000;
        type Ends<'a> = &'a dyn Fn(usize, usize) -> (Option<u128>, String);
        let looked = |tail: &[u8], image: &[u8], work: usize, ends: Ends| {
            let head = image.len() * IMAGES;
            let mut bytes = image.repeat(IMAGES);
            bytes.extend_from_slice(tail);
            let content = Content::single(bytes.into(), stream(4));
            let mut search = EndSearch {
                work,
                ..EndSearch::default()
            };
            let data = image.windows(3).position(|bytes| bytes == b"ID ").unwrap() + 3;
            let mut rows = Vec::new();
            for index in 0..IMAGES {
                let bi = index * image.len();
                let (expected, keys) = ends(index, head - bi - data);
                let dict = inline_dict(keys.as_bytes(), &Limits::default());
                let end = inline_end(
                    &content,
                    &mut search,
                    bi + data - 3,
                    bi + data,
                    dict.as_ref(),
                    expected,
                );
                // `Row::Glued` holds places: rows of one kind are one.
                let kind = std::mem::discriminant(&end.row);
                if !rows.iter().any(|row| std::mem::discriminant(row) == kind) {
                    rows.push(end.row);
                }
            }
            (rows, search.looked, content.len())
        };
        // No `EI` at all.
        let (rows, count, len) = looked(b"Q", b"BI ID ab x\n", WALKS, &|_, _| {
            (Some(2), "/L 0".into())
        });
        assert_eq!(rows, [Row::NoEi]);
        assert!(count <= 2 * len, "{count} of {len}");
        // An `EI` of their own; in turn `/L` ends in one far run of white-space, and `/L` holds
        // and the W·H bytes end in another.
        let run = 100_000;
        let mut tail = vec![b' '; run];
        tail.push(b'x');
        tail.extend(vec![b' '; run]);
        tail.push(b'x');
        let (rows, count, len) = looked(&tail, b"BI ID abcd EI\n", WALKS, &|index, far| {
            if index % 2 == 0 {
                (Some(2), format!("/L {far}"))
            } else {
                (Some((far + run + 1) as u128), "/L 4".into())
            }
        });
        assert_eq!(rows, [Row::Excess(2), Row::Short]);
        assert!(count <= 4 * len, "{count} of {len}");
        // Coded data without an end-of-data code: the next image seen, `/L` that holds at a glued
        // `EI`, and the next image not seen.
        let bound = 1 << 21;
        for (image, keys, work, times, most) in [
            (&b"BI/W 1/F/RL ID \x05ab EI\n"[..], "/W 1/F/RL", WALKS, 5, 0),
            (b"BI/F/A85/L 3 ID abcEI\n", "/F/A85/L 3", WALKS, 5, 0),
            (
                b"BI ]/W 1/F/RL ID \x05ab EI\n",
                "]/W 1/F/RL",
                bound,
                5,
                bound,
            ),
        ] {
            let (rows, count, len) = looked(b"Q", image, work, &|_, _| (None, keys.into()));
            assert_eq!(rows, [Row::Whole], "{keys}");
            assert!(count <= times * len + most, "{keys}: {count} of {len}");
        }
        // Coded data ended by `EIQ`, which alone makes the walk of FlateDecode run.
        let image = b"BI/F/Fl ID x\x01\x01\x02\x00\xfd\xffab\x01&\x00\xc4EIQ\n";
        let (rows, count, len) = looked(b"Q", image, WALKS, &|_, _| (None, "/F/Fl".into()));
        assert!(matches!(rows[..], [Row::Glued { .. }]), "{rows:?}");
        assert!(count <= 5 * len, "{count} of {len}");
    }

    /// A search that starts at the `EI` an earlier one found: the data are empty, not from the
    /// byte before.
    #[test]
    fn inline_end_at_the_ei_already_found() {
        let content = Content::single(Arc::from(&b"BI ID ab BI ID EI Q"[..]), stream(4));
        let mut search = EndSearch::default();
        let first = inline_end(&content, &mut search, 3, 6, None, Some(2));
        assert_eq!((first.row, first.next), (Row::NoEi, 8));
        let second = inline_end(&content, &mut search, 12, 15, None, None);
        assert_eq!((second.data_end, second.next), (15, 17));
    }
}
