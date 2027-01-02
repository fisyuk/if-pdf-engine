//! The by-span edit of streams: only the needed segment of the unpacked stream changes, the rest
//! byte for byte; `/PieceInfo` is R15.
use std::collections::{BTreeMap, BTreeSet, btree_map};
use std::sync::Arc;

use ifpdf_model::{
    Body, Bytes, Dict, Document, EditOptions, Error, ErrorKind, Name, ObjId, Object, Page,
    PageEdit, Put, Resources, StreamData, Warning,
};

use super::names::{Link, Lists, PartsId, Roots, frame_of, page_streams};
use super::scan::{Lexemes, Truncated, lexemes};
use super::{Budget, Frame, Held, Lookup, Steps, inline_components, limits, page_content};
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
    /// [`Rewrite::apply`] it is empty: the date is already set. A page that cannot be read is never
    /// among them, though it may use the stream, and gets no `/LastModified`.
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
/// through the resources and `/AP`. What pages share is kept once: the lists by their place, and for
/// a part and a stream the first two pages that use it. Which pages more is an answer of its own
/// ([`Index::pages_of`], [`Index::listed`]).
struct Index {
    /// A page that cannot be read fails only the edits that touch it: it is kept as its error and
    /// uses nothing.
    pages: Vec<Result<PageAt, Error>>,
    /// The first of them.
    unread: Option<usize>,
    parts: BTreeMap<ObjId, Users>,
    /// How many pages of the index have a list of parts, at most two.
    met: Vec<u8>,
    /// The first path to a stream from a page (the name lookup at the callers), and its second page.
    links: BTreeMap<ObjId, Link>,
    lists: Lists,
    /// The stream last asked for in [`Index::reaches`] and the lists that lead to it.
    asked: Option<(ObjId, Vec<bool>)>,
}

/// The first two pages of a part, in page order; 0 is none.
#[derive(Clone, Copy)]
struct Users {
    first: u32,
    second: u32,
}

/// A page of the index: its object, its parts and the lists that it starts from.
struct PageAt {
    id: Option<ObjId>,
    parts: PartsId,
    roots: Roots,
}

/// Where parts stand ([`Index::listed`]), both ascending.
#[derive(Default)]
struct Listed {
    /// A part, a list that has it and a position there.
    places: Vec<(ObjId, PartsId, u32)>,
    /// A list of them and a page that has it.
    pages: Vec<(PartsId, u32)>,
}

impl Listed {
    /// The places of `part`.
    fn of(&self, part: ObjId) -> &[(ObjId, PartsId, u32)] {
        let from = self.places.partition_point(|(id, ..)| *id < part);
        let to = self.places.partition_point(|(id, ..)| *id <= part);
        self.places.get(from..to).unwrap_or_default()
    }

    /// The pages of `list`.
    fn pages(&self, list: PartsId) -> &[(PartsId, u32)] {
        let from = self.pages.partition_point(|(id, _)| *id < list);
        let to = self.pages.partition_point(|(id, _)| *id <= list);
        self.pages.get(from..to).unwrap_or_default()
    }
}

impl Index {
    fn new(limits: &crate::Limits) -> Index {
        Index {
            pages: Vec::new(),
            unread: None,
            parts: BTreeMap::new(),
            met: Vec::new(),
            links: BTreeMap::new(),
            lists: Lists::within(Held::new(limits)),
            asked: None,
        }
    }

    fn build(doc: &Document, limits: &crate::Limits) -> Result<Index, Error> {
        let mut index = Index::new(limits);
        for number in 1..=doc.page_count() {
            index.add(doc, number)?;
        }
        Ok(index)
    }

    /// The page `number` comes after those before it.
    fn add(&mut self, doc: &Document, number: usize) -> Result<(), Error> {
        let page = doc
            .page(number)
            .ok_or_else(|| argument(format!("no page {number}")))?;
        let at = u32::try_from(number)
            .map_err(|_| Error::new(ErrorKind::Limit, "too many pages to edit"))?;
        self.lists.held().charge(size_of::<PageAt>(), None)?;
        let found = match page.and_then(|page| self.read(doc, &page, at)) {
            Err(error) if error.kind == ErrorKind::Limit => return Err(error),
            Err(error) => {
                let size = super::name_weight(error.message.len());
                self.lists.held().charge(size, error.object)?;
                self.unread.get_or_insert(number);
                Err(error)
            }
            Ok(page) => {
                self.meet(page.parts, at)?;
                Ok(page)
            }
        };
        self.pages.push(found);
        Ok(())
    }

    fn read(&mut self, doc: &Document, page: &Page<'_>, number: u32) -> Result<PageAt, Error> {
        let parts = self.lists.parts(doc, page)?;
        let roots = page_streams(doc, number, page, &mut self.lists, &mut self.links)?;
        Ok(PageAt {
            id: page.id(),
            parts,
            roots,
        })
    }

    /// The error of a page that cannot be read, where the edit `edit` needs it: the page itself is
    /// edited, or a page alone with what the unread one may use as well: a form, or parts that one
    /// span joins. A single part is copied instead.
    fn unread_by(&self, edit: &Edit) -> Option<Error> {
        let Scope::Page(page) = edit.scope else {
            return None;
        };
        let error = |page: usize| {
            self.pages
                .get(page.checked_sub(1)?)?
                .as_ref()
                .err()
                .cloned()
        };
        let one = |pos: Pos| match pos.stream {
            StreamRef::Contents { part, .. } => Some(part),
            StreamRef::Object(_) => None,
        };
        error(page).or_else(|| {
            let (from, to) = (one(edit.span.from), one(edit.span.to));
            match from.is_some() && from == to {
                true => None,
                false => error(self.unread?),
            }
        })
    }

    /// The page `number` uses the parts of `list`: the third page of a list changes nothing.
    fn meet(&mut self, list: PartsId, number: u32) -> Result<(), Error> {
        let at = list as usize;
        if self.met.len() <= at {
            self.met.resize(at + 1, 0);
        }
        let Some(met) = self.met.get_mut(at).filter(|met| **met < 2) else {
            return Ok(());
        };
        *met += 1;
        let first = *met == 1;
        let ids = Arc::clone(self.lists.part_ids(list));
        if first {
            // With the reading of the list, one look at each entry.
            self.lists.held().work(ids.len())?;
        } else {
            self.lists.pass(ids.len())?;
        }
        for part in ids.iter() {
            match self.parts.entry(*part) {
                btree_map::Entry::Occupied(mut users) => {
                    let users = users.get_mut();
                    if users.first != number && users.second == 0 {
                        users.second = number;
                    }
                }
                btree_map::Entry::Vacant(users) => {
                    let size = size_of::<(ObjId, Users)>();
                    self.lists.held().charge(size, Some(*part))?;
                    users.insert(Users {
                        first: number,
                        second: 0,
                    });
                }
            }
        }
        Ok(())
    }

    fn page(&self, page: usize) -> Option<&PageAt> {
        self.pages.get(page.checked_sub(1)?)?.as_ref().ok()
    }

    /// The pages that could be read, with their numbers.
    fn read_pages(&self) -> impl Iterator<Item = (usize, &PageAt)> {
        let pages = (1..).zip(&self.pages);
        pages.filter_map(|(number, page)| Some((number, page.as_ref().ok()?)))
    }

    fn parts_of(&self, page: usize) -> &[ObjId] {
        self.page(page)
            .map_or(&[], |page| self.lists.part_ids(page.parts))
    }

    /// The part stands in `/Contents` of `page` more than once.
    fn twice(&self, part: ObjId, page: usize) -> bool {
        self.page(page)
            .is_some_and(|page| self.lists.twice(page.parts, part))
    }

    /// The part belongs to another page, twice to this one, or to a form as well.
    fn shared_part(&self, part: ObjId, page: usize) -> bool {
        let others = self
            .parts
            .get(&part)
            .is_some_and(|users| users.second != 0 || users.first as usize != page);
        others || self.twice(part, page) || self.links.contains_key(&part)
    }

    /// Whether `page` reaches the stream `id` through its resources or annotations.
    fn reaches(&mut self, page: usize, id: ObjId) -> Result<bool, Error> {
        let Some(link) = self.links.get(&id) else {
            return Ok(false);
        };
        if link.page as usize == page || link.second as usize == page {
            return Ok(true);
        }
        if link.second == 0 {
            return Ok(false);
        }
        if self.asked.as_ref().is_none_or(|(asked, _)| *asked != id) {
            let marks = self.lists.leading(&BTreeSet::from([id]))?;
            self.asked = Some((id, marks));
        }
        let marks = self.asked.as_ref().map(|(_, marks)| marks);
        Ok(marks.is_some_and(|marks| self.page(page).is_some_and(|page| page.leads(marks))))
    }

    /// The pages affected by the edit of the streams `ids`, for all of them together: one pass over
    /// the lists and one over the pages, where one of them has more than one page.
    fn pages_of(&mut self, ids: &BTreeSet<ObjId>) -> Result<BTreeSet<usize>, Error> {
        let mut out = BTreeSet::new();
        let (mut parts, mut streams) = (BTreeSet::new(), BTreeSet::new());
        for id in ids {
            let part = self.parts.get(id).map(|users| (users.first, users.second));
            let stream = self.links.get(id).map(|link| (link.page, link.second));
            for (users, several) in [(part, &mut parts), (stream, &mut streams)] {
                if let Some((first, second)) = users {
                    out.insert(first as usize);
                    if second != 0 {
                        several.insert(*id);
                    }
                }
            }
        }
        if parts.is_empty() && streams.is_empty() {
            return Ok(out);
        }
        let marks = match streams.is_empty() {
            true => Vec::new(),
            false => self.lists.leading(&streams)?,
        };
        let listed = self.listed(&parts)?;
        self.lists.pass(self.pages.len())?;
        out.extend(listed.pages.iter().map(|(_, page)| *page as usize));
        let leading = self.read_pages().filter(|(_, page)| page.leads(&marks));
        out.extend(leading.map(|(number, _)| number));
        Ok(out)
    }

    /// Where the parts `parts` stand: one pass over the lists and one over the pages.
    fn listed(&mut self, parts: &BTreeSet<ObjId>) -> Result<Listed, Error> {
        let mut out = Listed::default();
        if parts.is_empty() {
            return Ok(out);
        }
        out.places = self.lists.places_of(parts)?;
        let mut lists: Vec<PartsId> = out.places.iter().map(|(_, list, _)| *list).collect();
        lists.sort_unstable();
        lists.dedup();
        self.lists.pass(self.pages.len())?;
        for (number, page) in (1u32..).zip(&self.pages) {
            let Ok(page) = page else { continue };
            if lists.binary_search(&page.parts).is_ok() {
                let size = size_of::<(PartsId, u32)>();
                self.lists.held().charge(size, page.id)?;
                out.pages.push((page.parts, number));
            }
        }
        out.pages.sort_unstable();
        Ok(out)
    }
}

impl PageAt {
    /// Whether one of the lists of `marks` is one that the page starts from.
    fn leads(&self, marks: &[bool]) -> bool {
        let mut roots = self.roots.iter().flatten();
        roots.any(|list| marks.get(*list as usize) == Some(&true))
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
    /// the `/PieceInfo` of pages and forms in the same transaction (R15). A page that cannot be read
    /// fails only the edits of [`Scope::Page`] that touch it or what it may share; an edit of
    /// [`Scope::Object`] goes on as if that page were not there. The same as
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
        Ok(self.prepare_within(doc, &limits(doc), false)?.0)
    }

    /// As [`Rewrite::prepare`], but an edit that cannot be made is given back with its reason, and
    /// so is every other edit of its stream. If any is given back, prepare the rest anew: an edit
    /// across parts may have been made in one part only. `Err` is a limit, or what concerns no
    /// single stream.
    pub fn prepare_each(self, doc: &Document) -> Result<(Prepared, Vec<(Span, Error)>), Error> {
        self.prepare_within(doc, &limits(doc), true)
    }

    /// [`Rewrite::prepare_each`] with `each`; without it the first edit that cannot be made ends
    /// the call.
    pub(super) fn prepare_within(
        self,
        doc: &Document,
        limits: &crate::Limits,
        each: bool,
    ) -> Result<(Prepared, Vec<(Span, Error)>), Error> {
        if self.edits.is_empty() {
            return Ok(Default::default());
        }
        let mut index = Index::build(doc, limits)?;
        let mut groups = Groups::default();
        let spans: Vec<Span> = self.edits.iter().map(|edit| edit.span).collect();
        // The edits given back by their number, and the streams that cannot be edited.
        let mut edits: BTreeMap<usize, Error> = BTreeMap::new();
        let mut streams = Refused {
            each,
            streams: BTreeMap::new(),
        };
        for (seq, edit) in self.edits.into_iter().enumerate() {
            let (StreamRef::Object(from) | StreamRef::Contents { id: from, .. }) =
                edit.span.from.stream;
            if let Some(error) = index.unread_by(&edit) {
                streams.add(from, error.clone())?;
                edits.insert(seq, error);
                continue;
            }
            if let Err(error) = split(&mut index, &mut groups, seq, edit, doc.page_count()) {
                streams.add(error.object.unwrap_or(from), error.clone())?;
                edits.insert(seq, error);
            }
        }
        for (id, (object, page)) in &groups.kinds {
            if *object && *page {
                let error = argument(format!(
                    "stream {} is edited in one Rewrite by both the Object and Page scopes",
                    id.num
                ));
                streams.add(*id, error)?;
            }
        }
        let written = prepare(doc, limits, &mut index, &groups, &mut streams)?;
        for ((id, _), pieces) in &groups.pieces {
            if let Some(error) = streams.streams.get(id) {
                for piece in pieces {
                    edits.entry(piece.seq).or_insert_with(|| error.clone());
                }
            }
        }
        let back = edits
            .into_iter()
            .filter_map(|(seq, error)| Some((*spans.get(seq)?, error)))
            .collect();
        let in_place = written.iter().filter(|stream| stream.key.1.is_none());
        let in_place: BTreeSet<ObjId> = in_place.map(|stream| stream.key.0).collect();
        let pages = index.pages_of(&in_place)?;
        let forms = in_place.into_iter();
        let prepared = Prepared {
            written,
            pages,
            forms: forms.filter(|id| index.links.contains_key(id)).collect(),
        };
        Ok((prepared, back))
    }
}

/// The streams that cannot be edited, each with its first reason.
struct Refused {
    /// Gather them ([`Rewrite::prepare_each`]); otherwise the first ends the call.
    each: bool,
    streams: BTreeMap<ObjId, Error>,
}

impl Refused {
    fn add(&mut self, id: ObjId, error: Error) -> Result<(), Error> {
        if !self.each || error.kind == ErrorKind::Limit {
            return Err(error);
        }
        self.streams.entry(id).or_insert(error);
        Ok(())
    }
}

/// The edits prepared by [`Rewrite::prepare`]: written by [`Prepared::commit`] inside the caller's
/// transaction.
#[derive(Default)]
pub struct Prepared {
    written: Vec<Written>,
    /// The pages that the streams written in place affect, and those of them that are forms.
    pages: BTreeSet<usize>,
    forms: Vec<ObjId>,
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
        let mut touched = self.pages;
        touched.extend(pages);
        let mut all_forms = self.forms;
        all_forms.extend(forms);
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
    index: &mut Index,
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
            if index.page(n).and_then(|page| page.id).is_none() {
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
                let alone = index
                    .links
                    .get(&a)
                    .is_some_and(|link| link.page as usize == n && link.second == 0);
                if !alone && !index.reaches(n, a)? {
                    return Err(argument(format!(
                        "stream {} is unreachable from page {n}",
                        a.num
                    )));
                }
                if !alone || index.parts.contains_key(&a) {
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
                    if let Some(first) = index.parts.get(&a).map(|users| users.first) {
                        groups.page_of.entry(a).or_insert(first as usize);
                    }
                    groups.push((a, None), scope, piece);
                    return Ok(());
                }
                None => {
                    let at = |index: &Index, n| {
                        let parts = index.parts_of(n);
                        parts.get(i) == Some(&a) && parts.get(j) == Some(&b)
                    };
                    let users = index.parts.get(&a).copied();
                    let first = users.map(|users| users.first as usize);
                    match first.filter(|n| at(index, *n)) {
                        Some(first) => Some(first),
                        // Another page is an error too: which one, the pages tell.
                        None if users.is_some_and(|users| users.second != 0) => {
                            index.lists.pass(count)?;
                            (1..=count).find(|n| at(index, *n))
                        }
                        None => None,
                    }
                    .ok_or_else(|| {
                        argument(format!(
                            "no page with the parts {} and {} at positions {i} and {j}",
                            a.num, b.num
                        ))
                    })?
                }
            };
            if i == j {
                if index.twice(a, owner) {
                    return Err(unsupported(
                        Some(a),
                        format!("part {} appears in /Contents of page {owner} twice", a.num),
                    ));
                }
                let copy = index.unread.is_some() || index.shared_part(a, owner);
                let copy = copy.then_some(owner);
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
            index.lists.held().work(j - i)?;
            let touched = index.parts_of(owner).get(i..=j).unwrap_or_default();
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

/// The bytes at the start of a `/Contents` part that belong to a token begun in an earlier part, and
/// those at its end from the start of a token that a later part ends: an inline image, or a string,
/// over a boundary that ISO 32000-2, 7.8.2 allows only between tokens. Both 0 for a whole part.
type Border = (usize, usize);

/// The borders of the parts of the pages of one call, by page: `None` for a page whose content
/// cannot be read or ends in a token. Found where the part alone refuses, in one pass a page.
struct Borders {
    budget: Budget,
    pages: BTreeMap<usize, Option<Vec<Border>>>,
    /// Where the parts of the call stand, found at the first refusal.
    listed: Option<Listed>,
}

impl Borders {
    /// The borders of the part `id` for the edit `key`, the same at every place it changes: `None`
    /// where the part is whole, stands with different borders, or is also a stream of another kind.
    fn of(
        &mut self,
        doc: &Document,
        index: &mut Index,
        groups: &Groups,
        key: Key,
        limits: &crate::Limits,
        steps: &std::rc::Rc<Steps>,
    ) -> Result<Option<Border>, Error> {
        let (id, copy) = key;
        if copy.is_none() && index.links.contains_key(&id) {
            return Ok(None);
        }
        let listed = match &mut self.listed {
            Some(listed) => listed,
            None => {
                let ids = groups.pieces.keys().map(|(id, _)| *id).collect();
                self.listed.insert(index.listed(&ids)?)
            }
        };
        let places = listed.of(id);
        // The pages in their order, each with its list.
        let pages: Vec<(usize, PartsId)> = match copy {
            Some(page) => {
                let at = index.page(page).map(|at| (page, at.parts));
                at.into_iter().collect()
            }
            None => {
                let mut lists: Vec<PartsId> = places.iter().map(|(_, list, _)| *list).collect();
                lists.dedup();
                let mut pages = Vec::new();
                for list in lists {
                    let having = listed.pages(list);
                    index.lists.pass(having.len())?;
                    pages.extend(having.iter().map(|(list, page)| (*page as usize, *list)));
                }
                pages.sort_unstable();
                pages
            }
        };
        let mut found = None;
        for (page, list) in pages {
            let count = index.lists.part_ids(list).len();
            // A part that is the whole content has no neighbours.
            let known = match count {
                1 => Some(&[(0, 0)][..]),
                _ => Borders::page(
                    &mut self.pages,
                    &mut self.budget,
                    index.lists.held(),
                    (doc, page),
                    limits,
                    steps,
                )?,
            };
            let Some(borders) = known.filter(|borders| borders.len() == count) else {
                return Ok(None);
            };
            let from = places.partition_point(|(_, at, _)| *at < list);
            let to = places.partition_point(|(_, at, _)| *at <= list);
            let places = places.get(from..to).unwrap_or_default();
            index.lists.pass(places.len())?;
            let borders = places
                .iter()
                .filter_map(|(.., at)| borders.get(*at as usize));
            for border in borders {
                if *found.get_or_insert(*border) != *border {
                    return Ok(None);
                }
            }
        }
        Ok(found.filter(|border| *border != (0, 0)))
    }

    /// The borders of the parts of `page`, kept in `pages` for the call and charged to `held`.
    fn page<'p>(
        pages: &'p mut BTreeMap<usize, Option<Vec<Border>>>,
        budget: &mut Budget,
        held: &mut Held,
        (doc, page): (&Document, usize),
        limits: &crate::Limits,
        steps: &std::rc::Rc<Steps>,
    ) -> Result<Option<&'p [Border]>, Error> {
        if let btree_map::Entry::Vacant(slot) = pages.entry(page) {
            let found = match borders(doc, page, budget, limits, steps) {
                Err(error) if error.kind == ErrorKind::Limit => return Err(error),
                found => found.ok().flatten(),
            };
            held.charge(found.as_deref().map_or(0, size_of_val), None)?;
            slot.insert(found);
        }
        Ok(pages.get(&page).and_then(Option::as_deref))
    }
}

/// The borders of the parts of `page` in one pass over its joined content; `None` where it ends in a
/// token.
fn borders(
    doc: &Document,
    page: usize,
    budget: &mut Budget,
    limits: &crate::Limits,
    steps: &std::rc::Rc<Steps>,
) -> Result<Option<Vec<Border>>, Error> {
    let Some(page) = doc.page(page).transpose()? else {
        return Ok(None);
    };
    let content = page_content(doc, &page, budget)?;
    let frame = Frame::page(&page, steps);
    let lookup = Lookup::Frame(&frame);
    let space = |object: &Object| inline_components(doc, &lookup, object);
    let found = part_borders(
        lexemes(&content, &limits.operands, &space),
        content.part_bounds(),
    );
    steps.check()?;
    Ok(found.ok())
}

/// The borders of the parts `bounds` of the content of `tokens`.
fn part_borders(
    mut tokens: Lexemes<'_>,
    bounds: impl Iterator<Item = (usize, usize)>,
) -> Result<Vec<Border>, Truncated> {
    let mut token = tokens.next()?;
    let mut out = Vec::new();
    for (from, to) in bounds {
        while token.is_some_and(|(_, end)| end <= from) {
            token = tokens.next()?;
        }
        let head = match token {
            Some((start, end)) if start < from => end.min(to) - from,
            _ => 0,
        };
        while token.is_some_and(|(_, end)| end <= to) {
            token = tokens.next()?;
        }
        let tail = match token {
            Some((start, _)) if start < to => to - start.max(from + head),
            _ => 0,
        };
        out.push((head, tail));
    }
    while token.is_some() {
        token = tokens.next()?;
    }
    Ok(out)
}

/// The data, the checks and the new streams of all groups, before the transaction. The streams are
/// read one at a time: the unpacked data of the previous one is released before the next (the
/// groups of one stream follow in a row); the decompression budget is per stream. The new data of
/// all streams of a call is at most the document's `file_bytes` (the edit memory), beyond that
/// `Limit` before reading the next stream. A stream that cannot be edited goes to `refused`, and
/// nothing of it is written.
fn prepare(
    doc: &Document,
    limits: &crate::Limits,
    index: &mut Index,
    groups: &Groups,
    refused: &mut Refused,
) -> Result<Vec<Written>, Error> {
    let file_bytes = limits.operands.file_bytes;
    let steps = Steps::new();
    let mut borders = Borders {
        budget: Budget::repeats(limits.decoded),
        pages: BTreeMap::new(),
        listed: None,
    };
    let mut current: Option<(ObjId, Dict, Arc<[u8]>)> = None;
    let mut held = 0usize;
    let mut out: Vec<Written> = Vec::new();
    let mut stream = |key: &Key, pieces: &[Piece]| -> Result<Option<Written>, Error> {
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
            return Ok(None);
        };
        let rewritten = |links: &BTreeMap<ObjId, Link>, border| {
            rewrite_stream(
                doc, links, groups, id, dict, original, border, pieces, limits, file_bytes, &steps,
            )
        };
        // A part that its neighbours cut a token of is refused alone, or its bytes read as other
        // tokens: once more between its borders. The first refusal stands where that does not
        // help.
        let data = match rewritten(&index.links, (0, 0)) {
            Err(first) if first.kind != ErrorKind::Limit => {
                match borders.of(doc, index, groups, *key, limits, &steps)? {
                    Some(border) => {
                        rewritten(&index.links, border).map_err(|second| match second.kind {
                            ErrorKind::Limit => second,
                            _ => first,
                        })?
                    }
                    None => return Err(first),
                }
            }
            data => data?,
        };
        let Some(data) = data else {
            return Ok(None);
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
        Ok(Some(Written {
            key: *key,
            dict,
            data,
            refiltered,
            plain,
            length,
        }))
    };
    for (key, pieces) in &groups.pieces {
        let id = key.0;
        if refused.streams.contains_key(&id) {
            continue;
        }
        match stream(key, pieces) {
            Ok(written) => out.extend(written),
            Err(error) => {
                refused.add(id, error)?;
                out.retain(|written| written.key.0 != id);
            }
        }
    }
    Ok(out)
}

/// The new data of the stream `id` with the edits `pieces`; without changes, `None`. The bytes of
/// `border` are copied and no edit reaches into them.
#[allow(clippy::too_many_arguments)]
fn rewrite_stream(
    doc: &Document,
    links: &BTreeMap<ObjId, Link>,
    groups: &Groups,
    id: ObjId,
    dict: &Dict,
    original: &Arc<[u8]>,
    border: Border,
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
        None => match frame_of(doc, links, id, steps, limits)? {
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
        None => Lookup::Dict(&empty, steps),
    };
    let space = |object: &Object| inline_components(doc, &lookup, object);
    // The new data. The capacity is by an estimate of the result length: no doubling on growth (the
    // edit memory).
    let mut out: Vec<u8> = Vec::with_capacity(grown);
    let mut at = 0usize;
    // How far what stays after a piece has moved.
    let mut moved: Vec<usize> = Vec::with_capacity(sorted.len());
    for piece in &sorted {
        out.extend_from_slice(original.get(at..piece.from).unwrap_or_default());
        if let Some(first) = piece.bytes.first()
            && out.last().is_some_and(|last| regular(*last))
            && regular(*first)
        {
            out.push(b' ');
        }
        // Between `EI` and the operator that a deletion moves up to it: glued they would be read
        // apart, but are one token (ISO 32000-2, 8.9.7).
        if piece.bytes.is_empty()
            && out.ends_with(b"EI")
            && original.get(piece.to).is_some_and(|next| regular(*next))
            && piece.from < piece.to
        {
            out.push(b' ');
        }
        out.extend_from_slice(&piece.bytes);
        if let Some(last) = piece.bytes.last()
            && original.get(piece.to).is_some_and(|next| regular(*next))
            && regular(*last)
        {
            out.push(b' ');
        }
        at = piece.to;
        moved.push(out.len().wrapping_sub(at));
    }
    out.extend_from_slice(original.get(at..).unwrap_or_default());
    let changed = out.as_slice() != original.as_ref();
    // The tokens lie between the borders.
    let (head, tail) = border;
    let between = |bytes: &[u8]| -> Option<Content> {
        let inner = bytes.get(head..bytes.len().checked_sub(tail)?)?;
        Some(Content::single(inner.into(), StreamRef::Object(id)))
    };
    let source = match border {
        (0, 0) => Some(Content::single(Arc::clone(original), StreamRef::Object(id))),
        _ => between(original),
    };
    let result = match changed {
        true => between(&out),
        false => None,
    };
    let read = Reading {
        id,
        limits: &limits.operands,
        space: &space,
    };
    let mut check = Check {
        result: result
            .as_ref()
            .map(|content| (content, read.tokens(content))),
        truncated: changed && result.is_none(),
        differs: false,
    };
    let walked = match &source {
        Some(source) => side_by_side(&read, source, head, (&sorted, &moved), &mut check),
        None => Err(Truncated),
    };
    // The errors in their order, whichever was met first.
    let walked = walked.map_err(|Truncated| {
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
    let bordered = |piece: &Piece| piece.from < head || piece.to > len - tail;
    let cut = sorted
        .iter()
        .position(bordered)
        .into_iter()
        .chain(walked.cut)
        .min();
    if let Some(piece) = cut.and_then(|cut| sorted.get(cut)) {
        return Err(argument(format!(
            "span {}..{} of stream {} cuts a token or an inline image",
            piece.from, piece.to, id.num
        )));
    }
    if walked.replacement {
        return Err(argument(
            "edit by span broke the tokens: a truncated replacement",
        ));
    }
    if !changed {
        return Ok(None);
    }
    check.end();
    if check.truncated {
        return Err(argument(
            "edit by span broke the tokens: a truncated token in the result",
        ));
    }
    steps.check()?;
    if check.differs {
        return Err(argument(format!(
            "edit by span broke the tokens of stream {}: the tokens of the result are not equal to the tokens of the source and the replacements",
            id.num
        )));
    }
    Ok(Some(out))
}

/// The tokens of the result, asked for one by one as the source and the replacements give
/// them: no token is kept. Without a result there is nothing to compare.
struct Check<'c> {
    result: Option<(&'c Content, Lexemes<'c>)>,
    truncated: bool,
    differs: bool,
}

impl<'c> Check<'c> {
    /// The next token of the result; `None` at its end and past an error.
    fn token(&mut self) -> Option<&'c [u8]> {
        let (content, tokens) = self.result.as_mut()?;
        match tokens.next() {
            Ok(found) => {
                found.map(|(start, end)| content.bytes.get(start..end).unwrap_or_default())
            }
            Err(Truncated) => {
                self.truncated = true;
                self.result = None;
                None
            }
        }
    }

    /// The next token of the result is `want`. A difference does not end the walk: a truncated
    /// token after it is the error to name.
    fn expect(&mut self, want: &[u8]) {
        if self.result.is_some() && self.token() != Some(want) {
            self.differs = true;
        }
    }

    /// [`Check::expect`] of a token that stays: it is a copy where the edit has moved it, so the
    /// bytes are compared only for a token at another place.
    fn expect_at<'w>(&mut self, place: (usize, usize), want: impl FnOnce() -> &'w [u8]) {
        let Some((content, tokens)) = self.result.as_mut() else {
            return;
        };
        match tokens.next() {
            Ok(Some(found)) if found == place => {}
            Ok(found) => {
                let found = found.map(|(start, end)| content.bytes.get(start..end));
                self.differs |= found.flatten() != Some(want());
            }
            Err(Truncated) => {
                self.truncated = true;
                self.differs = true;
                self.result = None;
            }
        }
    }

    /// Nothing more is expected.
    fn end(&mut self) {
        while self.token().is_some() {
            self.differs = true;
        }
    }
}

/// How the tokens of the stream `id` are read.
struct Reading<'r> {
    id: ObjId,
    limits: &'r ifpdf_model::Limits,
    space: &'r dyn Fn(&Object) -> Option<usize>,
}

impl Reading<'_> {
    fn tokens<'c>(&'c self, content: &'c Content) -> Lexemes<'c> {
        lexemes(content, self.limits, self.space)
    }
}

/// What [`side_by_side`] met: the first piece that cuts a token of the source, and whether a
/// replacement ends in one.
#[derive(Default)]
struct Walked {
    cut: Option<usize>,
    replacement: bool,
}

/// One pass over the tokens of `source`, which begins at the offset `head` of the stream: those that
/// the pieces leave, and the tokens of the replacements in their places, go to `check`. The source
/// is read to its end, whatever is met: that it is truncated is the first error.
fn side_by_side(
    read: &Reading<'_>,
    source: &Content,
    head: usize,
    (pieces, moved): (&[Piece], &[usize]),
    check: &mut Check<'_>,
) -> Result<Walked, Truncated> {
    let mut walked = Walked::default();
    let replace = |piece: &Piece, walked: &mut Walked, check: &mut Check<'_>| {
        if piece.bytes.is_empty() || walked.replacement {
            return;
        }
        let content = Content::single(piece.bytes.as_slice().into(), StreamRef::Object(read.id));
        let mut tokens = read.tokens(&content);
        loop {
            match tokens.next() {
                Ok(Some((start, end))) => {
                    check.expect(content.bytes.get(start..end).unwrap_or_default());
                }
                Ok(None) => return,
                Err(Truncated) => {
                    walked.replacement = true;
                    return;
                }
            }
        }
    };
    let ends = (0..).zip(pieces);
    let mut ends = ends
        .flat_map(|(k, piece)| [(k, piece.from), (k, piece.to)])
        .peekable();
    let mut tokens = read.tokens(source);
    // The pieces not met yet, and whether the replacement of the first is given.
    let mut left = pieces;
    let mut given = false;
    // The next end of a piece: a token up to it stays, as most do.
    let mut next = ends.peek().map_or(usize::MAX, |(_, at)| *at);
    let mut shift = 0usize;
    while let Some((start, end)) = tokens.next()? {
        let bytes = || source.bytes.get(start..end).unwrap_or_default();
        if !given && end + head <= next {
            check.expect_at((start.wrapping_add(shift), end.wrapping_add(shift)), bytes);
            continue;
        }
        let bytes = bytes();
        let (start, end) = (start + head, end + head);
        // The ends ascend with the pieces: the first inside a token is of the first piece that cuts.
        while let Some((k, at)) = ends.next_if(|(_, at)| *at < end) {
            if at > start && walked.cut.is_none() {
                walked.cut = Some(k);
            }
        }
        next = ends.peek().map_or(usize::MAX, |(_, at)| *at);
        let mut leaves = false;
        while let Some((piece, rest)) = left.split_first() {
            if end <= piece.from {
                break;
            }
            if !given {
                replace(piece, &mut walked, check);
                given = true;
            }
            if end <= piece.to {
                leaves = true;
                break;
            }
            left = rest;
            given = false;
        }
        if !leaves {
            check.expect(bytes);
        }
        let passed = (pieces.len() - left.len()).checked_sub(1);
        shift = passed.and_then(|at| moved.get(at)).map_or(0, |by| *by);
    }
    if given {
        left = left.get(1..).unwrap_or_default();
    }
    for piece in left {
        replace(piece, &mut walked, check);
    }
    Ok(walked)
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

#[cfg(test)]
mod tests {
    use super::super::files::{document, form, raw, stream};
    use super::*;

    /// Numbers that only look random, the same at each run (xorshift).
    struct Draw(u64);

    impl Draw {
        fn below(&mut self, count: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as usize % count
        }

        /// One of `count` objects from the number `first`.
        fn one(&mut self, first: usize, count: usize) -> String {
            format!("{} 0 R ", first + self.below(count))
        }

        /// Up to three entries of a dictionary, each one of `count` objects from `first`.
        fn entries(&mut self, first: usize, count: usize) -> String {
            let names = 0..self.below(4);
            names
                .map(|k| format!("/N{k} {}", self.one(first, count)))
                .collect()
        }

        /// A `/Resources` dictionary: its categories direct, shared, or behind two references.
        fn resources(&mut self) -> String {
            let forms = match self.below(5) {
                0 => String::new(),
                1 => format!("/XObject << {} >>", self.entries(FORMS, 8)),
                2 => "/XObject 36 0 R".into(),
                _ => format!("/XObject {}", self.one(23, 3)),
            };
            let fonts = match self.below(4) {
                0 | 1 => String::new(),
                2 => format!("/Font << {} >>", self.entries(FONTS, 2)),
                _ => format!("/Font {}", self.one(26, 2)),
            };
            format!("<< {forms} {fonts} >>")
        }

        /// The entries of a page.
        fn page(&mut self) -> String {
            let resources = match self.below(3) {
                0 => self.one(28, 2),
                _ => self.resources(),
            };
            let annots = match self.below(4) {
                0 => String::new(),
                1 => format!("/Annots [{}]", self.one(ANNOTS, 2)),
                2 => "/Annots 37 0 R".into(),
                _ => format!("/Annots {}", self.one(32, 2)),
            };
            let contents = match self.below(5) {
                0 => format!("/Contents {}", self.one(PARTS, 4)),
                1 => "/Contents 38 0 R".into(),
                2 => format!("/Contents [{}]", self.parts()),
                _ => format!("/Contents {}", self.one(34, 2)),
            };
            format!("/Resources {resources} {annots} {contents}")
        }

        /// Parts of a page, now and then a form among them.
        fn parts(&mut self) -> String {
            let count = self.below(4);
            (0..count)
                .map(|_| match self.below(8) {
                    0 => self.one(FORMS, 8),
                    _ => self.one(PARTS, 4),
                })
                .collect()
        }
    }

    const FORMS: usize = 3;
    const PARTS: usize = 11;
    const FONTS: usize = 15;
    const GLYPHS: usize = 17;
    const ANNOTS: usize = 30;

    /// A document of 6 pages, 8 forms, 4 parts and 2 Type 3 fonts that share dictionaries and
    /// arrays at random; the last page is a direct dictionary in `/Kids`. With `both`, a glyph
    /// procedure may stand in both fonts.
    fn random(draw: &mut Draw, both: bool) -> Document {
        let first = 39;
        let kids: String = (0..5).map(|k| format!("{} 0 R ", first + k)).collect();
        let last = draw.page();
        let mut all = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            format!(
                "<< /Type /Pages /Kids [{kids} << /Type /Page /Parent 2 0 R \
                 /MediaBox [0 0 99 99] {last} >>] /Count 6 >>"
            ),
        ];
        for _ in 0..8 {
            let own = match draw.below(3) {
                0 => String::new(),
                1 => format!("/Resources {}", draw.one(28, 2)),
                _ => format!("/Resources {}", draw.resources()),
            };
            all.push(form(&own, "a"));
        }
        all.extend((0..4).map(|_| stream("", "a")));
        for font in 0..2 {
            let glyphs = match both {
                true => draw.entries(GLYPHS, 4),
                false => draw.entries(GLYPHS + 2 * font, 2),
            };
            let resources = draw.resources();
            all.push(format!(
                "<< /Type /Font /Subtype /Type3 /CharProcs << {glyphs} >> /Resources {resources} >>"
            ));
        }
        for _ in 0..4 {
            let own = match draw.below(3) {
                0 => format!("/Resources {}", draw.resources()),
                _ => String::new(),
            };
            all.push(stream(&own, "a"));
        }
        all.push("null".into());
        all.push("null".into());
        all.extend((0..3).map(|_| format!("<< {} >>", draw.entries(FORMS, 8))));
        all.extend((0..2).map(|_| format!("<< {} >>", draw.entries(FONTS, 2))));
        all.extend((0..2).map(|_| draw.resources()));
        for _ in 0..2 {
            let look = match draw.below(2) {
                0 => draw.one(FORMS, 8),
                _ => format!("<< {} >>", draw.entries(FORMS, 8)),
            };
            all.push(format!(
                "<< /Type /Annot /Subtype /Stamp /Rect [0 0 9 9] /AP << /N {look} >> >>"
            ));
        }
        for _ in 0..2 {
            let count = draw.below(3);
            let items: String = (0..count).map(|_| draw.one(ANNOTS, 2)).collect();
            all.push(format!("[{items}]"));
        }
        all.extend((0..2).map(|_| format!("[{}]", draw.parts())));
        all.extend([draw.one(23, 3), draw.one(32, 2), draw.one(34, 2)]);
        assert_eq!(all.len() + 1, first);
        for _ in 0..5 {
            let entries = draw.page();
            all.push(format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 99 99] {entries} >>"
            ));
        }
        raw(&all, &ifpdf_model::Limits::default())
    }

    type Path = (u32, Option<ObjId>, bool, Option<ObjId>);

    fn path(link: &Link) -> Path {
        (link.page, link.holder, link.bound, link.caller)
    }

    /// Two users for a stream and lists that two pages have walked answer as the pages taken
    /// one by one, where nothing is shared between two walks.
    #[test]
    fn two_users_answer_as_the_pages_alone() {
        let mut draw = Draw(0x5147_6000_2026_1231);
        let (mut shared, mut third) = (0, 0);
        for turn in 0..40 {
            let both = turn % 2 == 1;
            let doc = random(&mut draw, both);
            let limits = limits(&doc);
            let mut index = Index::build(&doc, &limits).unwrap();
            let alone: Vec<Index> = (1..=6)
                .map(|number| {
                    let mut index = Index::new(&limits);
                    index.add(&doc, number).unwrap();
                    index
                })
                .collect();
            let parts = |page: usize| -> &[ObjId] { alone[page - 1].parts_of(1) };
            let ids = (3..39).map(|number| ObjId::new(number, 0));
            let mut all = BTreeSet::new();
            for id in ids.clone() {
                let label = format!("document {turn}, object {}", id.num);
                let using = |has: &dyn Fn(usize) -> bool| -> Vec<usize> {
                    (1..=6).filter(|page| has(*page)).collect()
                };
                let having = using(&|page| parts(page).contains(&id));
                let reaching = using(&|page| alone[page - 1].links.contains_key(&id));
                let two = |pages: &[usize]| {
                    let at = |k: usize| pages.get(k).map_or(0, |page| *page as u32);
                    (at(0), at(1))
                };
                let users = index
                    .parts
                    .get(&id)
                    .map(|users| (users.first, users.second));
                assert_eq!(users.unwrap_or_default(), two(&having), "{label}: part");
                let users = index.links.get(&id).map(|link| (link.page, link.second));
                assert_eq!(users.unwrap_or_default(), two(&reaching), "{label}: stream");
                if !both && let Some(first) = reaching.first() {
                    let want = path(&alone[first - 1].links[&id]);
                    assert_eq!(path(&index.links[&id]), want, "{label}: path");
                }
                for page in 1..=6 {
                    let times = parts(page).iter().filter(|part| **part == id).count();
                    let others = having.iter().any(|other| *other != page);
                    let want = others || times > 1 || !reaching.is_empty();
                    assert_eq!(index.shared_part(id, page), want, "{label}, page {page}");
                    let want = reaching.contains(&page);
                    assert_eq!(
                        index.reaches(page, id).unwrap(),
                        want,
                        "{label}, page {page}"
                    );
                }
                let listed = index.listed(&BTreeSet::from([id])).unwrap();
                let mut places: Vec<(usize, usize)> = Vec::new();
                for (_, list, at) in listed.of(id) {
                    let pages = listed.pages(*list).iter();
                    places.extend(pages.map(|(_, page)| (*page as usize, *at as usize)));
                }
                places.sort_unstable();
                let want: Vec<(usize, usize)> = (1..=6)
                    .flat_map(|page| {
                        let places = parts(page).iter().enumerate();
                        places
                            .filter(|(_, part)| **part == id)
                            .map(move |(at, _)| (page, at))
                    })
                    .collect();
                assert_eq!(places, want, "{label}: places");
                let want: BTreeSet<usize> = having.iter().chain(&reaching).copied().collect();
                let pages = index.pages_of(&BTreeSet::from([id])).unwrap();
                assert_eq!(pages, want, "{label}: pages");
                shared += usize::from(want.len() > 1);
                third += usize::from(reaching.len() > 2);
                all.extend(want);
            }
            assert_eq!(
                index.pages_of(&ids.collect()).unwrap(),
                all,
                "document {turn}"
            );
        }
        assert!(
            shared > 200 && third > 100,
            "{shared} shared, {third} of three pages"
        );
    }

    /// A glyph procedure of two fonts has the resources of both (ISO 32000-2, 9.6.4). What the page
    /// itself names keeps its first path; what the font met second alone leads to has the page too.
    ///
    #[test]
    fn a_glyph_of_two_fonts_has_the_resources_of_both() {
        let font = |entries: &str| {
            format!("<< /Type /Font /Subtype /Type3 /CharProcs << /g 5 0 R >> {entries} >>")
        };
        let doc = document(
            &[
                font("/Resources << /XObject << /X 6 0 R /Y 7 0 R >> >>"),
                font("/Resources << >>"),
                stream("", "a"),
                form("", "a"),
                form("", "a"),
            ],
            &["/Resources << /XObject << /X 6 0 R >> /Font << /A 3 0 R /B 4 0 R >> >>".into()],
        );
        let id = |number| ObjId::new(number, 0);
        let mut index = Index::build(&doc, &limits(&doc)).unwrap();
        // A list is taken from its end: the font met first is `/B`.
        assert_eq!(index.links[&id(5)].holder, Some(id(4)));
        assert_eq!(index.links[&id(6)].caller, None);
        let hidden = index.links.get(&id(7)).expect("behind the second font");
        assert_eq!((hidden.page, hidden.second), (1, 0));
        let pages = index.pages_of(&BTreeSet::from([id(7)])).unwrap();
        assert_eq!(pages, BTreeSet::from([1]));
    }

    /// A page of 100 parts, each ending inside an inline image that the next one ends, all edited in
    /// one call: the joined content is read for the borders once, not once for each part.
    #[test]
    fn borders_of_a_page_are_found_once() {
        const PARTS: usize = 100;
        let first = 10;
        let mut bodies = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        ];
        let list: String = (0..PARTS).map(|k| format!("{} 0 R ", first + k)).collect();
        bodies.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Contents [{list}] >>"
        ));
        bodies.resize(first - 1, "null".to_owned());
        let mut length = 0;
        for k in 0..PARTS {
            let head = if k > 0 { "(d EI " } else { "" };
            let tail = match k + 1 < PARTS {
                true => " BI /W 5 /H 1 /CS /G /BPC 8 ID ab",
                false => "",
            };
            let data = format!("{head}0 g{tail}");
            length += data.len() + 1;
            bodies.push(format!(
                "<< /Length {} >>\nstream\n{data}\nendstream",
                data.len()
            ));
        }
        let mut file = b"%PDF-1.7\n".to_vec();
        let mut places = Vec::new();
        for (index, body) in bodies.iter().enumerate() {
            places.push(file.len());
            file.extend(format!("{} 0 obj\n{body}\nendobj\n", index + 1).bytes());
        }
        let xref = file.len();
        let size = bodies.len() + 1;
        file.extend(format!("xref\n0 {size}\n0000000000 65535 f \n").bytes());
        for place in places {
            file.extend(format!("{place:010} 00000 n \n").bytes());
        }
        let trailer =
            format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n");
        file.extend(trailer.bytes());
        let doc = Document::open(Bytes::from(file), &ifpdf_model::Limits::default()).unwrap();

        let (limits, steps) = (limits(&doc), Steps::new());
        let mut index = Index::build(&doc, &limits).unwrap();
        // All parts are asked for in one call.
        let mut groups = Groups::default();
        for part in 0..PARTS {
            let id = ObjId::new((first + part) as u32, 0);
            groups.pieces.insert((id, None), Vec::new());
        }
        let mut borders = Borders {
            // Less than two readings of the page.
            budget: Budget::repeats(2 * length - 1),
            pages: BTreeMap::new(),
            listed: None,
        };
        let mut rewrite = Rewrite::new();
        for part in 0..PARTS {
            let id = ObjId::new((first + part) as u32, 0);
            let border = borders.of(&doc, &mut index, &groups, (id, None), &limits, &steps);
            let head = if part > 0 { "(d EI".len() } else { 0 };
            let tail = match part + 1 < PARTS {
                true => "BI /W 5 /H 1 /CS /G /BPC 8 ID ab".len(),
                false => 0,
            };
            assert_eq!(border.unwrap(), Some((head, tail)), "part {part}");
            let at = |offset: usize| Pos {
                stream: StreamRef::Contents {
                    part: part as u32,
                    id,
                },
                offset: offset as u64,
            };
            let from = if part > 0 { head + 1 } else { 0 };
            let span = Span {
                from: at(from),
                to: at(from + 1),
            };
            rewrite.replace(Scope::Object, span, b"1".to_vec());
        }
        assert_eq!(rewrite.prepare(&doc).unwrap().written.len(), PARTS);
    }

    /// What the pages of a document share is read once and walked by two pages: at most twice its
    /// entries and ten steps a page. The edits of a page look at each of its parts once together.
    ///
    #[test]
    fn the_index_walks_what_pages_share_twice() {
        const N: usize = 300;
        let each = |count: usize, text: &dyn Fn(usize) -> String| -> String {
            (0..count).map(text).collect()
        };
        let look = "<< /Type /Annot /Subtype /Stamp /Rect [0 0 9 9] /AP << /N 5 0 R >> >>";
        let parts = |count: usize| {
            let mut objects = vec![format!("[{}]", each(count, &|k| format!("{} 0 R ", 4 + k)))];
            objects.extend(vec![stream("", "a"); count]);
            objects
        };
        let mut forms = vec![format!(
            "<< {} >>",
            each(N, &|k| format!("/X{k} {} 0 R ", 4 + k))
        )];
        forms.extend(vec![form("", ""); N]);
        let annots = vec![
            format!("[{}]", "4 0 R ".repeat(N)),
            look.into(),
            form("", ""),
        ];
        let rows = [
            ("/XObject", forms, "/Resources << /XObject 3 0 R >>"),
            ("/Annots", annots, "/Annots 3 0 R"),
            ("/Contents", parts(N), "/Contents 3 0 R"),
        ];
        for (label, objects, page) in rows {
            let doc = document(&objects, &vec![page.to_string(); N]);
            let steps = Index::build(&doc, &limits(&doc)).unwrap().lists.steps();
            assert!(steps >= N, "{label}: {steps}");
            assert!(steps <= (2 + 10) * N, "{label}: {steps}");
        }
        const PARTS: usize = 1_000;
        let doc = document(&parts(PARTS), &["/Contents 3 0 R".to_string()]);
        let mut index = Index::build(&doc, &limits(&doc)).unwrap();
        let mut groups = Groups::default();
        for part in 0..PARTS {
            let at = |offset| Pos {
                stream: StreamRef::Contents {
                    part: part as u32,
                    id: ObjId::new((4 + part) as u32, 0),
                },
                offset,
            };
            let edit = Edit {
                scope: Scope::Page(1),
                span: Span {
                    from: at(0),
                    to: at(1),
                },
                bytes: b"b".to_vec(),
            };
            split(&mut index, &mut groups, part, edit, 1).unwrap();
        }
        assert_eq!(groups.pieces.len(), PARTS);
        assert_eq!(index.lists.steps(), PARTS);
    }
}
