//! Image records outside the process: the hook an embedder gives a [`crate::KeptDocument`] to
//! keep decoded image records past the store and the process ([`ImageRecords`]), the key of a
//! record ([`RecordKey`], D3) and its bytes ([`ImageRecord`], D4).
//!
//!
//! A record is head ‖ rows ‖ trailer, integers little-endian:
//! - the head: magic `ifpdfimr`, [`FORMAT`] (u32), the head's length (u32, these fields
//!   included), the key (32 bytes), `row_bytes` (u64), `height` (u32), the rows held (u32, at most
//!   `height`), the `image_work` charge of its decode on one thread (u64), the profile header's answer (u8: 0 none,
//!   1 false, 2 true; the work of its read, u64, follows 1 and 2), then the notes: warnings,
//!   repairs, not ready, by the standard, each a u32 count and per text a u32 length and its UTF-8
//!   bytes; drawn, a u32 count and per note its text, a u8 (1 when the former text follows) and
//!   that text; last, what a DCT decode's memory and charge depend on: one decoder's working set
//!   (u64), whether it runs in bands (u8), the charge of one decode (u64), the count of several
//!   threads whose charge it tells (u32, 0 for any, 1 for none) and whether a decode on several
//!   threads is charged once more (u8);
//! - the rows: `count × row_bytes` bytes, row 0 first;
//! - the trailer: CRC-32 of head ‖ rows (u32).

use std::fmt;
use std::io::{self, Write};
use std::sync::Arc;

use ifpdf_image::{Branch, Codec, DrawnNote, JpxColor, Layout, Notes};
use sha2::{Digest as _, Sha256};

use crate::image::{Header, Kept, Needs};
use crate::kept::ImageKey;
use crate::kept_key::{self, Source};

/// The byte layout of a record (D4), in its head and its key; bumped in the commit that changes
/// the layout.
pub(crate) const FORMAT: u32 = 3;

const MAGIC: [u8; 8] = *b"ifpdfimr";

/// The head's fixed fields, through the answer's tag byte.
const FIXED: usize = 8 + 4 + 4 + 32 + 8 + 4 + 4 + 8 + 1;

/// The trailer: the CRC-32.
const TRAILER: usize = 4;

/// The longest head a record has (D4): a decode whose head would pass it is not offered, a record
/// whose head passes it is rejected. Its notes allocate at most about 20 × this at a get.
const HEAD_MAX: usize = 1 << 20;

/// The tag of a record key's hash.
const KEY_TAG: &[u8] = b"ifpdf-render image record key";

/// The engine identity (D3) as `build.rs` passes it: 64 lowercase hex digits.
const IDENTITY: &str = env!("IFPDF_RECORDS_IDENTITY");

/// The bytes a hook gave for a record (D4).
pub(crate) type Buffer = Box<dyn AsRef<[u8]> + Send + Sync>;

/// The engine identity of image records: a digest of the engine's sources (every file of the
/// `ifpdf-*` packages this crate is built from, their manifests included) and of the settings it
/// is built with (target, target features, optimisation level, debug assertions, Rust flags, the
/// `rustc` version, the C compiler of the engine's C code, its arguments and version). A constant
/// made at build time: it names no build, time, path or embedder input, so two builds of one
/// engine revision with the same compilers, target and flags give one identity.
///
/// Every [`RecordKey`] holds it. A folder of records named by it lets the embedder delete the
/// records of other identities.
///
/// Third-party decoder versions are **not** included: the versions of the registry crates the
/// engine's packages depend on (and their transitive dependencies) are resolved by the embedder's
/// `Cargo.lock`, which no build script of the engine can read. The host adds them: it names its
/// folder of records from this identity plus a digest of the names, versions and sources its
/// lockfile resolves for the packages `ifpdf-render` reaches.
pub fn records_identity() -> [u8; 32] {
    let mut out = [0u8; 32];
    for (byte, pair) in out.iter_mut().zip(IDENTITY.as_bytes().as_chunks::<2>().0) {
        *byte = std::str::from_utf8(pair.as_slice())
            .ok()
            .and_then(|pair| u8::from_str_radix(pair, 16).ok())
            .unwrap_or(0);
    }
    out
}

/// The storage of decoded image records outside the process, given to
/// [`crate::KeptDocument::with_records`].
///
/// The store asks [`ImageRecords::get`] when a draw reads an image its memory does not hold, and
/// offers [`ImageRecords::put`] each record it decodes whole; [`ImageRecords::reject`] names a
/// record `get` gave that is damaged or of another key. An image without a filter is the exception:
/// the store keeps it by its object, and it is neither asked for nor offered. The three calls run
/// on the render's threads, synchronously, never under the store's lock; one hook may serve any
/// number of stores and documents (a key names no document or object). The store never assumes a
/// put kept, never orders puts, and renders as fresh whatever `get` gives: a missing, short or
/// damaged record is a miss, and the image is decoded and offered again.
///
/// A record with the right key and a valid checksum is served: the checksum guards against
/// damage, not forgery. Keep the folder of records writable by the embedder only.
///
/// ```
/// use std::collections::HashMap;
/// use std::sync::{Arc, Mutex};
///
/// use ifpdf_model::{Bytes, Document, Limits};
/// use ifpdf_render::{
///     ImageRecord, ImageRecords, KeptDocument, Options, RecordKey, Rejected, render,
/// };
///
/// /// Records in memory: the bytes `write_to` gives, by key.
/// #[derive(Default)]
/// struct Memory(Mutex<HashMap<RecordKey, Vec<u8>>>);
///
/// impl ImageRecords for Memory {
///     fn get(&self, key: &RecordKey) -> Option<Box<dyn AsRef<[u8]> + Send + Sync>> {
///         let bytes = self.0.lock().ok()?.get(key)?.clone();
///         Some(Box::new(bytes))
///     }
///
///     fn put(&self, key: &RecordKey, record: ImageRecord) {
///         // A file store queues the record to its own writer thread instead: `write_to` writes
///         // the rows chunk by chunk and computes the checksum as it writes.
///         let mut bytes = Vec::with_capacity(record.size() as usize);
///         if record.write_to(&mut bytes).is_ok()
///             && let Ok(mut map) = self.0.lock()
///         {
///             map.insert(*key, bytes);
///         }
///     }
///
///     fn reject(&self, key: &RecordKey, reason: Rejected) {
///         eprintln!("record {key} rejected: {reason}");
///         if let Ok(mut map) = self.0.lock() {
///             map.remove(key);
///         }
///     }
/// }
/// # fn pdf() -> Vec<u8> {
/// #     let content = b"q 72 0 0 72 0 0 cm /Im Do Q";
/// #     let objects: Vec<Vec<u8>> = vec![
/// #         b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
/// #         b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
/// #         b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 72] \
/// #           /Resources << /XObject << /Im 4 0 R >> >> /Contents 5 0 R >>".to_vec(),
/// #         b"<< /Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceGray \
/// #           /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 33 >>\nstream\n\
/// #           30313233343536373839616263646566>\nendstream".to_vec(),
/// #         [format!("<< /Length {} >>\nstream\n", content.len()).as_bytes(), content,
/// #          b"\nendstream"].concat(),
/// #     ];
/// #     let mut out = b"%PDF-1.7\n".to_vec();
/// #     let mut offsets = Vec::new();
/// #     for (i, body) in objects.iter().enumerate() {
/// #         offsets.push(out.len());
/// #         out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
/// #         out.extend_from_slice(body);
/// #         out.extend_from_slice(b"\nendobj\n");
/// #     }
/// #     let xref = out.len();
/// #     let size = objects.len() + 1;
/// #     out.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f \n").as_bytes());
/// #     for at in offsets {
/// #         out.extend_from_slice(format!("{at:010} 00000 n \n").as_bytes());
/// #     }
/// #     out.extend_from_slice(
/// #         format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n")
/// #             .as_bytes(),
/// #     );
/// #     out
/// # }
///
/// let records = Arc::new(Memory::default());
/// for run in 0..2 {
///     // Each run opens the file anew, as a new process would.
///     let doc = Arc::new(Document::open(Bytes::from(pdf()), &Limits::default()).unwrap());
///     let kept = KeptDocument::with_records(doc.clone(), 256 << 20, records.clone());
///     let page = doc.page(1).unwrap().unwrap();
///     let mut options = Options::new(72);
///     options.kept = Some(kept.clone());
///     render(&doc, &page, &options).unwrap();
///     let stats = kept.stats();
///     // The first run decodes the image and offers its record; the second reads it.
///     let expected = if run == 0 { (0, 1) } else { (1, 0) };
///     assert_eq!((stats.records_read, stats.records_put), expected);
/// }
/// ```
pub trait ImageRecords: Send + Sync {
    /// The bytes of the record of `key` as [`ImageRecord::write_to`] wrote them, or `None`. The
    /// rows are served from the buffer given, never copied; the store holds it while it holds the
    /// record. A mapped file must not be truncated or rewritten while mapped.
    fn get(&self, key: &RecordKey) -> Option<Box<dyn AsRef<[u8]> + Send + Sync>>;

    /// A record decoded whole, offered for keeping: it shares the store's rows, so this call
    /// copies nothing; write it with [`ImageRecord::write_to`], here or on another thread.
    fn put(&self, key: &RecordKey, record: ImageRecord);

    /// The record `get` gave for `key` is not served: damaged, or of another key, format or size.
    fn reject(&self, key: &RecordKey, reason: Rejected);
}

/// The key of an image record outside the process (D3): SHA-256 of the record format, the content
/// key's version, the engine identity ([`records_identity`]), the image's content digest, its row
/// slicing, mask role and limits, the layout of the opened image, and whether the document repairs
/// a wrong Flate checksum. It names no document, object or path. [`fmt::Display`] gives 64 lowercase hex digits, usable as a file name.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct RecordKey([u8; 32]);

impl RecordKey {
    /// The 32 bytes of the key.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Display for RecordKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for b in self.0 {
            write!(f, "{b:02x}")?;
        }
        Ok(())
    }
}

/// Why a record [`ImageRecords::get`] gave is not served (D4).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rejected {
    /// Its length does not hold or does not match its fields.
    Length,
    /// Another magic or format, an unknown tag, or a text that is not UTF-8.
    Format,
    /// The record of another key.
    Key,
    /// A size field out of its bounds: the row size or height not the key's, more rows than the
    /// height, a head over 1 MiB, a text past the head.
    Size,
    /// The checksum does not match.
    Checksum,
}

impl fmt::Display for Rejected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Rejected::Length => "the record's length does not match its fields",
            Rejected::Format => "not an image record of this format",
            Rejected::Key => "the record of another key",
            Rejected::Size => "a size field out of its bounds",
            Rejected::Checksum => "the checksum does not match",
        })
    }
}

/// A decoded image record offered to [`ImageRecords::put`]: it shares the store's rows (no copy)
/// and stays in memory while the embedder holds it, after the store evicts it.
#[derive(Clone)]
pub struct ImageRecord {
    head: Arc<[u8]>,
    kept: Arc<Kept>,
}

impl fmt::Debug for ImageRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImageRecord")
            .field("size", &self.size())
            .finish()
    }
}

impl ImageRecord {
    /// The record of `kept` under `key`; `None` when its head would pass 1 MiB.
    pub(crate) fn new(key: &RecordKey, kept: Arc<Kept>) -> Option<ImageRecord> {
        let head = head(key, &kept)?;
        Some(ImageRecord {
            head: head.into(),
            kept,
        })
    }

    /// The bytes [`ImageRecord::write_to`] writes.
    pub fn size(&self) -> u64 {
        let rows: usize = self.kept.parts().map(<[u8]>::len).sum();
        (self.head.len() + rows + TRAILER) as u64
    }

    /// Write the record: the head, the rows chunk by chunk, the checksum trailer, computing the
    /// checksum as it writes, on the caller's thread.
    pub fn write_to(&self, out: &mut dyn Write) -> io::Result<()> {
        let mut crc = crc32fast::Hasher::new();
        out.write_all(&self.head)?;
        crc.update(&self.head);
        for part in self.kept.parts() {
            out.write_all(part)?;
            crc.update(part);
        }
        out.write_all(&crc.finalize().to_le_bytes())
    }
}

/// A count or a length as u32, or `None`.
fn put_u32(out: &mut Vec<u8>, n: usize) -> Option<()> {
    out.extend_from_slice(&u32::try_from(n).ok()?.to_le_bytes());
    Some(())
}

fn put_text(out: &mut Vec<u8>, text: &str) -> Option<()> {
    put_u32(out, text.len())?;
    out.extend_from_slice(text.as_bytes());
    (out.len() <= HEAD_MAX).then_some(())
}

/// The head of `kept` under `key`; `None` past [`HEAD_MAX`].
fn head(key: &RecordKey, kept: &Kept) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&FORMAT.to_le_bytes());
    // The head's length, set at the end.
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&key.0);
    out.extend_from_slice(&u64::try_from(kept.row_bytes()).ok()?.to_le_bytes());
    out.extend_from_slice(&kept.height().to_le_bytes());
    out.extend_from_slice(&kept.count().to_le_bytes());
    out.extend_from_slice(&kept.work().to_le_bytes());
    match kept.answer() {
        None => out.push(0),
        Some((lab, spent)) => {
            out.push(1 + u8::from(lab));
            out.extend_from_slice(&spent.to_le_bytes());
        }
    }
    let Notes {
        warnings,
        repairs,
        not_ready,
        standard,
        drawn,
    } = kept.notes();
    for list in [warnings, repairs, not_ready, standard] {
        put_u32(&mut out, list.len())?;
        for text in list {
            put_text(&mut out, text)?;
        }
    }
    put_u32(&mut out, drawn.len())?;
    for DrawnNote { text, was } in drawn {
        put_text(&mut out, text)?;
        match was {
            None => out.push(0),
            Some(was) => {
                out.push(1);
                put_text(&mut out, was)?;
            }
        }
    }
    let Needs {
        set,
        bands,
        charge,
        bound,
        again,
    } = kept.needs();
    out.extend_from_slice(&set.to_le_bytes());
    out.push(u8::from(bands));
    out.extend_from_slice(&charge.to_le_bytes());
    out.extend_from_slice(&bound.unwrap_or(0).to_le_bytes());
    out.push(u8::from(again));
    if out.len() > HEAD_MAX {
        return None;
    }
    let len = u32::try_from(out.len()).ok()?;
    out.get_mut(12..16)?.copy_from_slice(&len.to_le_bytes());
    Some(out)
}

/// The fields of a record's head that a get takes (D4).
#[derive(Debug)]
pub(crate) struct Parsed {
    /// The head's length: the offset of row 0.
    pub(crate) head: usize,
    pub(crate) count: u32,
    pub(crate) work: u64,
    pub(crate) answer: Option<Header>,
    pub(crate) notes: Notes,
    pub(crate) needs: Needs,
}

/// The bytes of a head read in order, within `end`.
struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
    end: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], Rejected> {
        if n > self.end.saturating_sub(self.at) {
            return Err(Rejected::Length);
        }
        let out = self
            .bytes
            .get(self.at..self.at + n)
            .ok_or(Rejected::Length)?;
        self.at += n;
        Ok(out)
    }

    fn u8(&mut self) -> Result<u8, Rejected> {
        self.take(1)?.first().copied().ok_or(Rejected::Length)
    }

    fn flag(&mut self) -> Result<bool, Rejected> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Rejected::Format),
        }
    }

    fn u32(&mut self) -> Result<u32, Rejected> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes(
            b.try_into().map_err(|_| Rejected::Length)?,
        ))
    }

    fn u64(&mut self) -> Result<u64, Rejected> {
        let b = self.take(8)?;
        Ok(u64::from_le_bytes(
            b.try_into().map_err(|_| Rejected::Length)?,
        ))
    }

    /// A text: its length within the head's bytes left ([`Rejected::Size`]), then UTF-8.
    fn text(&mut self) -> Result<String, Rejected> {
        let n = self.u32()? as usize;
        if n > self.end.saturating_sub(self.at) {
            return Err(Rejected::Size);
        }
        let bytes = self.take(n)?;
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|_| Rejected::Format)
    }
}

/// The checks of a get (D4), in order, before any allocation: the length holds the fixed fields
/// and the trailer; magic and format; the head's length within the record and at most 1 MiB; the
/// key the one `asked`; the row size and height the key's, the rows at most the height; the
/// length exactly head + rows + trailer; the CRC; then the notes, each text within the head and
/// UTF-8, the head ending at its stated length. Nothing is reserved from a count or a length: an
/// entry is allocated once its bytes are read.
pub(crate) fn parse(
    bytes: &[u8],
    asked: &RecordKey,
    row_bytes: usize,
    height: u32,
) -> Result<Parsed, Rejected> {
    if bytes.len() < FIXED + TRAILER {
        return Err(Rejected::Length);
    }
    let mut at = Cursor {
        bytes,
        at: 0,
        end: FIXED,
    };
    if at.take(MAGIC.len())? != MAGIC || at.u32()? != FORMAT {
        return Err(Rejected::Format);
    }
    let head = at.u32()? as usize;
    let body = bytes.len() - TRAILER;
    if head < FIXED || head > body {
        return Err(Rejected::Length);
    }
    if head > HEAD_MAX {
        return Err(Rejected::Size);
    }
    if at.take(asked.0.len())? != asked.0 {
        return Err(Rejected::Key);
    }
    let rows = at.u64()?;
    let stated = at.u32()?;
    let count = at.u32()?;
    if usize::try_from(rows) != Ok(row_bytes) || stated != height || count > height {
        return Err(Rejected::Size);
    }
    let total = (count as usize)
        .checked_mul(row_bytes)
        .and_then(|rows| rows.checked_add(head))
        .and_then(|n| n.checked_add(TRAILER));
    if total != Some(bytes.len()) {
        return Err(Rejected::Length);
    }
    let (data, trailer) = bytes.split_at_checked(body).ok_or(Rejected::Length)?;
    let stored = u32::from_le_bytes(trailer.try_into().map_err(|_| Rejected::Length)?);
    if crc32fast::hash(data) != stored {
        return Err(Rejected::Checksum);
    }
    let work = at.u64()?;
    at.end = head;
    let answer = match at.u8()? {
        0 => None,
        tag @ (1 | 2) => Some((tag == 2, at.u64()?)),
        _ => return Err(Rejected::Format),
    };
    let mut notes = Notes::default();
    let Notes {
        warnings,
        repairs,
        not_ready,
        standard,
        drawn,
    } = &mut notes;
    for list in [warnings, repairs, not_ready, standard] {
        for _ in 0..at.u32()? {
            list.push(at.text()?);
        }
    }
    for _ in 0..at.u32()? {
        let text = at.text()?;
        let was = match at.u8()? {
            0 => None,
            1 => Some(at.text()?),
            _ => return Err(Rejected::Format),
        };
        drawn.push(DrawnNote { text, was });
    }
    let needs = Needs {
        set: at.u64()?,
        bands: at.flag()?,
        charge: at.u64()?,
        bound: Some(at.u32()?).filter(|&threads| threads > 0),
        again: at.flag()?,
    };
    if at.at != head {
        return Err(Rejected::Length);
    }
    Ok(Parsed {
        head,
        count,
        work,
        answer,
        notes,
        needs,
    })
}

/// The record `buffer` holds for `asked`, its rows served from the buffer (D4), or why not.
pub(crate) fn read(
    buffer: Buffer,
    asked: &RecordKey,
    row_bytes: usize,
    height: u32,
) -> Result<Kept, Rejected> {
    let parsed = parse((*buffer).as_ref(), asked, row_bytes, height)?;
    Ok(Kept::from_read(buffer, row_bytes, height, parsed))
}

/// The record key of `key` with the image opened as `layout` (D3); `None` for an image kept by its
/// object, which names nothing across processes. `repairs`: the document repairs a wrong Flate
/// checksum.
pub(crate) fn record_key(key: &ImageKey, layout: &Layout, repairs: bool) -> Option<RecordKey> {
    key_with(&records_identity(), key, layout, repairs)
}

fn key_with(
    identity: &[u8; 32],
    key: &ImageKey,
    layout: &Layout,
    repairs: bool,
) -> Option<RecordKey> {
    let ImageKey {
        source,
        row_bytes,
        height,
        mask,
        image_bytes,
        codec_memory,
    } = key;
    let Source::Content(digest) = source else {
        return None;
    };
    let Layout {
        width: opened_width,
        height: opened_height,
        components,
        bits,
        row_bytes: opened_row_bytes,
        stencil,
        branch,
        codec,
        jpx,
        codec_memory: opened_codec_memory,
    } = layout;
    let mut hash = Sha256::new();
    hash.update(KEY_TAG);
    hash.update(FORMAT.to_le_bytes());
    hash.update(kept_key::VERSION.to_le_bytes());
    hash.update(identity);
    hash.update(digest);
    hash.update((*row_bytes as u64).to_le_bytes());
    hash.update(height.to_le_bytes());
    hash.update([u8::from(*mask)]);
    hash.update(image_bytes.to_le_bytes());
    hash.update(codec_memory.to_le_bytes());
    hash.update(opened_width.to_le_bytes());
    hash.update(opened_height.to_le_bytes());
    hash.update([*components, *bits]);
    hash.update((*opened_row_bytes as u64).to_le_bytes());
    hash.update([u8::from(*stencil)]);
    hash.update([match branch {
        Branch::Mono => 0u8,
        Branch::Color => 1,
        Branch::Frac => 2,
    }]);
    hash.update([match codec {
        Codec::None => 0u8,
        Codec::Dct => 1,
        Codec::Jpx => 2,
        Codec::Jbig2 => 3,
        Codec::Ccitt => 4,
    }]);
    match jpx {
        None => hash.update([0u8]),
        Some(JpxColor::Cmyk) => hash.update([1u8]),
        Some(JpxColor::Rgb) => hash.update([2u8]),
        Some(JpxColor::SRgb) => hash.update([3u8]),
        Some(JpxColor::SGray) => hash.update([4u8]),
        Some(JpxColor::Icc(profile)) => {
            hash.update([5u8]);
            hash.update((profile.len() as u64).to_le_bytes());
            hash.update(profile);
        }
        Some(JpxColor::Gray) => hash.update([6u8]),
        Some(JpxColor::SYcc) => hash.update([7u8]),
        Some(JpxColor::Lab(range)) => {
            hash.update([8u8]);
            for v in range.get() {
                hash.update(v.to_bits().to_le_bytes());
            }
        }
        Some(JpxColor::RommRgb) => hash.update([9u8]),
    }
    hash.update(opened_codec_memory.to_le_bytes());
    hash.update([u8::from(repairs)]);
    Some(RecordKey(hash.finalize().into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: RecordKey = RecordKey([7; 32]);

    const NEEDS: Needs = Needs {
        set: 78,
        bands: true,
        charge: 617,
        bound: Some(8),
        again: true,
    };

    /// T2's record: 3 rows of 5 bytes, a note in each list, a header answer.
    fn record(notes: Notes) -> (Vec<u8>, Vec<u8>) {
        let rows: Vec<u8> = (0u8..15).map(|b| b.wrapping_mul(29)).collect();
        let parsed = Parsed {
            head: 0,
            count: 3,
            work: 1234,
            answer: Some((true, 56)),
            notes,
            needs: NEEDS,
        };
        let kept = Kept::from_read(Box::new(rows.clone()), 5, 3, parsed);
        let record = ImageRecord::new(&KEY, Arc::new(kept)).expect("a small head");
        let mut bytes = Vec::new();
        record.write_to(&mut bytes).unwrap();
        assert_eq!(bytes.len() as u64, record.size());
        (bytes, rows)
    }

    fn notes() -> Notes {
        Notes {
            warnings: vec!["a warning".into()],
            repairs: vec!["a repair".into()],
            not_ready: vec!["a kind".into()],
            standard: vec!["a rule".into()],
            drawn: vec![DrawnNote {
                text: "drawn".into(),
                was: Some("was".into()),
            }],
        }
    }

    fn check(bytes: &[u8]) -> Result<Parsed, Rejected> {
        parse(bytes, &KEY, 5, 3)
    }

    /// The bytes with `change` made, the CRC made valid again.
    fn forged(bytes: &[u8], change: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
        let mut out = bytes[..bytes.len() - TRAILER].to_vec();
        change(&mut out);
        let crc = crc32fast::hash(&out);
        out.extend_from_slice(&crc.to_le_bytes());
        out
    }

    fn set_u32(bytes: &mut [u8], at: usize, value: u32) {
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }

    /// The offset of the warnings' count: past the fixed fields and the answer's work.
    const LISTS: usize = FIXED + 8;

    #[test]
    fn record_checks() {
        // (a) The bytes parse back to equal rows, notes, work and answer.
        let (bytes, rows) = record(notes());
        let kept = read(Box::new(bytes.clone()), &KEY, 5, 3).expect("parses");
        let back: Vec<u8> = kept.parts().flatten().copied().collect();
        assert_eq!(back, rows);
        assert_eq!(
            (kept.notes(), kept.work(), kept.answer(), kept.count()),
            (&notes(), 1234, Some((true, 56)), 3)
        );
        assert_eq!(kept.needs(), NEEDS);

        // (b) Every truncation and one byte appended: `Length`.
        for n in 0..bytes.len() {
            assert_eq!(check(&bytes[..n]).unwrap_err(), Rejected::Length, "{n}");
        }
        let mut longer = bytes.clone();
        longer.push(0);
        assert_eq!(check(&longer).unwrap_err(), Rejected::Length);

        // (c) Each single byte XOR 0x01: never served.
        for at in 0..bytes.len() {
            let mut flipped = bytes.clone();
            flipped[at] ^= 0x01;
            assert!(check(&flipped).is_err(), "byte {at}");
        }

        // (d) Forged, the CRC valid: each its reason.
        let head = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
        let cases: Vec<(&str, Vec<u8>, Rejected)> = vec![
            (
                "count > height",
                forged(&bytes, |b| set_u32(b, 60, 4)),
                Rejected::Size,
            ),
            (
                "row_bytes",
                forged(&bytes, |b| b[48..56].copy_from_slice(&6u64.to_le_bytes())),
                Rejected::Size,
            ),
            (
                "head past the data",
                forged(&bytes, |b| {
                    let past = b.len() as u32 + 1;
                    set_u32(b, 12, past);
                }),
                Rejected::Length,
            ),
            (
                "head over 1 MiB",
                forged(&bytes, |b| {
                    let rows = b.split_off(head);
                    b.resize(HEAD_MAX + 1, 0);
                    b.extend_from_slice(&rows);
                    set_u32(b, 12, (HEAD_MAX + 1) as u32);
                }),
                Rejected::Size,
            ),
            (
                "text length",
                forged(&bytes, |b| set_u32(b, LISTS + 4, u32::MAX)),
                Rejected::Size,
            ),
            (
                "invalid UTF-8",
                forged(&bytes, |b| b[LISTS + 8] = 0xFF),
                Rejected::Format,
            ),
            ("magic", forged(&bytes, |b| b[0] ^= 0x20), Rejected::Format),
            (
                "FORMAT",
                forged(&bytes, |b| set_u32(b, 8, FORMAT - 1)),
                Rejected::Format,
            ),
            ("key", forged(&bytes, |b| b[16] ^= 0xFF), Rejected::Key),
        ];
        for (name, forged, reason) in &cases {
            assert_eq!(check(forged).unwrap_err(), *reason, "{name}");
        }
        // A list count of u32::MAX with no texts: the head ends inside the list.
        let (empty, _) = record(Notes::default());
        let end = u32::from_le_bytes(empty[12..16].try_into().unwrap()) as usize;
        let counted = forged(&empty, |b| {
            b.drain(LISTS + 4..end);
            set_u32(b, 12, LISTS as u32 + 4);
            set_u32(b, LISTS, u32::MAX);
        });
        assert_eq!(check(&counted).unwrap_err(), Rejected::Length);
        // Another key asked, through the get's path.
        let other = RecordKey([8; 32]);
        let asked = read(Box::new(bytes.clone()), &other, 5, 3).map(|_| ());
        assert_eq!(asked, Err(Rejected::Key));
    }

    fn layout() -> Layout {
        Layout {
            width: 4,
            height: 3,
            components: 1,
            bits: 8,
            row_bytes: 4,
            stencil: false,
            branch: Branch::Mono,
            codec: Codec::None,
            jpx: Some(JpxColor::Icc(vec![1, 2, 3])),
            codec_memory: 1 << 20,
        }
    }

    fn image_key() -> ImageKey {
        ImageKey {
            source: Source::Content([3; 32]),
            row_bytes: 4,
            height: 3,
            mask: false,
            image_bytes: 1 << 30,
            codec_memory: 1 << 20,
        }
    }

    #[test]
    fn record_key_separates() {
        let id = [1u8; 32];
        let base = key_with(&id, &image_key(), &layout(), false).expect("a content");
        assert_eq!(key_with(&id, &image_key(), &layout(), false), Some(base));
        let mut keys: Vec<(&str, ImageKey, Layout, [u8; 32])> = Vec::new();
        let mut add = |name, change: &dyn Fn(&mut ImageKey, &mut Layout), id| {
            let (mut key, mut layout) = (image_key(), layout());
            change(&mut key, &mut layout);
            keys.push((name, key, layout, id));
        };
        add("identity", &|_, _| {}, [2; 32]);
        add("digest", &|k, _| k.source = Source::Content([4; 32]), id);
        add("row_bytes", &|k, _| k.row_bytes = 5, id);
        add("height", &|k, _| k.height = 4, id);
        add("mask", &|k, _| k.mask = true, id);
        add("image_bytes", &|k, _| k.image_bytes += 1, id);
        add("codec_memory", &|k, _| k.codec_memory += 1, id);
        add("width", &|_, l| l.width = 5, id);
        add("codec", &|_, l| l.codec = Codec::Dct, id);
        add(
            "jpx Icc",
            &|_, l| l.jpx = Some(JpxColor::Icc(vec![1, 2, 4])),
            id,
        );
        let lab = |b_max| {
            move |_: &mut ImageKey, l: &mut Layout| {
                let range = ifpdf_image::LabRange::new([-100.0, 100.0, -100.0, b_max]);
                l.jpx = Some(JpxColor::Lab(range));
            }
        };
        add("jpx Lab", &lab(100.0), id);
        add("jpx Lab of another range", &lab(99.0), id);
        add("jpx RommRgb", &|_, l| l.jpx = Some(JpxColor::RommRgb), id);
        let mut seen = vec![Some(base)];
        for (name, key, layout, id) in &keys {
            let found = key_with(id, key, layout, false);
            assert!(!seen.contains(&found), "{name}");
            seen.push(found);
        }
    }
}
