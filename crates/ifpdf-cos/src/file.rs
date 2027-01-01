//! An opened file: header, tail, chain of xref sections, revision index, bodies and gaps (§7.5).
//! One path for all files, without a rebuild.
//!
//! [`File::open`] checks the bounds and the structure; the values of objects are parsed by
//! [`File::get`]. The open warnings do not depend on what was read afterwards.
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::btree_map::Entry as Slot;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use compact::{FoundBodies, History, Line, Places};
use ifpdf_host::{AccessError, Permit, open_permitted, open_regular};

use crate::bytes::Bytes;
use crate::error::{
    Error, ErrorKind, Limits, STRUCTURAL_BASE, Warning, limit, malformed, quote, quote_path,
    unsupported,
};
use crate::filter::{self, Filter, Params, Predictor, PredictorKind, Work};
use crate::indirect::{self, Closing, Fix, Head, HeadKind, Length, Reach, Word};
use crate::ledger::{self, Ledger};
use crate::lexer::{Lexer, boundary, whitespace};
use crate::object::{Body, Dict, Name, ObjId, Object, Parsed, Stream, Version};
use crate::objstm::{self, Container};
use crate::repair::{Repair, RepairKind, hint, is_repair_code};
use crate::scan;
use crate::xref::{
    self, Raw, direct_name, keyword_at, optional_int, required_int, root_of, skip_whitespace,
    structural_limit,
};

/// An entry of the merged index or of a section.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Entry {
    /// The body in the file: from the first digit of N to the end of `endobj`.
    Direct {
        r#gen: u16,
        span: Range<usize>,
    },
    /// A compressed object of `/ObjStm` number `stream`, at index `index`.
    Packed {
        stream: u32,
        index: u32,
    },
    Free {
        r#gen: u16,
    },
    /// An entry of a stream section about itself or pointing to the start of another section: it
    /// closes the number.
    Service {
        r#gen: u16,
    },
    /// The entry `n` with offset 0 (`pdf.xref_zero`): not in use.
    ZeroOffset {
        r#gen: u16,
    },
}

/// Kind of section.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SectionKind {
    Table,
    Stream(ObjId),
    /// A table with an `/XRefStm` stream at `offset`.
    Hybrid {
        stream: ObjId,
        offset: usize,
    },
    /// A table rebuilt by scanning the file (kind `xref`): the section is not in the file,
    /// `Revision::offset` is 0.
    Rebuilt,
}

/// A section of the chain and its own entries.
#[derive(Clone, Debug, PartialEq)]
pub struct Revision {
    pub offset: usize,
    pub kind: SectionKind,
    /// The trailer of a table or the dictionary of a stream section.
    pub trailer: Dict,
    pub entries: BTreeMap<u32, Entry>,
}

/// The revision index: merged entries without selection by reachability.
#[derive(Clone, Debug, PartialEq)]
pub struct Index {
    /// `/Size` of the newest section; with kind `size` — the number equal to `/Size`, + 1.
    pub size: u32,
    pub entries: BTreeMap<u32, Entry>,
    /// From the new section to the old one.
    pub revisions: Vec<Revision>,
    /// Bodies outside sections (`pdf.gap`).
    pub orphans: BTreeSet<ObjId>,
}

impl Index {
    /// Whether the number has an in-use entry above `/Size`: missing by ISO 32000-2 Table 15
    /// (`pdf.size`), so it is not in `entries`, while the newest section that lists it holds a body
    /// or a compressed object. A compressed object of an object stream numbered above `/Size` is
    /// such an entry whatever its own number: the stream is ignored and missing, so the object
    /// cannot be read. A number with no entry, or with a free one, gives `false`; after a rebuild
    /// `/Size` cuts nothing, so the answer is `false` for every number.
    pub fn above_size(&self, number: u32) -> bool {
        !self.entries.contains_key(&number)
            && self
                .revisions
                .iter()
                .find_map(|revision| revision.entries.get(&number))
                .is_some_and(|entry| matches!(entry, Entry::Direct { .. } | Entry::Packed { .. }))
    }
}

/// The result of [`File::decode`].
#[derive(Clone, Debug, PartialEq)]
pub struct Decoded {
    pub warnings: Vec<Warning>,
    /// The image filter at which decompression stopped.
    pub image: Option<ImageFilter>,
    /// The bytes read from the external file of a stream with `/F` (ISO 32000-2, 7.3.8.2), 0 for
    /// an internal stream. They count against the call's budget beside the decoded bytes: the
    /// caller charges both.
    pub external: usize,
}

/// The parsed `/Filter` chain of a stream.
struct Chain {
    filters: Vec<Filter>,
    params: Vec<Params>,
    /// Predictor of the last link in the chain.
    predictor: Option<Predictor>,
    real_predictor: bool,
    image: Option<ImageFilter>,
    /// The readings of the chain itself: `pdf.by_standard` for a `/Crypt /Identity` dropped,
    /// `pdf.gs_reading` for extra null `/DecodeParms` items.
    warnings: Vec<Warning>,
}

/// The image filter at the end of the chain and its `/DecodeParms`.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageFilter {
    pub name: Name,
    pub params: Option<Dict>,
}

/// A live direct body: the boundary and the stream frame.
#[derive(Clone, Debug)]
struct Located {
    head: Head,
    data: Option<Range<usize>>,
}

/// From how many items on an object is heavy ([`File::heavy`]).
const HEAVY: usize = 1024;

/// Cache of [`File::get`] with the shared limit `Limits::cache_items`: an entry weighs as many
/// items as the value has (at least 1), the oldest are evicted over the limit.
#[derive(Debug, Default)]
struct Cache {
    values: BTreeMap<ObjId, (Result<Arc<Parsed>, Error>, usize)>,
    /// Insertion order.
    order: VecDeque<ObjId>,
    items: usize,
    /// The heavy objects read so far, held in `values` or not. An entry costs the file more than
    /// [`HEAVY`] items.
    heavy: BTreeSet<ObjId>,
}

impl Cache {
    fn get(&self, id: ObjId) -> Option<Result<Arc<Parsed>, Error>> {
        self.values.get(&id).map(|(result, _)| result.clone())
    }

    /// Remember the result of `get`. A repeat of the same number (two streams at once) does not
    /// change the count; a value heavier than the limit is not cached.
    fn insert(&mut self, id: ObjId, result: Result<Arc<Parsed>, Error>, weight: usize, cap: usize) {
        let weight = weight.max(1);
        if weight > HEAVY && result.is_ok() {
            self.heavy.insert(id);
        }
        if weight > cap || self.values.contains_key(&id) {
            return;
        }
        while self.items + weight > cap {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some((_, freed)) = self.values.remove(&oldest) {
                self.items -= freed;
            }
        }
        self.values.insert(id, (result, weight));
        self.order.push_back(id);
        self.items += weight;
    }
}

/// A body at offset 0 found by scanning (R3a): the body, its end, the header and frame warnings
/// with `pdf.repair_xref_zero` last, and the body repair.
#[derive(Clone, Debug)]
struct Zero {
    located: Located,
    end: usize,
    warnings: Vec<Warning>,
    fix: Option<BodyFix>,
}

/// Why the body at offset 0 was not taken (R3a): the result of the search, as a value, not text.
#[derive(Clone, Debug)]
enum Miss {
    /// By scanning there is no body of the number with this generation.
    Absent(Error),
    /// The bodies of the number differ, and the set has no `duplicate` kind.
    Duplicate(Error),
    /// Another error: scan, header, frame.
    Failed(Error),
}

impl Miss {
    fn error(self) -> Error {
        match self {
            Self::Absent(error) | Self::Duplicate(error) | Self::Failed(error) => error,
        }
    }
}

/// Body repair (R5, 'body with body repair'): on open or on reading the R3a body, the kind
/// `length`, `truncated`, `endobj`, `stream_keyword` or `generation` fired.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct BodyFix {
    /// `length` or `truncated` fired: the stream frame is not by `/Length`.
    pub(crate) frame: bool,
}

/// Kinds of body repair (R5).
const BODY_KINDS: [RepairKind; 5] = [
    RepairKind::Length,
    RepairKind::Truncated,
    RepairKind::Endobj,
    RepairKind::StreamKeyword,
    RepairKind::Generation,
];

/// Count the warning kind in the body repair: the code is compared with the code of the kind, not
/// the text.
fn fold_fix(fix: &mut Option<BodyFix>, code: &str) {
    if BODY_KINDS.iter().any(|kind| kind.code() == code) {
        let frame = code == RepairKind::Length.code() || code == RepairKind::Truncated.code();
        fix.get_or_insert_with(BodyFix::default).frame |= frame;
    }
}

/// The body warning lies within the bounds of the body `span`: the kind `generation` at the start
/// of the body (the header), the others after the start, not past the end (`endobj` — at the end).
/// So an adjacent dead body of the same number (`>>5 0 obj`, `endobj5 0 obj`) does not belong to
/// the live one.
fn in_body(span: &Range<usize>, warning: &Warning) -> bool {
    let Some(at) = warning.offset else {
        return false;
    };
    if warning.code == RepairKind::Generation.code() {
        at == span.start
    } else {
        span.start < at && at <= span.end
    }
}

/// Result of the search for the body at offset 0 for an entry (R3a).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ZeroFound {
    Found,
    /// Not found or the `duplicate` kind is needed: the number stays a defect.
    Missing,
}

/// Results of reading after open: each is counted once — per file (scan) or per number (body at
/// offset 0, indirect `/Length`), successful or with an error. So one target read from many places
/// is parsed once (principle 7).
#[derive(Debug, Default)]
struct Lazy {
    /// Lexical scan for the point repair of offset 0 (R3a).
    scanned: std::sync::OnceLock<Result<Bodies, Error>>,
    /// All the bodies at offset 0, framed at the first read of any ([`File::zero_frames`]).
    frames: std::sync::OnceLock<BTreeMap<ObjId, Result<Zero, Miss>>>,
    /// The bodies at offset 0 read by this time, for [`File::repair_warnings`]; one that is only
    /// framed is not among them.
    zeros: Mutex<BTreeSet<ObjId>>,
    /// Body repair of the live direct bodies by the open warnings (R5).
    fixes: std::sync::OnceLock<BTreeMap<u32, BodyFix>>,
    /// The integer of an indirect `/Length` by target; the error is without the place of the owner.
    lengths: Mutex<BTreeMap<ObjId, Result<usize, Error>>>,
    /// The repair warnings of bodies read by [`File::get`] (`pdf.repair_number`).
    read: Mutex<BTreeMap<ObjId, Vec<Warning>>>,
    /// `pdf.repair_adler32` of stream data decoded after open ([`File::decode`], `Store::decode`),
    /// one per object that owns the data. A log of its own: a cache reread of a body inserts its
    /// `read` entry again.
    adler32: Mutex<BTreeMap<ObjId, Warning>>,
    /// [`File::external_reads`].
    external_reads: AtomicU64,
    /// The compressed objects kept above `/Size` by their object stream number, a field of up to
    /// 8 bytes: set at open, not lazily. After a rebuild, where `/Size` cuts nothing, only the
    /// `Raw::Beyond` entries of the sections kept before a broken `/Prev`.
    ///
    far: BTreeMap<u32, u64>,
}

/// Body headers by scan and by number — the last body and whether the bodies of the number differ.
#[derive(Debug)]
struct Bodies {
    headers: Vec<scan::Header>,
    last: BTreeMap<u32, (usize, bool)>,
    /// Positions of `endstream` and `endobj`: the stream boundary of the body at offset 0 (R4).
    keywords: scan::Keywords,
}

impl Bodies {
    /// Linear: each body is compared only with the last body of its number, and the bodies do not
    /// overlap.
    fn new(bytes: &[u8], scanned: scan::Scan) -> Self {
        let (headers, keywords) = (scanned.headers, scanned.keywords);
        let mut last = BTreeMap::new();
        for (i, head) in headers.iter().enumerate() {
            last.insert(head.id.num, (i, false));
        }
        for (i, head) in headers.iter().enumerate() {
            if let Some((winner, differ)) = last.get_mut(&head.id.num)
                && !*differ
                && *winner != i
            {
                *differ = bytes.get(span(&headers, bytes.len(), i))
                    != bytes.get(span(&headers, bytes.len(), *winner));
            }
        }
        Self {
            headers,
            last,
            keywords,
        }
    }
}

/// The body of the `i`-th header: up to the end of `endobj` or up to the next header (the end of
/// the file).
fn span(headers: &[scan::Header], len: usize, i: usize) -> Range<usize> {
    let bound = headers.get(i + 1).map_or(len, |next| next.start);
    headers
        .get(i)
        .map_or(0..0, |head| head.start..head.end.unwrap_or(bound))
}

/// Exactly one token `source[from..to]` is an integer; otherwise `None` after at most two tokens:
/// the container is not parsed (principle 7). The second is the token count.
fn sole_integer(source: &[u8], from: usize, to: usize) -> (Option<i64>, usize) {
    let Some(source) = source.get(..to) else {
        return (None, 0);
    };
    let mut lexer = Lexer::new(source, from);
    let first = match lexer.next() {
        Ok(Some(token)) if token.is_integer(source) => token,
        _ => return (None, 1),
    };
    if !matches!(lexer.next(), Ok(None)) {
        return (None, 2);
    }
    (crate::lexer::integer(first.bytes(source)).ok(), 2)
}

/// An open PDF.
#[derive(Debug)]
pub struct File {
    /// The PDF bytes: with `%PDF-` at byte 0 if offsets count from `%` (T7), otherwise the whole
    /// input.
    bytes: Bytes,
    /// The input as given, with the bytes before `%PDF-`: `bytes` is its tail.
    input: Bytes,
    header: Version,
    index: Index,
    root: ObjId,
    /// `file_bytes` is the value in force for this file ([`Limits::file_bytes`]).
    limits: Limits,
    given_bytes: usize,
    /// The set of repair kinds the file is opened with.
    repair: Repair,
    warnings: Vec<Warning>,
    structural_used: usize,
    #[cfg(any(test, feature = "testing"))]
    index_charged: usize,
    /// Direct bodies in use.
    located: Places,
    /// `/ObjStm` in use by number.
    containers: BTreeMap<u32, Arc<Container>>,
    /// The start of stream data → its object: the place of `decode` errors.
    owners: BTreeMap<usize, ObjId>,
    /// Offsets of bodies outside sections.
    orphan_offsets: BTreeMap<u32, usize>,
    /// The indirect `/Length` object → direct streams in use whose frame takes it.
    length_holders: BTreeMap<ObjId, Vec<ObjId>>,
    /// Unreadable bodies of the rebuild: the number is in the index, reading gives this error (R3).
    unreadable: BTreeMap<u32, Error>,
    /// Read results counted once per file or per number (principle 7).
    lazy: Lazy,
    cache: Mutex<Cache>,
    /// Where external stream files are read from: [`ExternalFiles::Off`], the default,
    /// reads none.
    external_files: ExternalFiles,
    /// External files that streams copied from other documents name ([`File::foreign_externals`]):
    /// the setting of each document and the names.
    foreign: Vec<(ExternalFiles, BTreeSet<Vec<u8>>)>,
    /// The count of [`File::get`] parses for work tests.
    #[cfg(any(test, feature = "testing"))]
    parses: Parses,
}

/// Parses of [`File::get`]: passes of the parse branch (successful and with a parse error) and the
/// sum of `Parsed::items` of the successful ones. A cache hit and early exits are not counted.
#[cfg(any(test, feature = "testing"))]
#[derive(Debug, Default)]
struct Parses {
    count: std::sync::atomic::AtomicUsize,
    items: std::sync::atomic::AtomicUsize,
    /// Resolutions of an indirect `/Length` on reading and the tokens they read.
    lengths: std::sync::atomic::AtomicUsize,
    length_tokens: std::sync::atomic::AtomicUsize,
}

impl File {
    /// Open by the standard, without repair: `open_with(…, Repair::off())`.
    pub fn open(bytes: Bytes, limits: &Limits) -> Result<File, Error> {
        Self::open_with(bytes, limits, Repair::off())
    }

    /// Open with a set of repair kinds.
    pub fn open_with(bytes: Bytes, limits: &Limits, repair: Repair) -> Result<File, Error> {
        if bytes.len() > limits.file_bytes {
            return Err(limit("file size limit exceeded"));
        }
        let pct = signature(&bytes, limits.header_window)?;
        let ledger = Ledger::new(limits, bytes.len());
        let attempt = |base: Base| {
            let before = ledger.used();
            Opener::new(bytes.clone(), limits, repair, base, &ledger)
                .and_then(Opener::run)
                .inspect_err(|failure| {
                    let kept = failure.kept.as_ref().map_or(0, |kept| kept.charge());
                    ledger.back_to(before + kept);
                })
        };
        let failure = if pct == 0 {
            match attempt(Base::Start) {
                Ok(file) => return Ok(file),
                Err(failure) => failure,
            }
        } else {
            // T7: first offsets from `%` (§7.5.2); if unreadable — a fallback base from byte 0
            // (case 2, `pdf.offset_base`).
            match attempt(Base::Percent(pct)) {
                Ok(file) => return Ok(file),
                Err(first) if first.error.kind() == ErrorKind::Malformed => {
                    match attempt(Base::Zero(pct)) {
                        Ok(file) => return Ok(file),
                        Err(second) => {
                            // Only what the first attempt kept goes on.
                            let kept = second.kept.as_ref().map_or(0, |kept| kept.charge());
                            ledger.back_to(ledger.used() - kept);
                            first
                        }
                    }
                }
                Err(first) => first,
            }
        };
        // R3, T7: the chain is unreadable from `%` and from byte 0 — with the kind `xref` a rebuild
        // by scanning, without it the former error.
        match failure.cause {
            Some(cause) if repair.contains(RepairKind::Xref) => {
                rebuild::rebuild(bytes, limits, repair, pct, cause, failure.kept, &ledger)
            }
            _ => Err(failure.error),
        }
    }

    /// The set of repair kinds the file is opened with.
    pub fn repair(&self) -> Repair {
        self.repair
    }

    /// Whether the open warnings include a repair (`pdf.repair_*`). Point repairs while reading
    /// (`xref_zero`) are in `Parsed::warnings` and are not included here.
    pub fn repaired(&self) -> bool {
        self.warnings
            .iter()
            .any(|warning| is_repair_code(warning.code))
    }

    /// The bytes a PDF is read from: xref offsets count from their start.
    pub fn bytes(&self) -> &Bytes {
        &self.bytes
    }

    /// The input as given: `bytes()` is its tail without the bytes before `%PDF-`, if offsets are
    /// read from `%` (§7.5.2), otherwise the same.
    pub fn input(&self) -> &Bytes {
        &self.input
    }

    pub fn header(&self) -> Version {
        self.header
    }

    /// The limits the file is opened with, `file_bytes` as in force for this file
    /// ([`Limits::file_bytes`]).
    pub(crate) fn limits(&self) -> &Limits {
        &self.limits
    }

    /// [`Limits::file_bytes`] as given on opening.
    pub(crate) fn given_bytes(&self) -> usize {
        self.given_bytes
    }

    pub fn index(&self) -> &Index {
        &self.index
    }

    /// Whether the number has an in-use entry above `/Size` ([`Index::above_size`]), a compressed
    /// object of an object stream numbered above `/Size` included: the object is missing by
    /// ISO 32000-2 Table 15 and is not read, where Ghostscript reads it.
    pub fn above_size(&self, number: u32) -> bool {
        self.index.above_size(number)
    }

    /// The object stream number of a compressed object kept above `/Size` because its stream is
    /// numbered above it ([`File::above_size`]); `None` for any other number. A `u64`: an xref
    /// stream field may exceed a `u32`.
    pub fn above_size_stream(&self, number: u32) -> Option<u64> {
        self.lazy.far.get(&number).copied()
    }

    /// The trailer of the newest section; for a hybrid, the trailer of the table.
    pub fn trailer(&self) -> &Dict {
        static EMPTY: std::sync::OnceLock<Dict> = std::sync::OnceLock::new();
        self.index
            .revisions
            .first()
            .map(|revision| &revision.trailer)
            .unwrap_or_else(|| EMPTY.get_or_init(Dict::default))
    }

    pub fn root(&self) -> ObjId {
        self.root
    }

    /// Warnings of opening.
    pub fn warnings(&self) -> &[Warning] {
        &self.warnings
    }

    /// Repair warnings `pdf.repair_*`: first those of opening, then those of bodies with offset 0
    /// (R3a) read by this time, by ascending number, then the other repair warnings of bodies read
    /// by this time (`pdf.repair_number`), by ascending number, then `pdf.repair_adler32` of the
    /// stream data decoded by this time, one per object, by ascending number.
    ///
    pub fn repair_warnings(&self) -> Vec<Warning> {
        let repair = |warning: &&Warning| is_repair_code(warning.code);
        let mut warnings: Vec<Warning> = self.warnings.iter().filter(repair).cloned().collect();
        let zeros = self
            .lazy
            .zeros
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let frames = self.lazy.frames.get();
        for zero in (zeros.iter()).filter_map(|id| frames?.get(id)?.as_ref().ok()) {
            warnings.extend(zero.warnings.iter().filter(repair).cloned());
        }
        drop(zeros);
        let read = self
            .lazy
            .read
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        warnings.extend(read.values().flatten().cloned());
        drop(read);
        let adler32 = self
            .lazy
            .adler32
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        warnings.extend(adler32.values().cloned());
        warnings
    }

    /// Record `pdf.repair_adler32` of a decode of data that `object` owns, once per object.
    pub(crate) fn record_adler32(&self, object: Option<ObjId>, warnings: &[Warning]) {
        let code = RepairKind::Adler32.code();
        let (Some(object), Some(warning)) =
            (object, warnings.iter().find(|warning| warning.code == code))
        else {
            return;
        };
        self.lazy
            .adler32
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .entry(object)
            .or_insert_with(|| warning.clone());
    }

    /// Whether [`File::repair_warnings`] holds `pdf.repair_adler32` for the object whose data
    /// `stream` is: a decode repaired its checksum by this time.
    #[doc(hidden)]
    pub fn repaired_checksum(&self, stream: &Stream) -> bool {
        self.owner(&stream.data).is_some_and(|object| {
            (self.lazy.adler32.lock())
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .contains_key(&object)
        })
    }

    /// The highest sum of the reckoned index memory during the open.
    #[cfg(any(test, feature = "testing"))]
    pub fn index_charged(&self) -> usize {
        self.index_charged
    }

    /// How much was taken from the structural decompression budget.
    pub fn structural_used(&self) -> usize {
        self.structural_used
    }

    /// The value of an in-use entry with this generation; `None` — the object is absent (§7.3.10).
    /// The value is parsed within the limit `Limits::value_items`.
    pub fn get(&self, id: ObjId) -> Result<Option<Arc<Parsed>>, Error> {
        if let Some(result) = self.cached(id) {
            return result.map(Some);
        }
        self.readable(id)?;
        let mut items_left = self.limits.value_items;
        let result = match self.index.entries.get(&id.num) {
            Some(Entry::Direct { r#gen, .. }) if *r#gen == id.r#gen => {
                let located = self
                    .located
                    .get(id.num)
                    .ok_or_else(|| malformed("no verified object body").at(Some(id), 0))?;
                indirect::parse_counted(
                    &self.bytes,
                    &located.head,
                    located.data.clone(),
                    &self.limits,
                    &mut items_left,
                    self.repair.contains(RepairKind::Number),
                )
            }
            Some(Entry::Direct { .. }) if self.other_gen(id) => {
                let located = self
                    .located
                    .get(id.num)
                    .ok_or_else(|| malformed("no verified object body").at(Some(id), 0))?;
                indirect::parse_counted(
                    &self.bytes,
                    &located.head,
                    located.data.clone(),
                    &self.limits,
                    &mut items_left,
                    self.repair.contains(RepairKind::Number),
                )
            }
            Some(Entry::Packed { stream, index }) if id.r#gen == 0 => {
                let container = self.containers.get(stream).ok_or_else(|| {
                    malformed("no /ObjStm for the compressed object").at(Some(id), 0)
                })?;
                if let Some(refusal) = container.refused(id, *index) {
                    return Err(refusal);
                }
                if container.gone(*index) {
                    return Ok(None);
                }
                container.parse(
                    id,
                    *index,
                    &self.limits,
                    &mut items_left,
                    self.repair.contains(RepairKind::Number),
                )
            }
            Some(Entry::ZeroOffset { r#gen })
                if *r#gen == id.r#gen && self.repair.contains(RepairKind::XrefZero) =>
            {
                self.zero(id).map_err(Miss::error).and_then(|zero| {
                    let mut parsed = indirect::parse_counted(
                        &self.bytes,
                        &zero.located.head,
                        zero.located.data,
                        &self.limits,
                        &mut items_left,
                        self.repair.contains(RepairKind::Number),
                    )?;
                    parsed.warnings.extend(zero.warnings);
                    Ok(parsed)
                })
            }
            Some(Entry::ZeroOffset { .. }) => {
                return Err(malformed("xref entry with offset 0").at(Some(id), 0));
            }
            // A free entry or none: the object is null, also where a body of the number lies
            // outside the sections (ISO 32000-2, 7.3.10, 7.5.4).
            Some(Entry::Direct { .. } | Entry::Packed { .. } | Entry::Free { .. }) | None => {
                return Ok(None);
            }
            Some(Entry::Service { .. }) => match self.orphan_offsets.get(&id.num) {
                Some(offset) => {
                    return Err(
                        malformed("object body outside the xref tables").at(Some(id), *offset)
                    );
                }
                None => return Ok(None),
            },
        };
        // An error and a value without items weigh 1.
        let weight = match &result {
            Ok(_) => (self.limits.value_items - items_left).max(1),
            Err(_) => 1,
        };
        #[cfg(any(test, feature = "testing"))]
        {
            use std::sync::atomic::Ordering::Relaxed;
            self.parses.count.fetch_add(1, Relaxed);
            if result.is_ok() {
                self.parses.items.fetch_add(weight, Relaxed);
            }
        }
        let result = result.map(|mut parsed| {
            parsed.items = weight;
            Arc::new(parsed)
        });
        if let Ok(parsed) = &result {
            let number = RepairKind::Number.code();
            let repairs: Vec<Warning> = parsed
                .warnings
                .iter()
                .filter(|warning| warning.code == number)
                .cloned()
                .collect();
            if !repairs.is_empty() {
                self.lazy
                    .read
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .insert(id, repairs);
            }
        }
        if let Ok(mut cache) = self.cache.lock() {
            cache.insert(id, result.clone(), weight, self.limits.cache_items);
        }
        result.map(Some)
    }

    /// The reference the compressed object `id` holds when its value is a single reference: the
    /// object [`File::get`] refuses with the error [`Error::is_single_reference`] names. `None`
    /// for any other object.
    pub(crate) fn single_reference(&self, id: ObjId) -> Option<ObjId> {
        let Some(Entry::Packed { stream, index }) = self.index.entries.get(&id.num) else {
            return None;
        };
        if id.r#gen != 0 {
            return None;
        }
        let container = self.containers.get(stream)?;
        if container.gone(*index) || container.refused(id, *index).is_some() {
            return None;
        }
        container.single_reference(id, *index, &self.limits)
    }

    /// A point repair of offset 0 (R3a, kind `xref_zero`): the body of the number by lexical scan
    /// (once per file), the last one; if the bodies differ, kind `duplicate` is needed. The body,
    /// its end and the warning `pdf.repair_xref_zero`.
    fn zero(&self, id: ObjId) -> Result<Zero, Miss> {
        let frames = self.lazy.frames.get_or_init(|| self.zero_frames());
        let Some(result) = frames.get(&id) else {
            // The scan failed or found no such body: `zero_head` says which.
            self.zero_head(id)?;
            return Err(Miss::Absent(
                malformed("the xref entry of the object is not at offset 0").at(Some(id), 0),
            ));
        };
        let zero = result.clone()?;
        self.lazy
            .zeros
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(id);
        Ok(zero)
    }

    /// The bodies of all the entries with offset 0, by ascending offset from one room: what a body
    /// gives does not depend on the order of the reads. The numbers come from the scan, as a small
    /// table can name millions without a body.
    fn zero_frames(&self) -> BTreeMap<ObjId, Result<Zero, Miss>> {
        let Ok(bodies) = self.scanned() else {
            return BTreeMap::new();
        };
        let mut found: Vec<(usize, ObjId)> = bodies
            .last
            .values()
            .filter_map(|&(last, _)| Some((last, bodies.headers.get(last)?.id)))
            .filter(|(_, id)| {
                matches!(
                    self.index.entries.get(&id.num),
                    Some(Entry::ZeroOffset { r#gen }) if *r#gen == id.r#gen
                )
            })
            .collect();
        found.sort_unstable_by_key(|(last, _)| *last);
        let mut room = indirect::room(self.bytes.len());
        found
            .into_iter()
            .map(|(_, id)| (id, self.zero_frame(id, &mut room)))
            .collect()
    }

    fn zero_frame(&self, id: ObjId, room: &mut usize) -> Result<Zero, Miss> {
        let (parsed, mut warnings, limit) = self.zero_head(id)?;
        let start = parsed.start;
        let (data, end) = match parsed.kind {
            HeadKind::Plain { end } => (None, end),
            HeadKind::Stream {
                keyword, length, ..
            } => {
                let length = match length {
                    Length::Direct(length) => Ok(length),
                    Length::Ref(target) => self.length_integer(target, id, start),
                    Length::Missing => Err(indirect::missing_length(&parsed)),
                };
                let keywords = self.scanned().ok().map(|bodies| &bodies.keywords);
                let frame = indirect::frame_fixed(
                    &self.bytes,
                    &parsed,
                    keyword,
                    length,
                    limit,
                    Reach::Scan(room),
                    Fix::of(self.repair),
                    &mut |word, at| Ok(keywords.and_then(|keywords| keywords.from(word, at))),
                )
                .map_err(Miss::Failed)?;
                warnings.extend(frame.warnings);
                (Some(frame.data), frame.end)
            }
        };
        let mut fix = None;
        for warning in &warnings {
            fold_fix(&mut fix, warning.code);
        }
        warnings.push(
            Warning::new(
                RepairKind::XrefZero.code(),
                "xref entry with offset 0: object body found by scanning",
            )
            .at(Some(id), start),
        );
        Ok(Zero {
            located: Located { head: parsed, data },
            end,
            warnings,
            fix,
        })
    }

    /// The result of searching the body for an entry with offset 0 (R3a): found; not found or kind
    /// `duplicate` needed; any other error goes outside. Without kind `xref_zero` — not found.
    pub(crate) fn zero_found(&self, id: ObjId) -> Result<ZeroFound, Error> {
        if !self.repair.contains(RepairKind::XrefZero) {
            return Ok(ZeroFound::Missing);
        }
        match self.zero(id) {
            Ok(_) => Ok(ZeroFound::Found),
            Err(Miss::Absent(_) | Miss::Duplicate(_)) => Ok(ZeroFound::Missing),
            Err(Miss::Failed(error)) => Err(error),
        }
    }

    /// A repair of the body of a number (R5): for an in-use direct body — by the warnings of
    /// opening, for a body with offset 0 — by the reading of the R3a body. `None` — a body without
    /// body repair.
    pub(crate) fn body_fix(&self, id: ObjId) -> Result<Option<BodyFix>, Error> {
        match self.index.entries.get(&id.num) {
            Some(Entry::Direct { .. }) => Ok(self
                .lazy
                .fixes
                .get_or_init(|| {
                    let mut fixes: BTreeMap<u32, Option<BodyFix>> = BTreeMap::new();
                    for warning in &self.warnings {
                        let Some(object) = warning.object else {
                            continue;
                        };
                        // Only the warnings of a live body: a dead body of the same number (an
                        // earlier revision, an early duplicate of the rebuild) sets no flag.
                        if let Some(Entry::Direct { span, .. }) =
                            self.index.entries.get(&object.num)
                            && in_body(span, warning)
                        {
                            fold_fix(fixes.entry(object.num).or_default(), warning.code);
                        }
                    }
                    fixes
                        .into_iter()
                        .filter_map(|(num, fix)| fix.map(|fix| (num, fix)))
                        .collect()
                })
                .get(&id.num)
                .copied()),
            Some(Entry::ZeroOffset { r#gen })
                if *r#gen == id.r#gen && self.repair.contains(RepairKind::XrefZero) =>
            {
                self.zero(id).map(|zero| zero.fix).map_err(Miss::error)
            }
            _ => Ok(None),
        }
    }

    /// The generations of the entry and of the header of an in-use direct body, if they differ and
    /// the body is read by both (T2, kind `generation`).
    pub(crate) fn generations(&self, num: u32) -> Option<(u16, u16)> {
        if !self.repair.contains(RepairKind::Generation) {
            return None;
        }
        let Some(Entry::Direct { r#gen, .. }) = self.index.entries.get(&num) else {
            return None;
        };
        let header = self.located.get(num)?.head.id.r#gen;
        (header != *r#gen).then_some((*r#gen, header))
    }

    /// The bodies by the lexical scan of the file, run once.
    fn scanned(&self) -> Result<&Bodies, &Error> {
        let bodies = self.lazy.scanned.get_or_init(|| {
            // The scan is from `%PDF-` (R3): with a base from byte 0 the bytes before it are not
            // read.
            let from = if self.bytes.len() == self.input.len() {
                signature(&self.bytes, self.limits.header_window).unwrap_or(0)
            } else {
                0
            };
            // After the open: the memory of the index is not in this ledger.
            let ledger = Ledger::new(&self.limits, self.input.len());
            scan::scan(&self.bytes, from, &self.limits, &ledger)
                .map(|scanned| Bodies::new(&self.bytes, scanned))
        });
        bodies.as_ref()
    }

    /// The header of the body of a number with offset 0 by scan and the body boundary — without
    /// stream framing and without resolving references: resolving `/Length` does not recurse
    /// (principle 7).
    fn zero_head(&self, id: ObjId) -> Result<(Head, Vec<Warning>, usize), Miss> {
        let bodies = self
            .scanned()
            .map_err(|error| Miss::Failed(error.clone().at(Some(id), 0)))?;
        let not_found = || {
            Miss::Absent(
                malformed("xref entry with offset 0; object body not found by scanning")
                    .at(Some(id), 0),
            )
        };
        let &(last, differ) = bodies.last.get(&id.num).ok_or_else(not_found)?;
        let head = bodies.headers.get(last).ok_or_else(not_found)?;
        if head.id.r#gen != id.r#gen {
            return Err(not_found());
        }
        if differ && !self.repair.contains(RepairKind::Duplicate) {
            return Err(Miss::Duplicate(
                malformed(format!(
                    "xref entry with offset 0: the object number has different bodies, kind {} is needed{}",
                    RepairKind::Duplicate.name(),
                    hint(RepairKind::Duplicate)
                ))
                .at(Some(id), head.start),
            ));
        }
        let limit = bodies
            .headers
            .get(last + 1)
            .map_or(self.bytes.len(), |next| next.start);
        let fix = Fix::of(self.repair);
        let (parsed, warnings) =
            indirect::scan_with(&self.bytes, head.start, limit, Some(id), false, fix)
                .map_err(Miss::Failed)?;
        Ok((parsed, warnings, limit))
    }

    /// The indirect `/Length` of the stream `owner` when reading: an integer of a direct body, of a
    /// compressed object or of a body with offset 0 by scan. One parse per target, the result is
    /// cached (principle 7).
    fn length_integer(&self, target: ObjId, owner: ObjId, at: usize) -> Result<usize, Error> {
        let lock = || {
            self.lazy
                .lengths
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
        };
        let known = lock().get(&target).cloned();
        let result = known.unwrap_or_else(|| {
            let result = self.resolve_length(target);
            lock().entry(target).or_insert_with(|| result.clone());
            result
        });
        result.map_err(|error| error.at(Some(owner), at))
    }

    /// The integer target of `/Length`: the value is exactly one integer. If the first token is not
    /// an integer — an error at once, without parsing the container. If the target is a stream — an
    /// error: the `/Length` of the target is not resolved (depth 1, without `get`). An error
    /// without a place gets the place of the owner.
    fn resolve_length(&self, target: ObjId) -> Result<usize, Error> {
        let unresolved = || malformed("indirect /Length did not resolve to an integer");
        let to_stream = || malformed("indirect /Length points to a stream");
        let plain = |head: &Head| match head.kind {
            HeadKind::Plain { .. } => Ok((&self.bytes[..], head.value.start, head.value.end)),
            HeadKind::Stream { .. } => Err(to_stream()),
        };
        let zero;
        let (source, from, to) = match self.index.entries.get(&target.num) {
            Some(Entry::Direct { r#gen, .. }) if *r#gen == target.r#gen => {
                plain(&self.located.get(target.num).ok_or_else(unresolved)?.head)?
            }
            Some(Entry::Packed { stream, index }) if target.r#gen == 0 => {
                let container = self
                    .containers
                    .get(stream)
                    .filter(|container| {
                        !container.gone(*index) && container.refused(target, *index).is_none()
                    })
                    .ok_or_else(unresolved)?;
                let member = container.member(target.num, *index)?;
                (member, 0, member.len())
            }
            Some(Entry::ZeroOffset { r#gen })
                if *r#gen == target.r#gen && self.repair.contains(RepairKind::XrefZero) =>
            {
                zero = self.zero_head(target).map_err(Miss::error)?.0;
                plain(&zero)?
            }
            _ => return Err(unresolved()),
        };
        let (value, tokens) = sole_integer(source, from, to);
        #[cfg(any(test, feature = "testing"))]
        {
            use std::sync::atomic::Ordering::Relaxed;
            self.parses.lengths.fetch_add(1, Relaxed);
            self.parses.length_tokens.fetch_add(tokens, Relaxed);
        }
        #[cfg(not(any(test, feature = "testing")))]
        let _ = tokens;
        value
            .and_then(|value| usize::try_from(value).ok())
            .ok_or_else(unresolved)
    }

    /// T2, kind `generation`: the generation of the reference does not match the entry but matches
    /// the body header (`gen_entry1_body0`) — the body. It matches the entry while the header
    /// differs (`gen_mismatch`) — the body by the entry (the first branch of the caller); it
    /// matches nothing — the object is absent (§7.3.10).
    fn other_gen(&self, id: ObjId) -> bool {
        self.repair.contains(RepairKind::Generation)
            && self
                .located
                .get(id.num)
                .is_some_and(|located| located.head.id.r#gen == id.r#gen)
            && matches!(
                self.index.entries.get(&id.num),
                Some(Entry::Direct { r#gen, .. }) if *r#gen != id.r#gen
            )
    }

    /// An unreadable body of the rebuild (R3, 'Index', item 2) is an error of reading the number.
    fn readable(&self, id: ObjId) -> Result<(), Error> {
        match (
            self.unreadable.get(&id.num),
            self.index.entries.get(&id.num),
        ) {
            (Some(error), Some(Entry::Direct { r#gen, span })) if *r#gen == id.r#gen => {
                Err(error.clone().at(Some(id), span.start))
            }
            _ => Ok(()),
        }
    }

    /// A compressed object of an `/ObjStm` with an unknown filter, or one lost where the
    /// FlateDecode data of its `/ObjStm` breaks, read with the kind `objstm`: not in use in the
    /// input.
    pub(crate) fn dropped_member(&self, number: u32) -> bool {
        match self.index.entries.get(&number) {
            Some(Entry::Packed { stream, index }) => self
                .containers
                .get(stream)
                .is_some_and(|container| container.gone(*index)),
            _ => false,
        }
    }

    /// The index was rebuilt and holds an `/ObjStm` dropped for an unknown filter or for broken
    /// Flate data whose pairs do not read: its object list is not read, so its members have no index
    /// entry and a number without one may be a member.
    pub(crate) fn rebuilt_with_dropped(&self) -> bool {
        self.containers.values().any(|container| container.dropped)
            && self
                .index
                .revisions
                .iter()
                .any(|revision| revision.kind == SectionKind::Rebuilt)
    }

    /// Unreadable bodies of the rebuild by ascending number.
    pub fn unreadable(&self) -> impl Iterator<Item = ObjId> + '_ {
        self.unreadable
            .keys()
            .filter_map(|&num| match self.index.entries.get(&num) {
                Some(Entry::Direct { r#gen, .. }) => Some(ObjId::new(num, *r#gen)),
                _ => None,
            })
    }

    fn cached(&self, id: ObjId) -> Option<Result<Arc<Parsed>, Error>> {
        self.cache.lock().map_or_else(
            |poisoned| poisoned.into_inner().get(id),
            |cache| cache.get(id),
        )
    }

    /// Whether the object `id` was read and has more than 1,024 items. Such an object is an array,
    /// a dictionary or a stream, so a question that a reference, a name or a number answers needs
    /// no read of it, which may be a whole parse again.
    #[doc(hidden)]
    pub fn heavy(&self, id: ObjId) -> bool {
        self.cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .heavy
            .contains(&id)
    }

    /// How many items the `get` cache holds.
    #[cfg(any(test, feature = "testing"))]
    pub fn cached_items(&self) -> usize {
        self.cache
            .lock()
            .map_or_else(|poisoned| poisoned.into_inner().items, |cache| cache.items)
    }

    /// How many times [`File::get`] parsed an object: every parse pass over a direct or compressed
    /// body, successful or with a parse error. A cache hit, an absent object and other early exits
    /// are not counted.
    #[cfg(any(test, feature = "testing"))]
    pub fn parse_count(&self) -> usize {
        self.parses.count.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Resolutions of an indirect `/Length` while reading (without the cache) and the tokens they
    /// read.
    #[cfg(any(test, feature = "testing"))]
    pub fn length_resolutions(&self) -> (usize, usize) {
        use std::sync::atomic::Ordering::Relaxed;
        (
            self.parses.lengths.load(Relaxed),
            self.parses.length_tokens.load(Relaxed),
        )
    }

    /// The sum of `Parsed::items` of successful parses of [`File::get`].
    #[cfg(any(test, feature = "testing"))]
    pub fn parsed_items(&self) -> usize {
        self.parses.items.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The source bytes: for a direct object from the first digit of N to the end of `endobj`, for
    /// a compressed one the bytes of the compressed object.
    pub fn raw(&self, id: ObjId) -> Result<Option<Cow<'_, [u8]>>, Error> {
        self.readable(id)?;
        match self.index.entries.get(&id.num) {
            Some(Entry::Direct { r#gen, span }) if *r#gen == id.r#gen || self.other_gen(id) => {
                Ok(self.bytes.get(span.clone()).map(Cow::Borrowed))
            }
            Some(Entry::Packed { stream, index }) if id.r#gen == 0 => {
                let container = self.containers.get(stream).ok_or_else(|| {
                    malformed("no /ObjStm for the compressed object").at(Some(id), 0)
                })?;
                if let Some(refusal) = container.refused(id, *index) {
                    return Err(refusal);
                }
                if container.gone(*index) {
                    return Ok(None);
                }
                container
                    .member(id.num, *index)
                    .map(|bytes| Some(Cow::Borrowed(bytes)))
                    .map_err(|error| error.at(Some(id), container.offset))
            }
            Some(Entry::ZeroOffset { r#gen })
                if *r#gen == id.r#gen && self.repair.contains(RepairKind::XrefZero) =>
            {
                let zero = self.zero(id).map_err(Miss::error)?;
                Ok(self
                    .bytes
                    .get(zero.located.head.start..zero.end)
                    .map(Cow::Borrowed))
            }
            Some(Entry::ZeroOffset { .. }) => {
                Err(malformed("xref entry with offset 0").at(Some(id), 0))
            }
            // As in `get`.
            Some(Entry::Direct { .. } | Entry::Packed { .. } | Entry::Free { .. }) | None => {
                Ok(None)
            }
            Some(Entry::Service { .. }) => match self.orphan_offsets.get(&id.num) {
                Some(offset) => {
                    Err(malformed("object body outside the xref tables").at(Some(id), *offset))
                }
                None => Ok(None),
            },
        }
    }

    /// The offset of the body of this number outside the xref sections (`pdf.gap`), if any.
    pub(crate) fn orphan_offset(&self, number: u32) -> Option<usize> {
        self.orphan_offsets.get(&number).copied()
    }

    /// The bytes of the value without `N G obj` and `endobj`: for a direct object — the tokens of
    /// the value without outer white-space (for a stream, the dictionary), for a compressed one —
    /// the bytes of the compressed object, as [`File::raw`]. For a number with offset 0 and kind
    /// `xref_zero` — by the body found by scan (R3a), as for a direct one.
    pub fn raw_value(&self, id: ObjId) -> Result<Option<Cow<'_, [u8]>>, Error> {
        let trimmed = |head: &Head| {
            let value = self.bytes.get(head.value.clone()).unwrap_or_default();
            let lead = value.iter().take_while(|byte| whitespace(**byte)).count();
            let trail = value
                .iter()
                .rev()
                .take_while(|byte| whitespace(**byte))
                .count();
            Some(Cow::Borrowed(
                value
                    .get(lead..value.len().saturating_sub(trail).max(lead))
                    .unwrap_or_default(),
            ))
        };
        match self.index.entries.get(&id.num) {
            Some(Entry::Direct { r#gen, .. }) if *r#gen == id.r#gen || self.other_gen(id) => {
                let located = self
                    .located
                    .get(id.num)
                    .ok_or_else(|| malformed("no verified object body").at(Some(id), 0))?;
                Ok(trimmed(&located.head))
            }
            Some(Entry::ZeroOffset { r#gen })
                if *r#gen == id.r#gen && self.repair.contains(RepairKind::XrefZero) =>
            {
                let zero = self.zero(id).map_err(Miss::error)?;
                Ok(trimmed(&zero.located.head))
            }
            _ => self.raw(id),
        }
    }

    /// The indirect `/Length` of the in-use direct stream `id` or of a stream with offset 0 whose
    /// body was found by scan (R3a).
    pub fn length_ref(&self, id: ObjId) -> Option<ObjId> {
        let zero;
        let head = match self.index.entries.get(&id.num) {
            Some(Entry::Direct { r#gen, .. }) if *r#gen == id.r#gen => {
                &self.located.get(id.num)?.head
            }
            Some(Entry::ZeroOffset { r#gen })
                if *r#gen == id.r#gen && self.repair.contains(RepairKind::XrefZero) =>
            {
                zero = self.zero(id).ok()?;
                &zero.located.head
            }
            _ => return None,
        };
        match head.kind {
            HeadKind::Stream {
                length: Length::Ref(target),
                ..
            } => Some(target),
            _ => None,
        }
    }

    /// In-use direct streams whose indirect `/Length` is `target`, by ascending number (the frame
    /// map built on opening).
    pub fn length_holders(&self, target: ObjId) -> &[ObjId] {
        self.length_holders
            .get(&target)
            .map_or(&[][..], Vec::as_slice)
    }

    /// The slice is bytes of this file (the same buffer).
    pub(crate) fn owns(&self, data: &crate::bytes::Slice) -> bool {
        let buffer: &[u8] = data.bytes();
        let own: &[u8] = &self.bytes;
        std::ptr::eq(buffer.as_ptr(), own.as_ptr()) && buffer.len() == own.len()
    }

    /// The object whose data is `data`: only for a slice of bytes of this file.
    pub(crate) fn owner(&self, data: &crate::bytes::Slice) -> Option<ObjId> {
        if !self.owns(data) {
            return None;
        }
        self.owners.get(&data.range().start).copied()
    }

    /// Decompress a stream. `/Filter` and `/DecodeParms` are parsed with references; a chain ending
    /// in an image filter is decompressed up to it. The work counter is held by the caller. Data of
    /// this file is read with its repair kind `adler32`, and the warning of that kind is also kept
    /// for [`File::repair_warnings`].
    pub fn decode(
        &self,
        stream: &Stream,
        budget: usize,
        work: &mut Work,
        append: impl FnMut(&[u8]),
    ) -> Result<Decoded, Error> {
        let object = self.owners.get(&stream.data.range().start).copied();
        let adler32 = self.owns(&stream.data) && self.repair.contains(RepairKind::Adler32);
        let decoded = decode_with(
            stream,
            object,
            budget,
            work,
            append,
            &|id| self.get(id),
            adler32,
            self.externals(),
            None,
        )?;
        self.record_adler32(object, &decoded.warnings);
        Ok(decoded)
    }

    /// Set where the external files of streams with `/F` (ISO 32000-2, 7.3.8.2) are read from:
    /// [`ExternalFiles::Off`], the default, reads none; [`ExternalFiles::InFolder`] reads only
    /// from inside the folder of the input; [`ExternalFiles::Permitted`] only at the paths the
    /// caller permits, and [`ExternalFiles::Anywhere`] any local file, as `-dNOSAFER`, which
    /// is not for untrusted input. Each call replaces the setting of the one before.
    ///
    pub fn set_external_files(&mut self, external_files: ExternalFiles) {
        self.external_files = external_files;
    }

    /// Streams copied into this document from another one, whose setting is `from`, name the
    /// external files `names` (the strings of their file specifications). A specification holds
    /// only a name, not the document it came from, so under another setting than `from` none of
    /// these names is read here, for a stream of this document too: one document must not read a
    /// file next to another.
    pub fn foreign_externals(
        &mut self,
        from: &ExternalFiles,
        names: impl IntoIterator<Item = Vec<u8>>,
    ) {
        let mut names = names.into_iter().map(|name| text_bytes(&name)).peekable();
        if names.peek().is_none() {
            return;
        }
        match self.foreign.iter_mut().find(|(known, _)| known == from) {
            Some((_, known)) => known.extend(names),
            None => self.foreign.push((from.clone(), names.collect())),
        }
    }

    /// The setting of [`File::set_external_files`].
    pub fn external_files(&self) -> &ExternalFiles {
        &self.external_files
    }

    /// Whether no external file is read: the setting is [`ExternalFiles::Off`].
    #[doc(hidden)]
    pub fn external_files_off(&self) -> bool {
        matches!(self.external_files, ExternalFiles::Off)
    }

    /// Where the data of an external stream of this file are read from.
    pub(crate) fn externals(&self) -> Externals<'_> {
        Externals {
            setting: &self.external_files,
            reads: Some(&self.lazy.external_reads),
            foreign: &self.foreign,
            file_bytes: self.limits.file_bytes,
        }
    }

    /// The attempts so far to find or open an external file, each a use of a setting other than
    /// [`ExternalFiles::Off`]; one that found no file, or that was refused, counts as one that read
    /// it. A caller that keeps what it derived from the document compares two values: equal ones
    /// say that no external file was looked at in between.
    #[doc(hidden)]
    pub fn external_reads(&self) -> u64 {
        self.lazy.external_reads.load(Ordering::Relaxed)
    }

    /// The external file of the stream dictionary `dict` (ISO 32000-2, 7.3.8.2), without reading
    /// its data: `None` for a stream with no file specification in `/F`, else the path built in the
    /// folder of the input, or the text `<path>: <reason>` where no data come from it. The reasons:
    /// "a URL is not read", "external files are off" ([`ExternalFiles::Off`]), "named by a stream
    /// of another document" ([`File::foreign_externals`]), "absolute path" (a specification that
    /// starts with a solidus, under [`ExternalFiles::InFolder`]; on Windows under every setting,
    /// and there also a drive, a UNC or a root in a component), "relative path with no folder of
    /// the input" (a relative specification under [`ExternalFiles::Permitted`] or
    /// [`ExternalFiles::Anywhere`] with no folder), "outside the folder of the input" (under
    /// [`ExternalFiles::InFolder`]: a `..` with no component before it to cancel, or a file whose
    /// real path, symbolic links resolved, lies outside the real path of the folder), "not a local
    /// file" (another component that is not one plain name), "outside the permitted paths" (under
    /// [`ExternalFiles::Permitted`]: a path no permit names, refused by its text, so that the
    /// answer does not tell whether it exists, or a link that leads out of a permitted folder),
    /// "not a file" (on Windows also a path with a device name in it), "real path unknown" (the
    /// system gives no real path of the opened file, of the folder under
    /// [`ExternalFiles::InFolder`], or of a folder holding `..` for a relative specification), a
    /// missing or unreadable file, one over `Limits::file_bytes` or over `budget`; first of all
    /// "not named: /F is not a file specification" (a name, an array, a number, a dictionary
    /// without a string). An `/F` that is null or refers to no object is no `/F` (§7.3.9): `None`.
    /// A refusal before the path is built names the specification, a later one the built path.
    /// `budget` is what the call that reads the stream has left of its decode budget; `usize::MAX`
    /// checks the file size limit only. The file is opened and its real path and size checked on
    /// the opened handle.
    ///
    ///
    pub fn external_file(&self, dict: &Dict, budget: usize) -> Option<Result<PathBuf, String>> {
        self.external_file_with(dict, budget, &|id| self.get(id))
    }

    /// [`File::external_file`] with the references of `/F` resolved through `get`.
    pub(crate) fn external_file_with(
        &self,
        dict: &Dict,
        budget: usize,
        get: &Getter<'_>,
    ) -> Option<Result<PathBuf, String>> {
        let externals = self.externals();
        let spec = file_spec(dict, &|value| resolve_with(value, get))?;
        Some(spec.and_then(|spec| {
            let path = externals.path(&spec)?;
            externals.open(&path, budget)?;
            Ok(path)
        }))
    }

    /// The data of the external file of `dict`, read within `budget`, with the checks of
    /// [`File::external_file`]. The caller charges their length to that budget.
    pub fn external_bytes(&self, dict: &Dict, budget: usize) -> Option<Result<Vec<u8>, String>> {
        self.external_bytes_with(dict, budget, &|id| self.get(id))
    }

    /// [`File::external_bytes`] with the references of `/F` resolved through `get`.
    pub(crate) fn external_bytes_with(
        &self,
        dict: &Dict,
        budget: usize,
        get: &Getter<'_>,
    ) -> Option<Result<Vec<u8>, String>> {
        let externals = self.externals();
        let spec = file_spec(dict, &|value| resolve_with(value, get))?;
        Some(spec.and_then(|spec| externals.read(&externals.path(&spec)?, budget)))
    }

    /// The filter of the stream dictionary `dict` the engine cannot read, as `/Name`: a name
    /// outside the general filters, their abbreviations and the image codecs, or a `/Crypt` that
    /// is not the first filter or names a crypt filter other than `/Identity`. `None` for a chain
    /// [`File::decode`] reads and for every other refusal. References in `/Filter` and
    /// `/DecodeParms` are resolved in this file.
    pub fn unreadable_filter(&self, dict: &Dict) -> Option<String> {
        unreadable_filter_with(dict, &|id| self.get(id), &|id| self.heavy(id))
    }
}

/// Reading an object to dereference `/Filter` and `/DecodeParms`.
pub(crate) type Getter<'a> = dyn Fn(ObjId) -> Result<Option<Arc<Parsed>>, Error> + 'a;

/// The restart index a decode builds: the image's row bytes, the spacing of the points, and
/// where the index goes.
pub(crate) struct Indexing<'a> {
    pub(crate) row_bytes: usize,
    pub(crate) span: u64,
    pub(crate) index: &'a mut Option<filter::FlateIndex>,
}

/// Decoding a stream (shared by [`File::decode`] and `Store::decode`): `get` dereferences the
/// references, the place of errors is `object` and the start of the data. `adler32`: the repair
/// kind of that name in the set of the file the data belongs to (off for data of no source file).
/// With `indexing`, the data of an internal stream whose chain is one `/FlateDecode` with no
/// predictor or one whose row is `row_bytes` is decoded by [`filter::decode_indexed`] (the same
/// bytes, warnings and work); every other decode is the one without it. The values of the chain and
/// of `/F` are charged to `work` too ([`Values`]).
#[allow(clippy::too_many_arguments)]
pub(crate) fn decode_with(
    stream: &Stream,
    object: Option<ObjId>,
    budget: usize,
    work: &mut Work,
    append: impl FnMut(&[u8]),
    get: &Getter<'_>,
    adler32: bool,
    externals: Externals<'_>,
    indexing: Option<Indexing<'_>>,
) -> Result<Decoded, Error> {
    let at = stream.data.range().start;
    let place = |error: Error| error.at(object, at);
    let dict = &stream.dict;
    // With `/F` the data come from the named file, decoded by `/FFilter` and `/FDecodeParms`;
    // the bytes between `stream` and `endstream` are ignored (§7.3.8.2). Without `/F` the
    // stream is internal and the two keys are not read (Table 5). The file is read within
    // `budget` and decoded within what it leaves. Every value of the chain and of `/F` takes
    // its items from `work`.
    let values = Values::new(get, work);
    let resolve = |value: &Object| values.resolve(value);
    let spec = file_spec(dict, &resolve);
    // `file_spec` drops the error of a value; without room it is not the answer about `/F`.
    values.room().map_err(place)?;
    let external = match spec {
        None => None,
        Some(spec) => {
            let refused =
                |reason: String| place(unsupported(format!("external stream file {reason}")));
            let path = spec
                .and_then(|spec| externals.path(&spec))
                .map_err(refused)?;
            let bytes = externals.read(&path, budget).map_err(refused)?;
            Some((path, bytes))
        }
    };
    let (data, chain): (&[u8], Chain) = match &external {
        None => {
            let chain = codec(dict, [b"Filter", b"DecodeParms"], &resolve);
            (&stream.data, chain.map_err(place)?)
        }
        Some((_, bytes)) => {
            let chain = codec(dict, [b"FFilter", b"FDecodeParms"], &resolve);
            (bytes, chain.map_err(place)?)
        }
    };
    let read = external.as_ref().map_or(0, |(_, bytes)| bytes.len());
    let indexing = indexing.filter(|indexing| {
        external.is_none()
            && chain.image.is_none()
            && chain.filters == [Filter::Flate]
            && chain
                .predictor
                .is_none_or(|p| p.row_bytes() == indexing.row_bytes as u64)
    });
    let decoded = match indexing {
        Some(indexing) => filter::decode_indexed(
            data,
            chain.predictor,
            budget,
            work,
            append,
            adler32,
            indexing.row_bytes,
            indexing.span,
        )
        .map(|(warnings, index)| {
            *indexing.index = index;
            warnings
        }),
        None => filter::decode_predicted_with(
            data,
            &chain.filters,
            &chain.params,
            chain.predictor,
            budget.saturating_sub(read),
            work,
            append,
            adler32,
        ),
    };
    let mut warnings: Vec<Warning> = decoded
        .map_err(place)?
        .into_iter()
        .map(|warning| warning.at(object, at))
        .collect();
    if chain.real_predictor {
        warnings.push(
            Warning::new("pdf.predictor_real", "/Predictor in fractional notation").at(object, at),
        );
    }
    warnings.extend(chain.warnings.into_iter().map(|w| w.at(object, at)));
    if let Some((path, _)) = &external {
        warnings.push(
            Warning::new(
                "pdf.by_standard",
                format!(
                    "stream data read from the external file {} (ISO 32000-2, 7.3.8.2)",
                    shown_path(path)
                ),
            )
            .at(object, at),
        );
    }
    Ok(Decoded {
        warnings,
        image: chain.image,
        external: read,
    })
}

/// Where the external files of streams with `/F` (ISO 32000-2, 7.3.8.2) are read from; set
/// by [`File::set_external_files`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExternalFiles {
    /// None is read: a stream with `/F` gives no data (`pdf.external_file`), with the reason
    /// "external files are off". The default; the setting for a server that takes untrusted files.
    #[default]
    Off,
    /// Read only from inside this folder, the folder of the input: an absolute specification is
    /// refused ("absolute path"), a `..` may not leave the folder, and the real path of the opened
    /// file (symbolic links resolved) must lie under the real path of the folder ("outside the
    /// folder of the input"); see [`File::external_file`] for every reason.
    InFolder(PathBuf),
    /// Read only the files `permits` name: the mapping of the gs keys `--permit-file-read` and
    /// `--permit-file-all`. A path no permit names is refused before any look at the file system,
    /// and a link that leads out of a permitted folder after the open ("outside the permitted
    /// paths", [`ifpdf_host::open_permitted`]).
    ///
    /// `folder` only locates a relative specification: it is read where a permit says so,
    /// [`Permit::below`] of it. It is the absolute folder of the input, `None` for standard input
    /// or a document with no path: a relative specification is then refused ("relative path with no
    /// folder of the input"). A specification is located as ISO 32000-2, 7.11.2.2 says: a relative
    /// one from `folder`, its `..` cancelling the component before it, also of `folder`, lexically,
    /// never above the root; a `folder` holding `..` is taken by its real path; on Unix one that
    /// starts with a solidus from the root; on Windows one that is absolute stays refused
    /// ("absolute path"). For untrusted input permit single files.
    Permitted {
        folder: Option<PathBuf>,
        permits: Vec<Permit>,
    },
    /// Read any local file, as under `-dNOSAFER`.
    ///
    /// The mapping of `-dNOSAFER` and `-dDELAYSAFER` before the first input, with which
    /// Ghostscript 10.08 reads an absolute external file at any path. `folder` and the location
    /// of a specification are as under `Permitted`; no real-path check is made, but only a
    /// regular file is opened and read, within the limits. Not for untrusted input.
    Anywhere { folder: Option<PathBuf> },
}

/// Where the data of an external stream are read from: the setting of the file and the file size
/// limit.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Externals<'a> {
    pub(crate) setting: &'a ExternalFiles,
    /// The count of [`File::external_reads`]; `None` without a source file.
    pub(crate) reads: Option<&'a AtomicU64>,
    /// [`File::foreign_externals`].
    pub(crate) foreign: &'a [(ExternalFiles, BTreeSet<Vec<u8>>)],
    pub(crate) file_bytes: usize,
}

/// A file specification (ISO 32000-2, 7.11): the path bytes, or a URL (`/FS /URL`), never fetched.
enum Spec {
    Path(Vec<u8>),
    Url(Vec<u8>),
}

impl Externals<'_> {
    /// The path of `spec` (7.11.2): the bytes split at each solidus not escaped by a reverse
    /// solidus. [`ExternalFiles::Off`]: external files are off. [`ExternalFiles::InFolder`]: the
    /// components joined to the folder of the input; a leading solidus is an absolute path,
    /// refused on every platform; a `..` cancels the component before it (7.11.2.2), with none to
    /// cancel it would leave the folder and is refused, even where later components lead back in.
    /// [`ExternalFiles::Permitted`] and [`ExternalFiles::Anywhere`]: the components walked from
    /// the folder ([`Externals::base`]), or on Unix from the root for a leading solidus. On
    /// Windows a component that holds a drive or other prefix or a root is an absolute path under
    /// every setting (7.11.2 names no volume for it), and so is a leading solidus. Every other
    /// component must be one plain name on this platform: one with a separator is not a local
    /// file.
    ///
    fn path(&self, spec: &Spec) -> Result<PathBuf, String> {
        // Counted before any look at the file system: a file that is missing now may be there at
        // the next read.
        if let Some(reads) = self.reads
            && !matches!(self.setting, ExternalFiles::Off)
        {
            reads.fetch_add(1, Ordering::Relaxed);
        }
        let bytes = match spec {
            Spec::Path(bytes) => bytes,
            Spec::Url(url) => {
                return Err(format!("{}: a URL is not read", quote_path(url)));
            }
        };
        let shown = quote_path(bytes);
        let foreign = |(from, names): &(ExternalFiles, BTreeSet<Vec<u8>>)| {
            from != self.setting && names.contains(bytes)
        };
        if !matches!(self.setting, ExternalFiles::Off) && self.foreign.iter().any(foreign) {
            return Err(format!("{shown}: named by a stream of another document"));
        }
        let (folder, walked) = match self.setting {
            ExternalFiles::Off => return Err(format!("{shown}: external files are off")),
            ExternalFiles::InFolder(folder) => (Some(folder.as_path()), false),
            ExternalFiles::Permitted { folder, .. } | ExternalFiles::Anywhere { folder } => {
                (folder.as_deref(), true)
            }
        };
        let mut components = vec![Vec::new()];
        let mut escaped = false;
        for &byte in bytes {
            match byte {
                b'\\' if !escaped => escaped = true,
                b'/' if !escaped => components.push(Vec::new()),
                _ => {
                    escaped = false;
                    if let Some(last) = components.last_mut() {
                        last.push(byte);
                    }
                }
            }
        }
        let names: Vec<String> = components
            .iter()
            .map(|component| String::from_utf8_lossy(component).into_owned())
            .collect();
        let absolute = || format!("{shown}: absolute path");
        let leading = bytes.first() == Some(&b'/');
        if leading && (!walked || cfg!(windows)) {
            return Err(absolute());
        }
        if cfg!(windows)
            && names.iter().any(|name| {
                Path::new(name).components().any(|part| {
                    matches!(
                        part,
                        std::path::Component::Prefix(_) | std::path::Component::RootDir
                    )
                })
            })
        {
            return Err(absolute());
        }
        let plain = |name: &str| {
            let mut parts = Path::new(name).components();
            matches!(
                (parts.next(), parts.next()),
                (Some(std::path::Component::Normal(_)), None)
            ) && !name.chars().any(std::path::is_separator)
        };
        let folder = match (walked, folder) {
            (false, Some(folder)) => folder,
            (_, folder) => {
                let start = match (leading, folder) {
                    (true, _) => PathBuf::from("/"),
                    (false, None) => {
                        return Err(format!(
                            "{shown}: relative path with no folder of the input"
                        ));
                    }
                    (false, Some(folder)) => {
                        base(folder).ok_or_else(|| format!("{shown}: real path unknown"))?
                    }
                };
                return walk(start, &names, &plain)
                    .ok_or_else(|| format!("{shown}: not a local file"));
            }
        };
        let mut kept: Vec<&str> = Vec::new();
        for name in &names {
            match name.as_str() {
                "" | "." => {}
                ".." => {
                    if kept.pop().is_none() {
                        return Err(format!("{shown}: outside the folder of the input"));
                    }
                }
                name => {
                    if !plain(name) {
                        return Err(format!("{shown}: not a local file"));
                    }
                    kept.push(name);
                }
            }
        }
        let mut path = folder.to_path_buf();
        path.extend(kept);
        Ok(path)
    }

    /// The bytes an external file may have within `budget`, and the reason past them: the file
    /// size limit, or the call's budget where that is the smaller.
    fn cap(&self, budget: usize) -> (usize, &'static str) {
        match self.file_bytes <= budget {
            true => (self.file_bytes, "file size limit exceeded"),
            false => (budget, "decompression limit of the call exceeded"),
        }
    }

    /// The file at `path` opened once through the gate of the setting: for
    /// [`ExternalFiles::Permitted`] [`ifpdf_host::open_permitted`]; else
    /// [`ifpdf_host::open_regular`], and for [`ExternalFiles::InFolder`] the real path of the
    /// handle in the folder of the input; then the size within `budget` and the file size limit.
    /// What is not a regular file is refused unopened, and the handle is checked again against a
    /// swap (ruling 5 (3)). No byte is read before these checks.
    ///
    fn open(&self, path: &Path, budget: usize) -> Result<std::fs::File, String> {
        let shown = shown_path(path);
        let reason = |error: AccessError| format!("{shown}: {}", access_reason(error));
        let file = match self.setting {
            ExternalFiles::Off => return Err(format!("{shown}: external files are off")),
            ExternalFiles::InFolder(folder) => {
                let file = open_regular(path).map_err(reason)?;
                in_folder(folder, &file).map_err(|why| format!("{shown}: {why}"))?;
                file
            }
            ExternalFiles::Permitted { permits, .. } => {
                open_permitted(path, permits).map_err(reason)?
            }
            ExternalFiles::Anywhere { .. } => open_regular(path).map_err(reason)?,
        };
        let len = file.metadata().map_err(|error| reason(error.into()))?.len();
        let (cap, over) = self.cap(budget);
        if len > cap as u64 {
            return Err(format!("{shown}: {over}"));
        }
        Ok(file)
    }

    /// The whole file at `path`, read through one handle with at most one byte past the cap of
    /// `budget` (ruling 6 (a)).
    fn read(&self, path: &Path, budget: usize) -> Result<Vec<u8>, String> {
        use std::io::Read as _;
        let shown = shown_path(path);
        let file = self.open(path, budget)?;
        let (cap, over) = self.cap(budget);
        let mut bytes = Vec::new();
        file.take(cap as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| format!("{shown}: {}", access_reason(error.into())))?;
        if bytes.len() > cap {
            return Err(format!("{shown}: {over}"));
        }
        Ok(bytes)
    }
}

/// `path` for the text of an error or warning ([`quote_path`]).
fn shown_path(path: &Path) -> String {
    quote_path(path.as_os_str().as_encoded_bytes())
}

/// The real path of the opened `file` (symbolic links resolved by the system) lies under the real
/// path of `folder`, taken from the folder's own handle at this call, compared by components;
/// either one unknown refuses.
fn in_folder(folder: &Path, file: &std::fs::File) -> Result<(), &'static str> {
    let unknown = "real path unknown";
    let folder = ifpdf_host::real_folder(folder).ok_or(unknown)?;
    let real = ifpdf_host::real_path(file).ok_or(unknown)?;
    match real.starts_with(&folder) {
        true => Ok(()),
        false => Err("outside the folder of the input"),
    }
}

/// The start of the walk of a relative specification, `folder` by its components, or its real
/// path ([`ifpdf_host::real_folder`]) where it holds a `..`: the system opened the input
/// through any link before that `..`, and 7.11.2.2 locates a relative specification by the PDF
/// file. `None` where that real path is unknown.
fn base(folder: &Path) -> Option<PathBuf> {
    match folder
        .components()
        .any(|part| part == std::path::Component::ParentDir)
    {
        true => ifpdf_host::real_folder(folder),
        false => Some(folder.components().collect()),
    }
}

/// The components of a specification walked from `path` lexically, never resolved against the
/// file system: `""` and `.` skipped, `..` cancels the name before it and never goes above the
/// root (7.11.2.2), every other one a plain name; `None` for a component that is not.
///
fn walk(mut path: PathBuf, names: &[String], plain: &dyn Fn(&str) -> bool) -> Option<PathBuf> {
    for name in names {
        match name.as_str() {
            "" | "." => {}
            ".." => {
                path.pop();
            }
            name if plain(name) => path.push(name),
            _ => return None,
        }
    }
    Some(path)
}

fn access_reason(error: AccessError) -> &'static str {
    match error {
        AccessError::NotPermitted => "outside the permitted paths",
        AccessError::Missing => "file not found",
        AccessError::NoAccess(std::io::ErrorKind::PermissionDenied) => "permission denied",
        AccessError::NoAccess(_) => "unreadable file",
        AccessError::NotFile => "not a file",
        AccessError::RealPathUnknown => "real path unknown",
    }
}

/// The file specification of `/F` of a stream dictionary (7.11.1): `None` with no `/F`, a null one
/// or a reference to no object (7.3.9, 7.3.10); the reason for an `/F` that is neither a string nor
/// a dictionary with a string `/UF` or `/F`: such a stream has no data, as one whose file is
/// missing.
fn file_spec(dict: &Dict, resolve: &Resolve<'_>) -> Option<Result<Spec, String>> {
    let value = resolve(dict.get(b"F")?).ok();
    if matches!(value, Some(Object::Null)) {
        return None;
    }
    let malformed = || "not named: /F is not a file specification".to_string();
    let string = |value: Option<Object>| match value {
        Some(Object::Str(bytes)) => Ok(text_bytes(&bytes)),
        _ => Err(malformed()),
    };
    Some(match value {
        Some(Object::Str(bytes)) => Ok(Spec::Path(text_bytes(&bytes))),
        Some(Object::Dict(spec)) => {
            let entry = |key: &[u8]| spec.get(key).and_then(|value| resolve(value).ok());
            let url = matches!(entry(b"FS"), Some(Object::Name(name)) if name.as_bytes() == b"URL");
            match url {
                true => string(entry(b"F")).map(Spec::Url),
                false => string(entry(b"UF").or_else(|| entry(b"F"))).map(Spec::Path),
            }
        }
        _ => Err(malformed()),
    })
}

/// The bytes of a text string: UTF-16BE with its byte order mark as UTF-8, other bytes as they
/// are (7.9.2.2).
fn text_bytes(bytes: &[u8]) -> Vec<u8> {
    let Some(rest) = bytes.strip_prefix(&[0xfe, 0xff]) else {
        return bytes.to_vec();
    };
    let units = rest
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_be_bytes(*pair));
    char::decode_utf16(units)
        .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect::<String>()
        .into_bytes()
}

/// Reading a value: [`resolve_with`], or [`Values::resolve`] with its charge.
type Resolve<'a> = dyn Fn(&Object) -> Result<Object, Error> + 'a;

/// A value with a reference resolved through `get`; a missing one is null.
fn resolve_with(value: &Object, get: &Getter<'_>) -> Result<Object, Error> {
    match value {
        Object::Ref(id) => value_of(get(*id)?.as_deref()),
        _ => Ok(value.clone()),
    }
}

/// The value of the target of a reference; a missing one is null.
fn value_of(parsed: Option<&Parsed>) -> Result<Object, Error> {
    match parsed {
        None => Ok(Object::Null),
        Some(parsed) => match &parsed.body {
            Body::Object(object) => Ok(object.clone()),
            Body::Stream(_) => Err(malformed("a value expected, not a stream")),
        },
    }
}

/// The items a decode reads free of charge: four filters with every value behind a reference of its
/// own make 52.
const FREE_ITEMS: usize = 64;

//
const ITEM_WORK: usize = 256;

/// The values one decode reads for its chain and for `/F`, charged by their items each time, cached
/// or not, as a copy costs too.
struct Values<'a, 'w> {
    get: &'a Getter<'a>,
    work: RefCell<&'w mut Work>,
    free: Cell<usize>,
    /// A value found no room.
    refused: RefCell<Option<Error>>,
}

impl<'a, 'w> Values<'a, 'w> {
    fn new(get: &'a Getter<'a>, work: &'w mut Work) -> Self {
        Self {
            get,
            work: RefCell::new(work),
            free: Cell::new(FREE_ITEMS),
            refused: RefCell::new(None),
        }
    }

    /// [`resolve_with`] with the charge: a value behind a reference by `Parsed::items`, a refused
    /// one too, a direct one by all it holds, before the copy, at least 1.
    fn resolve(&self, value: &Object) -> Result<Object, Error> {
        let Object::Ref(id) = value else {
            // The count stops at the first item without room.
            let room = self.free.get() + self.work.borrow().left() / ITEM_WORK;
            self.charge(items_up_to(value, room.saturating_add(1)))?;
            return Ok(value.clone());
        };
        // The weight is known only after the parse: one counter pays for at most one value beyond
        // its room. An empty one refuses it unread, the free items notwithstanding.
        if self.work.borrow().left() == 0 {
            self.take(1)?;
        }
        self.charge(1)?;
        let parsed = (self.get)(*id)?;
        if let Some(parsed) = &parsed {
            self.charge(parsed.items.saturating_sub(1))?;
        }
        value_of(parsed.as_deref())
    }

    fn charge(&self, items: usize) -> Result<(), Error> {
        let free = self.free.get();
        self.free.set(free.saturating_sub(items));
        self.take(items.saturating_sub(free).saturating_mul(ITEM_WORK))
    }

    fn take(&self, cost: usize) -> Result<(), Error> {
        let taken = self.work.borrow_mut().take(cost);
        if let Err(error) = &taken {
            *self.refused.borrow_mut() = Some(error.clone());
        }
        taken
    }

    /// The refusal of a value that found no room.
    fn room(&self) -> Result<(), Error> {
        self.refused.borrow().clone().map_or(Ok(()), Err)
    }
}

/// The array items and dictionary pairs of `value` with everything nested, at least 1, counted up to
/// `most`.
fn items_up_to(value: &Object, most: usize) -> usize {
    if !matches!(value, Object::Array(_) | Object::Dict(_)) {
        return 1;
    }
    let mut items = 0usize;
    let mut stack = vec![value];
    while let Some(value) = stack.pop() {
        let own = match value {
            Object::Array(own) => own.len(),
            Object::Dict(own) => own.len(),
            _ => 0,
        };
        items = items.saturating_add(own);
        if items >= most {
            return most;
        }
        match value {
            Object::Array(own) => stack.extend(own),
            Object::Dict(own) => stack.extend(own.iter().map(|(_, value)| value)),
            _ => {}
        }
    }
    items.max(1)
}

/// The chain of a stream dictionary by its two `keys`, the filters and their parameters.
fn codec(dict: &Dict, keys: [&[u8]; 2], resolve: &Resolve<'_>) -> Result<Chain, Error> {
    let [filter, parms] = keys.map(|key| dict.get(key));
    chain_of(
        filter.map(resolve).transpose()?,
        parms.map(resolve).transpose()?,
        resolve,
    )
}

/// The chain by the values of `/Filter` and `/DecodeParms`, themselves resolved: the mapping of
/// names to links for every stream, the structural ones included.
fn chain_of(
    filter: Option<Object>,
    parms: Option<Object>,
    resolve: &Resolve<'_>,
) -> Result<Chain, Error> {
    let mut names = match filter {
        None | Some(Object::Null) => Vec::new(),
        Some(Object::Name(name)) => vec![name],
        Some(Object::Array(items)) => items
            .iter()
            .map(|item| match resolve(item)? {
                Object::Name(name) => Ok(name),
                _ => Err(malformed("invalid name in /Filter")),
            })
            .collect::<Result<Vec<_>, _>>()?,
        Some(_) => return Err(malformed("unreadable /Filter of the stream")),
    };
    let mut warnings = Vec::new();
    // With no filter `/DecodeParms` is not read ("used by the filters specified by Filter", ISO
    // 32000-2 Table 5), as gs reads it: the data as they are, no predictor.
    let parms = if names.is_empty() { None } else { parms };
    let mut dicts = match parms {
        None | Some(Object::Null) => vec![None; names.len()],
        Some(Object::Dict(params)) => vec![Some(params)],
        Some(Object::Array(items)) => items
            .iter()
            .map(|item| match resolve(item)? {
                Object::Null => Ok(None),
                Object::Dict(params) => Ok(Some(params)),
                _ => Err(malformed("unreadable /DecodeParms element")),
            })
            .collect::<Result<Vec<_>, _>>()?,
        Some(_) => return Err(malformed("unreadable /DecodeParms of the stream")),
    };
    if dicts.len() > names.len() && dicts.iter().skip(names.len()).all(Option::is_none) {
        dicts.truncate(names.len());
        warnings.push(Warning::new(
            "pdf.gs_reading",
            "/DecodeParms has more items than /Filter: the extra null items ignored (ISO 32000-2, Table 5: one item per filter)",
        ));
    }
    if dicts.len() != names.len() {
        return Err(malformed("/DecodeParms length differs from /Filter length"));
    }
    if crypt_identity(&mut names, &mut dicts, resolve)? {
        warnings.push(Warning::new(
            "pdf.by_standard",
            "/Crypt /Identity passes the data unchanged (ISO 32000-2, 7.4.10, Table 26)",
        ));
    }
    let mut filters = Vec::new();
    let mut params = Vec::new();
    let mut image = None;
    let mut predictors = Vec::new();
    let mut real = false;
    for (name, parms) in names.into_iter().zip(dicts) {
        if image.is_some() {
            return Err(unsupported(
                "image filter is not the last filter in the chain",
            ));
        }
        if image_codec(name.as_bytes()) {
            image = Some(ImageFilter {
                name,
                params: parms,
            });
            continue;
        }
        let filter = Filter::from_name(name.as_bytes()).ok_or_else(|| {
            unsupported(format!("filter /{} in the stream", quote(name.as_bytes())))
        })?;
        let (link, predictor, is_real) = decode_params(filter, parms.as_ref(), resolve)?;
        params.push(link);
        predictors.push(predictor);
        real |= is_real;
        filters.push(filter);
    }
    // The predictor is only on the last link before the codec or the end.
    let last = predictors.pop().flatten();
    if predictors.iter().any(Option::is_some) {
        return Err(unsupported(
            "predictor is not on the last filter in the filter chain",
        ));
    }
    Ok(Chain {
        filters,
        params,
        predictor: last,
        real_predictor: real,
        image,
        warnings,
    })
}

/// A `/Crypt` that is the first filter, with decode parameters that name `/Identity` or no `/Name`
/// (Table 14: "Default value: Identity"), is dropped from the chain with its `/DecodeParms` item
/// (Table 26: "passed through without any processing"): `true`. A `/Crypt` elsewhere ("shall be
/// the first filter", §7.4.10) or naming another crypt filter (none is defined without `/Encrypt`)
/// is `pdf.unsupported`.
fn crypt_identity(
    names: &mut Vec<Name>,
    dicts: &mut Vec<Option<Dict>>,
    resolve: &Resolve<'_>,
) -> Result<bool, Error> {
    let crypt = |name: &Name| name.as_bytes() == b"Crypt";
    if !names.first().is_some_and(crypt) {
        return match names.iter().any(crypt) {
            true => Err(not_first_crypt()),
            false => Ok(false),
        };
    }
    let name = match dicts.first().and_then(|parms| parms.as_ref()?.get(b"Name")) {
        None => None,
        Some(value) => match resolve(value)? {
            Object::Null => None,
            Object::Name(name) => Some(name),
            _ => {
                return Err(malformed(
                    "unreadable /Name of the /Crypt filter parameters",
                ));
            }
        },
    };
    if let Some(name) = name.filter(|name| name.as_bytes() != b"Identity") {
        return Err(unsupported(format!(
            "crypt filter /{} is not defined (no /Encrypt)",
            quote(name.as_bytes())
        )));
    }
    names.remove(0);
    if !dicts.is_empty() {
        dicts.remove(0);
    }
    if names.iter().any(crypt) {
        return Err(not_first_crypt());
    }
    Ok(true)
}

fn not_first_crypt() -> Error {
    unsupported("filter /Crypt is not the first filter")
}

/// The filter of a stream dictionary the engine cannot read: a name `chain_of` refuses as "filter
/// /X in the stream" (outside the general filters, their abbreviations and the image codecs), or
/// a `/Crypt` D1 does not read. `None` for a readable chain and for every other refusal of the
/// chain. A value of the array that is `heavy` ([`File::heavy`]) is no name and is passed over
/// without a read.
fn unreadable_filter_with(
    dict: &Dict,
    get: &Getter<'_>,
    heavy: &dyn Fn(ObjId) -> bool,
) -> Option<String> {
    let resolve = |value: &Object| resolve_with(value, get).ok();
    let filter = dict.get(b"Filter").and_then(resolve)?;
    let names: Vec<Name> = match filter {
        Object::Name(name) => vec![name],
        Object::Array(items) => items
            .iter()
            .filter(|item| !matches!(item, Object::Ref(id) if heavy(*id)))
            .filter_map(|item| match resolve(item)? {
                Object::Name(name) => Some(name),
                _ => None,
            })
            .collect(),
        _ => return None,
    };
    if let Some(name) = names.iter().find(|name| {
        let name = name.as_bytes();
        name != b"Crypt" && !image_codec(name) && Filter::from_name(name).is_none()
    }) {
        return Some(format!("/{}", quote(name.as_bytes())));
    }
    if !names.iter().any(|name| name.as_bytes() == b"Crypt") {
        return None;
    }
    let mut dicts = match dict.get(b"DecodeParms").and_then(resolve) {
        Some(Object::Dict(parms)) => vec![Some(parms)],
        Some(Object::Array(items)) => items
            .iter()
            .map(|item| match resolve(item) {
                Some(Object::Dict(parms)) => Some(parms),
                _ => None,
            })
            .collect(),
        _ => vec![None; names.len()],
    };
    let mut names = names;
    match crypt_identity(&mut names, &mut dicts, &|value| resolve_with(value, get)) {
        Err(error) if error.kind == ErrorKind::Unsupported => Some("/Crypt".to_string()),
        _ => None,
    }
}

/// Parameters of a link: for LZW `/EarlyChange 0|1`; for Flate and LZW the predictor (`/Predictor`,
/// `/Colors`, `/BitsPerComponent`, `/Columns`; defaults 1, 1, 8, 1). Invalid predictor parameters
/// are an error at creation; `/Colors`, `/BitsPerComponent` and `/Columns` are read only when
/// `/Predictor` ≠ 1: without a predictor gs does not look at them. The result is the parameters,
/// the predictor and the flag of a `/Predictor` in fractional form (`15.0`: gs accepts it with a
/// message — the warning `pdf.predictor_real`).
///
fn decode_params(
    filter: Filter,
    dict: Option<&Dict>,
    resolve: &Resolve<'_>,
) -> Result<(Params, Option<Predictor>, bool), Error> {
    let mut params = Params::default();
    let Some(dict) = dict else {
        return Ok((params, None, false));
    };
    let predictive = matches!(filter, Filter::Flate | Filter::Lzw);
    let mut predictor = 1i64;
    let (mut colors, mut bits, mut columns) = (None, None, None);
    let mut real = false;
    for (key, value) in dict.iter() {
        match key.as_bytes() {
            b"Predictor" if predictive => {
                let (number, is_real) = integer(value, "invalid /Predictor", resolve)?;
                predictor = number;
                real = is_real && number != 1;
            }
            b"Colors" if predictive => colors = Some(value),
            b"BitsPerComponent" if predictive => bits = Some(value),
            b"Columns" if predictive => columns = Some(value),
            b"EarlyChange" if filter == Filter::Lzw => {
                params.early_change = match resolve(value)? {
                    Object::Int(0) => false,
                    Object::Int(1) => true,
                    Object::Real(real) if real.value() == 0.0 => false,
                    Object::Real(real) if real.value() == 1.0 => true,
                    _ => return Err(malformed("/EarlyChange is neither 0 nor 1")),
                }
            }
            other => {
                return Err(unsupported(format!(
                    "key /{} in /DecodeParms",
                    quote(other)
                )));
            }
        }
    }
    if !predictive || predictor == 1 {
        return Ok((params, None, real));
    }
    let read = |value: Option<&Object>, default: i64, what: &'static str| {
        value.map_or(Ok(default), |value| Ok(integer(value, what, resolve)?.0))
    };
    let colors = read(colors, 1, "invalid /Colors")?;
    let bits = read(bits, 8, "invalid /BitsPerComponent")?;
    let columns = read(columns, 1, "invalid /Columns")?;
    Ok((
        params,
        Some(Predictor::new(predictor, colors, bits, columns)?),
        real,
    ))
}

/// An integer parameter value; a fractional spelling of an integer is (number, yes).
fn integer(
    value: &Object,
    what: &'static str,
    resolve: &Resolve<'_>,
) -> Result<(i64, bool), Error> {
    match resolve(value)? {
        Object::Int(number) => Ok((number, false)),
        Object::Real(real)
            if real.value().fract() == 0.0
                && (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&real.value()) =>
        {
            Ok((real.value() as i64, true))
        }
        _ => Err(malformed(what)),
    }
}

/// How a structural stream (an xref stream, an `/ObjStm`) is decoded.
enum Route {
    /// The present path: the bytes as they are or one FlateDecode with no predictor (on an xref
    /// stream also with PNG rows of the `/W` width, undone by the reader of the entries).
    Present { flate: bool },
    /// Every other shape of the general filters: the general decoder.
    General(Chain),
}

/// The route by the values of `/Filter` and `/DecodeParms`, themselves direct. `kind` names the
/// stream in the texts; `row` is the row width of an xref stream by `/W`. A filter name other than
/// the five general ones of ISO 32000-2 Table 6 (an image filter, `/Crypt`, an abbreviation, an
/// unknown name) and a reference nested in either value are `pdf.unsupported` naming themselves.
fn structural_route(
    filter: Option<&Object>,
    parms: Option<&Object>,
    kind: &'static str,
    row: Option<usize>,
) -> Result<Route, Error> {
    if let Some((flate, _)) = xref::present(filter, parms, row) {
        return Ok(Route::Present { flate });
    }
    for name in filter_names(filter) {
        // `/Crypt` on an `/ObjStm` goes to `chain_of`; never on an xref stream (§7.5.8.2:
        // "shall not have a Filter entry that specifies a Crypt filter").
        let crypt = name == b"Crypt" && row.is_none();
        if !crypt
            && !matches!(
                name,
                b"FlateDecode"
                    | b"LZWDecode"
                    | b"ASCIIHexDecode"
                    | b"ASCII85Decode"
                    | b"RunLengthDecode"
            )
        {
            return Err(unsupported(format!(
                "filter /{} on the {kind}",
                quote(name)
            )));
        }
    }
    let nested = |value: &Object| match value {
        Object::Ref(id) => Err(unsupported(format!(
            "reference {} {} R inside /Filter or /DecodeParms of the {kind}",
            id.num, id.r#gen
        ))),
        _ => Ok(value.clone()),
    };
    chain_of(filter.cloned(), parms.cloned(), &nested).map(Route::General)
}

/// The direct names of a `/Filter` value: the name itself or the names of the array.
fn filter_names(filter: Option<&Object>) -> impl Iterator<Item = &[u8]> {
    let items = match filter {
        Some(Object::Array(items)) => items.as_slice(),
        Some(other) => std::slice::from_ref(other),
        None => &[],
    };
    items.iter().filter_map(|item| match item {
        Object::Name(name) => Some(name.as_bytes()),
        _ => None,
    })
}

/// Image codecs and their abbreviations (§7.4, Table 6; §8.9.7, Table 94).
fn image_codec(name: &[u8]) -> bool {
    matches!(
        name,
        b"DCTDecode" | b"DCT" | b"JPXDecode" | b"JBIG2Decode" | b"CCITTFaxDecode" | b"CCF"
    )
}

/// A classic table or an xref stream and their place in the file.
struct Part {
    start: usize,
    end: usize,
    entries: xref::Entries,
}

/// A section of the chain. A hybrid one is a table with an `/XRefStm` stream.
struct Section {
    dict: Dict,
    table: Option<Part>,
    stream: Option<(ObjId, Part)>,
    subsections: Vec<(u32, u32)>,
}

impl Section {
    fn parts(&self) -> impl Iterator<Item = &Part> {
        self.table
            .iter()
            .chain(self.stream.iter().map(|(_, part)| part))
    }

    fn start(&self) -> usize {
        self.parts().map(|part| part.start).next().unwrap_or(0)
    }

    fn kind(&self) -> SectionKind {
        match (&self.table, &self.stream) {
            (Some(_), Some((id, part))) => SectionKind::Hybrid {
                stream: *id,
                offset: part.start,
            },
            (None, Some((id, _))) => SectionKind::Stream(*id),
            _ => SectionKind::Table,
        }
    }
}

/// An entry after parsing a section. A service one closes the number like `f` but defines no body.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    Free(u16),
    Zero(u16),
    Service(u16),
    Live(Raw),
}

/// A body indexed by a non-service entry of the chain.
struct Found {
    head: Head,
    offset: usize,
    /// The newest section where an entry indexes the body.
    section: u32,
    live: bool,
    /// Taken out of the bodies.
    gone: bool,
    /// The end of the object and the stream data.
    end: Option<usize>,
    data: Option<Range<usize>>,
    /// Bytes up to the next boundary.
    limit: usize,
}

/// The place of a body by the entries.
struct Indexed {
    offset: usize,
    id: ObjId,
    /// The newest section that lists it.
    section: u32,
    /// The newest entry of the number is this one.
    live: bool,
}

impl Kept {
    /// The part of the charge that goes on with it.
    fn charge(&self) -> usize {
        self.entries.len().saturating_mul(ledger::KEPT)
    }
}

/// The base of the file offsets for a file with bytes before `%PDF-` (T7).
#[derive(Clone, Copy, Debug)]
enum Base {
    /// `%PDF-` at byte 0.
    Start,
    /// The bytes are read from `%` (`pct` bytes before it): offsets are from `%` (§7.5.2).
    Percent(usize),
    /// The whole file, offsets from byte 0; `%PDF-` at `pct`.
    Zero(usize),
}

/// The xref rebuild reason is a closed list. Set at the place of detection; an error without a
/// reason does not start a rebuild.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Cause {
    /// 1: no `startxref` or no number after it.
    NoStartxref,
    /// 2: `startxref` or `/Prev` is not at the start of a section or is past the end of the file.
    NotSection,
    /// 3: the section is unreadable.
    BadSection,
    /// 4: the entry of a live number is not at the `N G obj` header of this number.
    BadEntry,
    /// 5: the `/Root` of the trailer has no live entry.
    RootMissing,
    /// 6: `/Root` is not a catalog.
    RootNotCatalog,
}

impl Cause {
    fn text(self) -> &'static str {
        match self {
            Cause::NoStartxref => "no startxref",
            Cause::NotSection => "startxref or /Prev does not point to an xref section",
            Cause::BadSection => "xref section is unreadable",
            Cause::BadEntry => "xref entry does not point to the header of its object",
            Cause::RootMissing => "/Root has no in-use xref entry",
            Cause::RootNotCatalog => "/Root does not point to a catalog",
        }
    }
}

/// An open refusal along the chain and the rebuild reason, if there is one.
struct Failure {
    error: Error,
    cause: Option<Cause>,
    /// The sections read before a broken `/Prev`.
    kept: Option<Box<Kept>>,
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Failure {
            error,
            cause: None,
            kept: None,
        }
    }
}

/// The xref sections read whole before a `/Prev` that does not point to a section (no `xref`
/// keyword and no xref stream there) or lies outside the file. The rebuild keeps their entries
/// and scans only the numbers they do not list.
#[derive(Debug)]
pub(super) struct Kept {
    /// The newest entry of each number the kept sections list, in use or free (ISO 32000-2,
    /// 7.5.6): `Raw::Direct`, `Raw::Packed`, `Raw::Beyond` or `Raw::Free`. An entry at offset 0
    /// and a service entry are not kept: such a number is scanned as the rest.
    pub(super) entries: BTreeMap<u32, Raw>,
    /// The trailer of the newest section (of the table in a hybrid).
    pub(super) trailer: Dict,
    /// The offset of the newest section.
    pub(super) at: usize,
    /// What broke the chain.
    pub(super) cause: String,
}

struct Opener<'l> {
    ledger: &'l Ledger,
    bytes: Bytes,
    input: Bytes,
    limits: Limits,
    repair: Repair,
    /// The start of `%PDF-` in `bytes`: the bytes before it are not PDF and do not count as a gap.
    start: usize,
    warnings: Vec<Warning>,
    structural_left: usize,
    /// The shared counter of items of values parsed in full on open.
    items_left: usize,
    header: Version,
    /// The position of the last `startxref`: bodies and sections lie before it.
    marker: usize,
    xref: usize,
    /// Results of an indirect `/Length`: many streams refer to one body, and parsing the body takes
    /// as long as it has bytes. By the offset of the direct body of the target.
    lengths: BTreeMap<usize, Result<usize, Error>>,
    /// The same for a compressed target: the `/ObjStm` offset, the index and the number of the
    /// compressed object.
    packed_lengths: BTreeMap<(usize, u32, u32), Result<usize, Error>>,
    /// The rebuild reason found at a refusal (R3).
    cause: Option<Cause>,
    /// Rebuild: a body error is not an open refusal but an unreadable body (R3, 'Index', item 2).
    tolerant: bool,
    /// Unreadable bodies of the rebuild by number; with a readable table, the live bodies made
    /// unreadable by the kind `body`.
    unreadable: BTreeMap<u32, Error>,
    /// Bodies at a correct entry made unreadable by the kind `body`: offset → object (R5).
    lost: BTreeMap<usize, ObjId>,
    /// Positions of `endstream` and `endobj` for the frame repair (R4): one search per open.
    keywords: Option<scan::Keywords>,
    /// The sections read before a broken `/Prev`, set where the chain breaks.
    kept: Option<Box<Kept>>,
}

impl<'l> Opener<'l> {
    /// The rebuild reason of a `Malformed` error; the first one found stays.
    fn tag(&mut self, error: Error, cause: Cause) -> Error {
        if error.kind == ErrorKind::Malformed && self.cause.is_none() {
            self.cause = Some(cause);
        }
        error
    }

    fn new(
        input: Bytes,
        limits: &Limits,
        repair: Repair,
        base: Base,
        ledger: &'l Ledger,
    ) -> Result<Self, Failure> {
        let bytes = match base {
            Base::Percent(pct) => input.tail(pct),
            Base::Start | Base::Zero(_) => input.clone(),
        };
        let mut warnings = Vec::new();
        let start = match base {
            Base::Zero(pct) => pct,
            Base::Start | Base::Percent(_) => 0,
        };
        let header = read_header(
            bytes.get(start..).unwrap_or_default(),
            &mut warnings,
            repair,
        )
        .map_err(|error| error.offset(start))?;
        match base {
            Base::Start => {}
            Base::Percent(pct) => warnings.push(
                Warning::new(
                    "pdf.header",
                    format!("{pct} bytes before %PDF-; offsets are from % (§7.5.2)"),
                )
                .at(None, 0),
            ),
            Base::Zero(pct) => warnings.push(
                Warning::new(
                    "pdf.offset_base",
                    format!("xref offsets are from byte 0, not from %PDF- ({pct} bytes before it)"),
                )
                .at(None, pct),
            ),
        }
        let (xref, marker) = tail(&bytes, &mut warnings).map_err(|error| Failure {
            cause: (error.kind == ErrorKind::Malformed).then_some(Cause::NoStartxref),
            error,
            kept: None,
        })?;
        Ok(Self {
            ledger,
            structural_left: limits.structural_of(STRUCTURAL_BASE, input.len()),
            bytes,
            input,
            limits: *limits,
            repair,
            start,
            warnings,
            items_left: limits.value_items,
            header,
            marker,
            xref,
            lengths: BTreeMap::new(),
            packed_lengths: BTreeMap::new(),
            cause: None,
            tolerant: false,
            unreadable: BTreeMap::new(),
            lost: BTreeMap::new(),
            keywords: None,
            kept: None,
        })
    }

    fn structural_used(&self) -> usize {
        self.limits
            .structural_of(STRUCTURAL_BASE, self.input.len())
            .saturating_sub(self.structural_left)
    }

    /// Warnings of one body: their count grows with the bodies, so they are charged.
    fn warn(&mut self, warnings: Vec<Warning>, at: usize) -> Result<(), Error> {
        self.ledger.charge(ledger::WARNING, warnings.len(), at)?;
        self.warnings.extend(warnings);
        Ok(())
    }

    /// An indirect `/Length` that is an integer: its item goes back to `value_items`, which bounds
    /// values and not the count of streams, and its place is charged.
    fn length_read(&mut self, integer: bool, before: usize, at: usize) -> Result<(), Error> {
        if integer {
            self.items_left = before;
        }
        self.ledger.charge(ledger::LENGTH, 1, at)
    }

    fn run(mut self) -> Result<File, Failure> {
        match self.build() {
            Ok(file) => Ok(file),
            Err(error) => Err(Failure {
                error,
                cause: self.cause,
                kept: self.kept.take(),
            }),
        }
    }

    fn build(&mut self) -> Result<File, Error> {
        let mut sections = self.read_chain()?;
        let starts = sections
            .iter()
            .flat_map(Section::parts)
            .map(|part| part.start)
            .collect::<BTreeSet<_>>();
        let history = combined(&mut sections, &starts)?;
        let newest = sections
            .first()
            .ok_or_else(|| malformed("empty xref chain"))?;
        let at = newest.start();
        let size = required_int(&newest.dict, b"Size")
            .map_err(|error| self.tag(error.offset(at), Cause::BadSection))?;
        let size = u32::try_from(size)
            .map_err(|_| self.tag(malformed("invalid /Size").offset(at), Cause::BadSection))?;
        // T3, Table 15: a number greater than /Size is absent (the body stays part of the file
        // layout but does not serve as an object); a number equal to /Size is the kind `size`.
        let absent = |number: u32, kind: Kind| number > size && matches!(kind, Kind::Live(_));
        let mut index_size = size;
        if matches!(history.lookup(0, size), Some(Kind::Live(_))) {
            if !self.repair.contains(RepairKind::Size) {
                return Err(
                    malformed(format!("object number {size} is not less than /Size")).offset(at),
                );
            }
            self.warnings.push(
                Warning::new(
                    RepairKind::Size.code(),
                    format!("object number {size} equals /Size"),
                )
                .at(None, at),
            );
            index_size = size.saturating_add(1);
        }
        // The first of the absent numbers and their count.
        let above = history
            .newest()
            .filter(|&(number, kind)| absent(number, kind))
            .fold(None, |seen: Option<(u32, usize)>, (number, _)| {
                Some(seen.map_or((number, 1), |(first, count)| (first, count + 1)))
            });
        if let Some((first, count)) = above {
            self.warnings.push(
                Warning::new(
                    "pdf.size",
                    format!(
                        "numbers above /Size {size}: {} (first {first}); the objects are missing (Table 15)",
                        count
                    ),
                )
                .at(None, at),
            );
        }
        let live = || {
            history.newest().filter_map(|(number, kind)| match kind {
                Kind::Live(raw) => Some((number, raw)),
                _ => None,
            })
        };
        // An object stream numbered above /Size is ignored and missing, so its compressed objects
        // cannot be read: they stay out of the merged entries and of the container reading, kept in
        // their sections (`Index::above_size`).
        let far = live()
            .filter_map(|(number, raw)| match raw {
                Raw::Packed { stream, .. } if stream > size => Some((number, u64::from(stream))),
                Raw::Beyond { field, .. } => Some((number, field)),
                _ => None,
            })
            .collect::<BTreeMap<_, _>>();
        if let Some((first, stream)) = far.first_key_value() {
            self.warnings.push(
                Warning::new(
                    "pdf.size",
                    format!(
                        "compressed objects in object streams above /Size {size}: {} (first {first} 0, \
                         object stream {stream}); the objects are missing (Table 15)",
                        far.len()
                    ),
                )
                .at(None, at),
            );
        }
        if live().count() > self.limits.entries {
            return Err(limit("too many in-use xref objects"));
        }
        let root = root_of(&newest.dict)
            .map_err(|error| error.offset(at))
            .and_then(|root| {
                root.ok_or_else(|| {
                    malformed("no /Root reference in the trailer of the last section").offset(at)
                })
            })
            .map_err(|error| self.tag(error, Cause::RootMissing))?;
        if sections.len() == 1
            && newest.stream.is_none()
            && !matches!(newest.subsections.as_slice(), [(0, _)])
        {
            self.warnings.push(
                Warning::new(
                    "pdf.xref_subsection",
                    "a single-section file does not have exactly one subsection starting at 0",
                )
                .at(None, newest.start()),
            );
        }

        let mut found = self.read_bodies(&starts, &history)?;
        let containers = self.read_containers(&mut found, &history, &far, size)?;
        self.frame_streams(&mut found, &history, &containers)?;
        let orphans = self.check_layout(&sections, &found)?;

        // Index: entries by sections and the merged view.
        let entry = |kind: Kind| -> Result<Entry, Error> {
            Ok(match kind {
                Kind::Free(r#gen) => Entry::Free { r#gen },
                Kind::Zero(r#gen) => Entry::ZeroOffset { r#gen },
                Kind::Service(r#gen) => Entry::Service { r#gen },
                Kind::Live(Raw::Packed { stream, index }) => Entry::Packed { stream, index },
                // Only in its section: the entry is never merged (`far`), so `u32::MAX` names no
                // stream that is read; the field is in `Lazy::far`.
                Kind::Live(Raw::Beyond { index, .. }) => Entry::Packed {
                    stream: u32::MAX,
                    index,
                },
                Kind::Live(Raw::Direct { offset, r#gen }) if self.lost.contains_key(&offset) => {
                    Entry::Direct {
                        r#gen,
                        span: offset..offset,
                    }
                }
                Kind::Live(Raw::Direct { offset, r#gen }) => {
                    let body = found
                        .get(offset)
                        .ok_or_else(|| malformed("no verified object body"))?;
                    Entry::Direct {
                        r#gen,
                        span: body.head.start..body.end.unwrap_or(body.head.start),
                    }
                }
                Kind::Live(Raw::Free { r#gen }) => Entry::Free { r#gen },
                Kind::Live(Raw::Zero { r#gen }) => Entry::ZeroOffset { r#gen },
            })
        };
        // From a sorted iterator a map has full nodes.
        let entries = history
            .newest()
            .filter(|(number, kind)| !absent(*number, *kind) && !far.contains_key(number))
            .map(|(number, kind)| entry(kind).map(|entry| (number, entry)))
            .collect::<Result<BTreeMap<_, _>, _>>()?;
        // Bodies outside the sections above /Size with no entry: a reference reads null by the
        // standard, gs rebuilds the table and reads the body.
        let above = orphans
            .iter()
            .filter(|(id, _)| id.num >= size && !entries.contains_key(&id.num))
            .collect::<Vec<_>>();
        if let Some((first, offset)) = above.first() {
            self.warnings.push(
                Warning::new(
                    "pdf.by_standard",
                    format!(
                        "{} bodies outside the cross-reference sections have numbers above /Size \
                         and no entry, the first object {} {}: a reference to such a number reads \
                         as null (ISO 32000-2, 7.3.10; Table 15)",
                        above.len(),
                        first.num,
                        first.r#gen
                    ),
                )
                .at(None, **offset),
            );
        }
        let alive = match entries.get(&root.num) {
            Some(Entry::Direct { r#gen, .. }) => *r#gen == root.r#gen,
            Some(Entry::Packed { .. }) => root.r#gen == 0,
            _ => false,
        };
        if !alive {
            let error = malformed("/Root is missing from the verified objects").offset(at);
            return Err(self.tag(error, Cause::RootMissing));
        }
        // Reason 6 (R3): `/Root` is not a catalog. Checked only if a rebuild is possible: without
        // the kind `xref` the open result is the former one. A dictionary with `/Pages` is one
        // whatever its `/Type`: `/Root` says so (ISO 32000-2 Table 15).
        if self.repair.contains(RepairKind::Xref) {
            let mut items = self.limits.value_items;
            let parsed = match entries.get(&root.num) {
                Some(Entry::Packed { stream, index }) => container_offset(&history, 0, *stream)
                    .and_then(|offset| containers.get(&offset))
                    .map(|container| {
                        container.parse(
                            root,
                            *index,
                            &self.limits,
                            &mut items,
                            self.repair.contains(RepairKind::Number),
                        )
                    }),
                _ => found
                    .iter()
                    .find(|body| body.live && body.head.id == root)
                    .map(|body| {
                        indirect::parse_counted(
                            &self.bytes,
                            &body.head,
                            body.data.clone(),
                            &self.limits,
                            &mut items,
                            self.repair.contains(RepairKind::Number),
                        )
                    }),
            };
            let catalog = |body: &Body| {
                is_catalog(body)
                    || matches!(body, Body::Object(Object::Dict(dict)) if dict.contains_key(b"Pages"))
            };
            if !parsed.is_some_and(|parsed| parsed.is_ok_and(|parsed| catalog(&parsed.body))) {
                let error = malformed("/Root does not point to a catalog").offset(at);
                return Err(self.tag(error, Cause::RootNotCatalog));
            }
        }

        // The rows are freed with the last map made of them, before the bodies are copied.
        let mut rows = history.into_sections().into_iter().peekable();
        let mut revisions = Vec::with_capacity(sections.len());
        for (index, section) in (0u32..).zip(sections) {
            let entries = std::iter::from_fn(|| rows.next_if(|row| row.section == index))
                .map(|row| entry(row.kind).map(|entry| (row.number, entry)))
                .collect::<Result<BTreeMap<_, _>, _>>()?;
            revisions.push(Revision {
                offset: section.start(),
                kind: section.kind(),
                trailer: section.dict,
                entries,
            });
        }
        drop(rows);
        let owners = owners(&found);
        let length_holders = length_holders(&found);
        // A live body above `/Size` is absent.
        let located = found.located(|body| body.live && body.head.id.num <= size);
        let containers = containers
            .into_values()
            .map(|container| (container.id.num, container))
            .collect::<BTreeMap<_, _>>();
        let orphan_offsets = orphans
            .iter()
            .map(|(id, offset)| (id.num, *offset))
            .collect::<BTreeMap<_, _>>();
        Ok(File {
            header: self.header,
            index: Index {
                size: index_size,
                entries,
                revisions,
                orphans: orphans.into_keys().collect(),
            },
            root,
            warnings: std::mem::take(&mut self.warnings),
            structural_used: self.structural_used(),
            #[cfg(any(test, feature = "testing"))]
            index_charged: self.ledger.highest(),
            limits: self.limits.in_force(self.input.len()),
            given_bytes: self.limits.file_bytes,
            repair: self.repair,
            located,
            containers,
            owners,
            orphan_offsets,
            length_holders,
            unreadable: std::mem::take(&mut self.unreadable),
            lazy: Lazy {
                far,
                ..Lazy::default()
            },
            bytes: self.bytes.clone(),
            input: self.input.clone(),
            cache: Mutex::new(Cache::default()),
            external_files: ExternalFiles::Off,
            foreign: Vec::new(),
            #[cfg(any(test, feature = "testing"))]
            parses: Parses::default(),
        })
    }

    /// Sections from the last `startxref` along `/Prev`, the newest first.
    fn read_chain(&mut self) -> Result<Vec<Section>, Error> {
        let mut sections = Vec::new();
        let mut read = BTreeSet::new();
        let mut streams = BTreeSet::new();
        // Read parts of the chain, start → end. A section inside a read part or over it is a
        // refusal at once, not in `check_layout`: otherwise nested sections copy each other in the
        // trailers and memory grows by the number of sections times.
        let mut extents = BTreeMap::new();
        let mut parts = 0;
        let mut remaining = self.limits.chain_entries;
        let mut offset = self.xref;
        loop {
            let newest = sections.is_empty();
            if read.contains(&offset) {
                return Err(malformed("/Prev loop in the xref chain").offset(offset));
            }
            self.count_section(&mut parts)?;
            if offset >= self.marker {
                let error = malformed("xref section is outside the file").offset(offset);
                return Err(self.tag(error, Cause::NotSection));
            }
            inside(&extents, offset)?;
            // The `startxref` offset of the newest section may hold white space or the `%` of a
            // comment before the section, as gs reads it without a repair.
            let at = if newest {
                skip_blank(&self.bytes, offset, self.marker)
            } else {
                offset
            };
            let holds = if self.bytes.get(offset) == Some(&b'%') {
                "a comment"
            } else {
                "white-space"
            };
            let classic_at =
                (at < self.marker && keyword_at(&self.bytes, at, b"xref")).then_some(at);
            let section = if let Some(at) = classic_at {
                if at != offset {
                    self.warnings.push(
                        Warning::new(
                            "pdf.startxref",
                            format!("startxref points to {holds} before xref"),
                        )
                        .at(None, offset),
                    );
                }
                let table = xref::read_table_counted(
                    self.ledger,
                    self.repair.contains(RepairKind::XrefEntry),
                    &self.bytes,
                    at,
                    self.marker,
                    &self.limits,
                    &mut remaining,
                    &mut self.items_left,
                )
                .map_err(|error| self.tag(error, Cause::BadSection))?;
                cover(&mut extents, table.start, table.end)?;
                read.insert(offset);
                self.warnings.extend(table.warnings);
                if table.trailer.contains_key(b"Encrypt") {
                    return Err(encrypted());
                }
                let stream = match optional_int(&table.trailer, b"XRefStm")
                    .map_err(|e| e.offset(table.start))?
                {
                    // The same stream is already counted in a newer section.
                    Some(position) if streams.contains(&position) => None,
                    Some(position) => {
                        const NOT_STREAM: &str = "/XRefStm does not point to an xref stream";
                        if position >= self.marker {
                            return Err(malformed("/XRefStm is outside the file").offset(position));
                        }
                        if read.contains(&position) {
                            return Err(malformed(NOT_STREAM).offset(position));
                        }
                        self.count_section(&mut parts)?;
                        inside(&extents, position)?;
                        // `/XRefStm` off the mark — not measured, a refusal without a rebuild (R3).
                        let (id, dict, part) = self
                            .stream_section(position, NOT_STREAM, &mut remaining)
                            .inspect_err(|_| self.cause = None)?;
                        cover(&mut extents, part.start, part.end)?;
                        if let (Some(stream_root), Some(trailer_root)) =
                            (root_of(&dict)?, root_of(&table.trailer)?)
                            && stream_root != trailer_root
                        {
                            return Err(malformed(
                                "/Root of the /XRefStm stream does not match the /Root of the trailer",
                            )
                            .offset(position));
                        }
                        read.insert(position);
                        streams.insert(position);
                        // The `/Prev` of the stream dictionary in a hybrid file is not used (Table
                        // 17).
                        Some((id, part))
                    }
                    None => None,
                };
                Section {
                    dict: table.trailer,
                    table: Some(Part {
                        start: table.start,
                        end: table.end,
                        entries: table.entries,
                    }),
                    stream,
                    subsections: table.subsections,
                }
            } else {
                let message = if newest {
                    "no /XRef stream at the startxref offset"
                } else {
                    "/Prev does not point to an xref section"
                };
                // No xref stream after the white space or the comment: the refusal of the offset
                // itself, as before.
                let (id, dict, part) = self
                    .stream_section(at, message, &mut remaining)
                    .map_err(|error| match at != offset && error.message == message {
                        true => error.offset(offset),
                        false => error,
                    })
                    .or_else(|error| {
                        if !newest
                            && error.message == message
                            && self.cause == Some(Cause::NotSection)
                        {
                            self.keep(&mut sections, message)?;
                        }
                        Err(self.tag(error, Cause::BadSection))
                    })?;
                if at != offset {
                    self.warnings.push(
                        Warning::new(
                            "pdf.startxref",
                            format!("startxref points to {holds} before the xref stream"),
                        )
                        .at(None, offset),
                    );
                }
                cover(&mut extents, part.start, part.end)?;
                // A stream section is from PDF 1.5 (§7.5.8.1); the `/XRefStm` of a hybrid is
                // allowed at any 1.x.
                if !matches!(
                    self.header,
                    Version {
                        major: 1,
                        minor: 5..
                    } | Version { major: 2.., .. }
                ) {
                    self.warnings.push(
                        Warning::new("pdf.version", "xref stream with a header below PDF 1.5")
                            .at(Some(id), offset),
                    );
                }
                read.insert(offset);
                streams.insert(offset);
                Section {
                    dict,
                    table: None,
                    stream: Some((id, part)),
                    subsections: Vec::new(),
                }
            };
            let previous = optional_int(&section.dict, b"Prev")
                .map_err(|e| self.tag(e.offset(offset), Cause::BadSection))?;
            sections.push(section);
            let Some(previous) = previous else {
                return Ok(sections);
            };
            if previous >= self.marker {
                let error = malformed("/Prev is outside the file").offset(offset);
                self.keep(&mut sections, "/Prev is outside the file")?;
                return Err(self.tag(error, Cause::NotSection));
            }
            offset = previous;
        }
    }

    /// Remember the sections read whole before the broken `/Prev` for the rebuild. The newest
    /// entry of a number wins (§7.5.6); sections whose table and `/XRefStm` conflict are not
    /// kept (the whole rebuild, as before).
    fn keep(&mut self, sections: &mut [Section], cause: &str) -> Result<(), Error> {
        let rows = sections
            .iter()
            .flat_map(Section::parts)
            .map(|part| part.entries.len());
        let count = rows.sum();
        let Some((at, trailer)) = sections
            .first()
            .map(|newest| (newest.start(), newest.dict.clone()))
        else {
            return Ok(());
        };
        self.ledger.charge(ledger::KEPT, count, at)?;
        let starts = sections
            .iter()
            .flat_map(Section::parts)
            .map(|part| part.start)
            .collect::<BTreeSet<_>>();
        let Ok(history) = combined(sections, &starts) else {
            return Ok(());
        };
        let raw = |kind| match kind {
            Kind::Free(r#gen) => Some(Raw::Free { r#gen }),
            // A `Beyond` entry is kept, and the rebuild reads it as the chain does: missing,
            // never scanned.
            Kind::Live(raw @ (Raw::Direct { .. } | Raw::Packed { .. } | Raw::Beyond { .. })) => {
                Some(raw)
            }
            Kind::Live(Raw::Free { .. } | Raw::Zero { .. }) | Kind::Zero(_) | Kind::Service(_) => {
                None
            }
        };
        self.kept = Some(Box::new(Kept {
            entries: history
                .newest()
                .filter_map(|(number, kind)| Some((number, raw(kind)?)))
                .collect(),
            trailer,
            at,
            cause: cause.to_string(),
        }));
        Ok(())
    }

    fn count_section(&self, parts: &mut usize) -> Result<(), Error> {
        if *parts >= self.limits.sections {
            return Err(limit("xref section limit exceeded"));
        }
        *parts += 1;
        Ok(())
    }

    /// An xref stream section at `offset`; otherwise an error with the text `message`.
    fn stream_section(
        &mut self,
        offset: usize,
        message: &str,
        remaining: &mut usize,
    ) -> Result<(ObjId, Dict, Part), Error> {
        let not_section = || malformed(message).offset(offset);
        let head = match indirect::scan(&self.bytes, offset, self.marker, None, false) {
            Ok((head, _)) => head,
            Err(error) if error.kind == ErrorKind::Malformed => {
                return Err(self.tag(not_section(), Cause::NotSection));
            }
            Err(error) => return Err(error),
        };
        let id = Some(head.id);
        let HeadKind::Stream {
            dict: range,
            keyword,
            ..
        } = head.kind.clone()
        else {
            return Err(self.tag(not_section(), Cause::NotSection));
        };
        let (dict, warnings) = indirect::dictionary(
            &self.bytes,
            range.clone(),
            id,
            &self.limits,
            &mut self.items_left,
        )?;
        if !direct_name(&dict, b"Type", b"XRef") {
            return Err(self.tag(not_section(), Cause::NotSection));
        }
        self.warnings.extend(warnings);
        let place = |error: Error| error.at(id, range.start);
        if dict.contains_key(b"Encrypt") {
            return Err(encrypted().at(id, range.start));
        }
        if dict.contains_key(b"XRefStm") {
            return Err(place(unsupported("/XRefStm in an xref stream dictionary")));
        }
        external(&dict).map_err(place)?;
        let size = required_int(&dict, b"Size").map_err(place)?;
        if size > self.limits.entries.saturating_add(1) {
            return Err(place(limit("invalid /Size of the xref stream")));
        }
        let size =
            u32::try_from(size).map_err(|_| place(limit("invalid /Size of the xref stream")))?;
        let layout =
            xref::stream_layout(&dict, size, self.limits.entries.min(*remaining)).map_err(place)?;
        self.ledger
            .charge(ledger::ROW, layout.count(), range.start)
            .map_err(place)?;
        // `/Filter` and `/DecodeParms` are direct (§7.5.8.2). An xref stream with an unknown filter
        // is unreadable (cause 3); so is one that names `/Crypt` ("shall not have a Filter entry
        // that specifies a Crypt filter", §7.5.8.2). The error stays `pdf.unsupported`, with the
        // kind `xref` a rebuild.
        let filter = xref::direct(&dict, b"Filter").map_err(place)?;
        let parms = xref::direct(&dict, b"DecodeParms").map_err(place)?;
        let route =
            structural_route(filter, parms, "xref stream", Some(layout.row)).map_err(|error| {
                let unreadable = xref::unknown_filter(filter).is_some()
                    || filter_names(filter).any(|name| name == b"Crypt");
                if unreadable && self.cause.is_none() {
                    self.cause = Some(Cause::BadSection);
                }
                place(error)
            })?;
        let length = required_int(&dict, b"Length").map_err(place)?;
        let frame = indirect::frame(
            &self.bytes,
            &head,
            keyword,
            length,
            self.marker,
            Closing::Section,
        )?;
        self.warnings.extend(frame.warnings);
        let expected = layout.expected().ok_or_else(structural_limit)?;
        let bytes = self.bytes.clone();
        let data = bytes.get(frame.data.clone()).unwrap_or_default();
        let decoded = match &route {
            Route::Present { flate } => {
                self.structural(data, *flate, Some(expected), id, frame.data.start)
            }
            Route::General(chain) => {
                self.structural_chain(data, chain, Some(expected), id, frame.data.start)
            }
        }
        .map_err(|error| error.at(id, frame.data.start))?;
        let (entries, warnings) =
            xref::stream_entries(self.ledger, range.start, &decoded, &layout).map_err(place)?;
        // Entry warnings are at the start of the xref stream.
        self.warnings
            .extend(warnings.into_iter().map(|w| w.at(id, frame.data.start)));
        *remaining = remaining.saturating_sub(entries.len());
        Ok((
            head.id,
            dict,
            Part {
                start: offset,
                end: frame.end,
                entries,
            },
        ))
    }

    /// Structural decoding counted in the budget `Limits::structural`. The warnings get the object
    /// `id` and the data offset `at`.
    fn structural(
        &mut self,
        data: &[u8],
        flate: bool,
        expected: Option<usize>,
        id: Option<ObjId>,
        at: usize,
    ) -> Result<Vec<u8>, Error> {
        if expected.is_some_and(|size| size > self.structural_left) {
            return Err(structural_limit());
        }
        let decoded = if flate {
            let mut out = Vec::new();
            let cap = expected.unwrap_or(self.structural_left);
            let adler32 = self.repair.contains(RepairKind::Adler32);
            let warnings = filter::inflate_structural(
                data,
                cap,
                |block| out.extend_from_slice(block),
                adler32,
            )
            .map_err(|error| match (error.kind, expected) {
                (ErrorKind::Limit, Some(_)) => malformed("decoded xref size exceeds /W and /Index"),
                (ErrorKind::Limit, None) => structural_limit(),
                _ => error,
            })?;
            self.warnings
                .extend(warnings.into_iter().map(|warning| warning.at(id, at)));
            out
        } else {
            data.to_vec()
        };
        if expected.is_some_and(|size| size != decoded.len()) {
            return Err(malformed("decoded xref size does not match /W and /Index"));
        }
        self.structural_left = self
            .structural_left
            .checked_sub(decoded.len())
            .ok_or_else(structural_limit)?;
        Ok(decoded)
    }

    /// The same through the general decoder: the output of every link of the chain counts in
    /// `Limits::structural`. `expected` is the size of an xref stream by `/W` and `/Index`: the
    /// decoded size must equal it, and the last link is capped by the size before the predictor
    /// (PNG: a tag byte per predictor row).
    fn structural_chain(
        &mut self,
        data: &[u8],
        chain: &Chain,
        expected: Option<usize>,
        id: Option<ObjId>,
        at: usize,
    ) -> Result<Vec<u8>, Error> {
        if expected.is_some_and(|size| size > self.structural_left) {
            return Err(structural_limit());
        }
        let xref_size = match (expected, chain.predictor) {
            (Some(size), Some(predictor)) if predictor.kind == PredictorKind::Png => {
                let row = predictor.row_bytes();
                let rows = (size as u64).div_ceil(row.max(1));
                Some(
                    rows.checked_mul(row + 1)
                        .and_then(|bytes| usize::try_from(bytes).ok())
                        .ok_or_else(structural_limit)?,
                )
            }
            (expected, _) => expected,
        };
        let mut work = Work::new(self.structural_left);
        let result = filter::decode_structural(
            data,
            &chain.filters,
            &chain.params,
            chain.predictor,
            xref_size,
            &mut work,
            self.repair.contains(RepairKind::Adler32),
        );
        self.structural_left = work.left();
        let (decoded, warnings) = result.map_err(|error| match error.kind {
            ErrorKind::Limit => structural_limit(),
            _ => error,
        })?;
        self.warnings
            .extend(warnings.into_iter().map(|warning| warning.at(id, at)));
        if chain.real_predictor {
            self.warnings.push(
                Warning::new("pdf.predictor_real", "/Predictor in fractional notation").at(id, at),
            );
        }
        self.warnings
            .extend(chain.warnings.iter().map(|w| w.clone().at(id, at)));
        if expected.is_some_and(|size| size != decoded.len()) {
            return Err(malformed("decoded xref size does not match /W and /Index"));
        }
        Ok(decoded)
    }

    /// All bodies indexed by non-service entries of the chain: live, replaced and deleted. Here —
    /// the boundary of the value; the stream frames come later.
    fn read_bodies(
        &mut self,
        starts: &BTreeSet<usize>,
        history: &History,
    ) -> Result<FoundBodies, Error> {
        let indexed = self.indexed(history)?;
        // The body of an entry runs to the next table offset, the start of a section or
        // `startxref`.
        let marker = self.marker;
        let next_boundary = |index: usize, offset: usize| {
            let section = starts.range(offset + 1..).next().copied();
            let body = indexed.get(index + 1).map(|next| next.offset);
            let next = section.unwrap_or(marker).min(body.unwrap_or(marker));
            next.min(marker)
        };
        // Reason 4 of R3 comes before the body errors: an entry off the header splits a foreign
        // body at the boundary, and its error ('no endobj') would hide the reason (`inc_upd_bad`).
        // Only with the kind `xref`: without it the refusal and its text are the former ones. The
        // lexer and the header go to the next boundary, as in the body parse below (R8): without it
        // the entries of different sections inside one long run of white space or a comment would
        // each pass through it anew.
        if self.repair.contains(RepairKind::Xref) {
            for (index, &Indexed { offset, id, .. }) in indexed.iter().enumerate() {
                if offset >= marker {
                    continue;
                }
                let source = self
                    .bytes
                    .get(..next_boundary(index, offset))
                    .unwrap_or_default();
                let at = {
                    let mut lexer = Lexer::new(source, offset);
                    lexer.skip_trivia();
                    lexer.position()
                };
                if header_at(source, at).is_none_or(|head| head.num != id.num) {
                    let error = malformed("xref entry does not point to an object header")
                        .at(Some(id), offset);
                    return Err(self.tag(error, Cause::BadEntry));
                }
            }
        }
        let mut found = Vec::with_capacity(indexed.len());
        for (index, body) in indexed.iter().enumerate() {
            let &Indexed {
                offset,
                id,
                section,
                live,
            } = body;
            if offset >= marker {
                let error =
                    malformed("xref object offset is outside the file").at(Some(id), offset);
                return Err(self.tag(error, Cause::BadEntry));
            }
            let next = next_boundary(index, offset);
            let fix = Fix::of(self.repair);
            let scanned = indirect::scan_with(&self.bytes, offset, next, Some(id), true, fix);
            let (head, warnings) = match scanned {
                Ok(scanned) => scanned,
                Err(error) => {
                    // Reason 4 is only a header of another number or not a header; an error inside
                    // the body and the generation (T2) do not start a rebuild. The pass without a
                    // boundary here is one per open: a return follows it.
                    let at = {
                        let mut lexer = Lexer::new(&self.bytes, offset);
                        lexer.skip_trivia();
                        lexer.position()
                    };
                    if header_at(&self.bytes, at).is_none_or(|head| head.num != id.num) {
                        return Err(self.tag(error, Cause::BadEntry));
                    }
                    // The header of the entry is in place, the body cannot be read after the
                    // boundary kinds — with `body` the number is unreadable.
                    if self.repair.contains(RepairKind::Body) && error.kind == ErrorKind::Malformed
                    {
                        let text = format!(
                            "object {} {}: body at a correct xref entry cannot be read ({}); the \
                             object is unreadable",
                            id.num, id.r#gen, error.message
                        );
                        // The refusal itself is kept too.
                        self.ledger.charge(ledger::WARNING, 1, offset)?;
                        self.warn(
                            vec![Warning::new(RepairKind::Body.code(), text).at(Some(id), offset)],
                            offset,
                        )?;
                        if live {
                            self.unreadable.insert(id.num, error);
                        }
                        self.lost.insert(offset, id);
                        continue;
                    }
                    return Err(error);
                }
            };
            self.warn(warnings, offset)?;
            let end = match head.kind {
                HeadKind::Plain { end } => Some(end),
                HeadKind::Stream { .. } => None,
            };
            found.push(Found {
                head,
                offset,
                section,
                live,
                gone: false,
                end,
                data: None,
                limit: next,
            });
        }
        Ok(FoundBodies::of(found))
    }

    /// The offsets of the bodies the entries of the chain index, in ascending order, each with the
    /// newest section that lists it.
    fn indexed(&mut self, history: &History) -> Result<Vec<Indexed>, Error> {
        let mut indexed = Vec::new();
        indexed.reserve_exact(
            history
                .rows()
                .iter()
                .filter(|row| matches!(row.kind, Kind::Live(Raw::Direct { .. })))
                .count(),
        );
        let mut before = None;
        for row in history.rows() {
            let newest = before.replace(row.number) != Some(row.number);
            if let Kind::Live(Raw::Direct { offset, r#gen }) = row.kind {
                indexed.push(Indexed {
                    offset,
                    id: ObjId::new(row.number, r#gen),
                    section: row.section,
                    live: newest,
                });
            }
        }
        // The order of the rows within an offset stays: by number, then by section.
        let key = |body: &Indexed| (body.offset, body.id.num, body.section);
        if !indexed.is_sorted_by_key(key) {
            indexed.sort_unstable_by_key(key);
        }
        // The refusal names the first row that repeats the offset of another object.
        let conflict = indexed
            .chunk_by(|a, b| a.offset == b.offset)
            .filter_map(|same| {
                let first = same.first()?.id;
                same.iter().find(|body| body.id != first)
            })
            .min_by_key(|body| (body.id.num, body.section))
            .map(|body| body.offset);
        if let Some(offset) = conflict {
            let error = malformed("one offset under different object numbers").offset(offset);
            return Err(self.tag(error, Cause::BadEntry));
        }
        indexed.dedup_by_key(|body| body.offset);
        let at = indexed.first().map_or(0, |body| body.offset);
        self.ledger.charge(ledger::BODY, indexed.len(), at)?;
        Ok(indexed)
    }

    /// Only `/ObjStm` with live compressed objects are decoded; they are checked against the
    /// `/Size` of the last section. Dead `/ObjStm` are checked only as bodies.
    fn read_containers(
        &mut self,
        found: &mut FoundBodies,
        history: &History,
        far: &BTreeMap<u32, u64>,
        size: u32,
    ) -> Result<BTreeMap<usize, Arc<Container>>, Error> {
        let missing = || malformed("xref entry refers to a missing /ObjStm");
        let mut containers = BTreeMap::new();
        let mut members = 0;
        for (number, kind) in history.newest() {
            let Kind::Live(Raw::Packed { stream, index }) = kind else {
                continue;
            };
            if far.contains_key(&number) {
                continue;
            }
            let id = Some(ObjId::new(number, 0));
            let offset = container_offset(history, 0, stream).ok_or_else(|| missing().at(id, 0))?;
            if let Slot::Vacant(slot) = containers.entry(offset) {
                let container = self.read_container(found, history, offset, size, &mut members)?;
                slot.insert(Arc::new(container));
            }
            let container = containers.get(&offset).ok_or_else(missing)?;
            if container.dropped {
                continue;
            }
            container
                .member(number, index)
                .map_err(|error| error.at(id, offset))?;
        }
        Ok(containers)
    }

    fn read_container(
        &mut self,
        found: &mut FoundBodies,
        history: &History,
        offset: usize,
        size: u32,
        members: &mut usize,
    ) -> Result<Container, Error> {
        let missing = || malformed("xref entry refers to a missing /ObjStm");
        let body = found.get(offset).ok_or_else(|| missing().offset(offset))?;
        let id = body.head.id;
        let place = |error: Error| error.at(Some(id), offset);
        let HeadKind::Stream {
            dict: range,
            keyword,
            length,
        } = body.head.kind.clone()
        else {
            return Err(place(missing()));
        };
        let (dict, warnings) = indirect::dictionary(
            &self.bytes,
            range,
            Some(id),
            &self.limits,
            &mut self.items_left,
        )?;
        if !direct_name(&dict, b"Type", b"ObjStm") {
            return Err(place(missing()));
        }
        self.warnings.extend(warnings);
        if id.r#gen != 0 {
            return Err(place(malformed("/ObjStm generation must be zero")));
        }
        external(&dict).map_err(place)?;
        let count = required_int(&dict, b"N").map_err(place)?;
        objstm::count_members(members, count, &self.limits).map_err(place)?;
        self.ledger
            .charge(ledger::CONTAINER, 1, offset)
            .and_then(|()| self.ledger.charge(ledger::MEMBER, count, offset))
            .map_err(place)?;
        let first = required_int(&dict, b"First").map_err(place)?;
        // `/Length` is a direct integer or a reference to a direct, not compressed, integer entry.
        let length = match length {
            Length::Direct(length) => length,
            Length::Ref(target) => self.direct_integer(found, history, 0, target)?,
            Length::Missing => return Err(indirect::missing_length(&body.head)),
        };
        let limit = body.limit;
        let head = body.head.clone();
        let frame = indirect::frame(&self.bytes, &head, keyword, length, limit, Closing::Endobj)?;
        self.warn(frame.warnings, offset)?;
        if let Some(body) = found.get_mut(offset) {
            body.end = Some(frame.end);
            body.data = Some(frame.data.clone());
        }
        // Either value may be a reference (§7.5.7: "the regular keys for streams").
        let filter = self
            .objstm_value(found, history, &dict, b"Filter")
            .map_err(place)?;
        let parms = self
            .objstm_value(found, history, &dict, b"DecodeParms")
            .map_err(place)?;
        let (filter, parms) = (filter.as_ref(), parms.as_ref());
        let route = match structural_route(filter, parms, "object stream", None) {
            Ok(route) => route,
            Err(error) => {
                // An unknown filter with the kind `objstm` — the stream gives no objects; its
                // compressed objects read as undefined ones (§7.3.10).
                let Some(name) = xref::unknown_filter(filter)
                    .filter(|_| self.repair.contains(RepairKind::Objstm))
                else {
                    return Err(place(error));
                };
                self.warnings.push(
                    Warning::new(
                        RepairKind::Objstm.code(),
                        format!(
                            "object stream {} {} has the unknown filter /{}: its compressed \
                             objects are not read, a reference to one is null (§7.3.10)",
                            id.num,
                            id.r#gen,
                            quote(name)
                        ),
                    )
                    .at(Some(id), offset),
                );
                return Ok(Container::dropped(id, offset));
            }
        };
        let bytes = self.bytes.clone();
        let data = bytes.get(frame.data.clone()).unwrap_or_default();
        let at = frame.data.start;
        let (decoded, ended) = match &route {
            Route::Present { flate: true } => self.inflate_objstm(data, id, at),
            Route::Present { flate: false } => self
                .structural(data, false, None, Some(id), at)
                .map(|decoded| (decoded, None)),
            Route::General(chain) => self.objstm_chain(data, chain, id, at),
        }
        .map_err(|error| error.at(Some(id), at))?;
        let chain = matches!(route, Route::General(_));
        match ended {
            Some(error) => self.read_broken(id, offset, decoded, count, first, size, error, chain),
            None => objstm::read(id, offset, decoded, count, first, size, false).map_err(place),
        }
    }

    /// An `/ObjStm` under a general chain. FlateDecode under a PNG predictor or after
    /// ASCIIHexDecode whose deflate data fail after whole predictor rows gives the bytes
    /// before the break and the inflater's refusal (`Some(Some(refusal))`, for
    /// [`Opener::read_broken`]); every other chain and break is read or refused as a whole.
    fn objstm_chain(
        &mut self,
        data: &[u8],
        chain: &Chain,
        id: ObjId,
        at: usize,
    ) -> Result<(Vec<u8>, Option<Option<Error>>), Error> {
        if !filter::breaks_like_flate(&chain.filters, chain.predictor) {
            return self
                .structural_chain(data, chain, None, Some(id), at)
                .map(|decoded| (decoded, None));
        }
        let mut work = Work::new(self.structural_left);
        let result = filter::decode_structural_broken(
            data,
            &chain.filters,
            &chain.params,
            chain.predictor,
            &mut work,
            self.repair.contains(RepairKind::Adler32),
        );
        self.structural_left = work.left();
        let (decoded, warnings, broken) = result.map_err(|error| match error.kind {
            ErrorKind::Limit => structural_limit(),
            _ => error,
        })?;
        self.warnings
            .extend(warnings.into_iter().map(|warning| warning.at(Some(id), at)));
        if chain.real_predictor {
            self.warnings.push(
                Warning::new("pdf.predictor_real", "/Predictor in fractional notation")
                    .at(Some(id), at),
            );
        }
        self.warnings
            .extend(chain.warnings.iter().map(|w| w.clone().at(Some(id), at)));
        Ok((decoded, broken.map(|error| Some(error.at(Some(id), at)))))
    }

    /// The only filter of an `/ObjStm` is FlateDecode with no predictor: the bytes inflated and how
    /// the data broke. `Some(Some(refusal))` — the inflater reported a data error, with every set:
    /// the bytes are those before it, and `refusal` is its error at the start of the stream data,
    /// the answer where the stream is not read. `Some(None)` — with the kind `objstm`, the data
    /// ended early (`pdf.flate_truncated`).
    fn inflate_objstm(
        &mut self,
        data: &[u8],
        id: ObjId,
        at: usize,
    ) -> Result<(Vec<u8>, Option<Option<Error>>), Error> {
        let mut out = Vec::new();
        let cap = self.structural_left;
        let result = filter::inflate_structural(
            data,
            cap,
            |block| out.extend_from_slice(block),
            self.repair.contains(RepairKind::Adler32),
        );
        let ended = match result {
            Ok(warnings) => {
                let truncated = warnings
                    .iter()
                    .any(|warning| warning.code == "pdf.flate_truncated");
                self.warnings
                    .extend(warnings.into_iter().map(|w| w.at(Some(id), at)));
                // Data that end early go to `read_broken` with every set.
                truncated.then_some(None)
            }
            Err(error) if filter::inflater_error(&error) => Some(Some(error.at(Some(id), at))),
            Err(error) if error.kind == ErrorKind::Limit => return Err(structural_limit()),
            Err(error) => return Err(error),
        };
        self.structural_left = self
            .structural_left
            .checked_sub(out.len())
            .ok_or_else(structural_limit)?;
        Ok((out, ended))
    }

    /// An `/ObjStm` whose FlateDecode data breaks. `data` is every byte inflated before the
    /// break; `error`: the refusal of the inflater that reported a data error, otherwise the data
    /// ended early (only with the kind `objstm`). Every compressed object is read once from its
    /// extent in `data`, each against a `Limits::value_items` of its own (not the open counter: a
    /// file the default set reads must not hit a limit here), and kept when its value reads whole
    /// or hits a limit (it is refused when fetched); after a data error a number that ends at the
    /// last byte of `data` is lost too.
    ///
    ///
    /// A data error with every object kept is read with every set as a whole stream, with the
    /// warning `pdf.flate_broken` and no repair. A stream that loses an object, or whose pairs do
    /// not read, is read with the kind `objstm` (`pdf.repair_objstm`; pairs that do not read give
    /// no objects) and is the inflater's refusal without it. Data that ends early with every
    /// object whole reads as before, with no repair warning.
    ///
    /// `chain`: the stream is under a PNG predictor or a chain: only a data error with every
    /// object kept is read; any other break is the inflater's refusal with every set.
    #[allow(clippy::too_many_arguments)]
    fn read_broken(
        &mut self,
        id: ObjId,
        offset: usize,
        data: Vec<u8>,
        count: usize,
        first: usize,
        size: u32,
        error: Option<Error>,
        chain: bool,
    ) -> Result<Container, Error> {
        let kind = self.repair.contains(RepairKind::Objstm) && !chain;
        let warning = |code: &'static str, outcome: String| {
            Warning::new(
                code,
                format!(
                    "object stream {} {}: FlateDecode data breaks{outcome}",
                    id.num, id.r#gen
                ),
            )
            .at(Some(id), offset)
        };
        let partly = |kept: usize| {
            format!(
                ": {kept} of {count} compressed objects are read, a reference to another is null \
                 (§7.3.10)"
            )
        };
        let repaired = RepairKind::Objstm.code();
        let mut container = match objstm::read(id, offset, data, count, first, size, true) {
            Ok(container) => container,
            // Pairs that do not read: the object list itself is lost.
            Err(pairs) if !kind => return Err(error.unwrap_or(pairs.at(Some(id), offset))),
            Err(_) => {
                self.warnings.push(warning(repaired, partly(0)));
                return Ok(Container::dropped(id, offset));
            }
        };
        let numbers = self.repair.contains(RepairKind::Number);
        for index in 0..u32::try_from(count).unwrap_or(u32::MAX) {
            if container.lost.contains(&index) {
                continue;
            }
            let whole = container.whole(index, &self.limits, numbers);
            if whole.is_none_or(|last_number| last_number && error.is_some()) {
                container.lost.insert(index);
            }
        }
        match (container.lost.len(), error) {
            (0, None) => {}
            // Nothing is lost: no kind is asked and nothing is repaired.
            (0, Some(_)) => self.warnings.push(warning(
                "pdf.flate_broken",
                format!(" after its last compressed object: all {count} are read"),
            )),
            (_, Some(refusal)) if chain => return Err(refusal),
            // Without the kind the file opens; a lost object refuses when read.
            (lost, _) if !kind => {
                container.unkinded = true;
                self.warnings.push(warning(
                    "pdf.flate_broken",
                    format!(
                        ": {} of {count} compressed objects are read; reading another needs kind \
                         objstm{}",
                        count - lost,
                        hint(RepairKind::Objstm)
                    ),
                ));
            }
            (lost, _) => self.warnings.push(warning(repaired, partly(count - lost))),
        }
        Ok(container)
    }

    /// `/Filter` or `/DecodeParms` of an `/ObjStm`: the value itself or, by a reference, the value
    /// of a live, uncompressed, plain object, found as the target of an indirect `/Length` is.
    /// Another target is `pdf.unsupported` naming the reference.
    fn objstm_value(
        &mut self,
        found: &FoundBodies,
        history: &History,
        dict: &Dict,
        key: &[u8],
    ) -> Result<Option<Object>, Error> {
        let Some(Object::Ref(target)) = dict.get(key) else {
            return Ok(dict.get(key).cloned());
        };
        let unresolved = || {
            unsupported(format!(
                "/{} {} {} R of the object stream does not point to a plain uncompressed object",
                quote(key),
                target.num,
                target.r#gen
            ))
        };
        let body = match history.lookup(0, target.num) {
            Some(Kind::Live(Raw::Direct { offset, r#gen })) if r#gen == target.r#gen => {
                found.get(offset).ok_or_else(unresolved)?
            }
            _ => return Err(unresolved()),
        };
        if !matches!(body.head.kind, HeadKind::Plain { .. }) {
            return Err(unresolved());
        }
        let parsed = indirect::parse_counted(
            &self.bytes,
            &body.head,
            None,
            &self.limits,
            &mut self.items_left,
            false,
        )?;
        self.warnings.extend(parsed.warnings);
        match parsed.body {
            Body::Object(object) => Ok(Some(object)),
            Body::Stream(_) => Err(unresolved()),
        }
    }

    /// The integer of a direct, not compressed, object `target` as the section `view` sees it.
    fn direct_integer(
        &mut self,
        found: &FoundBodies,
        history: &History,
        view: u32,
        target: ObjId,
    ) -> Result<usize, Error> {
        let unresolved = || malformed("indirect /Length did not resolve to an integer");
        let body = match history.lookup(view, target.num) {
            Some(Kind::Live(Raw::Direct { offset, r#gen })) if r#gen == target.r#gen => {
                found.get(offset).ok_or_else(unresolved)?
            }
            _ => return Err(unresolved().at(Some(target), 0)),
        };
        if !matches!(body.head.kind, HeadKind::Plain { .. }) {
            return Err(unresolved().at(Some(target), body.offset));
        }
        if let Some(known) = self.lengths.get(&body.offset) {
            return known.clone();
        }
        let before = self.items_left;
        let mut integer = false;
        let result = indirect::parse_counted(
            &self.bytes,
            &body.head,
            None,
            &self.limits,
            &mut self.items_left,
            false,
        )
        .and_then(|parsed| {
            self.warn(parsed.warnings, body.offset)?;
            match parsed.body {
                Body::Object(Object::Int(value)) => {
                    integer = true;
                    usize::try_from(value).map_err(|_| unresolved().at(Some(target), body.offset))
                }
                _ => Err(unresolved().at(Some(target), body.offset)),
            }
        });
        self.length_read(integer, before, body.offset)?;
        self.lengths.insert(body.offset, result.clone());
        result
    }

    /// Stream frames. The indirect `/Length` of a live body is resolved by the final set, of a dead
    /// one — by the newest indexing section and the older ones.
    fn frame_streams(
        &mut self,
        found: &mut FoundBodies,
        history: &History,
        containers: &BTreeMap<usize, Arc<Container>>,
    ) -> Result<(), Error> {
        let offsets = found
            .iter()
            .filter(|body| body.end.is_none())
            .map(|body| body.offset)
            .collect::<Vec<_>>();
        // The bodies pay by ascending offset, the order of `found`.
        let mut room = indirect::room(self.bytes.len());
        for offset in offsets {
            let Some(body) = found.get(offset) else {
                continue;
            };
            let HeadKind::Stream {
                keyword, length, ..
            } = body.head.kind.clone()
            else {
                continue;
            };
            let view = if body.live { 0 } else { body.section };
            let (head, limit) = (body.head.clone(), body.limit);
            let length = match length {
                Length::Direct(length) => Ok(length),
                Length::Ref(target) => self
                    .length_of(found, history, containers, view, target)
                    .map_err(|error| error.at(Some(head.id), head.start)),
                Length::Missing => Err(indirect::missing_length(&head)),
            };
            let fix = Fix::of(self.repair);
            let (bytes, limits, keywords) = (&self.bytes, &self.limits, &mut self.keywords);
            let ledger = self.ledger;
            // Positions of `endstream` — one search per open, only if the frame did not match (R8).
            let mut find = |word: Word, at: usize| -> Result<Option<usize>, Error> {
                if keywords.is_none() {
                    *keywords = Some(scan::Keywords::find(bytes, 0, limits, ledger)?);
                }
                Ok(keywords
                    .as_ref()
                    .and_then(|keywords| keywords.from(word, at)))
            };
            // With a readable table the body does not go past the next table offset (T9).
            let reach = match self.tolerant {
                true => Reach::Scan(&mut room),
                false => Reach::Table,
            };
            let frame =
                indirect::frame_fixed(bytes, &head, keyword, length, limit, reach, fix, &mut find);
            let frame = match frame {
                Ok(frame) => frame,
                // Rebuild: an unreadable body, not an open refusal (R3, 'Index', item 2).
                Err(error) if self.tolerant && error.kind == ErrorKind::Malformed => {
                    self.ledger.charge(ledger::WARNING, 1, offset)?;
                    self.unreadable.insert(head.id.num, error);
                    found.remove(offset);
                    continue;
                }
                Err(error) => return Err(error),
            };
            self.warn(frame.warnings, offset)?;
            if let Some(body) = found.get_mut(offset) {
                body.end = Some(frame.end);
                body.data = Some(frame.data);
            }
        }
        Ok(())
    }

    fn length_of(
        &mut self,
        found: &FoundBodies,
        history: &History,
        containers: &BTreeMap<usize, Arc<Container>>,
        view: u32,
        target: ObjId,
    ) -> Result<usize, Error> {
        let unresolved = || malformed("indirect /Length did not resolve to an integer");
        match history.lookup(view, target.num) {
            Some(Kind::Live(Raw::Direct { .. })) => {
                self.direct_integer(found, history, view, target)
            }
            Some(Kind::Live(Raw::Packed { stream, index })) if target.r#gen == 0 => {
                let (offset, container) = container_offset(history, view, stream)
                    .and_then(|offset| containers.get_key_value(&offset))
                    .filter(|(_, container)| {
                        !container.gone(index) && container.refused(target, index).is_none()
                    })
                    .ok_or_else(unresolved)?;
                let key = (*offset, index, target.num);
                if let Some(known) = self.packed_lengths.get(&key) {
                    return known.clone();
                }
                let before = self.items_left;
                let mut integer = false;
                let result = container
                    .parse(target, index, &self.limits, &mut self.items_left, false)
                    .and_then(|parsed| {
                        self.warn(parsed.warnings, *offset)?;
                        match parsed.body {
                            Body::Object(Object::Int(value)) => {
                                integer = true;
                                usize::try_from(value).map_err(|_| unresolved())
                            }
                            _ => Err(unresolved()),
                        }
                    });
                self.length_read(integer, before, *offset)?;
                self.packed_lengths.insert(key, result.clone());
                result
            }
            _ => Err(unresolved()),
        }
    }

    /// Between the header, the bodies and the sections there is white space, comments and
    /// `startxref` with a number. Anything else is `pdf.gap`: the garbage is skipped, the bodies in
    /// it are `orphans`.
    fn check_layout(
        &mut self,
        sections: &[Section],
        found: &FoundBodies,
    ) -> Result<BTreeMap<ObjId, usize>, Error> {
        let mut parts = sections
            .iter()
            .flat_map(Section::parts)
            .map(|part| (part.start, part.end))
            .collect::<Vec<_>>();
        parts.sort_unstable();
        let mut parts = parts.into_iter().peekable();
        let mut bodies = found
            .iter()
            .map(|body| (body.offset, body.end.unwrap_or(body.offset)))
            .peekable();
        // Both are by offset: the lesser of the two is the next extent.
        let extents = std::iter::from_fn(|| match (parts.peek(), bodies.peek()) {
            (Some(part), Some(body)) if part < body => parts.next(),
            (Some(_), None) => parts.next(),
            _ => bodies.next(),
        });
        let mut orphans = BTreeMap::new();
        let mut cursor = self.start;
        for (start, end) in extents {
            if start < cursor {
                return Err(overlap().offset(start));
            }
            self.gap(cursor, start, &mut orphans)?;
            cursor = end;
        }
        if cursor > self.marker {
            return Err(
                malformed("body or xref section extends past the last startxref").offset(cursor),
            );
        }
        self.gap(cursor, self.marker, &mut orphans)?;
        Ok(orphans)
    }

    /// One warning per gap; the number of bodies outside sections is at most `Limits::entries`.
    fn gap(
        &mut self,
        start: usize,
        end: usize,
        orphans: &mut BTreeMap<ObjId, usize>,
    ) -> Result<(), Error> {
        let bytes = self.bytes.clone();
        let gap = bytes.get(start..end).unwrap_or_default();
        let Some(garbage) = garbage(gap) else {
            return Ok(());
        };
        let mut bodies = 0usize;
        for (at, id) in headers(gap, garbage) {
            if let Slot::Vacant(slot) = orphans.entry(id) {
                self.ledger.charge(ledger::ORPHAN, 1, start + at)?;
                slot.insert(start + at);
            }
            if orphans.len() > self.limits.entries {
                return Err(limit("too many bodies outside xref sections").offset(start + at));
            }
            bodies += 1;
        }
        let text = if bodies == 0 {
            String::from("bytes outside bodies and xref sections skipped")
        } else {
            format!(
                "bytes outside bodies and xref sections skipped; N G obj headers in them: {bodies}, such bodies are not indexed"
            )
        };
        let warning = Warning::new("pdf.gap", text).at(None, start + garbage);
        self.warn(vec![warning], start + garbage)
    }
}

/// The end of the run of white space and comments from `from`, not past `end`.
fn skip_blank(bytes: &[u8], from: usize, end: usize) -> usize {
    let mut at = from;
    loop {
        at = skip_whitespace(bytes, at).min(end);
        if at >= end || bytes.get(at) != Some(&b'%') {
            return at;
        }
        at = bytes
            .get(at..end)
            .and_then(|rest| rest.iter().position(|byte| matches!(byte, b'\r' | b'\n')))
            .map_or(end, |eol| at + eol);
    }
}

/// The value is a dictionary with `/Type /Catalog` (§7.7.2).
fn is_catalog(body: &Body) -> bool {
    matches!(body, Body::Object(Object::Dict(dict)) if direct_name(dict, b"Type", b"Catalog"))
}

fn overlap() -> Error {
    malformed("bodies and xref sections overlap")
}

/// A new section of the chain cannot start inside an already read part.
fn inside(extents: &BTreeMap<usize, usize>, offset: usize) -> Result<(), Error> {
    match extents.range(..=offset).next_back() {
        Some((_, &end)) if offset < end => Err(overlap().offset(offset)),
        _ => Ok(()),
    }
}

/// The part `start..end` does not cover the read ones; otherwise a refusal, and the part is
/// remembered.
fn cover(extents: &mut BTreeMap<usize, usize>, start: usize, end: usize) -> Result<(), Error> {
    inside(extents, start)?;
    if extents.range(start..end.max(start)).next().is_some() {
        return Err(overlap().offset(start));
    }
    extents.insert(start, end);
    Ok(())
}

fn encrypted() -> Error {
    Error::new(ErrorKind::Encrypted, "encrypted PDF is not supported")
}

/// An external structural stream is a refusal.
fn external(dict: &Dict) -> Result<(), Error> {
    if [&b"F"[..], b"FFilter", b"FDecodeParms"]
        .into_iter()
        .any(|key| dict.contains_key(key))
    {
        return Err(unsupported("external structural stream"));
    }
    Ok(())
}

/// The header `%PDF-M.m` from byte 0. Outside the list 1.0…1.7, 2.0 — `pdf.header`. The start of
/// `%PDF-`: in the first `window` bytes of the file (T4), otherwise the file is not PDF.
fn signature(bytes: &[u8], window: usize) -> Result<usize, Error> {
    const MAGIC: &[u8] = b"%PDF-";
    let end = window.saturating_add(MAGIC.len() - 1).min(bytes.len());
    bytes
        .get(..end)
        .unwrap_or_default()
        .windows(MAGIC.len())
        .position(|window| window == MAGIC)
        .ok_or_else(|| malformed("no %PDF- header at the start of the file").offset(0))
}

/// The header read by a rebuild ([`rebuild::rebuild`]). A rebuild follows an open whose header was
/// read with the same set of kinds (a header error gives no rebuild cause), so a header that needs
/// [`RepairKind::Header`] reaches here only with the kind in the set.
fn header(bytes: &[u8], warnings: &mut Vec<Warning>) -> Result<Version, Error> {
    read_header(bytes, warnings, Repair::only([RepairKind::Header]))
}

/// The version of the header (ISO 32000-2 §7.5.2: `%PDF-1.n` or `%PDF-2.n`). `M.` (digits before
/// the point, none after) is read as M.0 with `pdf.header`. No digits before the point, or no point,
/// is read as 1.0, the lowest, by the repair kind [`RepairKind::Header`]; without it the file is
/// refused.
fn read_header(
    bytes: &[u8],
    warnings: &mut Vec<Warning>,
    repair: Repair,
) -> Result<Version, Error> {
    let missing = || malformed("no %PDF- header at the start of the file").offset(0);
    let rest = bytes.strip_prefix(b"%PDF-").ok_or_else(missing)?;
    let major_len = rest.iter().take_while(|byte| byte.is_ascii_digit()).count();
    let Some(minor) = rest
        .get(major_len..)
        .and_then(|rest| rest.strip_prefix(b"."))
        .filter(|_| major_len > 0)
    else {
        if !repair.contains(RepairKind::Header) {
            return Err(malformed("the %PDF- header has no version number").offset(0));
        }
        let shown: Vec<u8> = rest
            .iter()
            .take_while(|byte| !matches!(byte, b'\r' | b'\n'))
            .take(8)
            .copied()
            .collect();
        warnings.push(
            Warning::new(
                RepairKind::Header.code(),
                format!(
                    "PDF header version '{}' is not M.m: read as 1.0",
                    quote(&shown)
                ),
            )
            .at(None, 0),
        );
        return Ok(Version { major: 1, minor: 0 });
    };
    let minor_len = minor
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    let number =
        |digits: &[u8]| -> Option<u8> { std::str::from_utf8(digits).ok()?.parse::<u8>().ok() };
    // `M.`: the minor version is 0 (the `pdf.header` warning below names the header bytes).
    let minor_number = match minor_len {
        0 => Some(0),
        _ => minor.get(..minor_len).and_then(number),
    };
    let (Some(major), Some(minor)) = (rest.get(..major_len).and_then(number), minor_number) else {
        return Err(missing());
    };
    let version = Version { major, minor };
    let known = (major == 1 && minor <= 7 && minor_len == 1 && major_len == 1)
        || (major == 2 && minor == 0 && minor_len == 1 && major_len == 1);
    if !known {
        let text = match rest.get(..major_len + 1).filter(|_| minor_len == 0) {
            Some(shown) => format!(
                "PDF header '{}' has no minor version: read as {major}.0",
                String::from_utf8_lossy(shown)
            ),
            None => format!("PDF header {major}.{minor} is outside the list 1.0–1.7, 2.0"),
        };
        warnings.push(Warning::new("pdf.header", text).at(None, 0));
    }
    Ok(version)
}

/// The last `startxref` with a number and the xref offset. No `%%EOF` after it or garbage after
/// `%%EOF` — `pdf.eof`.
fn tail(bytes: &[u8], warnings: &mut Vec<Warning>) -> Result<(usize, usize), Error> {
    const WORD: &[u8] = b"startxref";
    let mut search = bytes.len();
    loop {
        let found = bytes
            .get(..search)
            .unwrap_or_default()
            .windows(WORD.len())
            .rposition(|window| window == WORD)
            .ok_or_else(|| malformed("missing startxref"))?;
        search = found + WORD.len() - 1;
        let before_ok = found == 0 || bytes.get(found - 1).is_some_and(|byte| boundary(*byte));
        let after = skip_whitespace(bytes, found + WORD.len());
        if !before_ok || after == found + WORD.len() {
            continue;
        }
        let digits = bytes
            .get(after..)
            .unwrap_or_default()
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        let end = after + digits;
        if digits == 0 || bytes.get(end).is_some_and(|byte| !boundary(*byte)) {
            continue;
        }
        let offset = std::str::from_utf8(bytes.get(after..end).unwrap_or_default())
            .ok()
            .and_then(|text| text.parse::<usize>().ok())
            .ok_or_else(|| malformed("invalid xref offset").offset(after))?;
        let rest = bytes.get(skip_whitespace(bytes, end)..).unwrap_or_default();
        let eof = rest
            .strip_prefix(b"%%EOF")
            .is_some_and(|after| after.iter().all(|byte| whitespace(*byte)));
        if !eof {
            warnings.push(
                Warning::new("pdf.eof", "no %%EOF after startxref or bytes after %%EOF")
                    .at(None, end),
            );
        }
        return Ok((offset, found));
    }
}

/// Entries of one section. The stream number of a section and an entry at the start of any section
/// of the chain are service ones. In a hybrid section `f` does not hide a live entry of the other
/// part (§7.5.8.4).
/// The rows of the section `index` are by number; its parts give their entries away.
fn combine(
    section: &mut Section,
    index: u32,
    starts: &BTreeSet<usize>,
) -> Result<Vec<Line>, Error> {
    let own = section.stream.as_ref().map(|(id, _)| id.num);
    let classify = |number: u32, raw: Raw| match raw {
        Raw::Free { r#gen } => Kind::Free(r#gen),
        Raw::Zero { r#gen } => Kind::Zero(r#gen),
        Raw::Direct { r#gen, .. } if own == Some(number) => Kind::Service(r#gen),
        Raw::Packed { .. } | Raw::Beyond { .. } if own == Some(number) => Kind::Service(0),
        Raw::Direct { offset, r#gen } if starts.contains(&offset) => Kind::Service(r#gen),
        raw => Kind::Live(raw),
    };
    let rows = |part: &mut Part| {
        let mut rows = std::mem::take(&mut part.entries)
            .into_iter()
            .map(|(number, raw)| Line {
                number,
                section: index,
                kind: classify(number, raw),
            })
            .collect::<Vec<_>>();
        rows.shrink_to_fit();
        rows
    };
    let (table, stream) = match (&mut section.table, &mut section.stream) {
        (Some(table), Some((_, stream))) => (rows(table), rows(stream)),
        (Some(part), None) | (None, Some((_, part))) => return Ok(rows(part)),
        (None, None) => return Ok(Vec::new()),
    };
    let mut merged = Vec::with_capacity(table.len() + stream.len());
    let mut stream = stream.into_iter().peekable();
    for mut row in table {
        while let Some(before) = stream.next_if(|other| other.number < row.number) {
            merged.push(before);
        }
        if let Some(other) = stream.next_if(|other| other.number == row.number) {
            row.kind = match (row.kind, other.kind) {
                (table, stream) if table == stream => table,
                (Kind::Free(_), other) | (other, Kind::Free(_)) => other,
                (Kind::Zero(_), other) | (other, Kind::Zero(_)) => other,
                _ => {
                    return Err(malformed(format!(
                        "conflict between the table and /XRefStm for object {}",
                        row.number
                    )));
                }
            };
        }
        merged.push(row);
    }
    merged.extend(stream);
    Ok(merged)
}

/// The entries of the sections, taken out of them.
fn combined(sections: &mut [Section], starts: &BTreeSet<usize>) -> Result<History, Error> {
    let mut failure = None;
    let rows = (0u32..).zip(sections).map_while(|(index, section)| {
        combine(section, index, starts)
            .map_err(|error| failure = Some(error))
            .ok()
    });
    let history = History::of(rows);
    failure.map_or(Ok(history), Err)
}

/// The start of the data of each stream and its object.
fn owners(found: &FoundBodies) -> BTreeMap<usize, ObjId> {
    found
        .iter()
        .filter_map(|body| Some((body.data.as_ref()?.start, body.head.id)))
        .collect()
}

/// The targets of the indirect `/Length` of the live streams and those streams by number.
fn length_holders(found: &FoundBodies) -> BTreeMap<ObjId, Vec<ObjId>> {
    let mut targets: BTreeMap<ObjId, Vec<ObjId>> = BTreeMap::new();
    for body in found.iter().filter(|body| body.live) {
        if let HeadKind::Stream {
            length: Length::Ref(target),
            ..
        } = body.head.kind
        {
            targets.entry(target).or_default().push(body.head.id);
        }
    }
    for holders in targets.values_mut() {
        holders.sort_unstable();
    }
    targets
}

fn container_offset(history: &History, view: u32, stream: u32) -> Option<usize> {
    match history.lookup(view, stream) {
        Some(Kind::Live(Raw::Direct { offset, .. })) => Some(offset),
        _ => None,
    }
}

/// The start of garbage in a gap: everything except white space, comments and `startxref` with a
/// number.
fn garbage(gap: &[u8]) -> Option<usize> {
    let mut at = 0;
    loop {
        at = skip_whitespace(gap, at);
        match gap.get(at) {
            None => return None,
            Some(b'%') => {
                at += gap
                    .get(at..)
                    .unwrap_or_default()
                    .iter()
                    .take_while(|byte| **byte != b'\r' && **byte != b'\n')
                    .count();
            }
            Some(_) if keyword_at(gap, at, b"startxref") => {
                let number = skip_whitespace(gap, at + b"startxref".len());
                let digits = gap
                    .get(number..)
                    .unwrap_or_default()
                    .iter()
                    .take_while(|byte| byte.is_ascii_digit())
                    .count();
                if digits == 0
                    || number == at + b"startxref".len()
                    || gap
                        .get(number + digits)
                        .is_some_and(|byte| !boundary(*byte))
                {
                    return Some(at);
                }
                at = number + digits;
            }
            Some(_) => return Some(at),
        }
    }
}

/// `N G obj` headers in the garbage from `from`: bodies without an entry.
fn headers(gap: &[u8], from: usize) -> impl Iterator<Item = (usize, ObjId)> + '_ {
    (from..gap.len()).filter_map(move |at| {
        let starts = gap.get(at).is_some_and(u8::is_ascii_digit)
            && (at == 0 || gap.get(at - 1).is_some_and(|byte| boundary(*byte)));
        if starts {
            header_at(gap, at).map(|id| (at, id))
        } else {
            None
        }
    })
}

fn header_at(gap: &[u8], at: usize) -> Option<ObjId> {
    let number_len = gap
        .get(at..)?
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .count();
    let space = at + number_len;
    let generation = skip_whitespace(gap, space);
    if generation == space {
        return None;
    }
    let generation_len = gap
        .get(generation..)?
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .count();
    let after = generation + generation_len;
    let keyword = skip_whitespace(gap, after);
    if generation_len == 0 || keyword == after || !keyword_at(gap, keyword, b"obj") {
        return None;
    }
    let number = std::str::from_utf8(gap.get(at..space)?)
        .ok()?
        .parse::<u32>()
        .ok()?;
    let generation = std::str::from_utf8(gap.get(generation..after)?)
        .ok()?
        .parse::<u16>()
        .ok()?;
    Some(ObjId::new(number, generation))
}

mod compact;
mod rebuild;

#[cfg(test)]
mod tests;
