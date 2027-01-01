//! UTF-8 text in the property lists of marked content: `BDC` and `DP` of a PDF 2.0 document whose
//! second operand is a dictionary written in the content (ISO 32000-2, 14.6.2) have the text
//! strings of [`crate::strings`], and the operator is written again with them in UTF-16BE. What
//! cannot be read or written stays as it is, with a line: no list refuses.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use ifpdf_content::Span;
use ifpdf_content::edit::{OpRecord, OpTarget, Prepared, Rewrite, Scope, each_operator};
use ifpdf_model::filter::Work;
use ifpdf_model::{Document, ObjId, Object, Stream, Value};

use crate::census::Place;
use crate::error::Error;
use crate::layers::{self, Carrier, Edits, Unwalked, weight};
use crate::pool::{ROOM, Room, each};
use crate::shared::{self, AGAIN, Again, At, Content};
use crate::{Limits, counted, strings};

/// The operators to write again, and what stays.
#[derive(Default)]
pub(crate) struct Plan {
    edits: Vec<(Span, Vec<u8>)>,
    /// The strings of the edits: the object of the stream and their number, in their order.
    strings: Vec<(ObjId, usize)>,
    /// The carriers of the operators.
    places: Vec<Place>,
    kept: Kept,
}

/// The operators that stay with their UTF-8 text, and the content that was not searched.
#[derive(Default)]
pub(crate) struct Kept {
    count: usize,
    object: Option<ObjId>,
    /// The first error, where there is one.
    why: Option<String>,
    /// The first content that cannot be read, and its error.
    unread: Option<(Option<ObjId>, String)>,
}

impl Kept {
    fn add(&mut self, count: usize, object: Option<ObjId>, why: Option<String>) {
        self.count += count;
        self.object = self.object.or(object);
        if self.why.is_none() {
            self.why = why;
        }
    }

    fn unread(&mut self, object: Option<ObjId>, why: String) {
        self.unread.get_or_insert((object, why));
    }

    /// The lines of the change, each with its first object.
    pub(crate) fn lines(self) -> impl Iterator<Item = (String, Option<ObjId>)> {
        let kept = (self.count > 0).then(|| {
            let what = counted(self.count, "marked-content sequence");
            let why = self.why.map(|why| format!(": {why}")).unwrap_or_default();
            (format!("UTF-8 text of {what} kept{why}"), self.object)
        });
        let unread = self.unread.map(|(object, why)| {
            let line = format!("marked-content sequences not searched for UTF-8 text: {why}");
            (line, object)
        });
        kept.into_iter().chain(unread)
    }
}

/// An operator with UTF-8 text in its property list: the operator to write and the number of its
/// strings, or why it cannot be written.
type Found = (Span, Result<(Vec<u8>, usize), Error>);

/// What a carrier gives.
#[derive(Default)]
struct Answer {
    found: Vec<Found>,
    /// An inline image names a colour space of the resources, so the operators can differ for a page
    /// with others.
    named: bool,
}

/// The lists are more than `Limits::walk` holds.
struct Over;

/// Finds the property lists with UTF-8 text in every content stream. `resolved`: the optional content
/// step runs too, and its operators are its own. `Limits::content` has the bytes of the content of
/// one page or stream, with a filter or without; `Limits::walk` the lists, by [`weight`]: past it,
/// and past the annotations of [`layers::walk`], the change is refused.
/// `threads` streams are read at once; the plan does not depend on them.
pub(crate) fn plan(
    doc: &Document,
    resolved: bool,
    limits: &Limits,
    threads: usize,
) -> Result<Plan, Error> {
    plan_within(doc, resolved, limits, threads, AGAIN)
}

/// [`plan`] with `again` bytes of shared content to read again.
fn plan_within(
    doc: &Document,
    resolved: bool,
    limits: &Limits,
    threads: usize,
    again: u64,
) -> Result<Plan, Error> {
    let mut plan = Plan::default();
    let walk = match layers::walk(doc, limits.walk) {
        Ok(walk) => walk,
        Err(Unwalked::Read(error)) => {
            plan.kept.unread(error.object, error.text);
            return Ok(plan);
        }
        Err(over) => return Err(over.into()),
    };
    let budget = limits.content.decoded;
    let room = Room::default();
    let reader = Reader {
        doc,
        resolved,
        budget,
        share: budget.min(ROOM as usize / threads.max(1)),
        room: &room,
        seen: Mutex::default(),
        walk: limits.walk,
        taken: AtomicUsize::new(0),
    };
    let shared = Shared::new(doc, &walk.carriers);
    let answers = match shared.together(&reader, threads, again) {
        Ok(answers) => answers,
        // Repeats among what was read at once may have spent the count: again, one carrier after
        // another, where a list known already takes nothing.
        Err(Over) => shared.in_turn(&reader, again).map_err(|Over| {
            Error::unconvertible(
                "marked content",
                "more property lists with UTF-8 text than the limit (Limits::walk)",
            )
        })?,
    };
    let mut done = BTreeSet::new();
    for (index, answer) in answers.found {
        if let Some(carrier) = walk.carriers.get(index) {
            plan.merge(carrier, answer, &mut done);
        }
    }
    if let Some(carrier) = answers.spent.and_then(|index| walk.carriers.get(index)) {
        let page = doc.page_value(carrier.page).and_then(Result::ok);
        plan.kept.unread(
            page.and_then(|page| page.id()),
            "the content streams that pages share are read again past the limit (image_work)"
                .to_owned(),
        );
    }
    Ok(plan)
}

/// The carriers by what they share: pages can have one content. The first page of each is read; its
/// answer holds for the others, unless an inline image names a colour space or it was not read: then
/// one page for each place of the resources is read too. Different contents can have one stream
/// among their parts. What is read again is counted.
struct Shared<'a> {
    doc: &'a Document,
    carriers: &'a [Carrier<'a>],
    /// The contents that a page has, each once.
    contents: BTreeMap<Content, usize>,
    /// The carriers whose content no earlier one has.
    firsts: Vec<usize>,
    /// The other pages, each with the first page of its content.
    rest: BTreeMap<usize, (usize, Content)>,
}

/// What the carriers gave, by their number.
struct Answers {
    found: BTreeMap<usize, Result<Answer, Error>>,
    /// The page where the count of what is read again was spent: nothing is read again after it.
    spent: Option<usize>,
}

/// The choice of the pages read again: the same in both orders of reading.
struct Choice<'a> {
    shared: &'a Shared<'a>,
    again: Again,
    places: BTreeSet<(&'a Content, Option<At>)>,
    spent: Option<usize>,
}

impl Choice<'_> {
    /// Whether the page `index` is read, `first` being the answer of the first with its content.
    /// The pages are asked for in their order.
    fn take(&mut self, index: usize, first: Option<&Result<Answer, Error>>) -> bool {
        let shared = self.shared;
        let Some((before, content)) = shared.rest.get(&index) else {
            return false;
        };
        let holds = first.is_some_and(|first| first.as_ref().is_ok_and(|answer| !answer.named));
        let at = shared.at(index);
        if self.spent.is_some()
            || holds
            || at == shared.at(*before)
            || !self.places.insert((content, at))
        {
            return false;
        }
        self.charge(index)
    }

    /// Counts the reading of the page `index`; `false`: the count is spent, and it is not read.
    fn charge(&mut self, index: usize) -> bool {
        let shared = self.shared;
        let carrier = shared.carriers.get(index);
        let taken = carrier.is_none_or(|carrier| self.again.take(shared.doc, carrier.page));
        if !taken && self.spent.is_none() {
            self.spent = Some(index);
        }
        taken
    }
}

impl<'a> Shared<'a> {
    fn new(doc: &'a Document, carriers: &'a [Carrier<'a>]) -> Shared<'a> {
        let mut shared = Shared {
            doc,
            carriers,
            contents: BTreeMap::new(),
            firsts: Vec::new(),
            rest: BTreeMap::new(),
        };
        for (index, carrier) in carriers.iter().enumerate() {
            let content = match carrier.id {
                Some(_) => None,
                None => shared::content(doc, carrier.page),
            };
            if let Some(content) = content {
                if let Some(first) = shared.contents.get(&content) {
                    shared.rest.insert(index, (*first, content));
                    continue;
                }
                shared.contents.insert(content, index);
            }
            shared.firsts.push(index);
        }
        shared
    }

    fn at(&self, index: usize) -> Option<At> {
        let carrier = self.carriers.get(index)?;
        carrier.resources.as_ref().map(shared::at)
    }

    /// The choice, and the carriers of [`Shared::firsts`] that are read. `again`: the bytes that may
    /// be read again. A page with a part of an earlier one is charged only where its operators are
    /// read, which is asked with `threads` pages at once.
    fn choice(
        &'a self,
        reader: &Reader<'_>,
        threads: usize,
        again: u64,
    ) -> (Choice<'a>, Vec<usize>) {
        let mut choice = Choice {
            shared: self,
            again: Again::new(again, reader.budget),
            places: BTreeSet::new(),
            spent: None,
        };
        let page = |index: usize| {
            let carrier = self.carriers.get(index)?;
            carrier.id.is_none().then_some(carrier.page)
        };
        let mut named = BTreeSet::new();
        let mut new = |number| {
            let mut new = true;
            // A stream behind a known one is known from here on too.
            shared::streams(self.doc, number, &mut |id| {
                new &= named.insert(id);
                true
            });
            new
        };
        let repeats: Vec<(usize, usize)> = self
            .firsts
            .iter()
            .filter_map(|index| Some((*index, page(*index)?)))
            .filter(|(_, number)| !new(*number))
            .collect();
        let plain = each(
            &repeats,
            threads,
            || (),
            |(), (index, number)| Ok::<_, Over>((*index, !reader.searched(*number))),
        );
        let plain: BTreeMap<usize, bool> = plain.into_iter().flatten().collect();
        let mut firsts = self.firsts.clone();
        firsts.retain(|index| {
            page(*index).is_none() || plain.get(index) == Some(&true) || choice.charge(*index)
        });
        (choice, firsts)
    }

    /// `threads` carriers at once. A list that two of them have is counted twice.
    fn together(&self, reader: &Reader<'_>, threads: usize, again: u64) -> Result<Answers, Over> {
        let read = |jobs: &[usize]| {
            // An error is an answer here: it stops no other carrier.
            each(
                jobs,
                threads,
                || (),
                |(), index| {
                    let carrier = self.carriers.get(*index).ok_or(Over)?;
                    reader.read(carrier, &|_| false)
                },
            )
        };
        let (mut choice, firsts) = self.choice(reader, threads, again);
        let answers = read(&firsts)?;
        let mut found: BTreeMap<_, _> = firsts.into_iter().zip(answers).collect();
        let rest = self.rest.iter();
        let jobs: Vec<usize> = rest
            .filter(|(index, (first, _))| choice.take(**index, found.get(first)))
            .map(|(index, _)| *index)
            .collect();
        let answers = read(&jobs)?;
        found.extend(jobs.into_iter().zip(answers));
        Ok(Answers {
            found,
            spent: choice.spent,
        })
    }

    /// One carrier after another, in their order: a list of an earlier one is passed over and takes
    /// nothing, nor does a reading that failed.
    fn in_turn(&self, reader: &Reader<'_>, again: u64) -> Result<Answers, Over> {
        let (mut choice, firsts) = self.choice(reader, 1, again);
        let firsts: BTreeSet<usize> = firsts.into_iter().collect();
        let mut found: BTreeMap<usize, Result<Answer, Error>> = BTreeMap::new();
        let mut known = BTreeSet::new();
        reader.taken.store(0, Ordering::Relaxed);
        for (index, carrier) in self.carriers.iter().enumerate() {
            let read = match self.rest.get(&index) {
                Some((first, _)) => choice.take(index, found.get(first)),
                None => firsts.contains(&index),
            };
            if !read {
                continue;
            }
            let before = reader.taken.load(Ordering::Relaxed);
            let answer = reader.read(carrier, &|span| known.contains(&key(span)))?;
            match &answer {
                Ok(answer) => known.extend(answer.found.iter().map(|(span, _)| key(span))),
                Err(_) => reader.taken.store(before, Ordering::Relaxed),
            }
            found.insert(index, answer);
        }
        Ok(Answers {
            found,
            spent: choice.spent,
        })
    }
}

/// An operator by its place in its stream.
fn key(span: &Span) -> (ObjId, u64) {
    (span.from.stream.id(), span.from.offset)
}

/// What a thread needs to read a carrier.
struct Reader<'a> {
    doc: &'a Document,
    resolved: bool,
    budget: usize,
    /// The decoded bytes a thread may hold without asking the room.
    share: usize,
    room: &'a Room,
    /// What the streams read before gave: pages may name one stream any number of times.
    seen: Mutex<BTreeMap<(ObjId, Test), Result<Seen, Error>>>,
    /// `Limits::walk`, and what the lists found took of it.
    walk: usize,
    taken: AtomicUsize,
}

/// What is looked for in the data of a stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Test {
    /// [`marked`].
    Mark,
    /// [`listed`].
    List,
}

/// A stream read for a [`Test`].
#[derive(Clone, Copy)]
struct Seen {
    found: bool,
    /// The bytes of its data.
    size: usize,
    /// What it takes of the budget: its data, or the work of its filters where that is more.
    cost: usize,
}

impl Reader<'_> {
    /// The lists of a carrier but those `known`, each counted before it is kept.
    fn read(
        &self,
        carrier: &Carrier<'_>,
        known: &dyn Fn(&Span) -> bool,
    ) -> Result<Result<Answer, Error>, Over> {
        let mut answer = Answer::default();
        let mut over = false;
        let mut visit = |record: OpRecord| {
            answer.named |= shared::names_space(&record);
            if let Some(new) = written(&record, self.resolved).transpose()
                && !known(&record.span)
            {
                let count = new.as_ref().map_or(4, |(bytes, _)| weight(bytes));
                over = self.taken.fetch_add(count, Ordering::Relaxed) + count > self.walk;
                answer.found.push((record.span, new));
            }
            !over
        };
        let read = self.visit(carrier, &mut visit);
        if over {
            return Err(Over);
        }
        Ok(read.map(|()| answer))
    }

    fn visit(
        &self,
        carrier: &Carrier<'_>,
        visit: &mut dyn FnMut(OpRecord) -> bool,
    ) -> Result<(), Error> {
        let doc = self.doc;
        match carrier.id {
            Some(id) => {
                let Some(value) = doc.value(id)? else {
                    return Ok(());
                };
                let Some(size) = self.may_hold(&[value])? else {
                    return Ok(());
                };
                let _taken = self.room.take(size);
                each_operator(doc, OpTarget::Stream(id), visit)?;
            }
            None => {
                if self.plain(carrier.page) {
                    return Ok(());
                }
                let Some(page) = doc.page(carrier.page).transpose()? else {
                    return Ok(());
                };
                let Some(size) = self.may_hold(&page.contents()?.value)? else {
                    return Ok(());
                };
                let _taken = self.room.take(size);
                each_operator(doc, OpTarget::Page(&page), visit)?;
            }
        }
        Ok(())
    }

    /// Whether the operators of page `number` are read.
    fn searched(&self, number: usize) -> bool {
        let Some(Ok(page)) = self.doc.page(number) else {
            return false;
        };
        let parts = page.contents().ok().map(|contents| contents.value);
        parts.is_some_and(|parts| matches!(self.may_hold(&parts), Ok(Some(_))))
    }

    /// Whether the content of `parts` may hold a property list with UTF-8 text: only then its
    /// operators are read. The answer is the room its data take. The operator and its dictionary may
    /// stand in different parts. The bytes of the mark are rare, so the operator is looked for only
    /// where one is found.
    fn may_hold(&self, parts: &[Value]) -> Result<Option<u64>, Error> {
        if !self.any(parts, Test::Mark)?.0 {
            return Ok(None);
        }
        let (found, size) = self.any(parts, Test::List)?;
        Ok(found.then_some(size as u64))
    }

    /// Whether the content of page `number` is one stream without the mark: told without the page
    /// model, for the many pages of which this is true. What it cannot tell or read is `false`.
    fn plain(&self, number: usize) -> bool {
        let Some(Ok(page)) = self.doc.page_value(number) else {
            return false;
        };
        let Some(Object::Ref(id)) = page.dict().and_then(|dict| dict.get(b"Contents")) else {
            return false;
        };
        let Ok(Some(value)) = self.doc.value(*id) else {
            return false;
        };
        value.stream().is_some() && matches!(self.any(&[value], Test::Mark), Ok((false, _)))
    }

    /// Whether `test` holds for the data of a part, and the bytes of all parts. The parts together
    /// have the budget, each as often as it is named.
    fn any(&self, parts: &[Value], test: Test) -> Result<(bool, usize), Error> {
        let (mut found, mut size, mut left) = (false, 0, self.budget);
        for part in parts {
            let Some(stream) = part.stream() else {
                continue;
            };
            let seen = match self.raw(stream) {
                Some(seen) if found => seen,
                _ => self.seen(part.id(), stream, test)?,
            };
            left = left.checked_sub(seen.cost).ok_or_else(|| {
                // As the decoder says it where one part alone is over the budget.
                let mut error = Error::new(
                    "pdf.limit",
                    "total decompression budget of the file exceeded",
                );
                error.object = part.id();
                error
            })?;
            size += seen.size;
            found |= seen.found;
        }
        Ok((found, size))
    }

    /// A stream without a filter, not read yet: its data are read where they stand, without a copy.
    /// `None`: it has one, or more data than the budget, which the decoder refuses.
    fn raw(&self, stream: &Stream) -> Option<Seen> {
        let keys = [&b"Filter"[..], b"F"];
        let size = stream.data.len();
        let raw = size <= self.budget && keys.iter().all(|key| !stream.dict.contains_key(key));
        raw.then_some(Seen {
            found: false,
            size,
            cost: size,
        })
    }

    /// The answer for a stream, by its number `id` where it was read before.
    fn seen(&self, id: Option<ObjId>, stream: &Stream, test: Test) -> Result<Seen, Error> {
        let known = || self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(seen) = id.and_then(|id| known().get(&(id, test)).cloned()) {
            return seen;
        }
        let seen = match self.look(stream, test, self.share) {
            // Data above the share of a thread, or an error: read again with the whole budget.
            Err(_) if self.share < self.budget => {
                let _taken = self.room.take(self.budget as u64);
                self.look(stream, test, self.budget)
            }
            answer => answer,
        };
        if let Some(id) = id {
            known().insert((id, test), seen.clone());
        }
        seen
    }

    /// Reads a stream alone, with at most `budget` bytes decoded.
    fn look(&self, stream: &Stream, test: Test, budget: usize) -> Result<Seen, Error> {
        let test = match test {
            Test::Mark => marked,
            Test::List => listed,
        };
        if let Some(seen) = self.raw(stream) {
            let found = test(&stream.data);
            return Ok(Seen { found, ..seen });
        }
        let mut work = Work::new(budget);
        let mut data = Vec::new();
        self.doc.decode(stream, budget, &mut work, |chunk| {
            data.extend_from_slice(chunk);
        })?;
        Ok(Seen {
            found: test(&data),
            size: data.len(),
            cost: data.len().max(budget - work.left()),
        })
    }
}

impl Plan {
    fn merge(
        &mut self,
        carrier: &Carrier<'_>,
        answer: Result<Answer, Error>,
        done: &mut BTreeSet<(ObjId, u64)>,
    ) {
        match answer {
            Ok(answer) => self.add(carrier, answer.found, done),
            Err(error) => self.kept.unread(error.object.or(carrier.id), error.text),
        }
    }

    fn add(&mut self, carrier: &Carrier<'_>, found: Vec<Found>, done: &mut BTreeSet<(ObjId, u64)>) {
        let mut any = false;
        for (span, new) in found {
            let Span { from, to } = span;
            let stream = from.stream.id();
            if !done.insert(key(&span)) {
                continue;
            }
            any = true;
            match new {
                Ok((bytes, count)) if from.stream == to.stream => {
                    self.edits.push((span, bytes));
                    self.strings.push((stream, count));
                }
                Ok(_) => self.kept.add(1, Some(stream), None),
                Err(error) => self.kept.add(1, Some(stream), Some(error.text)),
            }
        }
        if any {
            self.places.push(Place {
                page: Some(carrier.page),
                object: carrier.id,
            });
        }
    }

    pub(crate) fn places(&self) -> &[Place] {
        &self.places
    }

    /// The edits of the content streams, those of the optional content step (`layers`) and these,
    /// prepared on `doc` before the transaction as one: they may stand in the same streams. The
    /// content of the `flattened` pages (from 1) is replaced by the flattening and is not edited,
    /// unless another page has it too. It gives the strings written too. Only an error of the edits of `layers` alone is one.
    pub(crate) fn prepare(
        self,
        doc: &Document,
        layers: Edits,
        flattened: &[usize],
    ) -> Result<(Prepared, usize, Kept), Error> {
        // The parts of the flattened pages that no other page has.
        let parts = |number: usize| -> Result<Vec<ObjId>, Error> {
            let Some(page) = doc.page(number) else {
                return Ok(Vec::new());
            };
            let parts = page?.contents()?.value;
            Ok(parts.iter().filter_map(Value::id).collect())
        };
        let mut skip = BTreeSet::new();
        for number in flattened {
            skip.extend(parts(*number)?);
        }
        if !skip.is_empty() {
            let flattened: BTreeSet<_> = flattened.iter().collect();
            for number in (1..=doc.page_count()).filter(|number| !flattened.contains(number)) {
                for id in parts(number)? {
                    skip.remove(&id);
                }
            }
        }
        let mut own = Rewrite::new();
        for (span, bytes) in layers {
            if !skip.contains(&span.from.stream.id()) {
                own.replace(Scope::Object, span, bytes);
            }
        }
        let mut kept = self.kept;
        let mut both = None;
        let (mut count, mut lists) = (0, 0);
        for ((span, bytes), (id, strings)) in self.edits.into_iter().zip(self.strings) {
            if !skip.contains(&id) {
                let both = both.get_or_insert_with(|| own.clone());
                both.replace(Scope::Object, span, bytes);
                count += strings;
                lists += 1;
            }
        }
        if let Some(both) = both {
            match both.prepare(doc) {
                Ok(prepared) => return Ok((prepared, count, kept)),
                Err(error) => kept.add(lists, error.object, Some(error.message)),
            }
        }
        Ok((own.prepare(doc)?, 0, kept))
    }
}

/// The operator with its property list in UTF-16BE and the number of strings; `None`: nothing to
/// convert.
fn written(record: &OpRecord, resolved: bool) -> Result<Option<(Vec<u8>, usize)>, Error> {
    if !matches!(record.name.as_slice(), b"BDC" | b"DP") {
        return Ok(None);
    }
    let [tag, Object::Dict(list)] = record.operands.as_slice() else {
        return Ok(None);
    };
    if resolved && tag.as_name() == Some(b"OC") {
        return Ok(None);
    }
    let Some((list, count)) = strings::list(list) else {
        return Ok(None);
    };
    let mut out = Vec::new();
    for operand in [tag, &Object::Dict(list)] {
        ifpdf_cos::write::object(&mut out, operand)?;
        out.push(b' ');
    }
    out.extend_from_slice(&record.name);
    Ok(Some((out, count)))
}

/// The first byte of the UTF-8 mark, `EF`: as it is, as an octal escape or in hexadecimal digits.
fn marked(data: &[u8]) -> bool {
    const SPACE: &[u8] = b"\0\t\n\x0C\r ";
    // `\757` is the same byte (ISO 32000-2, 7.3.4.2: high-order overflow is ignored), and `3` and
    // `7` differ in one bit.
    has(
        data,
        |byte, next| {
            (byte == 0xEF)
                | (byte == b'\\') & (next & !4 == b'3')
                | (byte == b'<') & ((next | 0x20 == b'e') | (next <= b' '))
        },
        |from| match from {
            [0xEF, ..] => true,
            [b'\\', rest @ ..] => rest.starts_with(b"357") || rest.starts_with(b"757"),
            [_, rest @ ..] => {
                let mut digits = rest.iter().filter(|byte| !SPACE.contains(byte));
                matches!(
                    (digits.next(), digits.next()),
                    (Some(b'E' | b'e'), Some(b'F' | b'f'))
                )
            }
            [] => false,
        },
    )
}

/// An operator that takes a property list: `BDC` or `DP`.
fn listed(data: &[u8]) -> bool {
    has(
        data,
        |byte, next| (byte == b'B') & (next == b'D') | (byte == b'D') & (next == b'P'),
        |from| from.starts_with(b"BDC") || from.starts_with(b"DP"),
    )
}

/// Whether `test` holds for the data from some two bytes that are a `pair`. A block without a pair
/// is passed over whole: `pair` has no branch and the block a fixed length, so the compiler takes
/// many bytes at once.
fn has(data: &[u8], pair: impl Fn(u8, u8) -> bool, test: impl Fn(&[u8]) -> bool) -> bool {
    const BLOCK: usize = 64;
    let found = |from: usize, block: &[u8], next: &[u8]| {
        let mut pairs = block.iter().zip(next).enumerate();
        pairs.any(|(at, (byte, next))| {
            pair(*byte, *next) && test(data.get(from + at..).unwrap_or_default())
        })
    };
    let (blocks, _) = data.as_chunks::<BLOCK>();
    let (nexts, last) = data.get(1..).unwrap_or_default().as_chunks::<BLOCK>();
    let mut whole = blocks.iter().zip(nexts).enumerate();
    let tail = nexts.len() * BLOCK;
    whole.any(|(number, (block, next))| {
        let pairs = block.iter().zip(next);
        pairs.fold(0, |any, (byte, next)| any | u8::from(pair(*byte, *next))) != 0
            && found(number * BLOCK, block, next)
    }) || found(tail, data.get(tail..).unwrap_or_default(), last)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ifpdf_cos::testing::{document, stream_object};
    use ifpdf_model::Bytes;

    const LIST: &str = "/P << /ActualText (\\357\\273\\277a) >> BDC EMC ";

    /// Pages by their content and their colour space `/S`; the streams are the objects from 3.
    pub(crate) fn pages(streams: &[String], pages: &[(&str, &str)]) -> Document {
        let limits = ifpdf_model::Limits::default();
        Document::open(Bytes::from(file(streams, pages)), &limits).unwrap()
    }

    /// The file of [`pages`].
    fn file(streams: &[String], pages: &[(&str, &str)]) -> Vec<u8> {
        let first = 3 + streams.len();
        let kids: String = (first..first + pages.len())
            .map(|number| format!("{number} 0 R "))
            .collect();
        let mut objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            format!("<< /Type /Pages /Count {} /Kids [{kids}] >>", pages.len()).into_bytes(),
        ];
        objects.extend(
            streams
                .iter()
                .map(|data| stream_object(data.as_bytes(), "")),
        );
        objects.extend(pages.iter().map(|(content, space)| {
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Contents {content} \
                 /Resources << /ColorSpace << /S {space} >> >> >>"
            )
            .into_bytes()
        }));
        document(&objects)
    }

    /// An inline image of 20 bytes in a space of one component; of four, the list is its data.
    fn image() -> String {
        let data = format!("{} EI {LIST}", "a".repeat(20));
        format!("BI /W 20 /H 1 /BPC 8 /CS /S ID {data:<80} EI ")
    }

    type Told = (
        Vec<(Span, Vec<u8>)>,
        Vec<(ObjId, usize)>,
        Vec<Place>,
        Vec<(String, Option<ObjId>)>,
    );

    fn told(doc: &Document, walk: usize, threads: usize, again: u64) -> Result<Told, Error> {
        let limits = Limits {
            walk,
            ..Limits::for_ppi(72)
        };
        let plan = plan_within(doc, false, &limits, threads, again)?;
        Ok((
            plan.edits,
            plan.strings,
            plan.places,
            plan.kept.lines().collect(),
        ))
    }

    /// The carriers read at once and one after another give one plan; a limit that only the repeats
    /// pass refuses nothing. Catches: a list charged for each page that has it; an order of reading
    /// that keeps, names or reads other operators than the other.
    #[test]
    fn both_orders_of_reading_give_one_plan() {
        let streams = [
            LIST.repeat(3),
            format!("{} {LIST}", image()),
            "(open".to_owned(),
        ];
        let doc = pages(
            &streams,
            &[
                ("[3 0 R 5 0 R]", "/DeviceCMYK"),
                ("[3 0 R 4 0 R]", "/DeviceCMYK"),
                ("[3 0 R 4 0 R]", "/DeviceGray"),
                ("4 0 R", "/DeviceCMYK"),
                ("4 0 R", "/DeviceGray"),
                ("[3 0 R 5 0 R]", "/DeviceGray"),
            ],
        );
        let whole = told(&doc, 1 << 24, 1, AGAIN).unwrap();
        // Three lists of object 3, two of object 4: one of them in the data of the image.
        assert_eq!(whole.0.len(), 5);
        assert_eq!(whole.3.len(), 1, "{:?}", whole.3);
        let taken = whole.0.iter().map(|(_, bytes)| weight(bytes)).sum();
        for threads in [1, 8] {
            assert_eq!(told(&doc, taken, threads, AGAIN).as_ref(), Ok(&whole));
            let error = told(&doc, taken - 1, threads, AGAIN).unwrap_err();
            assert_eq!(error.code, crate::LOWER);
        }
    }

    /// Catches: a shared stream read again for each place of the resources without a count.
    #[test]
    fn what_is_read_again_is_counted() {
        let image = image();
        // The image under the two later pages, whose resources are their own, and object 4 once more.
        let size = (2 * image.len() + LIST.len()) as u64;
        let doc = pages(
            &[image, LIST.to_owned(), String::new()],
            &[
                ("3 0 R", "/DeviceCMYK"),
                ("3 0 R", "/DeviceCMYK"),
                ("3 0 R", "/DeviceGray"),
                ("4 0 R", "/DeviceGray"),
                ("[4 0 R 5 0 R]", "/DeviceGray"),
            ],
        );
        let whole = told(&doc, 1 << 24, 1, size).unwrap();
        assert_eq!((whole.0.len(), &whole.3), (2, &Vec::new()));
        // The second limit is that of the lists themselves: one carrier after another.
        let taken = whole.0.iter().map(|(_, bytes)| weight(bytes)).sum();
        for walk in [1 << 24, taken] {
            assert_eq!(told(&doc, walk, 1, size).as_ref(), Ok(&whole));
            let part = told(&doc, walk, 1, size - 1).unwrap();
            assert_eq!(part.0.len(), 1);
            let [(line, Some(_))] = part.3.as_slice() else {
                panic!("{:?}", part.3);
            };
            assert!(line.contains("not searched"), "{line}");
        }
    }

    /// Pages with one part among parts of their own, and with an item that has no number: each is a
    /// content of its own. Catches: the shared part read for every such page without a count; a page
    /// whose operators are not read charged, also where its first stream came behind a known one.
    #[test]
    fn a_part_that_pages_share_is_counted() {
        let streams = [LIST.to_owned(), "q ".to_owned(), "Q ".to_owned()];
        let contents = [
            "[3 0 R 4 0 R]",
            "[4 0 R 5 0 R]",
            "[3 0 R 5 0 R]",
            "[3 0 R null]",
        ];
        let bytes = file(&streams, &contents.map(|content| (content, "/DeviceGray")));
        let doc = Document::open_gs_reading(
            Bytes::from(bytes),
            &ifpdf_model::Limits::default(),
            ifpdf_model::Repair::off(),
        )
        .unwrap();
        // Object 3 under the third and the fourth page.
        let size = 2 * LIST.len() as u64;
        let whole = told(&doc, 1 << 24, 1, size).unwrap();
        assert_eq!((whole.0.len(), &whole.3), (1, &Vec::new()));
        let taken = whole.0.iter().map(|(_, bytes)| weight(bytes)).sum();
        for (walk, threads) in [(1 << 24, 1), (1 << 24, 8), (taken, 1)] {
            assert_eq!(told(&doc, walk, threads, size).as_ref(), Ok(&whole));
            let part = told(&doc, walk, threads, size - 1).unwrap();
            assert_eq!(part.0, whole.0);
            let [(line, page)] = part.3.as_slice() else {
                panic!("{:?}", part.3);
            };
            assert!(line.contains("not searched"), "{line}");
            assert_eq!(*page, doc.page(4).unwrap().unwrap().id());
        }
        // Object 3 under the second and the fourth page; the third has no list.
        let [list, save, restore] = streams;
        let contents = ["3 0 R", "[3 0 R 4 0 R]", "[4 0 R 5 0 R]", "[3 0 R 6 0 R]"];
        let doc = pages(
            &[list.clone(), save, restore, list],
            &contents.map(|content| (content, "/DeviceGray")),
        );
        let whole = told(&doc, 1 << 24, 1, size).unwrap();
        assert_eq!((whole.0.len(), &whole.3), (2, &Vec::new()));
    }
}
