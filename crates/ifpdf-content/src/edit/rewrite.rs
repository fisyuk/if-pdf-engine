//! The by-span edit of streams: only the needed segment of the unpacked stream changes, the rest
//! byte for byte; `/PieceInfo` is R15.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_model::{
    Body, Bytes, Dict, Document, EditOptions, Error, ErrorKind, Name, ObjId, Object, PageEdit, Put,
    Resources, StreamData, Warning,
};

use super::names::{Link, StreamMemo, frame_of, page_streams};
use super::scan::lexemes;
use super::{Budget, Frame, Lookup, Steps, inline_components, limits};
use crate::content::Content;
use crate::events::{Pos, Span, StreamRef};

/// The edit scope (R14): the stream object itself (all its users see the edit) or page `n` (the
/// shared part of `/Contents` is copied for it alone).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Scope {
    Object,
    Page(usize),
}

#[derive(Clone, Debug)]
struct Edit {
    scope: Scope,
    span: Span,
    bytes: Vec<u8>,
}

/// The edits by span; applied by one [`Rewrite::apply`].
#[derive(Clone, Debug, Default)]
pub struct Rewrite {
    edits: Vec<Edit>,
}

/// The result of [`Rewrite::apply`]: the streams 'was, became' (for an edit in place the numbers
/// are equal), the ones re-encoded to Flate, the `/PieceInfo` warnings.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rewritten {
    pub streams: Vec<(ObjId, ObjId)>,
    pub refiltered: Vec<ObjId>,
    pub warnings: Vec<Warning>,
    /// The pages (numbers from 1) and the forms of the rewritten streams that need `/LastModified`:
    /// only with [`Prepared::commit_untouched`] (the caller sets it); with [`Prepared::commit`] and
    /// [`Rewrite::apply`] it is empty: the date is already set.
    pub pages: Vec<usize>,
    pub forms: Vec<ObjId>,
}

fn argument(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Argument, message)
}

fn unsupported(object: Option<ObjId>, message: impl Into<String>) -> Error {
    Error {
        kind: ErrorKind::Unsupported,
        message: message.into(),
        object,
        offset: None,
    }
}

/// The 'stream → pages' index (Zh9): the `/Contents` parts of pages and the streams reachable
/// through the resources and `/AP`.
struct Index {
    parts: Vec<Vec<ObjId>>,
    pages: Vec<Option<ObjId>>,
    part_pages: BTreeMap<ObjId, BTreeSet<usize>>,
    stream_pages: BTreeMap<ObjId, BTreeSet<usize>>,
    /// The first path to a stream from a page (the name lookup at the callers).
    links: BTreeMap<ObjId, Link>,
}

impl Index {
    fn build(doc: &Document) -> Result<Index, Error> {
        let count = doc.page_count();
        let mut index = Index {
            parts: Vec::with_capacity(count),
            pages: Vec::with_capacity(count),
            part_pages: BTreeMap::new(),
            stream_pages: BTreeMap::new(),
            links: BTreeMap::new(),
        };
        let mut memo = StreamMemo::new();
        for number in 1..=count {
            let page = doc
                .page(number)
                .ok_or_else(|| argument(format!("no page {number}")))??;
            let parts: Vec<ObjId> = page
                .contents()?
                .value
                .iter()
                .map(|part| part.id().unwrap_or_else(|| part.holder()))
                .collect();
            for part in &parts {
                index.part_pages.entry(*part).or_default().insert(number);
            }
            for stream in page_streams(doc, number, &page, &mut memo, &mut index.links)? {
                index.stream_pages.entry(stream).or_default().insert(number);
            }
            index.parts.push(parts);
            index.pages.push(page.id());
        }
        Ok(index)
    }

    fn parts_of(&self, page: usize) -> &[ObjId] {
        page.checked_sub(1)
            .and_then(|at| self.parts.get(at))
            .map_or(&[][..], Vec::as_slice)
    }

    /// The part belongs to another page, twice to this one, or to a form as well.
    fn shared_part(&self, part: ObjId, page: usize) -> bool {
        let others = self
            .part_pages
            .get(&part)
            .is_some_and(|pages| pages.iter().any(|other| *other != page));
        let twice = self.parts_of(page).iter().filter(|id| **id == part).count() > 1;
        others || twice || self.stream_pages.contains_key(&part)
    }

    /// The pages affected by the edit of the stream `id`.
    fn users(&self, id: ObjId) -> BTreeSet<usize> {
        let mut out = BTreeSet::new();
        out.extend(self.part_pages.get(&id).into_iter().flatten());
        out.extend(self.stream_pages.get(&id).into_iter().flatten());
        out
    }
}

/// An edit segment in one stream. `to_end` means up to the end of the data (a span that crosses the
/// part boundary); the flag is separate rather than an offset marker: the call offset `u64::MAX`
/// lies beyond the end of the data, `edit.argument`.
#[derive(Clone, Debug)]
struct Piece {
    from: usize,
    to: usize,
    to_end: bool,
    bytes: Vec<u8>,
    seq: usize,
}

/// An edit stream and the page it is copied for (`None` means an edit in place).
type Key = (ObjId, Option<usize>);

/// The edits laid out by stream (R14, 'Edit groups').
#[derive(Default)]
struct Groups {
    pieces: BTreeMap<Key, Vec<Piece>>,
    kinds: BTreeMap<ObjId, (bool, bool)>,
    /// The page whose resources are looked up for a `/Contents` part (inline images).
    page_of: BTreeMap<ObjId, usize>,
}

impl Groups {
    fn push(&mut self, key: Key, scope: Scope, piece: Piece) {
        let kind = self.kinds.entry(key.0).or_default();
        match scope {
            Scope::Object => kind.0 = true,
            Scope::Page(_) => kind.1 = true,
        }
        self.pieces.entry(key).or_default().push(piece);
    }
}

impl Rewrite {
    pub fn new() -> Rewrite {
        Rewrite::default()
    }

    /// Replace the segment `span` with the bytes `bytes`.
    pub fn replace(&mut self, scope: Scope, span: Span, bytes: Vec<u8>) {
        self.edits.push(Edit { scope, span, bytes });
    }

    /// Insert `bytes` at the place `at`.
    pub fn insert(&mut self, scope: Scope, at: Pos, bytes: Vec<u8>) {
        self.replace(scope, Span { from: at, to: at }, bytes);
    }

    /// Delete the segment `span`.
    pub fn delete(&mut self, scope: Scope, span: Span) {
        self.replace(scope, span, Vec::new());
    }

    /// Apply all edits with one `edit_pages` (R14): the 'stream to pages' index once per call; the
    /// checks of places, tokens and scopes before the edit (on an error the document is as before);
    /// the `/PieceInfo` of pages and forms in the same transaction (R15). The same as
    /// [`Rewrite::prepare`] and [`Prepared::commit`] in one `edit_pages`.
    pub fn apply(self, doc: &mut Document, options: &EditOptions) -> Result<Rewritten, Error> {
        if self.edits.is_empty() {
            return Ok(Rewritten::default());
        }
        let prepared = self.prepare(doc)?;
        doc.edit_pages(|edit| prepared.commit(edit, options, &[], &[]))
    }

    /// All that [`Rewrite::apply`] does before the transaction: the index, the parse of the edits
    /// by streams and scopes, the checks of places and tokens, the new stream data. The document
    /// does not change; on an error there are no edits.
    pub fn prepare(self, doc: &Document) -> Result<Prepared, Error> {
        if self.edits.is_empty() {
            return Ok(Prepared::default());
        }
        let index = Index::build(doc)?;
        let mut groups = Groups::default();
        for (seq, edit) in self.edits.into_iter().enumerate() {
            split(&index, &mut groups, seq, edit, doc.page_count())?;
        }
        for (id, (object, page)) in &groups.kinds {
            if *object && *page {
                return Err(argument(format!(
                    "stream {} is edited in one Rewrite by both the Object and Page scopes",
                    id.num
                )));
            }
        }
        let written = prepare(doc, &index, &groups)?;
        Ok(Prepared {
            index: Some(index),
            written,
        })
    }
}

/// The edits prepared by [`Rewrite::prepare`]: written by [`Prepared::commit`] inside the caller's
/// transaction.
#[derive(Default)]
pub struct Prepared {
    index: Option<Index>,
    written: Vec<Written>,
}

impl Prepared {
    /// There are no stream edits.
    pub fn is_empty(&self) -> bool {
        self.written.is_empty()
    }

    /// Write the streams in the `edit` transaction: the scope `Object` is the data of the
    /// **current** value of the object through `batch().edit` (the data, `/Filter`,
    /// `/DecodeParms`, `/DL`; a dictionary changed earlier in the same transaction is kept), the
    /// scope `Page` is a new copy of the part and of the page `/Contents`. `/LastModified` is one
    /// `touch_contents` for its own pages and forms and for the caller's `pages`, `forms`.
    pub fn commit(
        self,
        edit: &mut PageEdit<'_>,
        options: &EditOptions,
        pages: &[usize],
        forms: &[ObjId],
    ) -> Result<Rewritten, Error> {
        if self.written.is_empty() && pages.is_empty() && forms.is_empty() {
            return Ok(Rewritten::default());
        }
        let (mut out, touched, all_forms) = self.write(edit, pages, forms)?;
        out.warnings = edit.touch_contents(&touched, &all_forms, options)?.warnings;
        Ok(out)
    }

    /// As [`Prepared::commit`], but without `/LastModified` (one `touch_contents` for both stages):
    /// the pages and forms of the rewritten streams are in [`Rewritten::pages`],
    /// [`Rewritten::forms`]; the caller sets their date.
    pub fn commit_untouched(self, edit: &mut PageEdit<'_>) -> Result<Rewritten, Error> {
        let (mut out, pages, forms) = self.write(edit, &[], &[])?;
        out.pages = pages;
        out.forms = forms;
        Ok(out)
    }

    /// Writing streams without `/LastModified`: the result, the pages and forms for it (its own and
    /// the caller's `pages`, `forms`, ascending, without repeats).
    fn write(
        self,
        edit: &mut PageEdit<'_>,
        pages: &[usize],
        forms: &[ObjId],
    ) -> Result<(Rewritten, Vec<usize>, Vec<ObjId>), Error> {
        let mut out = Rewritten::default();
        let mut copies: BTreeMap<usize, BTreeMap<ObjId, ObjId>> = BTreeMap::new();
        let mut touched: BTreeSet<usize> = pages.iter().copied().collect();
        let mut all_forms: Vec<ObjId> = forms.to_vec();
        for stream in self.written {
            let new = match stream.key.1 {
                Some(page) => {
                    let new = edit.batch().add(Put::Stream {
                        dict: stream.dict,
                        data: stream.data,
                    })?;
                    copies.entry(page).or_default().insert(stream.key.0, new);
                    touched.insert(page);
                    new
                }
                None => {
                    let id = stream.key.0;
                    let (plain, length, data) = (stream.plain, stream.length, stream.data);
                    edit.batch().edit(id, move |put| match put {
                        Put::Stream { dict, data: old } => {
                            if plain {
                                dict.remove(b"Filter");
                                dict.remove(b"DecodeParms");
                            }
                            if dict.contains_key(b"DL") {
                                dict.insert(Name::new("DL"), Object::Int(length));
                            }
                            *old = data;
                            Ok(())
                        }
                        Put::Object(_) => {
                            Err(argument(format!("object {} is not a stream", id.num)))
                        }
                    })?;
                    if let Some(index) = &self.index {
                        touched.extend(index.users(id));
                        if index.stream_pages.contains_key(&id) {
                            all_forms.push(id);
                        }
                    }
                    id
                }
            };
            out.streams.push((stream.key.0, new));
            if stream.refiltered {
                out.refiltered.push(new);
            }
        }
        for (page, map) in &copies {
            let list: Vec<ObjId> = edit
                .contents(*page)?
                .into_iter()
                .map(|part| map.get(&part).copied().unwrap_or(part))
                .collect();
            edit.set_contents(*page, &list)?;
        }
        all_forms.sort_unstable();
        all_forms.dedup();
        Ok((out, touched.into_iter().collect(), all_forms))
    }
}

/// Lay out an edit by streams and regions (R14, 'Region', 'Span across a part boundary').
fn split(
    index: &Index,
    groups: &mut Groups,
    seq: usize,
    edit: Edit,
    count: usize,
) -> Result<(), Error> {
    let Edit { scope, span, bytes } = edit;
    let (from, to) = (span.from, span.to);
    // An offset outside `usize` is beyond the end of any data: the place check rejects it.
    let offset = |pos: Pos| usize::try_from(pos.offset).unwrap_or(usize::MAX);
    let page = match scope {
        Scope::Object => None,
        Scope::Page(n) => {
            if n == 0 || n > count {
                return Err(argument(format!("page number {n} is outside 1..={count}")));
            }
            if index.pages.get(n - 1).copied().flatten().is_none() {
                return Err(unsupported(
                    None,
                    format!("dictionary of page {n} is direct in /Kids: the edit is not supported"),
                ));
            }
            Some(n)
        }
    };
    match (from.stream, to.stream) {
        (StreamRef::Object(a), StreamRef::Object(b)) => {
            if a != b {
                return Err(argument("span ends in different streams"));
            }
            if let Some(n) = page {
                let pages = index.stream_pages.get(&a);
                if !pages.is_some_and(|pages| pages.contains(&n)) {
                    return Err(argument(format!(
                        "stream {} is unreachable from page {n}",
                        a.num
                    )));
                }
                if pages.is_some_and(|pages| pages.len() > 1) || index.part_pages.contains_key(&a) {
                    return Err(unsupported(
                        Some(a),
                        format!(
                            "stream {} is reachable not only from page {n}: copying a form onto one page is not supported",
                            a.num
                        ),
                    ));
                }
            }
            let piece = Piece {
                from: offset(from),
                to: offset(to),
                to_end: false,
                bytes,
                seq,
            };
            groups.push((a, None), scope, piece);
        }
        (StreamRef::Contents { part: i, id: a }, StreamRef::Contents { part: j, id: b }) => {
            let (i, j) = (i as usize, j as usize);
            if i > j {
                return Err(argument("span start after its end"));
            }
            // The page by whose `/Contents` the part numbers are counted.
            let owner = match page {
                Some(n) => {
                    let parts = index.parts_of(n);
                    if parts.get(i) != Some(&a) || parts.get(j) != Some(&b) {
                        return Err(argument(format!(
                            "page {n}: span parts are not at positions {i} and {j}"
                        )));
                    }
                    n
                }
                None if i == j => {
                    if a != b {
                        return Err(argument("span ends in different streams"));
                    }
                    let piece = Piece {
                        from: offset(from),
                        to: offset(to),
                        to_end: false,
                        bytes,
                        seq,
                    };
                    if let Some(first) = index.part_pages.get(&a).and_then(|p| p.first()) {
                        groups.page_of.entry(a).or_insert(*first);
                    }
                    groups.push((a, None), scope, piece);
                    return Ok(());
                }
                None => (1..=count)
                    .find(|n| {
                        let parts = index.parts_of(*n);
                        parts.get(i) == Some(&a) && parts.get(j) == Some(&b)
                    })
                    .ok_or_else(|| {
                        argument(format!(
                            "no page with the parts {} and {} at positions {i} and {j}",
                            a.num, b.num
                        ))
                    })?,
            };
            let parts = index.parts_of(owner);
            if i == j {
                if index.parts_of(owner).iter().filter(|id| **id == a).count() > 1 {
                    return Err(unsupported(
                        Some(a),
                        format!("part {} appears in /Contents of page {owner} twice", a.num),
                    ));
                }
                let copy = index.shared_part(a, owner).then_some(owner);
                groups.page_of.entry(a).or_insert(owner);
                let piece = Piece {
                    from: offset(from),
                    to: offset(to),
                    to_end: false,
                    bytes,
                    seq,
                };
                groups.push((a, copy), scope, piece);
                return Ok(());
            }
            let touched = parts.get(i..=j).unwrap_or_default();
            if let Some(shared) = touched.iter().find(|id| index.shared_part(**id, owner)) {
                return Err(unsupported(
                    Some(*shared),
                    format!(
                        "a span across a part boundary touches part {}, which belongs to another page or appears twice",
                        shared.num
                    ),
                ));
            }
            for (k, part) in touched.iter().enumerate() {
                groups.page_of.entry(*part).or_insert(owner);
                let last = k + 1 == touched.len();
                let piece = Piece {
                    from: if k == 0 { offset(from) } else { 0 },
                    to: if last { offset(to) } else { 0 },
                    to_end: !last,
                    bytes: if k == 0 { bytes.clone() } else { Vec::new() },
                    seq,
                };
                groups.push((*part, None), scope, piece);
            }
        }
        _ => return Err(argument("span ends in streams of different kinds")),
    }
    Ok(())
}

/// A new edit stream: the dictionary, the data, whether it was re-encoded.
struct Written {
    key: Key,
    dict: Dict,
    data: StreamData,
    refiltered: bool,
    /// The filter is removed (the data is `Plain`): remove `/Filter`, `/DecodeParms` from the
    /// current value.
    plain: bool,
    /// The new length for `/DL`.
    length: i64,
}

/// A regular character (ISO 32000-1 §7.2.2): neither white-space nor a delimiter.
fn regular(byte: u8) -> bool {
    !matches!(
        byte,
        0 | 9
            | 10
            | 12
            | 13
            | 32
            | b'('
            | b')'
            | b'<'
            | b'>'
            | b'['
            | b']'
            | b'{'
            | b'}'
            | b'/'
            | b'%'
    )
}

/// The data, the checks and the new streams of all groups, before the transaction. The streams are
/// read one at a time: the unpacked data of the previous one is released before the next (the
/// groups of one stream follow in a row); the decompression budget is per stream. The new data of
/// all streams of a call is at most the document's `file_bytes` (the edit memory), beyond that
/// `Limit` before reading the next stream.
fn prepare(doc: &Document, index: &Index, groups: &Groups) -> Result<Vec<Written>, Error> {
    let limits = limits(doc);
    let file_bytes = limits.operands.file_bytes;
    let steps = Steps::new();
    let mut current: Option<(ObjId, Dict, Arc<[u8]>)> = None;
    let mut held = 0usize;
    let mut out = Vec::new();
    for (key, pieces) in &groups.pieces {
        let id = key.0;
        if !matches!(&current, Some((at, _, _)) if *at == id) {
            // Release the unpacked data of the previous stream before reading the next.
            drop(current.take());
            let parsed = doc
                .get(id)?
                .ok_or_else(|| argument(format!("no object {}", id.num)))?;
            let Body::Stream(stream) = &parsed.body else {
                return Err(argument(format!("object {} is not a stream", id.num)));
            };
            if stream.dict.contains_key(b"F") {
                return Err(unsupported(Some(id), "stream in an external file (/F)"));
            }
            // The decompression budget is per stream.
            let bytes = Budget::new(limits.decoded).decode(doc, stream, id)?;
            current = Some((id, stream.dict.clone(), bytes));
        }
        let Some((_, dict, original)) = &current else {
            continue;
        };
        let data = rewrite_stream(
            doc, index, groups, id, dict, original, pieces, &limits, file_bytes, &steps,
        )?;
        let Some(data) = data else {
            continue;
        };
        held = held.saturating_add(data.len());
        if data.len() > file_bytes || held > file_bytes {
            return Err(Error {
                kind: ErrorKind::Limit,
                message: format!(
                    "an edit by span inflates stream {} or the new data of the call exceed the file limit ({file_bytes} bytes)",
                    id.num
                ),
                object: Some(id),
                offset: None,
            });
        }
        let length = i64::try_from(data.len()).map_err(|_| argument("data longer than i64"))?;
        let (dict, data, refiltered) = stream_put(doc, dict, data)?;
        let plain = matches!(data, StreamData::Plain(_));
        out.push(Written {
            key: *key,
            dict,
            data,
            refiltered,
            plain,
            length,
        });
    }
    Ok(out)
}

/// The new data of the stream `id` with the edits `pieces`; without changes, `None`.
#[allow(clippy::too_many_arguments)]
fn rewrite_stream(
    doc: &Document,
    index: &Index,
    groups: &Groups,
    id: ObjId,
    dict: &Dict,
    original: &Arc<[u8]>,
    pieces: &[Piece],
    limits: &crate::Limits,
    file_bytes: usize,
    steps: &std::rc::Rc<Steps>,
) -> Result<Option<Vec<u8>>, Error> {
    let len = original.len();
    let mut sorted: Vec<Piece> = pieces
        .iter()
        .map(|piece| Piece {
            to: if piece.to_end { len } else { piece.to },
            ..piece.clone()
        })
        .collect();
    sorted.sort_by_key(|piece| (piece.from, piece.to, piece.seq));
    let mut last_end = 0usize;
    for piece in &sorted {
        if piece.from > piece.to || piece.to > len {
            return Err(argument(format!(
                "edit place {}..{} is beyond the end of the data of stream {} ({len} bytes)",
                piece.from, piece.to, id.num
            )));
        }
        if piece.from < last_end {
            return Err(argument(format!(
                "edits in stream {} overlap at offset {}",
                id.num, piece.from
            )));
        }
        last_end = piece.to;
    }
    // The limit is before the lexemes of the replacements (a replacement beyond the limit is not
    // parsed): the new data is at most `file_bytes` long (the joining spaces are at most two per
    // edit).
    let grown = sorted.iter().fold(len, |total, piece| {
        total
            .saturating_sub(piece.to - piece.from)
            .saturating_add(piece.bytes.len())
            .saturating_add(if piece.bytes.is_empty() { 0 } else { 2 })
    });
    if grown > file_bytes {
        return Err(Error {
            kind: ErrorKind::Limit,
            message: format!(
                "an edit by span inflates stream {} beyond the file limit ({file_bytes} bytes)",
                id.num
            ),
            object: Some(id),
            offset: None,
        });
    }
    // The inline image space is by the stream frame, as in the interpreter (decision 2026-11-28): a
    // `/Contents` part uses the page resources; a stream reachable from the page uses its own
    // resources and the callers along the first path of the index; otherwise its own.
    let page_number = groups.page_of.get(&id).copied();
    let frame = match page_number {
        Some(number) => doc
            .page(number)
            .transpose()?
            .map(|page| Frame::page(&page, steps)),
        None => match frame_of(doc, &index.links, id, steps, limits)? {
            Some(frame) => Some(frame),
            None => match dict.get(b"Resources") {
                Some(_) => match doc.value(id)? {
                    Some(value) => Resources::of(doc, &value)?
                        .value
                        .map(|own| Frame::alone(Some(own), steps)),
                    None => None,
                },
                None => None,
            },
        },
    };
    let empty = Dict::default();
    let lookup = match &frame {
        Some(frame) => Lookup::Frame(frame),
        None => Lookup::Dict(&empty),
    };
    let space = |object: &Object| inline_components(doc, &lookup, object);
    let lex = |bytes: &[u8]| {
        let content = Content::single(bytes.into(), StreamRef::Object(id));
        lexemes(&content, &limits.operands, &space)
    };
    let before = lex(original).ok_or_else(|| {
        unsupported(
            Some(id),
            format!(
                "stream {} ends with a truncated token: edit by span is not supported",
                id.num
            ),
        )
    })?;
    steps.check()?;
    // Edit ends are on token boundaries, not inside `BI … EI`.
    let inside = |at: usize| {
        let k = before.partition_point(|(start, _)| *start < at);
        k > 0
            && before
                .get(k - 1)
                .is_some_and(|(start, end)| *start < at && at < *end)
    };
    for piece in &sorted {
        if inside(piece.from) || inside(piece.to) {
            return Err(argument(format!(
                "span {}..{} of stream {} cuts a token or an inline image",
                piece.from, piece.to, id.num
            )));
        }
    }
    // The new data and the expected tokens.
    // The capacity is by an estimate of the result length: no doubling on growth (the edit memory).
    let mut out: Vec<u8> = Vec::with_capacity(grown);
    // The expected tokens are segments of the source and of the replacements, without copies.
    let mut expected: Vec<&[u8]> = Vec::new();
    let mut lexeme = 0usize;
    let mut at = 0usize;
    let source: &[u8] = original;
    for piece in &sorted {
        keep_lexemes(
            source,
            &before,
            &mut out,
            &mut expected,
            &mut lexeme,
            at,
            piece.from,
        );
        // The tokens of the segment leave.
        while let Some((_, end)) = before.get(lexeme) {
            if *end > piece.to {
                break;
            }
            lexeme += 1;
        }
        if let Some(first) = piece.bytes.first()
            && out.last().is_some_and(|last| regular(*last))
            && regular(*first)
        {
            out.push(b' ');
        }
        out.extend_from_slice(&piece.bytes);
        let replaced = lex(&piece.bytes)
            .ok_or_else(|| argument("edit by span broke the tokens: a truncated replacement"))?;
        expected.extend(
            replaced
                .iter()
                .map(|(start, end)| piece.bytes.get(*start..*end).unwrap_or_default()),
        );
        if let Some(last) = piece.bytes.last()
            && original.get(piece.to).is_some_and(|next| regular(*next))
            && regular(*last)
        {
            out.push(b' ');
        }
        at = piece.to;
    }
    keep_lexemes(
        source,
        &before,
        &mut out,
        &mut expected,
        &mut lexeme,
        at,
        len,
    );
    if out.as_slice() == original.as_ref() {
        return Ok(None);
    }
    let after = lex(&out).ok_or_else(|| {
        argument("edit by span broke the tokens: a truncated token in the result")
    })?;
    steps.check()?;
    let same = after.len() == expected.len()
        && after
            .iter()
            .zip(&expected)
            .all(|((start, end), want)| out.get(*start..*end) == Some(*want));
    if !same {
        return Err(argument(format!(
            "edit by span broke the tokens of stream {}: the tokens of the result are not equal to the tokens of the source and the replacements",
            id.num
        )));
    }
    Ok(Some(out))
}

/// An untouched segment `from..to` of the source goes to the result, its tokens (`before`, from the
/// number `lexeme`) go to the expected ones.
fn keep_lexemes<'s>(
    source: &'s [u8],
    before: &[(usize, usize)],
    out: &mut Vec<u8>,
    expected: &mut Vec<&'s [u8]>,
    lexeme: &mut usize,
    from: usize,
    to: usize,
) {
    out.extend_from_slice(source.get(from..to).unwrap_or_default());
    while let Some((start, end)) = before.get(*lexeme) {
        if *end > to {
            break;
        }
        if *start >= from {
            expected.push(source.get(*start..*end).unwrap_or_default());
        }
        *lexeme += 1;
    }
}

/// The dictionary and the data of the new stream (R14 'Stream write'): without a filter, without a
/// filter; Flate without parameters is `Plain` (the write compresses); other chains are `Plain`
/// (Flate), re-encoded. `/DL` is the new length.
fn stream_put(
    doc: &Document,
    dict: &Dict,
    data: Vec<u8>,
) -> Result<(Dict, StreamData, bool), Error> {
    let resolve = |value: Option<&Object>| -> Result<Option<Object>, Error> {
        match value {
            Some(object) => super::resolve(doc, object),
            None => Ok(None),
        }
    };
    let filter = resolve(dict.get(b"Filter"))?;
    let params = resolve(dict.get(b"DecodeParms"))?;
    let mut dict = dict.clone();
    if dict.contains_key(b"DL") {
        let length = i64::try_from(data.len()).map_err(|_| argument("data longer than i64"))?;
        dict.insert(Name::new("DL"), Object::Int(length));
    }
    let flate =
        |object: &Object| matches!(object, Object::Name(name) if name.as_bytes() == b"FlateDecode");
    let no_params = match &params {
        None => true,
        Some(Object::Array(items)) => items.iter().all(|item| *item == Object::Null),
        Some(_) => false,
    };
    let (plain, refiltered) = match &filter {
        None => (false, false),
        Some(Object::Array(items)) if items.is_empty() => (false, false),
        Some(object) if flate(object) && no_params => (true, false),
        Some(Object::Array(items)) if items.len() == 1 && items.iter().all(flate) && no_params => {
            (true, false)
        }
        Some(_) => (true, true),
    };
    if plain {
        dict.remove(b"Filter");
        dict.remove(b"DecodeParms");
        Ok((dict, StreamData::Plain(Bytes::from(data)), refiltered))
    } else {
        let length = data.len();
        Ok((
            dict,
            StreamData::Encoded(Bytes::from(data).slice(0..length)),
            false,
        ))
    }
}
