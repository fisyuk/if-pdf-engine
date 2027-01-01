//! A layer of changes over the source file: copy on write.
//!
//! The source [`File`] does not change: the edits are numbers with new values and freed numbers
//! over it. Reading (`get`, `decode`, `trailer`) sees the edits at once. The numbers of new objects
//! are never reused. The rollback log ([`Store::begin`]) writes the previous state of the first
//! touch only: the cost is O(touched).
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};

use crate::bytes::{Bytes, Slice};
use crate::error::{Error, Limits, Warning, limit, malformed, unsupported};
use crate::file::{Decoded, Entry, File, decode_with};
use crate::filter::{self, Work};
use crate::lexer::{Lexer, Token};
use crate::object::{Body, Dict, Name, ObjId, Object, Parsed, Stream, Version};
use crate::repair::RepairKind;
use crate::write::{SaveOptions, Saved, Spools};

/// Stream data in an edit.
#[derive(Clone, Debug)]
pub enum StreamData {
    /// Already encoded by the dictionary's `/Filter`; written as they are.
    Encoded(Slice),
    /// Decoded: the dictionary has no `/Filter` and `/DecodeParms`; the write compresses them.
    Plain(Bytes),
}

impl StreamData {
    /// The length of the data as they lie in memory.
    pub fn len(&self) -> usize {
        match self {
            Self::Encoded(slice) => slice.len(),
            Self::Plain(bytes) => bytes.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn slice(&self) -> Slice {
        match self {
            Self::Encoded(slice) => slice.clone(),
            Self::Plain(bytes) => bytes.slice(0..bytes.len()),
        }
    }
}

/// A new value of an object.
#[derive(Clone, Debug)]
pub enum Put {
    Object(Object),
    Stream { dict: Dict, data: StreamData },
}

/// A changed value.
#[derive(Clone, Debug)]
pub struct Value {
    pub r#gen: u16,
    pub parsed: Arc<Parsed>,
    /// Stream data: encoded or decoded.
    pub data: Option<StreamData>,
    weight: Weight,
}

/// What a changed value weighs, and the sum of it over the changes of a store.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Weight {
    /// An estimate of the edit's memory in bytes (R13).
    memory: usize,
    /// The bytes of its strings, names and dictionary keys: the output writes them, however
    /// often the values share them in memory.
    text: usize,
}

impl Weight {
    /// This sum with a value of weight `old` replaced by one of weight `new`.
    fn replaced(self, old: Weight, new: Weight) -> Weight {
        Weight {
            memory: (self.memory - old.memory).saturating_add(new.memory),
            text: (self.text - old.text).saturating_add(new.text),
        }
    }
}

/// An edit of a number.
#[derive(Clone, Debug)]
pub enum Change {
    Value(Value),
    /// The object is freed; the generation is the freed one's.
    Freed {
        r#gen: u16,
    },
}

impl Change {
    fn weight(&self) -> Weight {
        match self {
            Self::Value(value) => value.weight,
            Self::Freed { .. } => Weight::default(),
        }
    }
}

/// An open transaction [`Store::begin`].
#[must_use]
#[derive(Debug)]
pub struct Txn {
    id: u64,
}

/// The previous state, recorded at the first touch.
#[derive(Debug)]
struct Journal {
    id: u64,
    numbers: BTreeMap<u32, Option<Change>>,
    trailer: Option<Dict>,
    next: u32,
    required: Option<Version>,
    version: Version,
    cap: Option<Version>,
    live: usize,
    weight: Weight,
    rooms: usize,
    sources: usize,
}

/// What the transaction touched: numbers with their previous values and the flag of a trailer edit.
pub struct Touched<'a> {
    store: &'a Store,
    journal: Option<&'a Journal>,
}

impl Touched<'_> {
    /// The trailer was changed.
    pub fn trailer(&self) -> bool {
        self.journal
            .is_some_and(|journal| journal.trailer.is_some())
    }

    /// Touched numbers in ascending order.
    pub fn numbers(&self) -> impl Iterator<Item = u32> + '_ {
        self.journal
            .into_iter()
            .flat_map(|journal| journal.numbers.keys().copied())
    }

    /// The value of a number before the transaction; `None` — there was no object or it is freed.
    pub fn before(&self, number: u32) -> Result<Option<Arc<Parsed>>, Error> {
        match self
            .journal
            .and_then(|journal| journal.numbers.get(&number))
        {
            Some(Some(Change::Value(value))) => Ok(Some(value.parsed.clone())),
            Some(Some(Change::Freed { .. })) => Ok(None),
            Some(None) => self.store.source_value(number),
            None => match self.store.live_gen(number) {
                Some(r#gen) => self.store.get(ObjId::new(number, r#gen)),
                None => Ok(None),
            },
        }
    }
}

/// The source file and the changes on top of it.
#[derive(Debug)]
pub struct Store {
    pub(crate) file: Option<File>,
    version: Version,
    /// `file_bytes` is the value in force: `opening_bytes` and `rooms`, at most `given_bytes`.
    pub(crate) limits: Limits,
    /// [`Limits::file_bytes`] as given.
    given_bytes: usize,
    /// [`Limits::file_bytes`] in force at opening.
    opening_bytes: usize,
    pub(crate) changes: BTreeMap<u32, Change>,
    pub(crate) trailer: Dict,
    pub(crate) next: u32,
    pub(crate) required: Option<Version>,
    /// The highest output version allowed ([`Store::set_header`]); `None` — no cap.
    pub(crate) cap: Option<Version>,
    /// Service streams of the source: containers of in-use `/ObjStm` and xref stream sections.
    services: BTreeSet<u32>,
    live: usize,
    weight: Weight,
    /// The text rooms of the sources that transfers copied from ([`Store::add_text_room`]).
    rooms: usize,
    /// The bytes of the files of those sources ([`Store::add_source_bytes`]).
    sources: usize,
    journal: Option<Journal>,
    /// The journals held over the transactions between [`Store::hold`] and its end, the innermost
    /// last: each has the first value of every number the transactions inside it committed.
    held: Vec<Journal>,
    transactions: u64,
    /// One plus the highest number the source refers to, within `next` + [`REACH`]: a model reads
    /// a reference beyond the source's numbers as null, so no new object takes such a number.
    /// Computed once, at the first [`Store::next_id`], [`Store::add`] or compact save; not in the
    /// transaction journal, so a rollback keeps it.
    floor: OnceLock<FloorScan>,
    /// What every full save asks of the source ([`Store::facts`]). Computed once, at the first save
    /// that strips; it knows no edit, so neither a rollback nor [`Store::undo`] touches it.
    facts: OnceLock<Facts>,
}

/// Keys that only writing produces (R2, R4): of the trailer (ISO 32000-1 Tables 15 and 19), of the
/// stream dictionary (Table 5), of the xref stream (Table 17) and of the object stream (Table 16).
/// They are not carried over from the input trailer, `set_trailer` does not accept them: for an
/// output with an xref stream the trailer is the stream dictionary, and a foreign `/F`, `/Filter`
/// or `/W` in it would be read by readers differently from our own parse.
pub(crate) const WRITER_KEYS: [&[u8]; 18] = [
    b"Size",
    b"Prev",
    b"XRefStm",
    b"Encrypt",
    b"ID",
    b"Type",
    b"W",
    b"Index",
    b"Length",
    b"Filter",
    b"DecodeParms",
    b"F",
    b"FFilter",
    b"FDecodeParms",
    b"DL",
    b"N",
    b"First",
    b"Extends",
];

impl Store {
    pub fn from_file(file: File) -> Store {
        let index = file.index();
        // The greatest number in all sections and of bodies outside sections (`pdf.gap`): the
        // number of a new object will not coincide with the number of an orphan body that a
        // dangling reference of the input may lead to (R2, R8).
        let largest = index
            .revisions
            .iter()
            .filter_map(|revision| revision.entries.keys().next_back().copied())
            .chain(index.entries.keys().next_back().copied())
            .chain(index.orphans.iter().map(|orphan| orphan.num).max())
            .max()
            .unwrap_or(0);
        let mut services = BTreeSet::new();
        let mut live = 0;
        for (&number, entry) in &index.entries {
            match entry {
                Entry::Packed { stream, .. } => {
                    services.insert(*stream);
                    live += 1;
                }
                Entry::Direct { .. } => live += 1,
                Entry::Service { .. } => {
                    services.insert(number);
                }
                Entry::Free { .. } | Entry::ZeroOffset { .. } => {}
            }
        }
        Store {
            version: file.header(),
            limits: *file.limits(),
            given_bytes: file.given_bytes(),
            opening_bytes: file.limits().file_bytes,
            trailer: file.trailer().clone(),
            next: largest.saturating_add(1),
            file: Some(file),
            changes: BTreeMap::new(),
            required: None,
            cap: None,
            services,
            live,
            weight: Weight::default(),
            rooms: 0,
            sources: 0,
            journal: None,
            held: Vec::new(),
            transactions: 0,
            floor: OnceLock::new(),
            facts: OnceLock::new(),
        }
    }

    /// An empty document without a source: numbers from 1, no root until `set_trailer(/Root)`.
    pub fn new(version: Version, limits: &Limits) -> Store {
        Store {
            file: None,
            version,
            limits: *limits,
            given_bytes: limits.file_bytes,
            opening_bytes: limits.file_bytes,
            changes: BTreeMap::new(),
            trailer: Dict::default(),
            next: 1,
            required: None,
            cap: None,
            services: BTreeSet::new(),
            live: 0,
            weight: Weight::default(),
            rooms: 0,
            sources: 0,
            journal: None,
            held: Vec::new(),
            transactions: 0,
            floor: OnceLock::new(),
            facts: OnceLock::new(),
        }
    }

    /// Set where the external stream files of the source file are read from, see
    /// [`File::set_external_files`]: [`crate::ExternalFiles::Anywhere`] is not for untrusted input.
    /// A store with no source file reads none.
    pub fn set_external_files(&mut self, external_files: crate::ExternalFiles) {
        if let Some(file) = self.file.as_mut() {
            file.set_external_files(external_files);
        }
    }

    /// Streams copied into this store from another document name external files:
    /// [`File::foreign_externals`].
    pub fn foreign_externals(
        &mut self,
        from: &crate::ExternalFiles,
        names: impl IntoIterator<Item = Vec<u8>>,
    ) {
        if let Some(file) = self.file.as_mut() {
            file.foreign_externals(from, names);
        }
    }

    /// [`File::external_file`] with the references of `/F` resolved in the store: a stream copied
    /// into it may refer to a new object.
    pub fn external_file(
        &self,
        dict: &Dict,
        budget: usize,
    ) -> Option<Result<std::path::PathBuf, String>> {
        let file = self.file.as_ref()?;
        file.external_file_with(dict, budget, &|id| self.get(id))
    }

    /// [`File::external_bytes`], resolved as in [`Store::external_file`].
    pub fn external_bytes(&self, dict: &Dict, budget: usize) -> Option<Result<Vec<u8>, String>> {
        let file = self.file.as_ref()?;
        file.external_bytes_with(dict, budget, &|id| self.get(id))
    }

    pub fn file(&self) -> Option<&File> {
        self.file.as_ref()
    }

    /// The header of the source, the version of [`Store::new`] or the one [`Store::set_header`] set.
    pub fn header(&self) -> Version {
        self.version
    }

    /// The required output version ([`Store::require_version`]).
    pub fn required(&self) -> Option<Version> {
        self.required
    }

    /// The cap of the output version set by [`Store::set_header`]; `None` — no cap.
    pub fn cap(&self) -> Option<Version> {
        self.cap
    }

    /// Set the output header to `version`: the recorded requirements are cleared and `version`
    /// becomes the cap. A later [`Store::require_version`] above the cap is still recorded, and the
    /// full save refuses it (`Unsupported`) instead of raising the header; under a cap below PDF 1.5
    /// the full save writes the classic layout. Rolled back with the transaction.
    pub fn set_header(&mut self, version: Version) {
        self.version = version;
        self.required = None;
        self.cap = Some(version);
    }

    /// The limits in force for this document: `file_bytes` of an opened file follows its length and
    /// the rooms of transfers ([`Limits::file_bytes`]).
    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    /// The limits as given: what bounds the length of an output, and what its own opening takes.
    #[doc(hidden)]
    pub fn limits_given(&self) -> Limits {
        Limits {
            file_bytes: self.given_bytes,
            ..self.limits
        }
    }

    /// The trailer with the `set_trailer` edits; for a source with a stream section, the stream
    /// dictionary.
    pub fn trailer(&self) -> &Dict {
        &self.trailer
    }

    pub fn root(&self) -> Option<ObjId> {
        self.trailer.get(b"Root").and_then(Object::as_ref_id)
    }

    /// Warnings of opening the source.
    pub fn warnings(&self) -> &[Warning] {
        self.file.as_ref().map_or(&[], File::warnings)
    }

    /// The value: an edit, otherwise [`File::get`]; a freed and an absent object give `None`.
    pub fn get(&self, id: ObjId) -> Result<Option<Arc<Parsed>>, Error> {
        match self.changes.get(&id.num) {
            Some(Change::Value(value)) => {
                Ok((value.r#gen == id.r#gen).then(|| value.parsed.clone()))
            }
            Some(Change::Freed { .. }) => Ok(None),
            None => match &self.file {
                Some(file) => file.get(id),
                None => Ok(None),
            },
        }
    }

    /// [`File::heavy`] of an object of the source; `false` for a number with a change.
    #[doc(hidden)]
    pub fn heavy(&self, id: ObjId) -> bool {
        !self.changes.contains_key(&id.num) && self.file.as_ref().is_some_and(|file| file.heavy(id))
    }

    /// The reference `N G R` that the compressed object `id` of the source holds when its value is
    /// a single reference: the object [`Store::get`] refuses with the error that
    /// [`Error::is_single_reference`] names (ISO 32000-2 §7.5.7: an object in an object stream
    /// shall not consist solely of an object reference). `None` for any other object, and for an
    /// edited, freed or new one. A reader that follows Ghostscript calls it after that refusal to
    /// read the object as the integer N.
    pub fn single_reference(&self, id: ObjId) -> Option<ObjId> {
        if self.changes.contains_key(&id.num) {
            return None;
        }
        self.file.as_ref()?.single_reference(id)
    }

    /// Decompress a stream, as [`File::decode`]; references of `/Filter` and `/DecodeParms` go
    /// through [`Store::get`]. The error place is the source object, if the data are its bytes.
    /// Data of the source is read with its repair kind `adler32`, and the warning of that kind is
    /// also kept for [`File::repair_warnings`]; other data is read without it.
    pub fn decode(
        &self,
        stream: &Stream,
        budget: usize,
        work: &mut Work,
        append: impl FnMut(&[u8]),
    ) -> Result<Decoded, Error> {
        self.decode_inner(stream, budget, work, append, None)
    }

    /// [`Store::decode`] that also builds the Flate restart index of the stream's data: for an
    /// internal stream whose chain is one `/FlateDecode` with no predictor or one whose row is
    /// `row_bytes`, points `span` output bytes apart ([`filter::decode_indexed`]). The bytes,
    /// warnings, work and logs are those of [`Store::decode`]; the index is `None` for every
    /// other stream and every decode that does not end well.
    #[doc(hidden)]
    pub fn decode_indexed(
        &self,
        stream: &Stream,
        budget: usize,
        work: &mut Work,
        append: impl FnMut(&[u8]),
        row_bytes: usize,
        span: u64,
    ) -> Result<(Decoded, Option<filter::FlateIndex>), Error> {
        let mut index = None;
        let indexing = crate::file::Indexing {
            row_bytes,
            span,
            index: &mut index,
        };
        let decoded = self.decode_inner(stream, budget, work, append, Some(indexing))?;
        Ok((decoded, index))
    }

    /// The rows of the stream's data from row `from` on, resumed from `index`, built by
    /// [`Store::decode_indexed`] over the same stream ([`filter::resume`]).
    #[doc(hidden)]
    pub fn resume(
        &self,
        stream: &Stream,
        index: &filter::FlateIndex,
        from: u64,
        row: impl FnMut(u64, &[u8]) -> bool,
    ) -> Result<(), Error> {
        let object = self.file.as_ref().and_then(|file| file.owner(&stream.data));
        filter::resume(&stream.data, index, from, row)
            .map_err(|error| error.at(object, stream.data.range().start))
    }

    fn decode_inner(
        &self,
        stream: &Stream,
        budget: usize,
        work: &mut Work,
        append: impl FnMut(&[u8]),
        indexing: Option<crate::file::Indexing<'_>>,
    ) -> Result<Decoded, Error> {
        let source = self.file.as_ref().filter(|file| file.owns(&stream.data));
        let object = source.and_then(|file| file.owner(&stream.data));
        let adler32 = source.is_some_and(|file| file.repair().contains(RepairKind::Adler32));
        let decoded = decode_with(
            stream,
            object,
            budget,
            work,
            append,
            &|id| self.get(id),
            adler32,
            self.file.as_ref().map_or(
                crate::file::Externals {
                    setting: &crate::ExternalFiles::Off,
                    reads: None,
                    foreign: &[],
                    file_bytes: self.limits().file_bytes,
                },
                File::externals,
            ),
            indexing,
        )?;
        if let Some(file) = source {
            file.record_adler32(object, &decoded.warnings);
        }
        Ok(decoded)
    }

    /// The start of the body in the source (for a compressed one, its `/ObjStm`); for a changed,
    /// new and freed one `None`: the previous offset would point to the wrong object.
    pub fn offset_of(&self, id: ObjId) -> Option<usize> {
        if self.changes.contains_key(&id.num) {
            return None;
        }
        let entries = &self.file.as_ref()?.index().entries;
        match entries.get(&id.num)? {
            Entry::Direct { span, .. } => Some(span.start),
            Entry::Packed { stream, .. } => match entries.get(stream)? {
                Entry::Direct { span, .. } => Some(span.start),
                _ => None,
            },
            _ => None,
        }
    }

    /// A new object: number [`Store::next_id`], generation 0.
    pub fn add(&mut self, value: Put) -> Result<ObjId, Error> {
        if self.live >= self.limits.entries {
            return Err(limit("too many in-use objects"));
        }
        let number = self.next_number();
        // The number grows by one, so it cannot step over the reference.
        if self.scanned().beyond.is_some_and(|taken| number >= taken) {
            return Err(limit(format!(
                "new object number {number} is the target of a reference of the source"
            )));
        }
        // The `/Size` of the output — number + 1 — must fit in u32 and not reach 2³² − 1.
        if number >= u32::MAX - 1 {
            return Err(limit("new object number outside u32"));
        }
        let value = self.prepare(value, 0, Weight::default())?;
        self.touch(number);
        self.weight = self.weight.replaced(Weight::default(), value.weight);
        self.changes.insert(number, Change::Value(value));
        self.next = number + 1;
        self.live += 1;
        Ok(ObjId::new(number, 0))
    }

    /// Replace the value of an in-use object.
    pub fn put(&mut self, id: ObjId, value: Put) -> Result<(), Error> {
        self.editable(id)?;
        let old = self.weight_of(id.num);
        let value = self.prepare(value, id.r#gen, old)?;
        self.store_value(id.num, value, old);
        Ok(())
    }

    /// Copy on write: the current value is copied, `f` edits it and it becomes the change; an error
    /// of `f` or of reading — no changes.
    pub fn edit(
        &mut self,
        id: ObjId,
        f: impl FnOnce(&mut Put) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.editable(id)?;
        let mut put = match self.changes.get(&id.num) {
            Some(Change::Value(value)) => put_of(&value.parsed, value.data.clone()),
            _ => {
                let parsed = self.get(id)?.ok_or_else(|| unsupported(not_live(id)))?;
                put_of(&parsed, None)
            }
        };
        let before = match &put {
            Put::Stream {
                dict,
                data: StreamData::Encoded(_),
            } => Some(codec_keys(dict)),
            _ => None,
        };
        f(&mut put)?;
        if let (
            Some(before),
            Put::Stream {
                dict,
                data: StreamData::Encoded(_),
            },
        ) = (&before, &put)
            && codec_keys(dict) != *before
        {
            return Err(malformed(
                "editing /Filter or /DecodeParms of an encoded stream: the data are encoded with the previous filters",
            ));
        }
        let old = self.weight_of(id.num);
        let value = self.prepare(put, id.r#gen, old)?;
        self.store_value(id.num, value, old);
        Ok(())
    }

    /// Free an in-use object: `get` gives `None`, the write gives `f` with generation + 1.
    pub fn free(&mut self, id: ObjId) -> Result<(), Error> {
        self.editable(id)?;
        let old = self.weight_of(id.num);
        self.touch(id.num);
        self.weight = self.weight.replaced(old, Weight::default());
        self.changes
            .insert(id.num, Change::Freed { r#gen: id.r#gen });
        self.live -= 1;
        Ok(())
    }

    /// A trailer key of the output; `None` removes it.
    pub fn set_trailer(&mut self, key: Name, value: Option<Object>) -> Result<(), Error> {
        let bytes = key.as_bytes();
        if WRITER_KEYS.contains(&bytes) {
            return Err(unsupported(format!(
                "trailer key /{} is written by the writer",
                crate::error::quote(bytes)
            )));
        }
        match (bytes, &value) {
            (b"Root", None) => return Err(unsupported("removing /Root is not allowed")),
            (b"Root", Some(Object::Ref(id))) if self.live_gen(id.num) == Some(id.r#gen) => {}
            (b"Root", Some(_)) => {
                return Err(malformed("/Root is not a reference to an in-use object"));
            }
            (b"Info", Some(object)) if !matches!(object, Object::Ref(_)) => {
                return Err(malformed("/Info is not a reference"));
            }
            _ => {}
        }
        check_name(bytes)?;
        if let Some(value) = &value {
            check_value(Checked::Object(value), &self.limits)?;
        }
        if let Some(journal) = &mut self.journal
            && journal.trailer.is_none()
        {
            journal.trailer = Some(self.trailer.clone());
        }
        match value {
            Some(value) => {
                self.trailer.insert(key, value);
            }
            None => {
                self.trailer.remove(bytes);
            }
        }
        Ok(())
    }

    /// The output version is not lower than `version`; it is never lowered.
    pub fn require_version(&mut self, version: Version) {
        self.required = Some(
            self.required
                .map_or(version, |current| current.max(version)),
        );
    }

    /// The number the next [`Store::add`] will get, generation 0: `next`, and at least one above
    /// every number the source refers to. Numbers are not reused; a transaction rollback returns
    /// the previous one.
    pub fn next_id(&self) -> ObjId {
        ObjId::new(self.next_number(), 0)
    }

    /// `next`, at least the floor of the source references.
    pub(crate) fn next_number(&self) -> u32 {
        self.next.max(self.scanned().floor)
    }

    /// The lowest number the source refers to that is beyond the reach of the scan and not below
    /// the `/Size` of the source: the streams a compact save numbers itself must not take it.
    ///
    pub(crate) fn referenced_above(&self) -> Option<u32> {
        self.scanned().above
    }

    fn scanned(&self) -> &FloorScan {
        self.floor
            .get_or_init(|| floor_scan(self, REACH.min(self.limits.entries)))
    }

    /// The facts of the source; `make` computes them the first time, from the source alone: edits
    /// may be open then and be taken back later.
    pub(crate) fn facts(&self, make: impl FnOnce() -> Facts) -> &Facts {
        self.facts.get_or_init(make)
    }

    /// The number of in-use objects: of the source and new ones, without freed ones and service
    /// streams; [`Store::add`] checks `limits.entries` against it.
    pub fn live(&self) -> usize {
        self.live
    }

    /// What the bodies and object stream members of the source file can hold of strings, names and
    /// keys: none of them is longer decoded than written (ISO 32000-2 §7.3.4, §7.3.5).
    fn text_base(&self) -> usize {
        self.file.as_ref().map_or(0, |file| {
            file.bytes().len().saturating_add(file.structural_used())
        })
    }

    /// The room that a target gives to the strings, names and keys of one copy of everything in this
    /// store ([`Store::add_text_room`]): what its file can hold and the text of its changes.
    pub fn text_room(&self) -> usize {
        self.text_base().saturating_add(self.weight.text)
    }

    /// Let the strings, names and keys of the changes take `room` bytes more: for a transfer, once
    /// for each source whose objects it copies ([`Store::text_room`] of the source). Without it they
    /// take up to `file_bytes` and what the store's own file can hold; more is `Limit`. The value of
    /// `file_bytes` in force rises by the same room, up to the one given. Rolled back with the
    /// transaction.
    pub fn add_text_room(&mut self, room: usize) {
        self.set_rooms(self.rooms.saturating_add(room));
    }

    /// The rooms and the value of `file_bytes` that follows them.
    fn set_rooms(&mut self, rooms: usize) {
        self.rooms = rooms;
        self.limits.file_bytes = self
            .opening_bytes
            .saturating_add(rooms)
            .min(self.given_bytes);
    }

    /// The length of the files that the objects of this store come from: its own and those of the
    /// sources that transfers copied from.
    #[doc(hidden)]
    pub fn source_bytes(&self) -> usize {
        let own = self.file.as_ref().map_or(0, |file| file.bytes().len());
        own.saturating_add(self.sources)
    }

    /// A transfer copies from a source of `bytes` bytes ([`Store::source_bytes`]). Rolled back with the
    /// transaction.
    #[doc(hidden)]
    pub fn add_source_bytes(&mut self, bytes: usize) {
        self.sources = self.sources.saturating_add(bytes);
    }

    /// Edits by number: values and freed ones (the update section of the product).
    pub fn changes(&self) -> &BTreeMap<u32, Change> {
        &self.changes
    }

    /// Changed, new and freed numbers in ascending order.
    pub fn changed(&self) -> impl Iterator<Item = ObjId> + '_ {
        self.changes.iter().map(|(&number, change)| match change {
            Change::Value(value) => ObjId::new(number, value.r#gen),
            Change::Freed { r#gen } => ObjId::new(number, *r#gen),
        })
    }

    /// Open a transaction; a nested one gives `Unsupported`.
    pub fn begin(&mut self) -> Result<Txn, Error> {
        if self.journal.is_some() {
            return Err(unsupported("nested transaction"));
        }
        let journal = self.start();
        let id = journal.id;
        self.journal = Some(journal);
        Ok(Txn { id })
    }

    /// Hold one journal over the transactions that follow: each of them commits or rolls back
    /// as usual, and [`Store::undo`] takes back all they committed. A hold inside another one
    /// is undone alone; released, it leaves what it holds to the outer one. `Unsupported`
    /// inside a transaction.
    pub fn hold(&mut self) -> Result<Txn, Error> {
        if self.journal.is_some() {
            return Err(unsupported("nested transaction"));
        }
        let journal = self.start();
        let id = journal.id;
        self.held.push(journal);
        Ok(Txn { id })
    }

    /// End the hold and keep what the transactions inside it committed; a hold still open inside
    /// it ends the same way.
    pub fn release(&mut self, held: Txn) {
        while self.held.iter().any(|journal| journal.id == held.id) {
            if let Some(inner) = self.held.pop() {
                self.pass_on(inner);
            }
        }
    }

    /// End the hold and take back all that was committed inside it, by a hold still open there
    /// too.
    pub fn undo(&mut self, held: Txn) {
        while self.held.iter().any(|journal| journal.id == held.id) {
            if let Some(journal) = self.held.pop() {
                self.restore(journal);
            }
        }
    }

    /// The values `journal` recorded go to the innermost hold, where the first value of a number
    /// wins: that of the earliest transaction.
    fn pass_on(&mut self, journal: Journal) {
        let Some(held) = self.held.last_mut() else {
            return;
        };
        for (number, before) in journal.numbers {
            held.numbers.entry(number).or_insert(before);
        }
        if held.trailer.is_none() {
            held.trailer = journal.trailer;
        }
    }

    /// An empty journal of the state now.
    fn start(&mut self) -> Journal {
        self.transactions += 1;
        Journal {
            id: self.transactions,
            numbers: BTreeMap::new(),
            trailer: None,
            next: self.next,
            required: self.required,
            version: self.version,
            cap: self.cap,
            live: self.live,
            weight: self.weight,
            rooms: self.rooms,
            sources: self.sources,
        }
    }

    pub fn touched(&self, txn: &Txn) -> Touched<'_> {
        Touched {
            store: self,
            journal: self.journal.as_ref().filter(|journal| journal.id == txn.id),
        }
    }

    pub fn commit(&mut self, txn: Txn) {
        if let Some(journal) = self.journal.take_if(|journal| journal.id == txn.id) {
            self.pass_on(journal);
        }
    }

    pub fn rollback(&mut self, txn: Txn) {
        let Some(journal) = self.journal.take_if(|journal| journal.id == txn.id) else {
            return;
        };
        self.restore(journal);
    }

    /// The state `journal` recorded.
    fn restore(&mut self, journal: Journal) {
        for (number, before) in journal.numbers.into_iter().rev() {
            match before {
                Some(change) => {
                    self.changes.insert(number, change);
                }
                None => {
                    self.changes.remove(&number);
                }
            }
        }
        if let Some(trailer) = journal.trailer {
            self.trailer = trailer;
        }
        self.next = journal.next;
        self.required = journal.required;
        self.version = journal.version;
        self.cap = journal.cap;
        self.live = journal.live;
        self.weight = journal.weight;
        self.set_rooms(journal.rooms);
        self.sources = journal.sources;
    }

    /// Write the document as a full save (R4) with an output check (R14); appending is done by the
    /// product (`pdfe-incremental`).
    pub fn save(&self, options: &SaveOptions) -> Result<Saved, Error> {
        crate::write::save(self, options, None)
    }

    /// [`Store::save`] with the output sent to `spools` as it is written, the same bytes: the
    /// memory of the save does not grow with the streams. `Saved::bytes` are what
    /// [`Spool::finish`](crate::Spool::finish) gave.
    pub fn save_to(&self, options: &SaveOptions, spools: &dyn Spools) -> Result<Saved, Error> {
        crate::write::save(self, options, Some(spools))
    }

    /// The save with `SaveOptions::linearized`: `pages`, or why the document cannot be linearized.
    /// `ifpdf_model::Document::save` calls it.
    #[doc(hidden)]
    pub fn save_linear(
        &self,
        options: &SaveOptions,
        pages: Result<&crate::Linear, String>,
        spools: Option<&dyn Spools>,
    ) -> Result<Saved, Error> {
        crate::write::save_linear(self, options, pages, spools)
    }

    /// The generation of an in-use number: edits first, then the source.
    pub fn live_gen(&self, number: u32) -> Option<u16> {
        match self.changes.get(&number) {
            Some(Change::Value(value)) => Some(value.r#gen),
            Some(Change::Freed { .. }) => None,
            None => match self.file.as_ref()?.index().entries.get(&number)? {
                Entry::Direct { r#gen, .. } => Some(*r#gen),
                Entry::Packed { .. } => Some(0),
                _ => None,
            },
        }
    }

    /// A number of the source with an in-use entry above `/Size` ([`File::above_size`]), a
    /// compressed object of an object stream numbered above `/Size` included: missing by
    /// ISO 32000-2 Table 15. An edited, freed or new number gives `false`.
    pub fn above_size(&self, number: u32) -> bool {
        !self.changes.contains_key(&number)
            && self
                .file
                .as_ref()
                .is_some_and(|file| file.above_size(number))
    }

    /// A service stream of the source.
    pub fn is_service(&self, number: u32) -> bool {
        self.services.contains(&number) && !self.changes.contains_key(&number)
    }

    /// The value of a number in the source.
    fn source_value(&self, number: u32) -> Result<Option<Arc<Parsed>>, Error> {
        let Some(file) = &self.file else {
            return Ok(None);
        };
        let r#gen = match file.index().entries.get(&number) {
            Some(Entry::Direct { r#gen, .. }) => *r#gen,
            Some(Entry::Packed { .. }) => 0,
            _ => return Ok(None),
        };
        file.get(ObjId::new(number, r#gen))
    }

    /// A number can be edited: in use, with this generation, not a service one.
    fn editable(&self, id: ObjId) -> Result<(), Error> {
        if self.is_service(id.num) {
            return Err(unsupported(format!(
                "object {} {} is a structural stream of the source (/ObjStm or xref stream)",
                id.num, id.r#gen
            )));
        }
        if self.live_gen(id.num) != Some(id.r#gen) {
            return Err(unsupported(not_live(id)));
        }
        Ok(())
    }

    /// The first touch of a number in the transaction.
    fn touch(&mut self, number: u32) {
        if let Some(journal) = &mut self.journal
            && !journal.numbers.contains_key(&number)
        {
            journal
                .numbers
                .insert(number, self.changes.get(&number).cloned());
        }
    }

    /// The weight of the change of a number.
    fn weight_of(&self, number: u32) -> Weight {
        self.changes
            .get(&number)
            .map_or(Weight::default(), Change::weight)
    }

    fn store_value(&mut self, number: u32, value: Value, old: Weight) {
        self.touch(number);
        self.weight = self.weight.replaced(old, value.weight);
        self.changes.insert(number, Change::Value(value));
    }

    /// Value check (R2, R13) and its in-memory form; `old` is the weight of the edit being
    /// replaced.
    fn prepare(&self, put: Put, r#gen: u16, old: Weight) -> Result<Value, Error> {
        let (body, data) = match put {
            Put::Object(object) => (Body::Object(object), None),
            Put::Stream { mut dict, data } => {
                if matches!(data, StreamData::Plain(_))
                    && (dict.contains_key(b"Filter") || dict.contains_key(b"DecodeParms"))
                {
                    return Err(malformed(
                        "decoded stream data with /Filter or /DecodeParms in the dictionary",
                    ));
                }
                let length =
                    i64::try_from(data.len()).map_err(|_| limit("stream data longer than i64"))?;
                dict.insert(Name::new("Length"), Object::Int(length));
                (
                    Body::Stream(Stream {
                        dict,
                        data: data.slice(),
                    }),
                    Some(data),
                )
            }
        };
        let (items, text) = check_value(checked(&body), &self.limits)?;
        let outside = match &data {
            Some(StreamData::Plain(bytes)) => bytes.len(),
            Some(StreamData::Encoded(slice)) => match &self.file {
                Some(file) if file.owns(slice) => 0,
                _ => slice.len(),
            },
            None => 0,
        };
        let weight = Weight {
            memory: items.saturating_mul(ITEM_BYTES).saturating_add(outside),
            text,
        };
        let sum = self.weight.replaced(old, weight);
        if sum.memory > self.limits.file_bytes {
            return Err(limit("edit memory exceeds the file size limit"));
        }
        // The value at opening: the one in force has the rooms already.
        let bound = self
            .opening_bytes
            .saturating_add(self.text_base())
            .saturating_add(self.rooms);
        if sum.text > bound {
            return Err(limit(format!(
                "strings and names of the changed objects take {} bytes, the limit is {bound}: \
                 the file size limit and the size of the sources",
                sum.text
            )));
        }
        Ok(Value {
            r#gen,
            parsed: Arc::new(Parsed {
                body,
                warnings: Vec::new(),
                items,
            }),
            data,
            weight,
        })
    }
}

/// The memory estimate of an item of a changed value (R13).
pub(crate) const ITEM_BYTES: usize = 64;

fn not_live(id: ObjId) -> String {
    format!(
        "number {} {} is not in use: use add for a new object",
        id.num, id.r#gen
    )
}

/// An edit from a value: a stream with a slice of its own data.
fn put_of(parsed: &Parsed, data: Option<StreamData>) -> Put {
    match &parsed.body {
        Body::Object(object) => Put::Object(object.clone()),
        Body::Stream(stream) => Put::Stream {
            dict: stream.dict.clone(),
            data: data.unwrap_or_else(|| StreamData::Encoded(stream.data.clone())),
        },
    }
}

/// The `/Filter` and `/DecodeParms` of a dictionary.
fn codec_keys(dict: &Dict) -> (Option<Object>, Option<Object>) {
    (
        dict.get(b"Filter").cloned(),
        dict.get(b"DecodeParms").cloned(),
    )
}

/// A name of an edit; the result is its length.
fn check_name(bytes: &[u8]) -> Result<usize, Error> {
    if bytes.contains(&0) {
        return Err(malformed("byte 0 in a PDF name"));
    }
    Ok(bytes.len())
}

/// A value or a stream dictionary for checking.
pub(crate) enum Checked<'a> {
    Object(&'a Object),
    Stream(&'a Dict),
}

pub(crate) fn checked(body: &Body) -> Checked<'_> {
    match body {
        Body::Object(object) => Checked::Object(object),
        Body::Stream(stream) => Checked::Stream(&stream.dict),
    }
}

/// How far above `next` a reference of the source moves the numbers of new objects. Not
/// `Limits::entries`: a stray reference far above `/Size` would move them in files that save
/// today.
const REACH: usize = 100_000;

/// What the references of the source tell about the numbers of new objects.
#[derive(Debug, Default)]
struct FloorScan {
    /// One plus the highest number referenced within the reach; no source — 0.
    floor: u32,
    /// The lowest number referenced beyond the reach: [`Store::add`] refuses on arriving at it.
    beyond: Option<u32>,
    /// The lowest of those that is not below the `/Size` of the source
    /// ([`Store::referenced_above`]).
    above: Option<u32>,
    /// The bytes the scan read (the test hook of its work).
    #[cfg_attr(not(test), allow(dead_code))]
    read: usize,
}

/// What a full save asks of the unedited source, the same at every save. The trailer is left out:
/// an edit changes it, so each save looks at its own.
#[derive(Debug, Default)]
pub(crate) struct Facts {
    /// A save that strips can go by these facts; the other fields count only then.
    pub(crate) plain: bool,
    /// The entries that are objects of the output of an unedited save.
    pub(crate) objects: usize,
    /// The containers of compressed objects.
    pub(crate) object_streams: usize,
    /// The xref stream sections.
    pub(crate) xref_streams: usize,
    /// The bodies outside the sections whose number is free or has no entry.
    pub(crate) not_live: usize,
    /// The numbers of the linearization dictionary, the hint streams and their `/Length`.
    pub(crate) candidates: BTreeSet<u32>,
    /// Those of them that a save drops, ascending.
    pub(crate) linearization: Vec<ObjId>,
}

/// The numbers the source refers to: in the trailer dictionary, in the value of every in-use
/// body, direct or packed (a stream's dictionary without its data), and in every orphan body.
/// Only `N G R` of integers counts; a body that fails to read is skipped (a dropped object
/// stream). A number above `next + reach` does not move the floor. Never fails.
///
/// The scan is linear in the input (principle 7: broken input gives no
/// hang). An orphan body is read only up to the next start the index knows (a body of any
/// revision, an xref section, another orphan), so the windows of orphans do not overlap. The
/// whole scan reads at most twice the file plus the bytes decompressed at open
/// ([`File::structural_used`]), which the bodies, members and orphans of a file whose parts do not
/// overlap stay within. When that budget runs out, the scan stops there: the floor is the highest
/// number found so far, and a reference in the part not read may take a number a new object gets.
fn floor_scan(store: &Store, reach: usize) -> FloorScan {
    let Some(file) = &store.file else {
        return FloorScan::default();
    };
    let cap = u64::from(store.next).saturating_add(reach as u64);
    let size = u64::from(file.index().size);
    let mut highest: Option<u64> = None;
    let (mut beyond, mut above) = (u64::MAX, u64::MAX);
    let mut note = |number: u64| {
        if number > cap {
            beyond = beyond.min(number);
            if number >= size {
                above = above.min(number);
            }
        } else if highest.is_none_or(|known| number > known) {
            highest = Some(number);
        }
    };
    let mut stack: Vec<&Object> = file.trailer().iter().map(|(_, value)| value).collect();
    while let Some(object) = stack.pop() {
        match object {
            Object::Ref(id) => note(u64::from(id.num)),
            Object::Array(items) => stack.extend(items.iter()),
            Object::Dict(dict) => stack.extend(dict.iter().map(|(_, value)| value)),
            _ => {}
        }
    }
    let budget = file
        .bytes()
        .len()
        .saturating_mul(2)
        .saturating_add(file.structural_used());
    let mut left = budget;
    let index = file.index();
    'scan: {
        for (&number, entry) in &index.entries {
            let id = match entry {
                Entry::Direct { r#gen, .. } => ObjId::new(number, *r#gen),
                Entry::Packed { .. } => ObjId::new(number, 0),
                // In use when `xref_zero` found its body; else `raw_value` fails and it is skipped.
                Entry::ZeroOffset { r#gen } => ObjId::new(number, *r#gen),
                _ => continue,
            };
            if let Ok(Some(bytes)) = file.raw_value(id)
                && !references(&bytes, 0, false, &mut note, &mut left)
            {
                break 'scan;
            }
        }
        if index.orphans.is_empty() {
            break 'scan;
        }
        // An orphan body is not an object (`pdf.gap`); the file keeps its offset. A stale body
        // whose number has a live entry is not scanned.
        let mut orphans: Vec<usize> = index
            .orphans
            .iter()
            .filter(|orphan| {
                !matches!(
                    index.entries.get(&orphan.num),
                    Some(Entry::Direct { .. } | Entry::Packed { .. })
                )
            })
            .filter_map(|orphan| file.orphan_offset(orphan.num))
            .collect();
        orphans.sort_unstable();
        orphans.dedup();
        let direct = |entry: &Entry| match entry {
            Entry::Direct { span, .. } => Some(span.start),
            _ => None,
        };
        let mut starts: Vec<usize> = index
            .entries
            .values()
            .chain(
                index
                    .revisions
                    .iter()
                    .flat_map(|revision| revision.entries.values()),
            )
            .filter_map(direct)
            .chain(index.revisions.iter().map(|revision| revision.offset))
            .chain(orphans.iter().copied())
            .collect();
        starts.sort_unstable();
        starts.dedup();
        let source: &[u8] = file.bytes();
        for offset in orphans {
            let end = starts
                .get(starts.partition_point(|&start| start <= offset))
                .map_or(source.len(), |&next| next.min(source.len()));
            let window = source.get(..end).unwrap_or(source);
            if !references(window, offset, true, &mut note, &mut left) {
                break 'scan;
            }
        }
    }
    let floor = highest.map_or(0, |number| {
        u32::try_from(number.saturating_add(1)).unwrap_or(u32::MAX)
    });
    FloorScan {
        floor,
        // A number outside `u32` is given to no object.
        beyond: u32::try_from(beyond).ok(),
        above: u32::try_from(above).ok(),
        read: budget - left,
    }
}

/// Each `N G R` of unsigned integers in `source` from `start`, to its end; `body` — an indirect
/// object `N G obj`: to its `endobj`, `stream` or the next `obj`. A lexer error ends the scan.
/// It reads at most `left` bytes and takes from it the bytes to the token that ended the body, or
/// the whole rest of `source` otherwise (the end or an error). `false`: the budget ran out before
/// the scan was done.
fn references(
    source: &[u8],
    start: usize,
    body: bool,
    note: &mut impl FnMut(u64),
    left: &mut usize,
) -> bool {
    let whole = source.len();
    let end = whole.min(start.saturating_add(*left));
    // The window cut by the budget: a token cannot run past it.
    let source = source.get(..end).unwrap_or_default();
    let mut read = end.saturating_sub(start);
    let mut done = end == whole;
    let mut lexer = Lexer::new(source, start);
    let mut last: [Option<Token>; 2] = [None, None];
    let mut heads = 0;
    while let Ok(Some(token)) = lexer.next() {
        if body
            && (token.is_word(source, b"endobj")
                || token.is_word(source, b"stream")
                || (token.is_word(source, b"obj") && {
                    heads += 1;
                    heads > 1
                }))
        {
            read = lexer.position().saturating_sub(start).min(read);
            done = true;
            break;
        }
        if token.is_word(source, b"R")
            && let [Some(number), Some(generation)] = &last
            && number.is_unsigned(source)
            && generation.is_unsigned(source)
        {
            let digits = number.bytes(source);
            let value = digits.iter().try_fold(0u64, |value, digit| {
                value
                    .checked_mul(10)
                    .and_then(|value| value.checked_add(u64::from(digit - b'0')))
            });
            note(value.unwrap_or(u64::MAX));
        }
        last = [last[1].take(), Some(token)];
    }
    *left = left.saturating_sub(read);
    done
}

/// Read limits for an edit value (R2): nesting ≤ `depth`, array items and dictionary pairs ≤
/// `items`, total ≤ `value_items`; a name without the byte 0; a finite number. The result is the
/// array items and dictionary pairs of the value, at least 1, and its text: the bytes of its
/// strings, names and dictionary keys. A walk without recursion.
pub(crate) fn check_value(value: Checked<'_>, limits: &Limits) -> Result<(usize, usize), Error> {
    let mut total = 0usize;
    let mut text = 0usize;
    // A value and the depth of its container: the top array or dictionary has depth 0.
    let mut stack: Vec<(&Object, usize)> = Vec::new();
    let container = |count: usize, depth: usize, total: &mut usize| -> Result<(), Error> {
        if depth >= limits.depth {
            return Err(limit("PDF value is nested too deeply"));
        }
        if count > limits.items {
            return Err(limit("too many elements in a PDF array or dictionary"));
        }
        *total = total.saturating_add(count);
        if *total > limits.value_items {
            return Err(limit("too many elements in a PDF value"));
        }
        Ok(())
    };
    match value {
        Checked::Object(object) => stack.push((object, 0)),
        Checked::Stream(dict) => {
            container(dict.len(), 0, &mut total)?;
            for (key, item) in dict.iter() {
                text = text.saturating_add(check_name(key.as_bytes())?);
                stack.push((item, 1));
            }
        }
    }
    while let Some((object, depth)) = stack.pop() {
        match object {
            Object::Array(items) => {
                container(items.len(), depth, &mut total)?;
                stack.extend(items.iter().map(|item| (item, depth + 1)));
            }
            Object::Dict(dict) => {
                container(dict.len(), depth, &mut total)?;
                for (key, item) in dict.iter() {
                    text = text.saturating_add(check_name(key.as_bytes())?);
                    stack.push((item, depth + 1));
                }
            }
            Object::Name(name) => text = text.saturating_add(check_name(name.as_bytes())?),
            Object::Str(bytes) => text = text.saturating_add(bytes.len()),
            Object::Real(real) if !real.value().is_finite() => {
                return Err(malformed("real number is not finite"));
            }
            _ => {}
        }
    }
    Ok((total.max(1), text))
}

#[cfg(test)]
mod tests;
