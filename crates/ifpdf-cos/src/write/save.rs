//! Writing a file: the full write (R4), `/ID` (R6), the check of the output (R14). The shared parts
//! — bodies, trailer, `/ID` — are here; the product writes the update section with them too
//! (appending is `pdfe-incremental`) through [`super::update`].
use std::ops::Range;
use std::sync::Arc;

use sha2::{Digest, Sha256};

use crate::bytes::Bytes;
use crate::error::{Error, ErrorKind, Warning, limit, malformed, unsupported};
use crate::object::{Body, Dict, Name, ObjId, Object, Parsed, Version};
use crate::store::{Store, WRITER_KEYS};
use crate::write::{Spool, Spools};

mod full;
mod hint;
mod linear;
pub(super) mod pack;
mod renumber;
pub(super) mod verify;

/// The layout of the full save (R7).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Layout {
    /// As in the source: if the newest section is an xref stream → `Compact`, otherwise `Classic`.
    Auto,
    /// A classic table, compressed objects as direct bodies.
    Classic,
    /// An xref stream and new `/ObjStm`.
    Compact,
}

/// Write parameters. Defaults: `Auto`, with compression, without cleanup, with output verification.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SaveOptions {
    pub layout: Layout,
    pub compress: bool,
    pub strip_unreachable: bool,
    pub verify: bool,
    /// A linearized file (ISO 32000-2, Annex F): every object gets a new number, and the tables are
    /// classic. What cannot be linearized is written as an ordinary file with the warning
    /// `pdf.linearization`. The save needs the pages of the document: `ifpdf_model::Document::save`
    /// knows them, [`Store::save`] refuses it.
    pub linearized: bool,
    /// Numbers without gaps where the gaps are the larger part: when more numbers below `/Size` name
    /// no object than do, the objects get new numbers from 1 in the order of the old ones, with
    /// generation 0, and a reference to no object becomes `null` (ISO 32000-2, 7.3.10). Otherwise
    /// the save is as without the field. A linearized file has numbers of its own.
    pub dense: bool,
}

impl Default for SaveOptions {
    fn default() -> Self {
        Self {
            layout: Layout::Auto,
            compress: true,
            strip_unreachable: false,
            verify: true,
            linearized: false,
            dense: false,
        }
    }
}

/// The result of the write.
#[derive(Clone, Debug)]
pub struct Saved {
    /// The output bytes — the same buffer that the check opened (R13); with a
    /// [`Spools`](crate::Spools) what its last output gave.
    pub bytes: Bytes,
    /// `pdf.id`, `pdf.linearization`.
    pub warnings: Vec<Warning>,
    pub summary: Summary,
}

/// What was written.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Summary {
    /// The decided layout: `Classic` or `Compact`.
    pub layout: Layout,
    pub version: Version,
    /// Untouched objects from the source bytes.
    pub raw: usize,
    /// Objects written by value.
    pub rewritten: usize,
    pub added: usize,
    pub freed: usize,
    pub dropped: Dropped,
    /// New `/ObjStm`.
    pub object_streams: usize,
}

/// What the full save dropped.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Dropped {
    /// Xref stream sections of the source.
    pub xref_streams: usize,
    /// Source `/ObjStm` with compressed objects in use.
    pub object_streams: usize,
    /// The linearization parameter dictionary, hint streams and their `/Length`.
    pub linearization: Vec<ObjId>,
    /// `ZeroOffset` numbers and bodies outside sections.
    pub not_live: usize,
    /// Unreachable ones under `strip_unreachable`.
    pub unreachable: usize,
}

pub(crate) fn save(
    store: &Store,
    options: &SaveOptions,
    spools: Option<&dyn Spools>,
) -> Result<Saved, Error> {
    if options.linearized {
        return Err(unsupported(
            "a linearized save needs the pages of the document: save it by Document::save",
        ));
    }
    full::save(store, options, spools)
}

pub(crate) use linear::save as save_linear;
pub use linear::{Inherited, Linear, LinearPage, LinearShared};

/// An internal write error: the output did not pass its own check (R14).
pub fn internal(message: impl std::fmt::Display) -> Error {
    malformed(format!("internal write error: {message}"))
}

/// Output bytes with a size limit (R13).
///
/// With a [`Spool`] of the save the bytes go on to it object by object, and the data of a stream
/// straight from where they lie; `bytes` is then only what has not gone yet.
pub struct Output {
    pub bytes: Vec<u8>,
    limit: usize,
    spooled: Option<Spooled>,
}

/// The part of an [`Output`] that has gone to its spool.
struct Spooled {
    spool: Box<dyn Spool>,
    /// Bytes sent, also those a failed spool no longer took: offsets are counted by them.
    sent: usize,
    /// The digest of the bytes sent.
    digest: Sha256,
    failed: Option<std::io::Error>,
}

/// Data from this length on go to the spool past `Output::bytes`.
const STRAIGHT: usize = 4096;
/// The table of the output goes on in pieces of this length.
const ROWS: usize = 1 << 16;

/// A failure of the place the output goes to, with the message of the system.
fn output_error(error: &std::io::Error) -> Error {
    Error::new(ErrorKind::Output, error.to_string())
}

impl Output {
    pub fn new(limit: usize) -> Self {
        Self {
            bytes: Vec::new(),
            limit,
            spooled: None,
        }
    }

    /// The output of a save: into a new spool, or into the memory without one.
    fn of(limit: usize, spools: Option<&dyn Spools>) -> Result<Self, Error> {
        let mut out = Self::new(limit);
        if let Some(spools) = spools {
            out.spooled = Some(Spooled {
                spool: spools.create().map_err(|error| output_error(&error))?,
                sent: 0,
                digest: Sha256::new(),
                failed: None,
            });
        }
        Ok(out)
    }

    pub fn check(&self) -> Result<(), Error> {
        if self.length() > self.limit {
            return Err(limit("output exceeds the file size limit"));
        }
        match self.spooled.as_ref().and_then(|one| one.failed.as_ref()) {
            Some(error) => Err(output_error(error)),
            None => Ok(()),
        }
    }

    /// The length of the output so far, sent on or not.
    fn length(&self) -> usize {
        self.spooled.as_ref().map_or(0, |one| one.sent) + self.bytes.len()
    }

    /// An object is complete: [`Output::check`], and what is not sent yet goes to the spool.
    fn settle(&mut self) -> Result<(), Error> {
        self.check()?;
        if self.spooled.is_some() {
            self.send(&[]);
            return self.check();
        }
        Ok(())
    }

    /// Inside the table: [`Output::settle`] once enough rows are gathered.
    fn settle_rows(&mut self) -> Result<(), Error> {
        if self.spooled.is_some() && self.bytes.len() >= ROWS {
            return self.settle();
        }
        Ok(())
    }

    /// `bytes`, then `data`, to the spool. Nothing goes past the limit or after a failure, which
    /// [`Output::check`] reports; the length counts on.
    fn send(&mut self, data: &[u8]) {
        let Some(one) = &mut self.spooled else {
            return;
        };
        for piece in [&self.bytes[..], data] {
            one.sent += piece.len();
            if piece.is_empty() || one.failed.is_some() || one.sent > self.limit {
                continue;
            }
            one.digest.update(piece);
            one.failed = one.spool.append(piece).err();
        }
        self.bytes.clear();
    }

    /// The data of a stream or a raw body.
    fn data(&mut self, data: &[u8]) {
        if self.spooled.is_some() && data.len() >= STRAIGHT {
            self.send(data);
        } else {
            self.bytes.extend_from_slice(data);
        }
    }

    /// The digest of the output so far, sent on or not.
    fn digest(&self) -> Sha256 {
        let mut digest = self
            .spooled
            .as_ref()
            .map_or_else(Sha256::new, |one| one.digest.clone());
        digest.update(&self.bytes);
        digest
    }

    /// The whole output.
    fn finish(mut self) -> Result<Bytes, Error> {
        self.settle()?;
        match self.spooled {
            Some(mut one) => one.spool.finish().map_err(|error| output_error(&error)),
            None => Ok(Bytes::from(self.bytes)),
        }
    }

    /// The header `%PDF-M.m` and the binary comment line (§7.5.2).
    pub fn header(&mut self, version: Version) {
        self.bytes
            .extend_from_slice(format!("%PDF-{}.{}\n", version.major, version.minor).as_bytes());
        self.bytes.extend_from_slice(b"%\xE2\xE3\xCF\xD3\n");
    }

    /// The raw bytes of a body and LF; the offset of the body.
    pub fn raw(&mut self, body: &[u8]) -> usize {
        let at = self.length();
        self.data(body);
        self.bytes.push(b'\n');
        at
    }

    /// `N G obj` LF.
    pub fn begin(&mut self, id: ObjId) -> usize {
        let at = self.length();
        self.bytes
            .extend_from_slice(format!("{} {} obj\n", id.num, id.r#gen).as_bytes());
        at
    }

    /// A value body; the offset.
    pub fn value(&mut self, id: ObjId, value: &Object) -> Result<usize, Error> {
        let at = self.begin(id);
        crate::write::object(&mut self.bytes, value)?;
        self.bytes.extend_from_slice(b"\nendobj\n");
        Ok(at)
    }

    /// A body with the value bytes as they are (a compressed object of the source); the offset.
    pub fn wrapped(&mut self, id: ObjId, value: &[u8]) -> usize {
        let at = self.begin(id);
        self.bytes.extend_from_slice(value);
        self.bytes.extend_from_slice(b"\nendobj\n");
        at
    }

    /// A stream (§7.3.8.1): dictionary, LF `stream` LF, data, LF `endstream` LF `endobj`; the
    /// offset and the range of the data.
    pub fn stream(
        &mut self,
        id: ObjId,
        dict: &Dict,
        data: &[u8],
    ) -> Result<(usize, Range<usize>), Error> {
        let at = self.begin(id);
        crate::write::dict(&mut self.bytes, dict)?;
        self.bytes.extend_from_slice(b"\nstream\n");
        let start = self.length();
        self.data(data);
        let end = self.length();
        self.bytes.extend_from_slice(b"\nendstream\nendobj\n");
        Ok((at, start..end))
    }

    /// A stream with the dictionary as source bytes: `N G obj` LF, the dictionary, LF `stream` CR
    /// LF, data, LF `endstream` LF `endobj`; the offset.
    pub fn raw_stream(&mut self, id: ObjId, dict: &[u8], data: &[u8]) -> usize {
        let at = self.begin(id);
        self.bytes.extend_from_slice(dict);
        self.bytes.extend_from_slice(b"\nstream\r\n");
        self.data(data);
        self.bytes.extend_from_slice(b"\nendstream\nendobj\n");
        at
    }

    /// `startxref` LF offset LF `%%EOF` LF.
    pub fn tail(&mut self, xref: usize) {
        self.bytes
            .extend_from_slice(format!("startxref\n{xref}\n%%EOF\n").as_bytes());
    }
}

/// The expected value of an object whose bytes the writer composed (R14).
pub enum Expected {
    /// The value as in the edit.
    Object(Arc<Parsed>),
    /// A stream: the written dictionary and the length of the written data (on the heap: there are
    /// more values, and the variant size is the size of the whole list).
    Stream { dict: Box<Dict>, length: usize },
}

/// A changed or new value as a body (R5, R7): a `Plain` stream when `compress` is set — Flate with
/// `/Filter /FlateDecode`; encoded data as they are. The offset of the body; in `composed` — what
/// to check in the output (R14).
pub fn write_value(
    out: &mut Output,
    id: ObjId,
    value: &crate::store::Value,
    compress: bool,
    composed: &mut Vec<(ObjId, Expected)>,
) -> Result<usize, Error> {
    use crate::store::StreamData;
    match &value.parsed.body {
        Body::Object(object) => {
            composed.push((id, Expected::Object(value.parsed.clone())));
            out.value(id, object)
        }
        Body::Stream(stream) => {
            let packed;
            let (dict, data): (Dict, &[u8]) = match &value.data {
                Some(StreamData::Plain(bytes)) if compress => {
                    packed = pack::flate(bytes)?;
                    let mut dict = with_length(&stream.dict, packed.len())?;
                    dict.insert(Name::new("Filter"), Object::Name(Name::new("FlateDecode")));
                    (dict, &packed)
                }
                Some(StreamData::Plain(bytes)) => (with_length(&stream.dict, bytes.len())?, bytes),
                Some(StreamData::Encoded(slice)) => {
                    (with_length(&stream.dict, slice.len())?, slice)
                }
                None => (with_length(&stream.dict, stream.data.len())?, &stream.data),
            };
            let (at, _) = out.stream(id, &dict, data)?;
            composed.push((
                id,
                Expected::Stream {
                    dict: Box::new(dict),
                    length: data.len(),
                },
            ));
            Ok(at)
        }
    }
}

/// A dictionary with a direct `/Length` in place of the previous one or at the end.
pub fn with_length(dict: &Dict, length: usize) -> Result<Dict, Error> {
    let mut dict = dict.clone();
    let length = i64::try_from(length).map_err(|_| limit("stream data longer than i64"))?;
    dict.insert(Name::new("Length"), Object::Int(length));
    Ok(dict)
}

/// The output trailer without `/ID` (R4): `/Size`, then the trailer keys of the source in its order
/// with the `set_trailer` edits, except the keys the write itself writes.
pub fn trailer(store: &Store, size: u32) -> Result<Dict, Error> {
    let mut pairs = vec![(Name::new("Size"), Object::Int(i64::from(size)))];
    pairs.extend(
        store
            .trailer()
            .iter()
            .filter(|(key, _)| !WRITER_KEYS.contains(&key.as_bytes()))
            .map(|(key, value)| (key.clone(), value.clone())),
    );
    Dict::from_pairs(pairs)
}

/// The first 16 bytes of SHA-256.
fn digest16(parts: &[&[u8]]) -> Vec<u8> {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part);
    }
    first16(hasher)
}

/// The first 16 bytes of a digest.
fn first16(digest: Sha256) -> Vec<u8> {
    digest.finalize().get(..16).unwrap_or_default().to_vec()
}

/// The output `/ID` (R6): the second part is from the output bytes up to the xref section and the
/// trailer record without `/ID`; the first is the first string of the source `/ID`, otherwise from
/// the bytes of `input` (update section: the source bytes), and without them, as in a full save,
/// equal to the second.
pub fn file_id(
    store: &Store,
    input: Option<&[u8]>,
    version: Version,
    prefix: &[u8],
    trailer: &[u8],
    warnings: &mut Vec<Warning>,
) -> Object {
    let second = digest16(&[prefix, trailer]);
    file_id_of(store, input, version, second, warnings)
}

/// [`file_id`] with its second string ready.
fn file_id_of(
    store: &Store,
    input: Option<&[u8]>,
    version: Version,
    second: Vec<u8>,
    warnings: &mut Vec<Warning>,
) -> Object {
    let source = source_id(store, warnings);
    let first = match (source, input) {
        (Some(first), _) => {
            if version >= (Version { major: 2, minor: 0 }) && first.len() < 16 {
                warnings.push(Warning::new(
                    "pdf.id",
                    format!(
                        "first string of the source /ID is {} bytes, in PDF 2.0 not shorter than 16; carried over as is",
                        first.len()
                    ),
                ));
            }
            first
        }
        (None, Some(input)) => digest16(&[input]),
        (None, None) => second.clone(),
    };
    Object::Array(vec![Object::Str(first), Object::Str(second)])
}

/// The first `/ID` line of the source: a direct array of two strings or a reference to it. Any
/// other `/ID` is as none, with the warning `pdf.id`.
fn source_id(store: &Store, warnings: &mut Vec<Warning>) -> Option<Vec<u8>> {
    let value = store.trailer().get(b"ID")?;
    let resolved = match value {
        Object::Ref(id) => match store.get(*id) {
            Ok(Some(parsed)) => match &parsed.body {
                Body::Object(object) => Some(object.clone()),
                Body::Stream(_) => None,
            },
            _ => None,
        },
        other => Some(other.clone()),
    };
    if let Some(Object::Array(items)) = &resolved
        && let [Object::Str(first), Object::Str(_)] = items.as_slice()
    {
        // An empty first string is no identifier (ISO 32000-1, 14.4): as no /ID.
        if first.is_empty() {
            warnings.push(Warning::new(
                "pdf.id",
                "the first /ID string of the source is empty: the first part of /ID is written anew",
            ));
            return None;
        }
        return Some(first.clone());
    }
    warnings.push(Warning::new(
        "pdf.id",
        "source /ID is not an array of two strings: the first part of /ID is written anew",
    ));
    None
}

/// The `/Version` of the catalog as a version; missing or not a name of the form `M.m` — `None`.
pub fn catalog_entry(catalog: &Dict) -> Option<Version> {
    let Some(Object::Name(name)) = catalog.get(b"Version") else {
        return None;
    };
    let text = std::str::from_utf8(name.as_bytes()).ok()?;
    let (major, minor) = text.split_once('.')?;
    Some(Version {
        major: major.parse().ok()?,
        minor: minor.parse().ok()?,
    })
}

/// The output catalog (an edit or the source).
pub fn catalog(store: &Store) -> Result<Option<(ObjId, Dict)>, Error> {
    let Some(root) = store.root() else {
        return Ok(None);
    };
    let Some(parsed) = store.get(root)? else {
        return Ok(None);
    };
    Ok(match &parsed.body {
        Body::Object(Object::Dict(dict)) => Some((root, dict.clone())),
        _ => None,
    })
}

/// The effective version of a full save: the output header `header` and the `/Version` of the
/// output catalog (§7.5.2). Compression, `pdf.id` at 2.0 and `Summary::version` follow it; it does
/// not raise the header. An unreadable catalog — the header version.
pub fn effective_version(store: &Store, header: Version) -> Version {
    catalog(store)
        .ok()
        .flatten()
        .and_then(|(_, dict)| catalog_entry(&dict))
        .map_or(header, |entry| entry.max(header))
}

/// The output version: the largest of the header, the required one and `floor`.
pub fn output_version(store: &Store, floor: Option<Version>) -> Version {
    [Some(store.header()), store.required(), floor]
        .into_iter()
        .flatten()
        .max()
        .unwrap_or(store.header())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod source_id_tests {
    use super::*;
    use crate::error::Limits;
    use crate::file::File;
    use crate::testing::{Builder, RED};

    fn store(trailer: &str) -> Store {
        let mut builder = Builder::new("1.7");
        let rows = builder.base(RED);
        let xref = builder.table(&rows, trailer);
        builder.startxref(xref);
        Store::from_file(File::open(Bytes::from(builder.0), &Limits::default()).unwrap())
    }

    fn id(store: &Store, input: Option<&[u8]>) -> (Object, Vec<Warning>) {
        let mut warnings = Vec::new();
        let version = Version { major: 1, minor: 7 };
        let id = file_id(
            store,
            input,
            version,
            b"%PDF-1.7",
            b"trailer",
            &mut warnings,
        );
        (id, warnings)
    }

    /// An empty first string gives the /ID of a source without /ID, with `pdf.id`; a non-empty one
    /// is carried over without a warning.
    #[test]
    fn empty_first_string_is_no_id() {
        let empty = store("/Size 5 /Root 1 0 R /ID [<> <0102>]");
        let none = store("/Size 5 /Root 1 0 R");
        let kept = store("/Size 5 /Root 1 0 R /ID [<0A0B> <0102>]");
        for input in [None, Some(&b"%PDF-1.7 source"[..])] {
            let (from_empty, warnings) = id(&empty, input);
            let (from_none, quiet) = id(&none, input);
            assert_eq!(from_empty, from_none);
            assert!(warnings.iter().any(|warning| warning.code == "pdf.id"));
            assert!(quiet.is_empty());
            let (from_kept, kept_warnings) = id(&kept, input);
            let Object::Array(items) = from_kept else {
                panic!("/ID is not an array")
            };
            assert_eq!(items.first(), Some(&Object::Str(vec![0x0A, 0x0B])));
            assert!(kept_warnings.is_empty());
        }
    }
}
