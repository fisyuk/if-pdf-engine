//! Comparing the write output with the input: shared by the tests `tests/save_*.rs` and the
//! stand `save_stand`.
//!
//! - (b) every live object of the input, except those allowed to be dropped, is in the output with
//!   the same number and generation and the same value; for streams the dictionaries are equal
//!   without `/Length`, the data of the untouched ones byte for byte; for the changed ones the
//!   decoded data equal the data of the edit; a `get` error of the input — the same error (kind and
//!   object) in the output;
//! - (c) untouched bodies — `raw` byte for byte (direct in the input and the output) or `raw_value`
//!   (a compressed object of an `/ObjStm` on either side), except streams with a changed indirect
//!   `/Length`;
//! - (d) the output warnings are a subset of the input warnings: structural ones by code, the
//!   others by the pair 'code, object'.
use std::collections::{BTreeMap, BTreeSet};

use crate::error::{Error, Warning};
use crate::file::{Entry, File};
use crate::filter::Work;
use crate::object::{Body, Dict, ObjId, Object, Stream};
use crate::store::{Change, Store, StreamData};

/// Structural codes: compared by code only (A3 (d)).
pub const STRUCTURAL: [&str; 11] = [
    "pdf.eof",
    "pdf.startxref",
    "pdf.header",
    "pdf.version",
    "pdf.xref_offset",
    "pdf.xref_subsection",
    "pdf.xref_zero",
    "pdf.xref_free0",
    "pdf.xref_free_gen",
    "pdf.gap",
    "pdf.endobj",
];

/// The result of the comparison.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Report {
    /// Live objects of the input found in the output.
    pub objects: usize,
    /// Of them the untouched ones with equal bytes.
    pub raw: usize,
    /// Dropped (numbers from `missing`, `/ObjStm` containers).
    pub dropped: usize,
    /// Warnings that disappeared, by code.
    pub vanished: BTreeMap<&'static str, usize>,
}

/// An open warning code is compared by code only: the structure, the trailer, stream sections and
/// source `/ObjStm`.
fn structural(code: &str) -> bool {
    STRUCTURAL.contains(&code)
        || code == "pdf.duplicate_key"
        || code == "pdf.predictor_real"
        || code.starts_with("pdf.flate_")
}

/// Compare the output `output` with the edited input `store`. `missing` — the numbers that the
/// output may not carry (what was dropped by R4, counted by the caller from the input).
pub fn compare(store: &Store, output: &File, missing: &BTreeSet<u32>) -> Result<Report, String> {
    let mut report = Report::default();
    let input = store.file();
    let mut input_warnings: Vec<Warning> =
        input.map_or_else(Vec::new, |file| file.warnings().to_vec());
    let mut output_warnings: Vec<Warning> = output.warnings().to_vec();
    let mut numbers: BTreeSet<u32> = store.changes.keys().copied().collect();
    if let Some(file) = input {
        numbers.extend(file.index().entries.iter().filter_map(|(&number, entry)| {
            matches!(entry, Entry::Direct { .. } | Entry::Packed { .. }).then_some(number)
        }));
    }
    let output_live = |number: u32| match output.index().entries.get(&number) {
        Some(Entry::Direct { r#gen, .. }) => Some(*r#gen),
        Some(Entry::Packed { .. }) => Some(0),
        _ => None,
    };
    let mut work = Work::new(usize::MAX);
    for &number in &numbers {
        match store.changes.get(&number) {
            Some(Change::Freed { r#gen }) => {
                if output_live(number) == Some(*r#gen) {
                    return Err(format!("freed {number} {gen} is in use in the output"));
                }
            }
            Some(Change::Value(value)) => {
                let id = ObjId::new(number, value.r#gen);
                if missing.contains(&number) && output_live(number).is_none() {
                    report.dropped += 1;
                    continue;
                }
                let parsed = output
                    .get(id)
                    .map_err(|error| format!("edited {number}: {error}"))?
                    .ok_or_else(|| format!("edited {number} is not in the output"))?;
                let same = match (&value.parsed.body, &parsed.body, &value.data) {
                    (Body::Object(left), Body::Object(right), _) => {
                        left == right || raised(store, number, left, right)
                    }
                    (Body::Stream(left), Body::Stream(right), Some(StreamData::Plain(data))) => {
                        same_except(
                            &left.dict,
                            &right.dict,
                            &[b"Length", b"Filter", b"DecodeParms"],
                        ) && decoded(output, right, &mut work)? == **data
                    }
                    (Body::Stream(left), Body::Stream(right), _) => {
                        same_except(&left.dict, &right.dict, &[b"Length"])
                            && *left.data == *right.data
                    }
                    _ => false,
                };
                if !same {
                    return Err(format!("edited {number} reads differently than written"));
                }
                output_warnings.retain(|warning| warning.object.map(|id| id.num) != Some(number));
                report.objects += 1;
            }
            None => {
                let Some(file) = input else {
                    continue;
                };
                let entry = file.index().entries.get(&number);
                let r#gen = match entry {
                    Some(Entry::Direct { r#gen, .. }) => *r#gen,
                    _ => 0,
                };
                let id = ObjId::new(number, r#gen);
                if store.is_service(number) || missing.contains(&number) {
                    if output_live(number).is_none() {
                        report.dropped += 1;
                        // The warnings of what is dropped go with it.
                        input_warnings
                            .retain(|warning| warning.object.map(|id| id.num) != Some(number));
                        continue;
                    }
                    if store.is_service(number) {
                        continue;
                    }
                }
                if output_live(number) != Some(r#gen) {
                    return Err(format!("object {number} {gen} is not in the output"));
                }
                let rewritten = file.length_ref(id).is_some_and(|target| {
                    store.changes.contains_key(&target.num) || output_live(target.num).is_none()
                });
                compare_untouched(
                    store,
                    file,
                    output,
                    id,
                    rewritten,
                    &mut input_warnings,
                    &mut output_warnings,
                )?;
                report.objects += 1;
                if !rewritten {
                    report.raw += 1;
                }
            }
        }
    }
    // The new live numbers of the output are only edits and new containers with an xref stream.
    for (&number, entry) in &output.index().entries {
        let live = matches!(entry, Entry::Direct { .. } | Entry::Packed { .. });
        if live && !numbers.contains(&number) && number < store.next {
            return Err(format!("an extra object {number} in use in the output"));
        }
    }
    subset(&input_warnings, &output_warnings, &mut report)?;
    Ok(report)
}

/// An untouched object: the same value or the same error; the bytes are equal.
fn compare_untouched(
    store: &Store,
    input: &File,
    output: &File,
    id: ObjId,
    rewritten: bool,
    input_warnings: &mut Vec<Warning>,
    output_warnings: &mut Vec<Warning>,
) -> Result<(), String> {
    let number = id.num;
    let mut rewritten_catalog = false;
    match (input.get(id), output.get(id)) {
        (Ok(Some(left)), Ok(Some(right))) => {
            let same = match (&left.body, &right.body) {
                (Body::Object(left), Body::Object(right)) => {
                    // A catalog with a raised /Version (R12) — rewritten.
                    rewritten_catalog = left != right && raised(store, number, left, right);
                    left == right || rewritten_catalog
                }
                (Body::Stream(left), Body::Stream(right)) => {
                    same_except(&left.dict, &right.dict, &[b"Length"]) && *left.data == *right.data
                }
                _ => false,
            };
            if !same {
                return Err(format!(
                    "object {number} in the output is a different value"
                ));
            }
            input_warnings.extend(left.warnings.iter().cloned());
            output_warnings.extend(right.warnings.iter().cloned());
        }
        (Err(left), Err(right)) if same_error(&left, &right) => {}
        (left, right) => {
            return Err(format!(
                "object {number}: in the input {:?}, in the output {:?}",
                left.map(|_| ()),
                right.map(|_| ())
            ));
        }
    }
    if rewritten || rewritten_catalog {
        return Ok(());
    }
    let direct = |file: &File| {
        matches!(
            file.index().entries.get(&number),
            Some(Entry::Direct { .. })
        )
    };
    let (left, right) = if direct(input) && direct(output) {
        (input.raw(id), output.raw(id))
    } else {
        (input.raw_value(id), output.raw_value(id))
    };
    match (left, right) {
        (Ok(Some(left)), Ok(Some(right))) if left == right => Ok(()),
        _ => Err(format!(
            "the bytes of the untouched object {number} in the output are different"
        )),
    }
}

/// A catalog whose `/Version` was raised by an incremental write by `require_version` (R12): the
/// output `/Version` is the required one, the input has none or a lower one; without `/Version`
/// both catalogs are equal. An edit only in the output.
fn raised(store: &Store, number: u32, input: &Object, output: &Object) -> bool {
    let Some(required) = store.required() else {
        return false;
    };
    if store.root().is_none_or(|root| root.num != number) {
        return false;
    }
    let (Object::Dict(input), Object::Dict(output)) = (input, output) else {
        return false;
    };
    let name = format!("{}.{}", required.major, required.minor);
    if output.get(b"Version") != Some(&Object::Name(crate::Name::new(name.as_str()))) {
        return false;
    }
    if input
        .get(b"Version")
        .and_then(version)
        .is_some_and(|version| version >= required)
    {
        return false;
    }
    let without = |dict: &Dict| {
        let mut dict = dict.clone();
        dict.remove(b"Version");
        dict
    };
    without(input) == without(output)
}

/// The `/Version` of a catalog as a version.
fn version(object: &Object) -> Option<crate::Version> {
    let Object::Name(name) = object else {
        return None;
    };
    let (major, minor) = std::str::from_utf8(name.as_bytes()).ok()?.split_once('.')?;
    Some(crate::Version {
        major: major.parse().ok()?,
        minor: minor.parse().ok()?,
    })
}

fn same_error(left: &Error, right: &Error) -> bool {
    left.kind == right.kind && left.object == right.object
}

/// The output warnings are a subset of the input warnings; those that disappeared — by code.
fn subset(input: &[Warning], output: &[Warning], report: &mut Report) -> Result<(), String> {
    let key = |warning: &Warning| {
        if structural(warning.code) {
            (warning.code, None)
        } else {
            (warning.code, warning.object)
        }
    };
    let mut counts: BTreeMap<(&'static str, Option<ObjId>), isize> = BTreeMap::new();
    let have: BTreeSet<_> = input.iter().map(key).collect();
    for warning in output {
        if !have.contains(&key(warning)) {
            return Err(format!("the output has a new warning: {warning}"));
        }
    }
    for warning in input {
        *counts.entry((warning.code, None)).or_default() += 1;
    }
    for warning in output {
        *counts.entry((warning.code, None)).or_default() -= 1;
    }
    for ((code, _), count) in counts {
        if count > 0 {
            report.vanished.insert(code, count as usize);
        }
    }
    Ok(())
}

/// The dictionaries are equal without the keys `skip`.
fn same_except(left: &Dict, right: &Dict, skip: &[&[u8]]) -> bool {
    let keep = |dict: &Dict| {
        dict.iter()
            .filter(|(key, _)| !skip.contains(&key.as_bytes()))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect::<Vec<_>>()
    };
    keep(left) == keep(right)
}

/// The decoded data of the output stream.
fn decoded(file: &File, stream: &Stream, work: &mut Work) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    file.decode(stream, usize::MAX, work, |block| {
        out.extend_from_slice(block)
    })
    .map_err(|error| format!("the output stream does not decompress: {error}"))?;
    Ok(out)
}

/// Linearization candidates of the input by the rules of R4, without checking references: the
/// dictionary is the live direct body with the smallest offset in the first 1 024 bytes with a
/// `/Linearized` dictionary; the hint streams are live direct streams at the offsets of `/H`; their
/// indirect `/Length` is inside the range of `/H`.
pub fn linearization(file: &File) -> BTreeSet<u32> {
    let mut found = BTreeSet::new();
    let entries = &file.index().entries;
    let direct = entries.iter().filter_map(|(&number, entry)| match entry {
        Entry::Direct { r#gen, span } => Some((ObjId::new(number, *r#gen), span.start)),
        _ => None,
    });
    let Some((first, start)) = direct.clone().min_by_key(|(_, start)| *start) else {
        return found;
    };
    if start >= 1024 {
        return found;
    }
    let Ok(Some(parsed)) = file.get(first) else {
        return found;
    };
    let Body::Object(Object::Dict(dict)) = &parsed.body else {
        return found;
    };
    if !dict.contains_key(b"Linearized") {
        return found;
    }
    found.insert(first.num);
    let Some(Object::Array(h)) = dict.get(b"H") else {
        return found;
    };
    let numbers: Vec<usize> = h
        .iter()
        .filter_map(|item| item.as_int().and_then(|value| usize::try_from(value).ok()))
        .collect();
    for &[offset, length] in numbers.as_chunks::<2>().0 {
        for (id, at) in direct.clone() {
            if at != offset {
                continue;
            }
            if let Ok(Some(parsed)) = file.get(id)
                && matches!(parsed.body, Body::Stream(_))
            {
                found.insert(id.num);
                if let Some(target) = file.length_ref(id)
                    && let Some(Entry::Direct { span, .. }) = entries.get(&target.num)
                    && (offset..offset.saturating_add(length)).contains(&span.start)
                {
                    found.insert(target.num);
                }
            }
        }
    }
    found
}

/// Write and compare: the input, an edit, a write, opening the output with the same limits, the
/// comparison.
pub struct Roundtrip {
    pub store: Store,
    pub saved: crate::write::Saved,
    pub output: File,
    pub report: Report,
}

/// A refusal of [`roundtrip`].
#[derive(Debug)]
pub enum Failure {
    /// Opening the input, an edit or the write.
    Save(Error),
    /// The output does not open or does not match the input.
    Check(String),
}

impl Failure {
    /// A write error; otherwise `None`.
    pub fn save(self) -> Option<Error> {
        match self {
            Self::Save(error) => Some(error),
            Self::Check(_) => None,
        }
    }
}

/// Open `bytes` with `limits`, edit with `edit`, write with `options`, open the output with the
/// same limits and compare (`missing` — what is allowed to be dropped).
pub fn roundtrip_with(
    bytes: &[u8],
    limits: &crate::Limits,
    options: &crate::write::SaveOptions,
    missing: &BTreeSet<u32>,
    edit: impl FnOnce(&mut Store) -> Result<(), Error>,
) -> Result<Roundtrip, Failure> {
    let file = File::open(crate::Bytes::from(bytes.to_vec()), limits).map_err(Failure::Save)?;
    let mut store = Store::from_file(file);
    edit(&mut store).map_err(Failure::Save)?;
    let saved = store.save(options).map_err(Failure::Save)?;
    let output = File::open(saved.bytes.clone(), limits)
        .map_err(|error| Failure::Check(format!("выход не открывается: {error}")))?;
    let report = compare(&store, &output, missing)
        .map_err(|error| Failure::Check(format!("{options:?}: {error}")))?;
    Ok(Roundtrip {
        store,
        saved,
        output,
        report,
    })
}

/// [`roundtrip_with`] with the default limits.
pub fn roundtrip(
    bytes: &[u8],
    options: &crate::write::SaveOptions,
    missing: &BTreeSet<u32>,
    edit: impl FnOnce(&mut Store) -> Result<(), Error>,
) -> Result<Roundtrip, Failure> {
    roundtrip_with(bytes, &crate::Limits::default(), options, missing, edit)
}

/// The trial edit A4: a new `Plain` stream and the key `/PDFEProbe` in the catalog with a reference
/// to it. A `get` error of the catalog is the same error.
pub fn probe(store: &mut Store) -> Result<ObjId, Error> {
    let root = store
        .root()
        .ok_or_else(|| crate::error::malformed("нет /Root"))?;
    let stream = store.add(crate::store::Put::Stream {
        dict: Dict::default(),
        data: StreamData::Plain(crate::Bytes::from(b"% PDF-E probe\n".to_vec())),
    })?;
    store.edit(root, |put| match put {
        crate::store::Put::Object(Object::Dict(dict)) => {
            dict.insert(crate::Name::new("PDFEProbe"), Object::Ref(stream));
            Ok(())
        }
        _ => Err(crate::error::malformed("каталог — не словарь")),
    })?;
    Ok(stream)
}

/// Compare a linearized output with its source: both are walked together from their trailers.
/// The pairs of numbers must be one to one and the values equal, but for the attributes a page
/// inherits in the source and has itself in the output, `/T` of a bead, the attributes a node
/// had directly, the `/Length` of streams and references to no object, which are `null`. The
/// pairs, source to output.
pub fn renumbered(source: &Store, output: &File) -> Result<BTreeMap<u32, u32>, String> {
    let mut walk = Renumbered {
        source,
        output,
        there: BTreeMap::new(),
        back: BTreeMap::new(),
        queue: Vec::new(),
    };
    // The keys of the file itself; the second row belongs to a cross-reference stream.
    let skipped: [&[u8]; 9] = [
        b"Size",
        b"Prev",
        b"ID", //
        b"Type",
        b"W",
        b"Index",
        b"Length",
        b"Filter",
        b"DecodeParms",
    ];
    let keys = |dict: &Dict| -> BTreeSet<Vec<u8>> {
        let names = dict.iter().map(|(key, _)| key.as_bytes().to_vec());
        names
            .filter(|key| !skipped.contains(&key.as_slice()))
            .collect()
    };
    let trailer = output.trailer();
    if keys(source.trailer()) != keys(trailer) {
        return Err(format!("the trailer has the keys {:?}", keys(trailer)));
    }
    for (key, value) in source.trailer().iter() {
        if !skipped.contains(&key.as_bytes()) {
            walk.same(
                value,
                trailer.get(key.as_bytes()).unwrap_or(&Object::Null),
                "trailer",
            )?;
        }
    }
    while let Some((from, to)) = walk.queue.pop() {
        walk.pair(from, to)?;
    }
    Ok(walk.there)
}

/// The attributes a page inherits (7.7.3.4).
const ATTRIBUTES: [&[u8]; 4] = [b"Resources", b"MediaBox", b"CropBox", b"Rotate"];

struct Renumbered<'a> {
    source: &'a Store,
    output: &'a File,
    there: BTreeMap<u32, u32>,
    back: BTreeMap<u32, u32>,
    queue: Vec<(ObjId, ObjId)>,
}

impl Renumbered<'_> {
    fn pair(&mut self, from: ObjId, to: ObjId) -> Result<(), String> {
        let read = |parsed: Result<Option<std::sync::Arc<crate::object::Parsed>>, Error>| {
            parsed
                .map_err(|error| error.to_string())?
                .ok_or_else(|| format!("no object {from:?}"))
        };
        let (left, right) = (read(self.source.get(from))?, read(self.output.get(to))?);
        let place = format!("object {} as {}", from.num, to.num);
        match (&left.body, &right.body) {
            (Body::Object(Object::Dict(left)), Body::Object(Object::Dict(right))) => {
                self.dicts(left, right, &place)
            }
            (Body::Object(left), Body::Object(right)) => self.same(left, right, &place),
            (Body::Stream(left), Body::Stream(right)) => {
                if *left.data != *right.data {
                    return Err(format!("{place}: other data"));
                }
                let mut dicts = [left.dict.clone(), right.dict.clone()];
                for dict in &mut dicts {
                    dict.remove(b"Length");
                }
                self.dicts(&dicts[0], &dicts[1], &place)
            }
            _ => Err(format!("{place}: a stream and a value")),
        }
    }

    fn dicts(&mut self, left: &Dict, right: &Dict, place: &str) -> Result<(), String> {
        for (key, value) in left.iter() {
            let key = key.as_bytes();
            let place = format!("{place} /{}", String::from_utf8_lossy(key));
            let other = right.get(key).ok_or_else(|| format!("{place} is gone"))?;
            match (value, other) {
                // An attribute of a node: now an object of its own.
                (value, Object::Ref(id))
                    if value.as_ref_id().is_none() && ATTRIBUTES.contains(&key) =>
                {
                    let parsed = self.output.get(*id).map_err(|error| error.to_string())?;
                    match parsed.as_ref().map(|parsed| &parsed.body) {
                        Some(Body::Object(other)) => self.same(value, other, &place)?,
                        _ => return Err(format!("{place}: no value")),
                    }
                }
                _ => self.same(value, other, &place)?,
            }
        }
        for (key, value) in right
            .iter()
            .filter(|(key, _)| !left.contains_key(key.as_bytes()))
        {
            let key = key.as_bytes();
            let place = format!("{place} new /{}", String::from_utf8_lossy(key));
            match key {
                b"T" if left.contains_key(b"N") && left.contains_key(b"V") => {
                    let thread = value.as_ref_id().and_then(|id| self.back.get(&id.num));
                    let thread =
                        thread.and_then(|number| self.source.get(ObjId::new(*number, 0)).ok()?);
                    let is_thread = thread.is_some_and(|parsed| match &parsed.body {
                        Body::Object(Object::Dict(dict)) => dict.contains_key(b"F"),
                        _ => false,
                    });
                    if !is_thread {
                        return Err(format!("{place}: no thread"));
                    }
                }
                key if ATTRIBUTES.contains(&key) => {
                    let given = self
                        .inherited(left, key)
                        .ok_or_else(|| format!("{place} is not inherited"))?;
                    let pair = [given, value.clone()]
                        .map(|value| Dict::from_pairs(vec![(crate::Name::new(key), value)]));
                    let [Ok(given), Ok(value)] = pair else {
                        return Err(place);
                    };
                    self.dicts(&given, &value, &place)?;
                }
                _ => return Err(place),
            }
        }
        Ok(())
    }

    /// The value a page takes from the nodes above it.
    fn inherited(&self, page: &Dict, key: &[u8]) -> Option<Object> {
        let mut dict = page.clone();
        for _ in 0..64 {
            let parent = self.source.get(dict.get(b"Parent")?.as_ref_id()?).ok()??;
            let Body::Object(Object::Dict(node)) = &parent.body else {
                return None;
            };
            if let Some(value) = node.get(key) {
                return Some(value.clone());
            }
            dict = node.clone();
        }
        None
    }

    fn same(&mut self, left: &Object, right: &Object, place: &str) -> Result<(), String> {
        match (left, right) {
            (Object::Ref(from), Object::Ref(to)) => {
                let known = (
                    self.there.get(&from.num).copied(),
                    self.back.get(&to.num).copied(),
                );
                match known {
                    (None, None) => {
                        self.there.insert(from.num, to.num);
                        self.back.insert(to.num, from.num);
                        self.queue.push((*from, *to));
                        Ok(())
                    }
                    (Some(there), Some(back)) if there == to.num && back == from.num => Ok(()),
                    _ => Err(format!(
                        "{place}: {from:?} is {to:?} here and {known:?} elsewhere"
                    )),
                }
            }
            (Object::Ref(from), Object::Null) => match self.source.get(*from) {
                Ok(None) => Ok(()),
                _ => Err(format!("{place}: {from:?} became null")),
            },
            (Object::Array(left), Object::Array(right)) if left.len() == right.len() => {
                for (left, right) in left.iter().zip(right) {
                    self.same(left, right, place)?;
                }
                Ok(())
            }
            (Object::Dict(left), Object::Dict(right)) => self.dicts(left, right, place),
            _ if left == right => Ok(()),
            _ => Err(format!("{place}: {left:?} became {right:?}")),
        }
    }
}
