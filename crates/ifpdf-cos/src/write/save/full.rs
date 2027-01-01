//! The full write: the live entries of the merged index with their former numbers and
//! generations, plus the added ones, minus the freed ones; the untouched — by the source bytes,
//! the changed — by writing the value.
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use sha2::Digest as _;

use crate::error::{Error, STRUCTURAL_BASE, Warning, limit, malformed, unsupported};
use crate::file::{Entry, File, Index, SectionKind, ZeroFound};
use crate::ledger::{self, Ledger};
use crate::object::{Body, Dict, Name, ObjId, Object, Parsed, Version};
use crate::store::{Change, Facts, Store, StreamData};
use crate::write::Spools;

use super::renumber;
use super::verify::{self, Expect, Kind};
use super::{
    Dropped, Expected, Layout, Output, SaveOptions, Saved, Summary, effective_version, file_id_of,
    first16, internal, output_version, pack, trailer, with_length, write_value,
};

/// What is written under a number.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Item {
    /// An untouched direct body — by the source bytes.
    Raw(u16),
    /// An untouched compressed object of the source `/ObjStm`.
    Member,
    /// A changed or new object — by writing the value.
    Value(u16),
    /// An untouched direct stream whose indirect `/Length` is changed or not written: the
    /// dictionary anew with a direct `/Length`, the data raw.
    Relength(u16),
    /// A body with body repair (R5, T11): the output generation (T10) and the flag 'the stream
    /// dictionary anew with a direct `/Length`' (the kind `length` or `truncated`, or the indirect
    /// `/Length` is not written). Read by the generation of the input entry.
    Repaired(u16, bool),
}

impl Item {
    fn r#gen(self) -> u16 {
        match self {
            Self::Raw(r#gen)
            | Self::Value(r#gen)
            | Self::Relength(r#gen)
            | Self::Repaired(r#gen, _) => r#gen,
            Self::Member => 0,
        }
    }

    /// A source body that is written: untouched or with body repair.
    fn source(self) -> bool {
        matches!(
            self,
            Self::Raw(_) | Self::Member | Self::Relength(_) | Self::Repaired(..)
        )
    }
}

/// A write refusal because of an input defect that the read repair does not remove (R5): the kind
/// is a read error, the text is with `save.repaired`.
fn repaired_refusal(what: impl std::fmt::Display) -> Error {
    malformed(format!("save.repaired: {what}"))
}

/// References to targets: the target number → (the reference, from where: an object number or the
/// trailer).
type Referrers = BTreeMap<u32, Vec<(ObjId, Option<u32>)>>;

/// Source entries that the plan classifies and objects read for their references outside the walk
/// of `strip`, as a test sees them.
#[cfg(test)]
mod steps {
    use std::cell::Cell;

    thread_local!(static COUNT: Cell<usize> = const { Cell::new(0) });

    pub(super) fn one() {
        COUNT.set(COUNT.get() + 1);
    }

    pub(super) fn take() -> usize {
        COUNT.take()
    }
}

/// What an entry of the source is for a save without edits of its number.
enum Class {
    Object(Item),
    /// A container of live compressed objects: the layout of the bytes (§7.5.7).
    Container,
    /// Not live because of a defect.
    Defect,
    None,
}

impl Class {
    fn of(store: &Store, file: &File, number: u32, entry: &Entry) -> Self {
        #[cfg(test)]
        steps::one();
        match entry {
            Entry::Direct { .. } if store.is_service(number) => Self::Container,
            Entry::Direct { r#gen, .. } => {
                // A body with body repair is T11; a body with two generations (T2) too: the
                // output header is written anew (T10).
                let fix = file.body_fix(ObjId::new(number, *r#gen)).ok().flatten();
                Self::Object(match fix {
                    Some(fix) => Item::Repaired(*r#gen, fix.frame),
                    None if file.generations(number).is_some() => Item::Repaired(*r#gen, false),
                    None => Item::Raw(*r#gen),
                })
            }
            Entry::Packed { .. } if file.dropped_member(number) => Self::Defect,
            Entry::Packed { .. } => Self::Object(Item::Member),
            Entry::ZeroOffset { .. } => Self::Defect,
            Entry::Service { .. } | Entry::Free { .. } => Self::None,
        }
    }
}

/// The candidates of the linearization of a source (R4).
#[derive(Default)]
struct Candidates {
    dict: Option<ObjId>,
    /// The hint streams and whether it is the primary one without `/S`.
    hints: Vec<(ObjId, bool)>,
    /// The `/Length` objects, each with its hint stream.
    lengths: Vec<(ObjId, ObjId)>,
}

impl Candidates {
    fn numbers(&self) -> BTreeSet<u32> {
        let hints = self.hints.iter().map(|(id, _)| id.num);
        let lengths = self.lengths.iter().map(|(id, _)| id.num);
        let dict = self.dict.iter().map(|id| id.num);
        dict.chain(hints).chain(lengths).collect()
    }
}

/// The output objects and what is dropped.
pub(super) struct Plan<'a> {
    store: &'a Store,
    file: Option<&'a File>,
    items: BTreeMap<u32, Item>,
    dropped: Dropped,
    /// Numbers not live in the input because of a defect: `ZeroOffset`, bodies outside sections
    /// under a service entry (R8) and compressed objects of an `/ObjStm` with an unknown
    /// filter.
    defects: BTreeSet<u32>,
    /// Targets of the reference walk `referrers`: defective numbers, linearization candidates,
    /// numbers with two generations (T10).
    targets: BTreeSet<u32>,
    /// T10: both generations refer to the number, the choice is after the cleanup; the cleanup walk
    /// goes through both.
    both: BTreeSet<u32>,
}

/// A new `/ObjStm`: the number, the compressed objects in ascending order (number, value bytes,
/// expected).
struct Container {
    number: u32,
    members: Vec<(u32, Vec<u8>, Arc<Parsed>)>,
}

/// The new numbers of a save with `SaveOptions::dense`: the old ones, ascending; the new number of
/// each is its place from 1.
struct Dense(Vec<u32>);

impl Dense {
    /// `None`: the numbers below `size` without an object are not the larger part.
    fn of(plan: &Plan<'_>, size: u32) -> Option<Self> {
        let live = plan.items.len();
        let missing = (size as usize).saturating_sub(live + 1);
        (missing > live).then(|| Self(plan.numbers().collect()))
    }

    fn id(&self, number: u32) -> Option<ObjId> {
        let place = self.0.binary_search(&number).ok()?;
        Some(ObjId::new(u32::try_from(place + 1).ok()?, 0))
    }
}

/// A version as written in a header: `1.4`.
fn dotted(version: Version) -> String {
    format!("{}.{}", version.major, version.minor)
}

/// Compressed objects in one new `/ObjStm` (R7).
const MEMBERS: usize = 100;
/// The output may list this many numbers without an object whatever its size.
const MISSING: usize = 100_000;
/// A reserve of the structural budget for writing the xref stream: a byte per number (the type,
/// field 2 up to 8 bytes, field 3 up to 2 bytes, the predictor byte).
const XREF_ROW: usize = 12;

pub(super) fn save(
    store: &Store,
    options: &SaveOptions,
    spools: Option<&dyn Spools>,
) -> Result<Saved, Error> {
    save_from(store, options, spools, STRUCTURAL_BASE)
}

/// The save with the structural decompression `base` that a file of any length has.
fn save_from(
    store: &Store,
    options: &SaveOptions,
    spools: Option<&dyn Spools>,
    base: usize,
) -> Result<Saved, Error> {
    // With `Limits::by_length` what the reader allows follows the length of the output, known only
    // when it is written; without it, it is `structural` (`structural_of` reads the field). First
    // the ceiling, on a miss the part every output is allowed.
    let most = store.limits.structural;
    if let Some(saved) = attempt(store, options, spools, base, most)? {
        return Ok(saved);
    }
    attempt(store, options, spools, base, most.min(base))?
        .ok_or_else(|| limit("xref stream and /ObjStm exceed the structural decompression limit"))
}

/// The cap of `Store::set_header` holds what the document requires.
pub(super) fn required_fits(store: &Store) -> Result<(), Error> {
    if let (Some(cap), Some(required)) = (store.cap(), store.required())
        && required > cap
    {
        return Err(unsupported(format!(
            "the output needs PDF {}, above the version {} the document was set to",
            dotted(required),
            dotted(cap)
        )));
    }
    Ok(())
}

/// The save with new `/ObjStm` of at most `budget` decoded bytes. `None`: the structural streams
/// are above what the reader allows a file of this length.
fn attempt(
    store: &Store,
    options: &SaveOptions,
    spools: Option<&dyn Spools>,
    base_structural: usize,
    budget: usize,
) -> Result<Option<Saved>, Error> {
    // The cap of `Store::set_header`: a requirement above it and a layout that needs a later
    // version refuse, never raise the header.
    let capped = store.cap().filter(|cap| *cap < pack::STREAMS);
    required_fits(store)?;
    let layout = match options.layout {
        Layout::Classic => Layout::Classic,
        Layout::Compact => match capped {
            Some(cap) => {
                return Err(unsupported(format!(
                    "the compact layout needs PDF {}, above the version {} the document was set to",
                    dotted(pack::STREAMS),
                    dotted(cap)
                )));
            }
            None => Layout::Compact,
        },
        Layout::Auto if capped.is_some() => Layout::Classic,
        Layout::Auto => match store
            .file()
            .and_then(|file| file.index().revisions.first())
            .map(|revision| revision.kind)
        {
            Some(SectionKind::Stream(_)) => Layout::Compact,
            _ => Layout::Classic,
        },
    };
    let compact = layout == Layout::Compact;
    // The output header; the effective version also takes the `/Version` of the catalog (§7.5.2).
    let version = output_version(store, compact.then_some(pack::STREAMS));
    let effective = effective_version(store, version);
    let compress = options.compress && effective >= pack::FLATE;
    let mut warnings = Vec::new();
    let mut plan = Plan::prepared(store, options.strip_unreachable, &mut warnings)?;
    let lengths = plan.relength();
    let root = plan.root()?;
    let largest = plan.items.keys().next_back().map_or(0, |number| number + 1);
    let source_size = plan.file.map_or(0, |file| file.index().size);
    let mut size = [source_size, largest, store.next]
        .into_iter()
        .max()
        .unwrap_or(1)
        .max(1);
    // Compact: the new `/ObjStm` and the xref stream get numbers after the added ones (§7.5.7) and
    // after the `/Size` of the input; `Size` is after them.
    let dense = match options.dense {
        true => Dense::of(&plan, size),
        false => None,
    };
    if let Some(dense) = &dense {
        size = u32::try_from(dense.0.len() + 1).unwrap_or(u32::MAX);
    }
    let of = dense.as_ref();
    // The reference of the output for one of the source.
    let to = |id: ObjId| match of {
        Some(dense) if plan.id(id.num) == Some(id) => dense.id(id.num),
        Some(_) => None,
        None => Some(id),
    };
    let root = to(root).ok_or_else(|| internal("no number for the /Root"))?;
    let containers = if compact {
        plan.pack(size, budget, of)?
    } else {
        Vec::new()
    };
    // And after every number the source refers to.
    let base = match (of, compact) {
        (Some(_), _) => size,
        (None, true) => store.next_number().max(source_size),
        (None, false) => store.next.max(source_size),
    };
    // `base` is not below the `/Size` of the source, so only a reference not below it can be met.
    // Under new numbers a reference to no object is `null`.
    let referenced = (compact && of.is_none())
        .then(|| store.referenced_above())
        .flatten();
    let xref_number = base
        .checked_add(u32::try_from(containers.len()).unwrap_or(u32::MAX))
        .filter(|number| *number < u32::MAX - 1)
        .ok_or_else(|| limit("xref stream number outside u32"))?;
    if compact {
        if let Some(taken) = referenced.filter(|taken| (base..=xref_number).contains(taken)) {
            return Err(limit(format!(
                "the number {taken} of a new stream is the target of a reference of the source"
            )));
        }
        size = size.max(xref_number + 1);
        if plan.items.len() + containers.len() > store.limits.entries {
            return Err(limit("in-use objects with new /ObjStm exceed the limit"));
        }
    }
    if size as usize > store.limits.entries {
        return Err(limit("/Size of the output exceeds the section entry limit"));
    }
    // Numbers without an object: `strip` drops objects, `/Size` stays. A table lists every number
    // (ISO 32000-2, 7.5.4), so their count is bounded by the objects and by what the source
    // itself lists; an xref stream leaves them out by `/Index` (Table 17).
    let live = plan.items.len() + containers.len() + usize::from(compact);
    let missing = (size as usize).saturating_sub(live + 1);
    let few = MISSING.min(store.limits.entries);
    let listed = plan.file.map_or(0, |file| file.index().entries.len());
    if !compact && missing > few.max(live.max(listed).saturating_mul(4)) {
        return Err(limit(format!(
            "the table of the output would list {missing} numbers without an object"
        )));
    }
    // The members of the containers go by ascending number, as the objects are packed.
    let mut members: Vec<(u32, (u32, u32))> = Vec::new();
    members.reserve_exact(containers.iter().map(|one| one.members.len()).sum());
    for container in &containers {
        let slots = (0u32..).zip(&container.members);
        members.extend(slots.map(|(index, (number, ..))| (*number, (container.number, index))));
    }

    let mut out = Output::of(store.limits_given().file_bytes, spools)?;
    out.header(version);
    // By ascending number: the objects of the plan, then the containers, numbered after them.
    let mut offsets: Vec<(u32, (u16, usize))> = Vec::new();
    offsets.reserve_exact(plan.items.len() - members.len() + containers.len());
    let mut composed = Vec::new();
    composed.reserve_exact(members.len() + containers.len());
    let mut packed = members.iter().peekable();
    let (mut raw, mut rewritten) = (0, 0);
    for (&number, &item) in &plan.items {
        let renewed = of.and_then(|dense| dense.id(number));
        let place = renewed.map_or(number, |id| id.num);
        if packed.next_if(|(member, _)| *member == place).is_some() {
            match item {
                _ if renewed.is_some() => rewritten += 1,
                Item::Value(_) | Item::Repaired(..) => rewritten += 1,
                _ => raw += 1,
            }
            continue;
        }
        if let Some(id) = renewed {
            rewritten += 1;
            let packed = match renumber::edited(store, number) {
                Some(StreamData::Plain(bytes)) if compress => Some(pack::flate(bytes)?),
                _ => None,
            };
            let parsed = plan.parsed(number)?;
            let (at, expected) = renumber::write(
                &mut out,
                store,
                (number, id),
                &parsed,
                packed.as_deref(),
                &to,
            )?;
            composed.push((id, expected));
            offsets.push((id.num, (0, at)));
            out.settle()?;
            continue;
        }
        let id = ObjId::new(number, item.r#gen());
        let at = match item {
            Item::Raw(_) => {
                raw += 1;
                let file = plan.source()?;
                let body = file
                    .raw(id)?
                    .ok_or_else(|| internal(format!("no object body {number}")))?;
                out.raw(&body)
            }
            Item::Member => {
                raw += 1;
                let file = plan.source()?;
                // The parse proves that the bytes of a compressed object are exactly one value
                // (R8).
                file.get(id)?;
                let body = file
                    .raw(id)?
                    .ok_or_else(|| internal(format!("no compressed object {number}")))?;
                out.wrapped(id, &body)
            }
            Item::Value(_) => {
                rewritten += 1;
                let Some(Change::Value(value)) = store.changes.get(&number) else {
                    return Err(internal(format!("no edit {number}")));
                };
                write_value(&mut out, id, value, compress, &mut composed)?
            }
            Item::Relength(_) => {
                rewritten += 1;
                let parsed = plan
                    .source()?
                    .get(id)?
                    .ok_or_else(|| internal(format!("no stream {number}")))?;
                let Body::Stream(stream) = &parsed.body else {
                    return Err(internal(format!("object {number} is not a stream")));
                };
                let dict = with_length(&stream.dict, stream.data.len())?;
                let (at, _) = out.stream(id, &dict, &stream.data)?;
                composed.push((
                    id,
                    Expected::Stream {
                        dict: Box::new(dict),
                        length: stream.data.len(),
                    },
                ));
                at
            }
            Item::Repaired(_, fresh) => {
                rewritten += 1;
                let file = plan.source()?;
                let source = plan.source_id(number)?;
                let parsed = file
                    .get(source)?
                    .ok_or_else(|| internal(format!("no object body {number}")))?;
                let value = || {
                    file.raw_value(source)?
                        .ok_or_else(|| internal(format!("no value of object {number}")))
                };
                match &parsed.body {
                    // T11: the dictionary anew with a direct `/Length`, the data is the source one.
                    Body::Stream(stream) if fresh => {
                        let dict = with_length(&stream.dict, stream.data.len())?;
                        let (at, _) = out.stream(id, &dict, &stream.data)?;
                        composed.push((
                            id,
                            Expected::Stream {
                                dict: Box::new(dict),
                                length: stream.data.len(),
                            },
                        ));
                        at
                    }
                    // T11: a new header, the dictionary by the source bytes, the source data.
                    Body::Stream(stream) => {
                        let at = out.raw_stream(id, &value()?, &stream.data);
                        composed.push((
                            id,
                            Expected::Stream {
                                dict: Box::new(stream.dict.clone()),
                                length: stream.data.len(),
                            },
                        ));
                        at
                    }
                    // T11: a new header, the value bytes, `endobj`.
                    Body::Object(_) => {
                        let at = out.wrapped(id, &value()?);
                        composed.push((id, Expected::Object(parsed.clone())));
                        at
                    }
                }
            }
        };
        offsets.push((number, (id.r#gen, at)));
        out.settle()?;
    }
    let object_streams = containers.len();
    let mut structural = 0;
    for (container, number) in containers.into_iter().zip(base..) {
        let id = ObjId::new(number, 0);
        let (dict, data, decoded) = object_stream(&container, compress)?;
        structural += decoded;
        let (at, _) = out.stream(id, &dict, &data)?;
        offsets.push((number, (0, at)));
        composed.push((
            id,
            Expected::Stream {
                dict: Box::new(dict),
                length: data.len(),
            },
        ));
        // The bytes of the members are freed with the container.
        for (member, _, parsed) in container.members {
            composed.push((ObjId::new(member, 0), Expected::Object(parsed)));
        }
        out.settle()?;
    }

    // Compact with many numbers without an object: only 0 and the numbers with one are listed.
    let sparse = (compact && missing > few)
        .then(|| Sparse::new(&offsets, &members, xref_number))
        // An array this long would not read back.
        .filter(|sparse| {
            2 * sparse.runs.len() < store.limits.items.min(store.limits.value_items) / 2
        });
    let free = match &sparse {
        Some(_) => Vec::new(),
        None => {
            let listed = by_number(&offsets, &members).map(|(number, _)| number);
            plan.free_entries(size, listed.chain(compact.then_some(xref_number)))
        }
    };
    let mut chain = free.iter().map(|&(number, _)| number).chain([0]);
    let head = chain.next().unwrap_or(0);
    let xref = out.length();
    let mut dict = trailer(store, size)?;
    if of.is_some() {
        dict = renumber::mapped_dict(&dict, &to)?;
    }
    // `/ID` (R6): the digest of the output up to the section and of the trailer without `/ID`.
    let mut digest = out.digest();
    let mut without_id = Vec::new();
    crate::write::dict(&mut without_id, &dict)?;
    digest.update(&without_id);
    let id = file_id_of(store, None, effective, first16(digest), &mut warnings);
    if compact {
        // The xref stream as the last body (§7.5.8): the entry about itself is type 1.
        let mut rows = vec![pack::Row {
            kind: 0,
            field: u64::from(head),
            third: 65535,
        }];
        let numbers: Box<dyn Iterator<Item = u32>> = match &sparse {
            Some(sparse) => Box::new(sparse.numbers.iter().copied()),
            None => Box::new(1..size),
        };
        let mut written = by_number(&offsets, &members).peekable();
        let mut generations = free.iter().map(|&(_, r#gen)| r#gen);
        for number in numbers {
            rows.push(match written.next_if(|(listed, _)| *listed == number) {
                Some((_, Place::Body(r#gen, at))) => pack::Row {
                    kind: 1,
                    field: at as u64,
                    third: u64::from(r#gen),
                },
                Some((_, Place::Member(container, index))) => pack::Row {
                    kind: 2,
                    field: u64::from(container),
                    third: u64::from(index),
                },
                None if number == xref_number => pack::Row {
                    kind: 1,
                    field: xref as u64,
                    third: 0,
                },
                None => pack::Row {
                    kind: 0,
                    field: u64::from(chain.next().unwrap_or(0)),
                    third: u64::from(generations.next().unwrap_or(0)),
                },
            });
        }
        let pack::XrefStream {
            data,
            decoded,
            keys,
        } = pack::xref_stream(&rows, compress)?;
        // The xref stream itself and the tail only add to the length.
        let allowed = store.limits.structural_of(base_structural, xref);
        if structural + decoded > allowed {
            return Ok(None);
        }
        let mut pairs = vec![
            (Name::new("Type"), Object::Name(Name::new("XRef"))),
            (Name::new("Size"), Object::Int(i64::from(size))),
        ];
        if let Some(sparse) = &sparse {
            let index = sparse
                .runs
                .iter()
                .flat_map(|&(first, count)| [first, count]);
            let index = index.map(|value| Object::Int(i64::from(value))).collect();
            pairs.push((Name::new("Index"), Object::Array(index)));
        }
        pairs.extend(
            keys.iter()
                .filter(|(key, _)| key.as_bytes() == b"W")
                .cloned(),
        );
        pairs.extend(
            dict.iter()
                .filter(|(key, _)| key.as_bytes() != b"Size")
                .map(|(key, value)| (key.clone(), value.clone())),
        );
        pairs.push((Name::new("ID"), id));
        pairs.extend(keys.into_iter().filter(|(key, _)| key.as_bytes() != b"W"));
        let stream = with_length(&Dict::from_pairs(pairs)?, data.len())?;
        out.stream(ObjId::new(xref_number, 0), &stream, &data)?;
    } else {
        // A table of one subsection `0 Size` (§7.5.4) and the free list.
        out.bytes
            .extend_from_slice(format!("xref\n0 {size}\n").as_bytes());
        out.bytes
            .extend_from_slice(format!("{head:010} 65535 f \n").as_bytes());
        let mut written = offsets.iter().peekable();
        let mut generations = free.iter().map(|&(_, r#gen)| r#gen);
        for number in 1..size {
            let row = match written.next_if(|(listed, _)| *listed == number) {
                Some((_, (r#gen, at))) => {
                    if *at > 9_999_999_999 {
                        return Err(limit("body offset does not fit in an xref entry"));
                    }
                    format!("{at:010} {gen:05} n \n")
                }
                None => {
                    let r#gen = generations.next().unwrap_or(0);
                    let next = chain.next().unwrap_or(0);
                    format!("{next:010} {gen:05} f \n")
                }
            };
            out.bytes.extend_from_slice(row.as_bytes());
            out.settle_rows()?;
        }
        out.check()?;
        dict.insert(Name::new("ID"), id);
        out.bytes.extend_from_slice(b"trailer\n");
        crate::write::dict(&mut out.bytes, &dict)?;
        out.bytes.push(b'\n');
    }
    out.tail(xref);
    out.check()?;
    // Without the check of the output nothing else would tell that it does not open.
    let rows = sparse
        .as_ref()
        .map_or(size as usize, |sparse| sparse.numbers.len() + 1);
    let ledger = Ledger::new(&store.limits, out.length());
    ledger.charge(ledger::ROW, rows, xref)?;
    ledger.charge(ledger::BODY, offsets.len(), xref)?;
    ledger.charge(ledger::MEMBER, members.len(), xref)?;
    ledger.charge(ledger::CONTAINER, object_streams, xref)?;
    ledger.charge(ledger::LENGTH, lengths, xref)?;

    let (added, freed) = plan.added_and_freed();
    let summary = Summary {
        layout,
        version: effective,
        raw,
        rewritten,
        added,
        freed,
        dropped: plan.dropped,
        object_streams,
    };
    let bytes = out.finish()?;
    // The check opens the output: the plan and the drafts before it are freed (memory peak, A8).
    drop(plan.items);
    drop(free);
    drop(sparse);
    if options.verify {
        let mut entries = Vec::with_capacity(offsets.len() + members.len());
        entries.extend(by_number(&offsets, &members).map(|(number, place)| {
            let kind = match place {
                Place::Body(r#gen, _) => (r#gen, Kind::Direct),
                Place::Member(..) => (0, Kind::Packed),
            };
            (number, kind)
        }));
        drop(offsets);
        drop(members);
        verify::check(
            store,
            &bytes,
            &Expect {
                size,
                root,
                entries,
                sections: vec![xref],
                composed,
                previous: None,
            },
        )?;
    }
    Ok(Some(Saved {
        bytes,
        warnings,
        summary,
    }))
}

/// Where a number of the output is written.
#[derive(Clone, Copy, Debug)]
enum Place {
    /// A body: the generation and the offset.
    Body(u16, usize),
    /// A compressed object: the `/ObjStm` and the index.
    Member(u32, u32),
}

/// The written objects by ascending number; both lists are.
fn by_number<'a>(
    offsets: &'a [(u32, (u16, usize))],
    members: &'a [(u32, (u32, u32))],
) -> impl Iterator<Item = (u32, Place)> + 'a {
    let mut offsets = offsets.iter().peekable();
    let mut members = members.iter().peekable();
    std::iter::from_fn(move || {
        let body = match (offsets.peek(), members.peek()) {
            (Some((body, _)), Some((member, _))) => body < member,
            (body, _) => body.is_some(),
        };
        if body {
            let &(number, (r#gen, at)) = offsets.next()?;
            Some((number, Place::Body(r#gen, at)))
        } else {
            let &(number, (container, index)) = members.next()?;
            Some((number, Place::Member(container, index)))
        }
    })
}

/// The numbers an xref stream lists when it leaves out those without an object.
struct Sparse {
    /// The numbers with an object, ascending.
    numbers: Vec<u32>,
    /// `/Index`: 0 and `numbers` as runs — the first number and the count.
    runs: Vec<(u32, u32)>,
}

impl Sparse {
    fn new(
        offsets: &[(u32, (u16, usize))],
        members: &[(u32, (u32, u32))],
        xref_number: u32,
    ) -> Self {
        let mut numbers = Vec::with_capacity(offsets.len() + members.len() + 1);
        numbers.extend(by_number(offsets, members).map(|(number, _)| number));
        numbers.push(xref_number);
        let mut runs = vec![(0, 1)];
        for &number in &numbers {
            match runs.last_mut() {
                Some((first, count)) if *first + *count == number => *count += 1,
                _ => runs.push((number, 1)),
            }
        }
        Self { numbers, runs }
    }
}

/// The dictionary and data of a new `/ObjStm` (§7.5.7): the pairs 'number offset' separated by a
/// space and an LF (`/First` is their length), the compressed objects separated by an LF; with
/// `compress` — Flate. The last is the decoded size.
fn object_stream(container: &Container, compress: bool) -> Result<(Dict, Vec<u8>, usize), Error> {
    let (header, body) = object_stream_data(container);
    let int = |value: usize| Object::Int(i64::try_from(value).unwrap_or(i64::MAX));
    let mut pairs = vec![
        (Name::new("Type"), Object::Name(Name::new("ObjStm"))),
        (Name::new("N"), int(container.members.len())),
        (Name::new("First"), int(header.len())),
    ];
    let mut data = header;
    data.extend_from_slice(&body);
    let decoded = data.len();
    if compress {
        pairs.push((Name::new("Filter"), Object::Name(Name::new("FlateDecode"))));
        data = pack::flate(&data)?;
    }
    let dict = with_length(&Dict::from_pairs(pairs)?, data.len())?;
    Ok((dict, data, decoded))
}

/// The table of contents and the body of a new `/ObjStm`.
fn object_stream_data(container: &Container) -> (Vec<u8>, Vec<u8>) {
    let mut header = Vec::new();
    let mut body = Vec::new();
    for (index, (number, bytes, _)) in container.members.iter().enumerate() {
        if index > 0 {
            header.push(b' ');
        }
        header.extend_from_slice(format!("{number} {}", body.len()).as_bytes());
        body.extend_from_slice(bytes);
        body.push(b'\n');
    }
    header.push(b'\n');
    (header, body)
}

impl<'a> Plan<'a> {
    fn empty(store: &'a Store) -> Self {
        Plan {
            store,
            file: store.file(),
            items: BTreeMap::new(),
            dropped: Dropped::default(),
            defects: BTreeSet::new(),
            targets: BTreeSet::new(),
            both: BTreeSet::new(),
        }
    }

    pub(super) fn new(store: &'a Store) -> Self {
        let mut plan = Plan::empty(store);
        if let Some(file) = plan.file {
            let index = file.index();
            for (&number, entry) in &index.entries {
                if store.changes.contains_key(&number) {
                    continue;
                }
                match Class::of(store, file, number, entry) {
                    Class::Object(item) => {
                        plan.items.insert(number, item);
                    }
                    Class::Container => plan.dropped.object_streams += 1,
                    Class::Defect => {
                        plan.dropped.not_live += 1;
                        plan.defects.insert(number);
                    }
                    Class::None => {}
                }
            }
            plan.dropped.xref_streams = xref_streams(index);
            let (defective, free) = outside_sections(index);
            plan.dropped.not_live += defective.len() + free;
            plan.defects.extend(defective);
        }
        for (&number, change) in &store.changes {
            if let Change::Value(value) = change {
                plan.items.insert(number, Item::Value(value.r#gen));
            }
        }
        plan
    }

    /// The plan with what the save drops gone from it (R4, R8, T10).
    pub(super) fn prepared(
        store: &'a Store,
        strip: bool,
        warnings: &mut Vec<Warning>,
    ) -> Result<Self, Error> {
        if strip && let Some(plan) = Plan::short(store)? {
            return Ok(plan);
        }
        Plan::long(store, strip, warnings)
    }

    /// The plan of a save that strips, by the facts of the source and what the trailer reaches: the
    /// other objects of the source are only counted. `None`: the source or the edits need
    /// [`Plan::long`], which gives the same plan where both serve.
    fn short(store: &'a Store) -> Result<Option<Self>, Error> {
        let Some(file) = store.file() else {
            return Ok(None);
        };
        let facts = store.facts(|| source_facts(store, file));
        if !facts.plain || touches(store, &facts.candidates) {
            return Ok(None);
        }
        let mut plan = Plan::empty(store);
        let entries = &file.index().entries;
        let (reached, _) = plan.walk(|number| match store.changes.get(&number) {
            Some(Change::Value(value)) => Some(Item::Value(value.r#gen)),
            Some(Change::Freed { .. }) => None,
            None => match Class::of(store, file, number, entries.get(&number)?) {
                Class::Object(item) => Some(item),
                _ => None,
            },
        })?;
        // The objects of the output before the cleanup: those of the source, an edit of one in its
        // place, and the added ones, without the linearization.
        let (mut replaced, mut values) = (0, 0);
        for (number, change) in &store.changes {
            let entry = entries.get(number);
            replaced += usize::from(matches!(
                entry,
                Some(Entry::Direct { .. } | Entry::Packed { .. })
            ));
            values += usize::from(matches!(change, Change::Value(_)));
        }
        let gone = replaced + facts.linearization.len() + reached.len();
        plan.dropped = Dropped {
            xref_streams: facts.xref_streams,
            object_streams: facts.object_streams,
            linearization: facts.linearization.clone(),
            not_live: facts.not_live,
            unreachable: (facts.objects + values).saturating_sub(gone),
        };
        plan.items = reached;
        Ok(Some(plan))
    }

    /// The plan by way of all the objects of the source.
    fn long(store: &'a Store, strip: bool, warnings: &mut Vec<Warning>) -> Result<Self, Error> {
        let mut plan = Plan::new(store);
        let mut referrers = plan.linearization(warnings)?;
        plan.zeros(&mut referrers)?;
        plan.choose_generations(&referrers, strip)?;
        if strip {
            plan.strip()?;
        }
        plan.after_strip(&referrers)?;
        // R8 — after `strip_unreachable`: a reference from an unreachable object is not written.
        plan.defective_references(&referrers)?;
        Ok(plan)
    }

    /// The catalog, an object of the output.
    pub(super) fn root(&self) -> Result<ObjId, Error> {
        self.store
            .root()
            .filter(|root| self.id(root.num) == Some(*root))
            .ok_or_else(|| malformed("output /Root is not an in-use object"))
    }

    /// The numbers of the output, ascending.
    pub(super) fn numbers(&self) -> impl Iterator<Item = u32> + '_ {
        self.items.keys().copied()
    }

    /// The value of an object of the output as the source or an edit has it.
    pub(super) fn parsed(&self, number: u32) -> Result<Arc<Parsed>, Error> {
        let id = match self.items.get(&number) {
            Some(Item::Value(_)) => {
                return match self.store.changes.get(&number) {
                    Some(Change::Value(value)) => Ok(value.parsed.clone()),
                    _ => Err(internal(format!("no edit {number}"))),
                };
            }
            Some(Item::Repaired(..)) => self.source_id(number)?,
            Some(item) => ObjId::new(number, item.r#gen()),
            None => return Err(internal(format!("no object {number} in the plan"))),
        };
        self.source()?
            .get(id)?
            .ok_or_else(|| internal(format!("no object body {number}")))
    }

    /// What the save dropped.
    pub(super) fn into_dropped(self) -> Dropped {
        self.dropped
    }

    /// The objects the edits added, and those they freed.
    pub(super) fn added_and_freed(&self) -> (usize, usize) {
        let (store, plan) = (self.store, self);
        let added = store
            .changes
            .iter()
            .filter(|(number, change)| {
                matches!(change, Change::Value(_))
                    && plan.file.is_none_or(|file| {
                        !matches!(
                            file.index().entries.get(number),
                            Some(Entry::Direct { .. } | Entry::Packed { .. })
                        )
                    })
            })
            .count();
        let freed = store
            .changes
            .values()
            .filter(|change| matches!(change, Change::Freed { .. }))
            .count();
        (added, freed)
    }

    fn source(&self) -> Result<&'a File, Error> {
        self.file.ok_or_else(|| internal("no source"))
    }

    /// A number with the generation of the input entry: this is how the source body is read,
    /// whatever generation it gets in the output (T10).
    fn source_id(&self, number: u32) -> Result<ObjId, Error> {
        match self.source()?.index().entries.get(&number) {
            Some(Entry::Direct { r#gen, .. } | Entry::ZeroOffset { r#gen }) => {
                Ok(ObjId::new(number, *r#gen))
            }
            _ => Err(internal(format!("no input entry of object {number}"))),
        }
    }

    /// Numbers of the written bodies with two generations (T2, the kind `generation`).
    fn two_generations(&self) -> BTreeMap<u32, (u16, u16)> {
        let Some(file) = self.file else {
            return BTreeMap::new();
        };
        self.items
            .iter()
            .filter(|(_, item)| matches!(item, Item::Repaired(..)))
            .filter_map(|(&number, _)| file.generations(number).map(|pair| (number, pair)))
            .collect()
    }

    /// A reference is written: from the trailer or from an object of the plan.
    fn written(&self, from: Option<u32>) -> bool {
        from.is_none_or(|from| self.items.contains_key(&from))
    }

    /// R3a: a number at offset 0 that the trailer or an object of the plan refers to, whose body
    /// was found by the scan, goes into the plan (`Raw` or T11) and out of the defects; the
    /// references of the found body go to `referrers`, their target candidates by the same rule, a
    /// number once. Not found or the kind `duplicate` is needed — the number stays a defect; any
    /// other error goes out.
    fn zeros(&mut self, referrers: &mut Referrers) -> Result<(), Error> {
        let Some(file) = self.file else {
            return Ok(());
        };
        let zero_gen = |number: u32| match file.index().entries.get(&number) {
            Some(Entry::ZeroOffset { r#gen }) => Some(*r#gen),
            _ => None,
        };
        let mut queue: VecDeque<u32> = self
            .defects
            .iter()
            .copied()
            .filter(|number| {
                zero_gen(*number).is_some()
                    && referrers
                        .get(number)
                        .is_some_and(|refs| refs.iter().any(|(_, from)| self.written(*from)))
            })
            .collect();
        let mut seen = BTreeSet::new();
        while let Some(number) = queue.pop_front() {
            let Some(r#gen) = zero_gen(number) else {
                continue;
            };
            if !seen.insert(number) || !self.defects.contains(&number) {
                continue;
            }
            let id = ObjId::new(number, r#gen);
            if file.zero_found(id)? == ZeroFound::Missing {
                continue;
            }
            self.defects.remove(&number);
            self.dropped.not_live = self.dropped.not_live.saturating_sub(1);
            let item = match file.body_fix(id)? {
                Some(fix) => Item::Repaired(r#gen, fix.frame),
                None => Item::Raw(r#gen),
            };
            self.items.insert(number, item);
            let parsed = file
                .get(id)?
                .ok_or_else(|| internal(format!("no body {number} found")))?;
            let mut found = Vec::new();
            match &parsed.body {
                Body::Object(object) => visit_refs(object, &mut |target| found.push(target)),
                Body::Stream(stream) => {
                    for (_, value) in stream.dict.iter() {
                        visit_refs(value, &mut |target| found.push(target));
                    }
                }
            }
            for target in found {
                if !self.targets.contains(&target.num) {
                    continue;
                }
                referrers
                    .entry(target.num)
                    .or_default()
                    .push((target, Some(number)));
                if self.defects.contains(&target.num) && !seen.contains(&target.num) {
                    queue.push_back(target.num);
                }
            }
        }
        Ok(())
    }

    /// T10: the output generation of a body with two generations is the generation of the written
    /// references to the number before the cleanup: one of {E, H} — that one, no references — E.
    /// References to both — with the cleanup the choice is after it (the walk goes through both),
    /// without the cleanup — a refusal.
    fn choose_generations(&mut self, referrers: &Referrers, strip: bool) -> Result<(), Error> {
        for (number, (entry, header)) in self.two_generations() {
            let (by_entry, by_header) = self.referenced(referrers, number, entry, header);
            let chosen = match (by_entry, by_header) {
                (true, true) if strip => {
                    self.both.insert(number);
                    entry
                }
                (true, true) => return Err(both_generations(number, entry, header)),
                (false, true) => header,
                _ => entry,
            };
            if let Some(Item::Repaired(r#gen, _)) = self.items.get_mut(&number) {
                *r#gen = chosen;
            }
        }
        Ok(())
    }

    /// Whether there are written references to the number with the generation of the entry and with
    /// the generation of the header.
    fn referenced(
        &self,
        referrers: &Referrers,
        number: u32,
        entry: u16,
        header: u16,
    ) -> (bool, bool) {
        let refs = referrers.get(&number).map_or(&[][..], Vec::as_slice);
        let has = |r#gen: u16| {
            refs.iter()
                .any(|(id, from)| id.r#gen == r#gen && self.written(*from))
        };
        (has(entry), has(header))
    }

    /// After the cleanup (or instead of it): T10 'references to both generations' — a refusal if
    /// both are written, otherwise the generation of the remaining ones; an unreadable source body
    /// in the plan — a refusal (R5). An edited number (`put`, `free`) is not written by the source
    /// body.
    fn after_strip(&mut self, referrers: &Referrers) -> Result<(), Error> {
        let Some(file) = self.file else {
            return Ok(());
        };
        for number in std::mem::take(&mut self.both) {
            let Some((entry, header)) = file.generations(number) else {
                continue;
            };
            if !self.items.contains_key(&number) {
                continue;
            }
            let chosen = match self.referenced(referrers, number, entry, header) {
                (true, true) => return Err(both_generations(number, entry, header)),
                (false, true) => header,
                _ => entry,
            };
            if let Some(Item::Repaired(r#gen, _)) = self.items.get_mut(&number) {
                *r#gen = chosen;
            }
        }
        for id in file.unreadable() {
            if self.items.get(&id.num).is_some_and(|item| item.source()) {
                let why = file
                    .get(id)
                    .err()
                    .map(|error| error.message)
                    .unwrap_or_default();
                return Err(repaired_refusal(format!(
                    "object body {} {} is unreadable: {why}",
                    id.num, id.r#gen
                )));
            }
        }
        Ok(())
    }

    pub(super) fn id(&self, number: u32) -> Option<ObjId> {
        self.items
            .get(&number)
            .map(|item| ObjId::new(number, item.r#gen()))
    }

    /// Remove a number from the output: a free entry with generation +1.
    fn drop_item(&mut self, number: u32) {
        self.items.remove(&number);
    }

    /// The linearization dictionary and the hint streams (R4; F.3.3, F.3.6, Tables F.1, F.2). The
    /// reference walk is one, shared with R8, only if there are candidates or defective numbers;
    /// its result is the references to the candidates and the defective numbers.
    fn linearization(&mut self, warnings: &mut Vec<Warning>) -> Result<Referrers, Error> {
        // One edited by the user is not a candidate. A body with body repair is also untouched:
        // before `choose_generations` its generation is the generation of the input entry.
        let untouched = |id: ObjId| {
            matches!(self.items.get(&id.num),
                Some(Item::Raw(r#gen) | Item::Repaired(r#gen, _)) if *r#gen == id.r#gen)
        };
        let found = self
            .file
            .map(|file| candidates(file, untouched))
            .unwrap_or_default();
        let candidates = found.numbers();
        let Candidates {
            dict,
            hints,
            lengths,
        } = found;
        let generations = self.two_generations();
        if dict.is_none() && self.defects.is_empty() && generations.is_empty() {
            return Ok(Referrers::new());
        }
        let mut interesting: BTreeSet<u32> = self.defects.clone();
        interesting.extend(generations.keys().copied());
        interesting.extend(candidates.iter().copied());
        let referrers = self.references(|number| interesting.contains(&number))?;
        self.targets = interesting;
        // An outer reference is from the trailer or from a written object outside the candidates.
        let external = |target: u32| -> Option<Option<u32>> {
            referrers.get(&target).and_then(|refs| {
                refs.iter()
                    .find(|(_, from)| from.is_none_or(|from| !candidates.contains(&from)))
                    .map(|(_, from)| *from)
            })
        };
        let kept = |id: ObjId, why: String, warnings: &mut Vec<Warning>| {
            warnings.push(
                Warning::new(
                    "pdf.linearization",
                    format!(
                        "linearization parameter dictionary or hint stream {} {} not dropped: {why}",
                        id.num, id.r#gen
                    ),
                )
                .at(Some(id), 0),
            );
        };
        let place = |from: Option<u32>| match from {
            Some(number) => format!("it is referenced by object {number}"),
            None => String::from("it is referenced by the trailer"),
        };
        let mut dropped = Vec::new();
        if let Some(id) = dict {
            match external(id.num) {
                Some(from) => kept(id, place(from), warnings),
                None => dropped.push(id),
            }
        }
        let mut dropped_hints = BTreeSet::new();
        for &(id, primary_without_s) in &hints {
            match external(id.num) {
                Some(from) => kept(id, place(from), warnings),
                None if primary_without_s => kept(
                    id,
                    String::from("primary hint stream has no /S (Table F.2)"),
                    warnings,
                ),
                None => {
                    dropped.push(id);
                    dropped_hints.insert(id.num);
                }
            }
        }
        for &(id, hint) in &lengths {
            let only_hints = referrers.get(&id.num).is_none_or(|refs| {
                refs.iter()
                    .all(|(_, from)| from.is_some_and(|from| dropped_hints.contains(&from)))
            });
            if dropped_hints.contains(&hint.num) && only_hints {
                dropped.push(id);
            }
        }
        dropped.sort_unstable();
        dropped.dedup();
        for id in &dropped {
            self.drop_item(id.num);
        }
        self.dropped.linearization = dropped;
        Ok(referrers)
    }

    /// R8: a reference from the trailer or a written object to a number that is not live because of
    /// a defect is a refusal: in the output it would become a reference to a free number (a silent
    /// repair). After a rebuild the members of a dropped `/ObjStm` have no entry: there a number
    /// with no entry and no change is such a number.
    fn defective_references(&self, referrers: &Referrers) -> Result<(), Error> {
        let refusal = |target: &ObjId, from: &Option<u32>| {
            let place = match from {
                Some(from) => format!("from object {from}"),
                None => String::from("from the trailer"),
            };
            malformed(format!(
                "reference to object {} {}, which is not in use in the input (entry with offset 0, body outside the xref tables under a service entry or compressed object of an object stream with an unknown filter), {place}",
                target.num, target.r#gen
            ))
        };
        for &number in &self.defects {
            let Some(refs) = referrers.get(&number) else {
                continue;
            };
            for (target, from) in refs {
                let written = from.is_none_or(|from| self.items.contains_key(&from));
                if written {
                    return Err(refusal(target, from));
                }
            }
        }
        let Some(file) = self.file.filter(|file| file.rebuilt_with_dropped()) else {
            return Ok(());
        };
        let entries = &file.index().entries;
        let unindexed = self.references(|number| {
            !entries.contains_key(&number) && !self.store.changes.contains_key(&number)
        })?;
        match unindexed.values().flatten().next() {
            Some((target, from)) => Err(refusal(target, from)),
            None => Ok(()),
        }
    }

    /// References to the numbers `wanted` from the output trailer (`None`) and the written
    /// objects: target → (reference, from where). Objects with a `get` error are skipped: their
    /// references are not visible.
    fn references(&self, wanted: impl Fn(u32) -> bool) -> Result<Referrers, Error> {
        let mut found = Referrers::new();
        let mut note = |from: Option<u32>, value: &Object| {
            visit_refs(value, &mut |id| {
                if wanted(id.num) {
                    found.entry(id.num).or_default().push((id, from));
                }
            });
        };
        for (key, value) in self.store.trailer().iter() {
            if !crate::store::WRITER_KEYS.contains(&key.as_bytes()) {
                note(None, value);
            }
        }
        for &number in self.items.keys() {
            let Some(id) = self.id(number) else {
                continue;
            };
            #[cfg(test)]
            steps::one();
            let Ok(Some(parsed)) = self.store.get(id) else {
                continue;
            };
            match &parsed.body {
                Body::Object(object) => note(Some(number), object),
                Body::Stream(stream) => {
                    for (_, value) in stream.dict.iter() {
                        note(Some(number), value);
                    }
                }
            }
        }
        Ok(found)
    }

    /// `strip_unreachable` (R10): what is unreachable is not written.
    fn strip(&mut self) -> Result<(), Error> {
        let (reached, _) = self.reachable()?;
        let unreachable: Vec<u32> = self
            .items
            .keys()
            .copied()
            .filter(|number| !reached.contains_key(number))
            .collect();
        self.dropped.unreachable = unreachable.len();
        for number in unreachable {
            self.drop_item(number);
        }
        Ok(())
    }

    /// Reachable numbers (R10): a breadth-first walk from the references of the output trailer; a
    /// reachable object with a `get` error is a refusal. A number enters the queue once: the queue
    /// is no longer than the number of objects, however many references there are. The result is
    /// the reached numbers and the greatest queue length.
    pub(super) fn reachable(&self) -> Result<(BTreeMap<u32, Item>, usize), Error> {
        self.walk(|number| self.items.get(&number).copied())
    }

    /// The walk of [`Plan::reachable`]; `find` gives the object of the output under a number.
    fn walk(
        &self,
        find: impl Fn(u32) -> Option<Item>,
    ) -> Result<(BTreeMap<u32, Item>, usize), Error> {
        let mut queue = VecDeque::new();
        let mut queued = BTreeSet::new();
        // Into the queue: a reference to a written object, if the number was not there yet.
        let mut enqueue = |id: ObjId, queue: &mut VecDeque<(ObjId, Item)>| {
            if queued.contains(&id.num) {
                return;
            }
            // T10: both generations refer to the number: the walk goes through both.
            let both = self.both.contains(&id.num)
                && self
                    .file
                    .and_then(|file| file.generations(id.num))
                    .is_some_and(|(entry, header)| id.r#gen == entry || id.r#gen == header);
            if let Some(item) = find(id.num)
                && (item.r#gen() == id.r#gen || both)
            {
                queued.insert(id.num);
                queue.push_back((id, item));
            }
        };
        for value in trailer_values(self.store) {
            visit_refs(value, &mut |id| enqueue(id, &mut queue));
        }
        let mut peak = queue.len();
        let mut reached = BTreeMap::new();
        while let Some((id, item)) = queue.pop_front() {
            let parsed = match self.store.get(id) {
                Ok(Some(parsed)) => parsed,
                Ok(None) => continue,
                Err(error)
                    if self
                        .file
                        .is_some_and(|file| file.unreadable().any(|u| u == id)) =>
                {
                    // An unreadable rebuild body (R5): a defect of the input, not of the edits.
                    return Err(repaired_refusal(format!(
                        "reachable object body {} {} is unreadable: {}",
                        id.num, id.r#gen, error.message
                    )));
                }
                Err(error) => {
                    return Err(malformed(format!(
                        "reachable object {} {} is unreadable, the unreachable cannot be determined: {}",
                        id.num, id.r#gen, error.message
                    )));
                }
            };
            reached.insert(id.num, item);
            visit_body(&parsed.body, &mut |id| enqueue(id, &mut queue));
            peak = peak.max(queue.len());
        }
        Ok((reached, peak))
    }

    /// Compressed objects of the new `/ObjStm` (R7): not streams, generation 0, not a single
    /// reference, `get` without an error; by ascending number, at most 100 per container. The sum
    /// of the decoded `/ObjStm` with a reserve for the xref stream is at most `structural`: the
    /// object with which it would exceed the limit, and all the following ones, stay direct. A
    /// compressed object of a source `/ObjStm` with a `get` error is a refusal (R8).
    /// With `dense` its numbers are in the containers and in the values, and the containers follow
    /// them.
    fn pack(
        &self,
        size: u32,
        structural: usize,
        dense: Option<&Dense>,
    ) -> Result<Vec<Container>, Error> {
        let rows = (size as usize)
            .saturating_add(self.items.len() / MEMBERS + 2)
            .saturating_mul(XREF_ROW);
        let budget = structural.saturating_sub(rows);
        let mut used = 0usize;
        let mut containers: Vec<Container> = Vec::new();
        let mut current = Vec::new();
        let mut full = false;
        let base = self
            .store
            .next_number()
            .max(self.file.map_or(0, |file| file.index().size));
        let base = dense.map_or(base, |_| size);
        for (&number, &item) in &self.items {
            let id = ObjId::new(number, item.r#gen());
            let renewed = dense.and_then(|dense| dense.id(number));
            let member = match item {
                _ if renewed.is_some() => {
                    let parsed = self.parsed(number)?;
                    match &parsed.body {
                        Body::Object(object) if packable(&parsed.body) => {
                            let to = |id: ObjId| {
                                let known = self.id(id.num) == Some(id);
                                dense.filter(|_| known)?.id(id.num)
                            };
                            let value = renumber::mapped(object, &to)?;
                            let mut bytes = Vec::new();
                            crate::write::object(&mut bytes, &value)?;
                            Some((bytes, renumber::plain(value, parsed.items)))
                        }
                        _ => None,
                    }
                }
                Item::Raw(0) | Item::Repaired(0, _) => {
                    let file = self.source()?;
                    // T11: not a stream with body repair — as a compressed object, like the
                    // untouched one.
                    let source = self.source_id(number)?;
                    match file.get(source) {
                        Ok(Some(parsed)) if packable(&parsed.body) && !numbers(&parsed) => file
                            .raw_value(source)?
                            .map(|bytes| (bytes.into_owned(), parsed)),
                        _ => None,
                    }
                }
                Item::Member => {
                    let file = self.source()?;
                    let parsed = file
                        .get(id)?
                        .ok_or_else(|| internal(format!("no compressed object {number}")))?;
                    if packable(&parsed.body) && !numbers(&parsed) {
                        file.raw(id)?.map(|bytes| (bytes.into_owned(), parsed))
                    } else {
                        None
                    }
                }
                Item::Value(0) => match self.store.changes.get(&number) {
                    Some(Change::Value(value)) if packable(&value.parsed.body) => {
                        let Body::Object(object) = &value.parsed.body else {
                            continue;
                        };
                        let mut bytes = Vec::new();
                        crate::write::object(&mut bytes, object)?;
                        Some((bytes, value.parsed.clone()))
                    }
                    _ => None,
                },
                _ => None,
            };
            let Some((bytes, parsed)) = member else {
                continue;
            };
            // A pair 'number offset' with a separator, the bytes and an LF.
            let cost = bytes.len() + 1 + 24;
            if full || used + cost > budget {
                full = true;
                continue;
            }
            used += cost;
            let number = renewed.map_or(number, |id| id.num);
            current.push((number, bytes, parsed));
            if current.len() == MEMBERS {
                containers.push(Container {
                    number: 0,
                    members: std::mem::take(&mut current),
                });
            }
        }
        if !current.is_empty() {
            containers.push(Container {
                number: 0,
                members: current,
            });
        }
        for (container, number) in containers.iter_mut().zip(base..) {
            container.number = number;
        }
        Ok(containers)
    }

    /// Untouched streams whose indirect `/Length` is changed, freed or not written — the dictionary
    /// anew with a direct `/Length` (R4). The result is the count of the objects that stay the
    /// `/Length` of a written stream: the reader is charged for each once.
    fn relength(&mut self) -> usize {
        let Some(file) = self.file else {
            return 0;
        };
        let kept = |target: ObjId| {
            self.items
                .get(&target.num)
                .is_some_and(|item| item.source())
        };
        let mut lengths = Vec::new();
        let mut changed = Vec::new();
        for (&number, item) in &self.items {
            let source = match item {
                Item::Raw(r#gen) => Some(ObjId::new(number, *r#gen)),
                // T11: an indirect `/Length` that does not go into the output — the dictionary
                // anew.
                Item::Repaired(_, false) => self.source_id(number).ok(),
                _ => None,
            };
            match source.and_then(|id| file.length_ref(id)) {
                Some(target) if kept(target) => lengths.push(target.num),
                Some(_) => changed.push(number),
                None => {}
            }
        }
        for number in changed {
            if let Some(item) = self.items.get_mut(&number) {
                *item = match *item {
                    Item::Repaired(r#gen, _) => Item::Repaired(r#gen, true),
                    other => Item::Relength(other.r#gen()),
                };
            }
        }
        lengths.sort_unstable();
        lengths.dedup();
        lengths.len()
    }

    /// Free entries `[1, size)` and their generations (R4): free in the source — its generation;
    /// was live or service and is not written, freed — +1 (not above 65 535); not met — 0.
    /// `live` are the written numbers, ascending.
    fn free_entries(&self, size: u32, live: impl Iterator<Item = u32>) -> Vec<(u32, u16)> {
        let mut live = live.peekable();
        let mut free = Vec::new();
        for number in 1..size {
            if live.next_if(|written| *written == number).is_some() {
                continue;
            }
            let r#gen = match self.store.changes.get(&number) {
                Some(Change::Freed { r#gen }) => r#gen.saturating_add(1),
                Some(Change::Value(value)) => value.r#gen.saturating_add(1),
                None => match self.file.and_then(|file| file.index().entries.get(&number)) {
                    Some(Entry::Free { r#gen }) => *r#gen,
                    Some(
                        Entry::Direct { r#gen, .. }
                        | Entry::Service { r#gen }
                        | Entry::ZeroOffset { r#gen },
                    ) => r#gen.saturating_add(1),
                    Some(Entry::Packed { .. }) => 1,
                    None => 0,
                },
            };
            free.push((number, r#gen));
        }
        free
    }
}

/// T10: references to both generations of a body are written — one would become a reference to an
/// undefined object.
fn both_generations(number: u32, entry: u16, header: u16) -> Error {
    repaired_refusal(format!(
        "object {number} is referenced with both body generations, {entry} and {header}, while only one is in use in the output"
    ))
}

/// A value can be put into an `/ObjStm` (§7.5.7): not a stream and not a single reference.
fn packable(body: &Body) -> bool {
    matches!(body, Body::Object(object) if !matches!(object, Object::Ref(_)))
}

/// The body was read with `RepairKind::Number`: its source bytes hold a number in exponent form,
/// which `verify` cannot read back in `Repair::off()`; it stays a direct body with its source
/// bytes.
fn numbers(parsed: &crate::object::Parsed) -> bool {
    let code = crate::repair::RepairKind::Number.code();
    parsed.warnings.iter().any(|warning| warning.code == code)
}

/// The xref stream sections of a source.
fn xref_streams(index: &Index) -> usize {
    index
        .revisions
        .iter()
        .filter(|revision| !matches!(revision.kind, SectionKind::Table | SectionKind::Rebuilt))
        .count()
}

/// The numbers of bodies outside the sections that are not live: those under a service entry, which
/// are defective, and the count of those whose entry is free or absent. Such a body is not an
/// object: a reference to it reads null and is copied.
fn outside_sections(index: &Index) -> (BTreeSet<u32>, usize) {
    let mut defective = BTreeSet::new();
    let mut free = BTreeSet::new();
    for orphan in &index.orphans {
        match index.entries.get(&orphan.num) {
            Some(Entry::Direct { .. } | Entry::Packed { .. } | Entry::ZeroOffset { .. }) => {}
            Some(Entry::Service { .. }) => {
                defective.insert(orphan.num);
            }
            Some(Entry::Free { .. }) | None => {
                free.insert(orphan.num);
            }
        }
    }
    (defective, free.len())
}

/// Linearization candidates: the dictionary is the live direct body with the smallest offset in the
/// first 1 024 bytes with a `/Linearized` dictionary; the hint streams are live direct streams
/// exactly at the offsets of `/H`; their indirect `/Length` is inside the range of `/H`. One that is
/// not `untouched` is not a candidate.
fn candidates(file: &File, untouched: impl Fn(ObjId) -> bool) -> Candidates {
    let mut found = Candidates::default();
    let entries = &file.index().entries;
    let direct = |(&number, entry): (&u32, &Entry)| match entry {
        Entry::Direct { r#gen, span } => Some((ObjId::new(number, *r#gen), span.start)),
        _ => None,
    };
    let Some((first, start)) = entries
        .iter()
        .filter_map(direct)
        .min_by_key(|(_, start)| *start)
    else {
        return found;
    };
    if start >= 1024 || !untouched(first) {
        return found;
    }
    let Ok(Some(parsed)) = file.get(first) else {
        return found;
    };
    let Body::Object(Object::Dict(linearized)) = &parsed.body else {
        return found;
    };
    if !linearized.contains_key(b"Linearized") {
        return found;
    }
    found.dict = Some(first);
    let Some(Object::Array(h)) = linearized.get(b"H") else {
        return found;
    };
    let numbers = h
        .iter()
        .map(|item| item.as_int().and_then(|value| usize::try_from(value).ok()))
        .collect::<Option<Vec<_>>>();
    let ranges: Vec<(usize, usize)> = match numbers.as_deref() {
        Some([offset, length]) => vec![(*offset, *length)],
        Some([offset1, length1, offset2, length2]) => {
            vec![(*offset1, *length1), (*offset2, *length2)]
        }
        _ => return found,
    };
    for (position, (offset, length)) in ranges.into_iter().enumerate() {
        let Some((hint, _)) = entries
            .iter()
            .filter_map(direct)
            .find(|(_, start)| *start == offset)
        else {
            continue;
        };
        if !untouched(hint) || hint == first {
            continue;
        }
        let Ok(Some(parsed)) = file.get(hint) else {
            continue;
        };
        let Body::Stream(stream) = &parsed.body else {
            continue;
        };
        let primary_without_s = position == 0 && !stream.dict.contains_key(b"S");
        found.hints.push((hint, primary_without_s));
        if let Some(target) = file.length_ref(hint)
            && let Some((target, at)) = entries
                .get_key_value(&target.num)
                .and_then(direct)
                .filter(|(id, _)| *id == target)
            && untouched(target)
            && (offset..offset.saturating_add(length)).contains(&at)
        {
            found.lengths.push((target, hint));
        }
    }
    found
}

/// The facts of the source of `store` for [`Plan::short`]. Only the index and [`File::get`] are
/// asked, never an edit: the first save may come with edits open that are taken back after it. The
/// pass ends at the first thing that needs [`Plan::long`].
fn source_facts(store: &Store, file: &File) -> Facts {
    let index = file.index();
    let (defective, not_live) = outside_sections(index);
    if !defective.is_empty() || file.unreadable().next().is_some() || file.rebuilt_with_dropped() {
        return Facts::default();
    }
    let mut facts = Facts {
        xref_streams: xref_streams(index),
        not_live,
        ..Facts::default()
    };
    for (&number, entry) in &index.entries {
        // No edit shows through `is_service`: a service stream cannot be edited.
        match Class::of(store, file, number, entry) {
            // A body with two generations is always `Repaired`.
            Class::Object(Item::Repaired(..)) if file.generations(number).is_some() => {
                return Facts::default();
            }
            Class::Object(_) => facts.objects += 1,
            Class::Container => facts.object_streams += 1,
            Class::Defect => return Facts::default(),
            Class::None => {}
        }
    }
    let found = candidates(file, |id| !store.is_service(id.num));
    facts.candidates = found.numbers();
    let Some(dropped) = clean_linearization(store, file, &found, &facts.candidates) else {
        return Facts::default();
    };
    facts.linearization = dropped;
    facts.plain = true;
    facts
}

/// What a save drops of the linearization of a source where nothing but the hint streams refers to
/// one of the candidates, `numbers`, ascending: all of them. `None`: another object refers to one (by
/// its number, whatever the generation), or the primary hint stream has no `/S`, so that a candidate
/// may stay.
fn clean_linearization(
    store: &Store,
    file: &File,
    found: &Candidates,
    numbers: &BTreeSet<u32>,
) -> Option<Vec<ObjId>> {
    if found.hints.iter().any(|(_, without_s)| *without_s) {
        return None;
    }
    let mut dropped: Vec<ObjId> = found.dict.into_iter().collect();
    // Without the dictionary there is no candidate.
    if dropped.is_empty() {
        return Some(dropped);
    }
    let hints: BTreeSet<u32> = found.hints.iter().map(|(id, _)| id.num).collect();
    for (&number, entry) in &file.index().entries {
        if hints.contains(&number) {
            continue;
        }
        let id = match entry {
            Entry::Direct { r#gen, .. } if !store.is_service(number) => ObjId::new(number, *r#gen),
            Entry::Packed { .. } => ObjId::new(number, 0),
            _ => continue,
        };
        #[cfg(test)]
        steps::one();
        let Ok(Some(parsed)) = file.get(id) else {
            continue;
        };
        let mut refers = false;
        visit_body(&parsed.body, &mut |target| {
            refers |= numbers.contains(&target.num);
        });
        if refers {
            return None;
        }
    }
    dropped.extend(found.hints.iter().map(|(id, _)| *id));
    dropped.extend(found.lengths.iter().map(|(id, _)| *id));
    dropped.sort_unstable();
    dropped.dedup();
    Some(dropped)
}

/// An edit changes or frees one of `candidates`, or the trailer or a changed value refers to one, by
/// its number.
fn touches(store: &Store, candidates: &BTreeSet<u32>) -> bool {
    if candidates.is_empty() {
        return false;
    }
    let mut found = candidates
        .iter()
        .any(|number| store.changes.contains_key(number));
    let mut note = |id: ObjId| found |= candidates.contains(&id.num);
    for value in trailer_values(store) {
        visit_refs(value, &mut note);
    }
    for change in store.changes.values() {
        if let Change::Value(value) = change {
            visit_body(&value.parsed.body, &mut note);
        }
    }
    found
}

/// The values of the trailer that go into the output as they are.
fn trailer_values(store: &Store) -> impl Iterator<Item = &Object> {
    let pairs = store.trailer().iter();
    pairs
        .filter(|(key, _)| !crate::store::WRITER_KEYS.contains(&key.as_bytes()))
        .map(|(_, value)| value)
}

/// All references of a value or of a stream dictionary.
fn visit_body(body: &Body, visit: &mut impl FnMut(ObjId)) {
    match body {
        Body::Object(object) => visit_refs(object, visit),
        Body::Stream(stream) => {
            for (_, value) in stream.dict.iter() {
                visit_refs(value, visit);
            }
        }
    }
}

/// All references of a value, without recursion.
pub(crate) fn visit_refs(value: &Object, visit: &mut impl FnMut(ObjId)) {
    let mut stack = vec![value];
    while let Some(value) = stack.pop() {
        match value {
            Object::Ref(id) => visit(*id),
            Object::Array(items) => stack.extend(items.iter()),
            Object::Dict(dict) => stack.extend(dict.iter().map(|(_, value)| value)),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Limits;
    use crate::repair::Repair;
    use crate::store::Put;
    use crate::testing::broken::cases::objstm_filter;
    use crate::testing::broken::replace1;
    use crate::testing::{Builder, RED, Row, object_stream};
    use crate::{Bytes, File};

    /// `/ObjStm` whose data deflate better than the 16 decoded bytes a reader allows per byte of
    /// the file: the save packs less and does not end in `pdf.limit`.
    #[test]
    fn pack_above_the_allowance_of_the_output_packs_less() {
        let mut builder = Builder::new("1.7");
        let mut rows = builder.base(RED);
        let value = format!("({})", "x".repeat(400));
        for number in 5..200 {
            rows.push((number, Row::At(builder.obj(number, 0, value.as_bytes()), 0)));
        }
        let xref = builder.table(&rows, "/Size 200 /Root 1 0 R");
        builder.startxref(xref);
        let file = File::open(Bytes::from(builder.0), &Limits::default()).unwrap();
        let options = SaveOptions {
            layout: Layout::Compact,
            ..SaveOptions::default()
        };
        let packed = |base: usize, by_length: bool| {
            let source = file_again(&file, by_length);
            let saved = save_from(&Store::from_file(source), &options, None, base).unwrap();
            let output = File::open(saved.bytes, &Limits::default()).unwrap();
            let entries = output.index().entries.range(5..200);
            entries
                .filter(|(_, entry)| matches!(entry, Entry::Packed { .. }))
                .count()
        };
        assert_eq!(packed(STRUCTURAL_BASE, true), 195);
        assert!((1..195).contains(&packed(4 * 1024, true)));
        // The save of a file opened without the share of the length is not held to it.
        assert_eq!(packed(4 * 1024, false), 195);
    }

    fn file_again(file: &File, by_length: bool) -> File {
        let limits = Limits {
            by_length,
            ..Limits::default()
        };
        File::open(file.bytes().clone(), &limits).unwrap()
    }

    const DICT: u32 = 2001;
    const HINT: u32 = 2002;
    const LENGTH: u32 = 2003;
    const LINEARIZED: &[u8] =
        b"<< /Linearized 1 /L 1 /H [9999999999 9999999999] /O 3 /E 1 /N 1 /T 1 >>";

    /// One page in the objects 1–4, then `more`. With `hint` a linearization dictionary stands
    /// before them, and its hint stream with these keys and an indirect `/Length`.
    fn source(hint: Option<&str>, more: &[(u32, &str)], trailer: &str) -> File {
        let mut builder = Builder::new("1.7");
        let mut linear = Vec::new();
        if let Some(keys) = hint {
            linear.push((DICT, Row::At(builder.obj(DICT, 0, LINEARIZED), 0)));
            let body = format!("<< {keys} /Length {LENGTH} 0 R >>\nstream\nhints\nendstream");
            let at = builder.obj(HINT, 0, body.as_bytes());
            linear.push((HINT, Row::At(at, 0)));
            linear.push((LENGTH, Row::At(builder.obj(LENGTH, 0, b"5"), 0)));
            let end = builder.0.len();
            builder.patch(at);
            builder.patch(end - at);
        }
        let mut rows = builder.base(RED);
        for (number, body) in more {
            rows.push((
                *number,
                Row::At(builder.obj(*number, 0, body.as_bytes()), 0),
            ));
        }
        rows.extend(linear);
        let xref = builder.table(&rows, &format!("/Size 2004 /Root 1 0 R {trailer}"));
        builder.startxref(xref);
        File::open(Bytes::from(builder.0), &Limits::default()).unwrap()
    }

    /// Of 2,000 objects the trailer reaches 10; a later save with `strip` does not go over the
    /// others again.
    #[test]
    fn a_later_save_looks_only_at_what_it_writes() {
        let more: Vec<(u32, &str)> = (5..=2000).map(|number| (number, "<< /A 1 >>")).collect();
        let reached = "/Own [5 0 R 6 0 R 7 0 R 8 0 R 9 0 R 10 0 R]";
        let options = SaveOptions {
            strip_unreachable: true,
            ..SaveOptions::default()
        };
        let looked = [None, Some("/S 36")].map(|hint| {
            let store = Store::from_file(source(hint, &more, reached));
            let first = store.save(&options).unwrap();
            steps::take();
            let second = store.save(&options).unwrap();
            assert_eq!(second.summary.raw, 10);
            assert_eq!(second.summary.dropped, first.summary.dropped);
            steps::take()
        });
        assert!(looked.iter().all(|steps| *steps <= 50), "{looked:?}");
    }

    fn gs(bytes: Vec<u8>) -> File {
        File::open_with(Bytes::from(bytes), &Limits::default(), Repair::gs()).unwrap()
    }

    fn id(number: u32) -> ObjId {
        ObjId::new(number, 0)
    }

    fn refs(targets: &[ObjId]) -> Object {
        Object::Array(targets.iter().map(|id| Object::Ref(*id)).collect())
    }

    /// Whether a save that strips takes the short way; if so, the way of all objects gives the same
    /// plan without a warning, or the same error.
    fn taken(store: &Store) -> bool {
        let mut warnings = Vec::new();
        let short = Plan::short(store);
        let long = Plan::long(store, true, &mut warnings);
        assert!(!matches!(short, Ok(Some(_))) || warnings.is_empty());
        let seen = |plan: Plan<'_>| (plan.items, plan.dropped);
        match (short.transpose(), long) {
            (None, _) => return false,
            (Some(Ok(short)), Ok(long)) => assert_eq!(seen(short), seen(long)),
            (Some(Err(short)), Err(long)) => assert_eq!(short.to_string(), long.to_string()),
            (Some(short), long) => panic!("{:?}, {:?}", short.err(), long.err()),
        }
        true
    }

    /// One source with every kind of entry an undamaged file has, then edits of what the trailer
    /// reaches (5, 6) and of what it does not (7, 8).
    #[test]
    fn the_short_way_gives_the_plan_of_the_long_one() {
        let mut builder = Builder::new("1.7");
        let mut rows = builder.base(RED);
        // A reference with a wrong generation reaches nothing.
        let five = builder.obj(5, 0, b"<< /Six 6 0 R /Seven 7 9 R >>");
        let seven = builder.obj(7, 0, b"[6 0 R]");
        // A wrong `/Length`: a repaired frame.
        let nine = builder.obj(9, 0, b"<< /Length 3 >>\nstream\n1 0 0 0 k\nendstream");
        builder.0.extend_from_slice(b"junk 10 0 obj << >> endobj\n");
        let members: [(u32, &[u8]); 2] = [(6, b"<< /B 1 >>"), (8, b"<< /C 1 >>")];
        let container = builder.obj(11, 0, &object_stream(&members));
        rows.extend([
            (5, Row::At(five, 0)),
            (6, Row::Packed(11, 0)),
            (7, Row::At(seven, 0)),
            (8, Row::Packed(11, 1)),
            (9, Row::At(nine, 0)),
            (10, Row::Free(0)),
            (11, Row::At(container, 0)),
        ]);
        let trailer = "/Size 13 /Root 1 0 R /Own [5 0 R 9 0 R]";
        let xref = builder.stream(12, &rows, trailer, true);
        builder.startxref(xref);
        let mut store = Store::from_file(gs(builder.0));
        assert!(taken(&store));
        let plan = Plan::short(&store).unwrap().unwrap();
        assert!(plan.numbers().eq([1, 2, 3, 4, 5, 6, 9]));
        assert_eq!(plan.items.get(&6), Some(&Item::Member));
        assert_eq!(plan.items.get(&9), Some(&Item::Repaired(0, true)));
        let expected = Dropped {
            xref_streams: 1,
            object_streams: 1,
            not_live: 1,
            unreachable: 2,
            ..Dropped::default()
        };
        assert_eq!(plan.dropped, expected);

        let mut edit = |change: &mut dyn FnMut(&mut Store)| {
            change(&mut store);
            assert!(taken(&store));
        };
        // Unreached: changed, added, freed.
        edit(&mut |store| store.put(id(7), Put::Object(refs(&[id(8)]))).unwrap());
        edit(&mut |store| {
            store.add(Put::Object(refs(&[id(8)]))).unwrap();
        });
        edit(&mut |store| store.free(id(8)).unwrap());
        // Reached: added and changed, freed.
        edit(&mut |store| {
            let new = store.add(Put::Object(Object::Int(1))).unwrap();
            store.put(id(5), Put::Object(refs(&[new, id(6)]))).unwrap();
        });
        edit(&mut |store| store.free(id(6)).unwrap());

        // The linearization goes; a reached object that does not read is the same error.
        assert!(taken(&Store::from_file(source(Some("/S 36"), &[], ""))));
        // A damaged `/H` gives the offset of a live container: that is no hint stream.
        let mut builder = Builder::new("1.7");
        let dict = builder.obj(DICT, 0, LINEARIZED);
        let mut rows = builder.base(RED);
        let packed = object_stream(&[(5, b"<< /A 1 >>")]);
        let packed = replace1(&packed, b"/Type /ObjStm", b"/Type /ObjStm /S 36");
        let container = builder.obj(6, 0, &packed);
        builder.patch(container);
        builder.patch(packed.len());
        rows.extend([
            (5, Row::Packed(6, 0)),
            (6, Row::At(container, 0)),
            (DICT, Row::At(dict, 0)),
        ]);
        let xref = builder.stream(7, &rows, "/Size 2002 /Root 1 0 R /Own 5 0 R", true);
        builder.startxref(xref);
        let store = Store::from_file(gs(builder.0));
        assert!(taken(&store));
        let plan = Plan::short(&store).unwrap().unwrap();
        assert_eq!(plan.dropped.linearization, [id(DICT)]);
        let broken = [(5, "<< /A 99999999999999999999 >>")];
        let store = Store::from_file(source(None, &broken, "/Own 5 0 R"));
        assert!(taken(&store));
        assert!(Plan::short(&store).is_err());
    }

    /// A source or an edit that needs the way of all objects gets it.
    #[test]
    fn the_short_way_is_not_taken_where_it_does_not_serve() {
        let long = |file: File| assert!(!taken(&Store::from_file(file)));
        let end = |mut builder: Builder, rows: &[(u32, Row)]| {
            let xref = builder.table(rows, "/Size 6 /Root 1 0 R");
            builder.startxref(xref);
            builder.0
        };
        // An entry with offset 0.
        let mut builder = Builder::new("1.7");
        let mut rows = builder.base(RED);
        rows.push((5, Row::At(0, 0)));
        long(gs(end(builder, &rows)));
        // Two generations.
        let mut builder = Builder::new("1.7");
        let mut rows = builder.base(RED);
        rows.push((5, Row::At(builder.obj(5, 1, b"null"), 0)));
        let file = gs(end(builder, &rows));
        assert!(file.generations(5).is_some());
        long(file);
        // An orphan body under a service entry.
        let mut builder = Builder::new("1.7");
        let rows = builder.base(RED);
        let first = builder.stream(5, &rows, "/Size 6 /Root 1 0 R", true);
        builder.startxref(first);
        builder.0.extend_from_slice(b"junk 5 0 obj << >> endobj\n");
        let trailer = format!("/Size 7 /Root 1 0 R /Prev {first}");
        let second = builder.stream(6, &[], &trailer, true);
        builder.startxref(second);
        let file = gs(builder.0);
        assert!(file.index().orphans.contains(&id(5)));
        long(file);
        // A member of a container with an unknown filter, by its entry and after a rebuild.
        let bytes = objstm_filter("XXXDecode", "FlateDecode");
        let file = gs(bytes.clone());
        assert!(file.dropped_member(9));
        long(file);
        let file = gs(replace1(&bytes, b"startxref\n", b"startxref\n9"));
        assert!(file.rebuilt_with_dropped());
        long(file);
        // A body that a rebuild finds and that does not read.
        let mut builder = Builder::new("1.7");
        builder.base(RED);
        builder.obj(5, 0, b"<< /A (b >>");
        let file = gs(builder.0);
        assert_eq!(file.unreadable().count(), 1);
        long(file);
        // A linearization that is not clean.
        let shared = format!("<< /Length {LENGTH} 0 R >>\nstream\n0 0 m\nendstream");
        long(source(Some("/S 36"), &[(5, &shared)], "/Own 5 0 R"));
        long(source(Some(""), &[], ""));
        // The dictionary refers to the `/Length` of the hint stream, so that one is not dropped with it.
        let bytes = source(Some("/S 36"), &[], "").bytes().to_vec();
        let held = replace1(&bytes, b"/E 1 /N 1 /T 1", b"/E 2003 0 R   ");
        assert_ne!(held, bytes);
        long(gs(held));

        // A clean one and an edit: of the hint stream; of the trailer, and taken out of it; of an
        // object nothing reaches, which refers to the dictionary by its number alone.
        let clean = || Store::from_file(source(Some("/S 36"), &[(5, "null")], ""));
        let mut store = clean();
        store.put(id(HINT), Put::Object(Object::Null)).unwrap();
        assert!(!taken(&store));
        let mut store = clean();
        let own = || Name::new("Own");
        store.set_trailer(own(), Some(refs(&[id(HINT)]))).unwrap();
        assert!(!taken(&store));
        store.set_trailer(own(), None).unwrap();
        assert!(taken(&store));
        let mut store = clean();
        let wrong = refs(&[ObjId::new(DICT, 7)]);
        store.put(id(5), Put::Object(wrong)).unwrap();
        assert!(!taken(&store));
    }

    /// The first save comes with an edit open that is taken back after it, as in a `%d` run: the
    /// facts are those of the source.
    #[test]
    fn the_facts_of_the_source_know_no_edit() {
        let around = |more: &[(u32, &str)], edited: u32| {
            let mut store = Store::from_file(source(Some("/S 36"), more, "/Own 5 0 R"));
            let held = store.hold().unwrap();
            let txn = store.begin().unwrap();
            store.put(id(edited), Put::Object(Object::Null)).unwrap();
            store.commit(txn);
            let before = taken(&store);
            store.undo(held);
            (before, taken(&store))
        };
        // The edit takes the only reference to the dictionary out.
        let holder = format!("[{DICT} 0 R]");
        assert_eq!(around(&[(5, &holder)], 5), (false, false));
        assert_eq!(around(&[(5, "null")], HINT), (false, true));
    }
}
