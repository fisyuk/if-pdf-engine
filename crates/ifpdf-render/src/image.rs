//! Drawing images: an image XObject and an inline one, an `ImageMask` with the fill colour, a
//! `/Mask` mask by a stream and a colour key, `/Interpolate` (variant (A) R9) and smoothing
//! enlargement of a mask.
//!
//!
//! The data and numbers — `ifpdf-image`, the pixel choice and the filter — `ifpdf-raster::image`,
//! the colour — `ifpdf-color` ([`ifpdf_color::Converter::image`]: input without clamping, OPM 0 for
//! an image; for an `ImageMask` — the fill colour by the fill path, OPM from the state). The clip —
//! to the chosen pixels (§2.9) by a device region. The rows go as they are decompressed; for a
//! codec — the whole image within R13.
//!
//! The kinds as the pass goes (R3, R16): G — into the gs complaints of the page ('gs-repair'), R7+ —
//! into not-ready 'R7+', class 2 — the warnings `pdf.image`, by the standard where gs differs —
//! `pdf.by_standard` (decision of 2026-11-29).
//!

use std::cell::Cell;
use std::ops::ControlFlow;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};

use ifpdf_color::{Converter, ImageFork, Ink, Intent, Painted, indexed_index, intent_of, quant};
use ifpdf_content::{ColorSpace, Flow, GState, IccNumbers, Image, Paint, Scope, Src};
use ifpdf_image::Opacity;
use ifpdf_image::smask::{self, Soft};
use ifpdf_image::{Decode, Layout, Opened, table_plane};
use ifpdf_model::filter::Work as Data;
use ifpdf_model::{Document, Object};
use ifpdf_raster::image::{
    Along, Axis, Branch, Context, Depth, Filter, FilterRules, FilterSpec, Interpolation, Kind,
    Orientation, Placement, Rules, Target,
};
use ifpdf_raster::{Area, PixelRect};

use crate::ahead;
use crate::ahead::colors::{Batches, Make, Measure};
use crate::band::Band;
use crate::device::compose::{
    EntryBuilder, EntryForm, EntryInks, Joined, JoinedInk, MakeEntry, ObjectWindow, RowFrame,
    RowInks, ScreenValue, Source,
};
use crate::device::{Device, Gather, plate_screen, space_feature};
use crate::limits;
use crate::list::{Cmd, RowDraw, SourceRow};
use crate::{Error, Features, ImageFilter, Process, Smooth};

/// The largest number of different records of image kinds per page (as for the colour conversion).
const NOTES: usize = 1024;

/// The image kinds of the page as the pass goes (R3).
#[derive(Clone, Debug, Default)]
pub(crate) struct Notes {
    /// Class 2: `pdf.image`.
    pub(crate) warnings: Vec<String>,
    /// G: a gs complaint.
    pub(crate) repairs: Vec<String>,
    /// R7+: not repeated.
    pub(crate) not_ready: Vec<String>,
    /// By the standard, gs differently: `pdf.by_standard`.
    pub(crate) standard: Vec<String>,
    /// An image key the standard forbids: the image not drawn, or drawn as its allowed twin;
    /// `pdf.content`, the text naming the clause.
    pub(crate) content: Vec<String>,
    /// G drawn (a measured gs repair kind is drawn as gs): the kinds gs
    /// does not draw either ([`ifpdf_image::Error::Drawn`]); the page is drawn without the image.
    /// And the kinds gs draws the same way ([`ifpdf_image::Notes::drawn`]), on every image route
    /// (DCT data that end early); the image is drawn as gs draws it. The text goes to
    /// `Rendered::repairs`, never to a refusal.
    pub(crate) drawn: Vec<String>,
    /// `pdf.external_file`: an image XObject, or its `/Mask` or `/SMask` stream, whose external
    /// file gives no data within the image work left or whose `/FFilter` output is over it
    /// ([`ifpdf_image::Error::External`]): the image left out, the page drawn, in every reading.
    ///
    pub(crate) external: Vec<String>,
    /// `render.unmodelled`: an `R7+` kind of an allowed shape, the image left out; the kind
    /// stays in `not_ready` for the draft's list and the mask routes.
    pub(crate) unmodelled: Vec<String>,
}

impl Notes {
    fn lists(&self) -> [&Vec<String>; 8] {
        [
            &self.warnings,
            &self.repairs,
            &self.not_ready,
            &self.standard,
            &self.content,
            &self.drawn,
            &self.external,
            &self.unmodelled,
        ]
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.lists().iter().all(|list| list.is_empty())
    }

    /// The texts of all lists.
    pub(crate) fn texts(&self) -> impl Iterator<Item = &String> {
        self.lists().into_iter().flatten()
    }

    /// Adds the notes of `more` as their objects would.
    pub(crate) fn join(&mut self, more: &Notes) {
        let to = [
            &mut self.warnings,
            &mut self.repairs,
            &mut self.not_ready,
            &mut self.standard,
            &mut self.content,
            &mut self.drawn,
            &mut self.external,
            &mut self.unmodelled,
        ];
        for (list, more) in to.into_iter().zip(more.lists()) {
            for text in more {
                push(list, text.clone());
            }
        }
    }
}

/// The class of an `R7+` image kind: a dictionary the standard forbids (`image_dict`,
/// `pdf.content` naming the clause), a decode fault (`image_data`, `pdf.gs_repair` drawn), else a
/// shape the standard allows that the engine does not draw yet (`unmodelled`).
fn r7_class(kind: &str) -> R7Class {
    const DICT: &[(&str, &str)] = &[
        ("/Mask: not a stream", "ISO 32000-2 8.9.6.3"),
        ("/Mask is longer than 2·n", "ISO 32000-2 8.9.6.4"),
        ("/Mask with a non-number", "ISO 32000-2 8.9.6.4"),
        ("/Mask: /Filter is not made of names", "ISO 32000-2 7.4"),
        (
            "/Mask: /Filter is neither a name nor an array",
            "ISO 32000-2 7.4",
        ),
        ("image without a space", "ISO 32000-2 8.9.5"),
        ("image XObject is not a stream", "ISO 32000-2 8.9.5"),
        ("image dictionary is not a dictionary", "ISO 32000-2 8.9.5"),
        ("/Decode is not an array", "ISO 32000-2 8.9.5.2"),
        ("odd /Decode", "ISO 32000-2 8.9.5.2"),
        ("inline image without data", "ISO 32000-2 8.9.7"),
        ("CCITT /Columns outside 1…2^32", "ISO 32000-2 7.4.6"),
        // No colour palette segment, and no colour, whose extension 7.4.7 excludes with it.
        ("JBIG2: colour", "ISO 32000-2 7.4.7"),
        (
            "filter /Crypt is not the first filter",
            "ISO 32000-2 7.4.10",
        ),
    ];
    const DATA: &[&str] = &[
        "CCITT /Columns 0",
        "CCITT: damaged row",
        "JPX: output does not match the header",
        "JPX: plane is not W·H",
        "DCT",
    ];
    if let Some((_, clause)) = DICT.iter().find(|(start, _)| kind.starts_with(start)) {
        return R7Class::Dict(clause);
    }
    if DATA.iter().any(|start| kind.starts_with(start)) {
        return R7Class::Data;
    }
    R7Class::Unmodelled
}

/// See [`r7_class`].
enum R7Class {
    Dict(&'static str),
    Data,
    Unmodelled,
}

/// A JPX `colr` 17 image drawn in its space (8 bits too).
const JPX_GRAY_SPACE: &str = "image: by the standard (ISO 32000-2 §7.4.9): a JPX colr 17 image drawn in its space, the gray of the sRGB curve (sGrey)";
/// A JPX `colr` 18 image on a page with `/DefaultRGB`, which gs substitutes.
const JPX_SYCC_DEFAULT: &str = "image: by the standard (ISO 32000-2 §8.6.5.6, §7.4.9): a JPX colr 18 (sYCC) image is not replaced by /DefaultRGB, which replaces DeviceRGB only";
/// The `pdf.by_standard` note of an image drawn without its `/Interpolate`: a 16-bit `Indexed`
/// image, and a stencil mask in the compositor, its smoothing by the document filter too.
///
const INTERPOLATE_OFF: &str = "image: by the standard (ISO 32000-2 §8.9.5.3, Table 87: /Interpolate is a hint): a 16-bit Indexed image or an ImageMask in the compositor drawn without interpolation";

/// A record of the divergence of the `Indexed` index of an image from gs.
///
const INDEX_NOTE: &str = "image: by the standard (ISO 32000-1 §8.6.6.3): the Indexed index after /Decode goes to the nearest integer";

/// Whether a drawn kind of `drawn` stands for the `not_ready` entry `text`
/// ([`ifpdf_image::DrawnNote::was`]): the image is drawn.
fn stands_for(drawn: &[ifpdf_image::DrawnNote], text: &str) -> bool {
    drawn.iter().any(|note| note.was.as_deref() == Some(text))
}

fn push(list: &mut Vec<String>, text: String) {
    if list.len() < NOTES && !list.contains(&text) {
        list.push(text);
    }
}

/// The key of the decompression cache: the object of the image stream after the choice of
/// `/Alternates` (for a mask — the mask object) and the row slicing — the bytes of a row and the
/// rows.
type Key = (ifpdf_model::ObjId, usize, u32);

/// The bytes of a chunk of a record: a record grows by whole rows in chunks of about this size,
/// never by doubling one buffer.
pub(crate) const CHUNK: usize = 16 << 20;

/// The rows of a stream without a codec, given by one decompression: the row samples in order,
/// their number, the decompression notes and the `image_work` count charged by it. The store of
/// [`crate::KeptDocument`] holds the same record for a stream with any codec.
///
/// The rows are held in chunks of `per` whole rows, each allocated once, at its first row, with
/// the capacity of the rows it can still take: row `y` is in chunk `y / per` at offset `(y % per)
/// × row_bytes`. A whole record holds `row_bytes × count` bytes of rows, with no spare capacity
/// and no growth copy.
///
/// The rows of an image XObject without a filter are the stream's own bytes, one after another, so
/// its record holds none: it points into the document's buffer. It keeps the `Bytes` of the stream
/// alone, never the document or the store, and is never given to a hook ([`Reader::capture`]).
///
pub(crate) struct Kept {
    chunks: Vec<Vec<u8>>,
    row_bytes: usize,
    height: u32,
    /// Rows per chunk, at least 1.
    per: usize,
    count: u32,
    notes: ifpdf_image::Notes,
    /// The `image_work` charge of the decode on one thread ([`Needs::again`]).
    work: u64,
    /// The profile header's answer of the reading and the work of its read ([`Header`]).
    answer: Option<Header>,
    /// What the decode's memory and charge depend on beside the key ([`Needs`]).
    needs: Needs,
    /// The bytes of a record an embedder's hook gave and the offset of its row 0: its rows
    /// are served from them, never copied, and `chunks` is empty.
    read: Option<(crate::kept_record::Buffer, usize)>,
    /// The buffer of the stream's data and the offset of row 0 in it, for an image without a
    /// filter ([`ifpdf_image::Opened::own_rows`]); `chunks` is empty.
    own: Option<(ifpdf_model::Bytes, usize)>,
}

/// The profile header's answer of a reading ([`ifpdf_image::Opened::header_answer`]) and the
/// `image_work` its read charged. A draw from a record of the reading settles its default
/// `/Decode` with the answer and reads no header; the work is replayed, as the rows'.
pub(crate) type Header = (bool, u64);

/// What the working memory and the charge of a DCT decode depend on beside the record's key, as
/// [`ifpdf_image::Opened::needs`] gives it; all zero for another codec.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Needs {
    /// One decoder's working set.
    pub(crate) set: u64,
    /// The decode runs in bands on the render's threads.
    pub(crate) bands: bool,
    /// The charge of one decode, below which the work left takes it to one thread.
    pub(crate) charge: u64,
    /// The one count of several threads the charge is known for, 1 for none of them; `None` where
    /// it is known for every count whose decoders fit `codec_memory`. One thread is charged once
    /// always.
    pub(crate) bound: Option<u32>,
    /// A decode on several threads is charged once more.
    pub(crate) again: bool,
}

impl Needs {
    fn of(opened: &Opened<'_>) -> Needs {
        let ((set, bands, charge), bound, again) = opened.needs();
        Needs {
            set,
            bands,
            charge,
            bound: bound.map(|threads| u32::try_from(threads).unwrap_or(u32::MAX)),
            again,
        }
    }
}

impl Kept {
    /// An empty record of an image of `height` rows of `row_bytes` bytes, in chunks of
    /// `max(1, chunk / row_bytes)` rows ([`CHUNK`] outside the tests).
    pub(crate) fn new(row_bytes: usize, height: u32, chunk: usize) -> Kept {
        Kept {
            chunks: Vec::new(),
            row_bytes,
            height,
            per: chunk.checked_div(row_bytes).unwrap_or(usize::MAX).max(1),
            count: 0,
            notes: ifpdf_image::Notes::default(),
            work: 0,
            answer: None,
            needs: Needs::default(),
            read: None,
            own: None,
        }
    }

    /// An empty record of an image of `height` rows of `row_bytes` bytes that lie in `buffer` from
    /// `at` on: it counts the rows the decode gives and copies none.
    fn pointing(row_bytes: usize, height: u32, own: (ifpdf_model::Bytes, usize)) -> Kept {
        Kept {
            own: Some(own),
            ..Kept::new(row_bytes, height, CHUNK)
        }
    }

    /// The record of a hook's `buffer` that [`crate::kept_record::parse`] accepted:
    /// `count` rows of `row_bytes` bytes from `parsed.head` on.
    pub(crate) fn from_read(
        buffer: crate::kept_record::Buffer,
        row_bytes: usize,
        height: u32,
        parsed: crate::kept_record::Parsed,
    ) -> Kept {
        let crate::kept_record::Parsed {
            head,
            count,
            work,
            answer,
            notes,
            needs,
        } = parsed;
        Kept {
            chunks: Vec::new(),
            row_bytes,
            height,
            per: 1,
            count,
            notes,
            work,
            answer,
            needs,
            read: Some((buffer, head)),
            own: None,
        }
    }

    /// The bytes of the rows of a hook's record, 0 for a decoded one.
    fn read_bytes(&self) -> usize {
        self.read
            .as_ref()
            .map_or(0, |_| (self.count as usize).saturating_mul(self.row_bytes))
    }

    /// The rows in order, as held: each chunk's rows, or the rows of a hook's record. None of a
    /// record that points into the document, which no encoder gets.
    ///
    pub(crate) fn parts(&self) -> impl Iterator<Item = &[u8]> {
        let read = self.read.as_ref().map(|(buffer, at)| {
            let bytes: &[u8] = (**buffer).as_ref();
            bytes.get(*at..at + self.read_bytes()).unwrap_or(&[])
        });
        read.into_iter()
            .chain(self.chunks.iter().map(Vec::as_slice))
    }

    pub(crate) fn row_bytes(&self) -> usize {
        self.row_bytes
    }

    pub(crate) fn height(&self) -> u32 {
        self.height
    }

    pub(crate) fn count(&self) -> u32 {
        self.count
    }

    pub(crate) fn work(&self) -> u64 {
        self.work
    }

    pub(crate) fn answer(&self) -> Option<Header> {
        self.answer
    }

    pub(crate) fn needs(&self) -> Needs {
        self.needs
    }

    /// Whether the record tells the charge of a decode asked for `threads` under `codec_memory`: on
    /// one thread and of a JPEG without bands always; on several where it is known for that count
    /// alone, or for every count and the decoders' sets fit `codec_memory`, under which whether a
    /// band fails depends on the data alone.
    pub(crate) fn runs_on(&self, threads: usize, codec_memory: u64) -> bool {
        let Needs {
            set, bands, bound, ..
        } = self.needs;
        threads <= 1
            || !bands
            || match bound {
                Some(bound) => usize::try_from(bound) == Ok(threads),
                None => set.saturating_mul(threads as u64) <= codec_memory,
            }
    }

    pub(crate) fn notes(&self) -> &ifpdf_image::Notes {
        &self.notes
    }

    /// Append the next row. A new chunk of `b` bytes is allocated only once `grow(b)` grants it.
    /// False, the row not kept: `grow` refused, or the row is past the image's height or not of
    /// its row size (a decode gives neither). A record that points into the document counts the
    /// row and asks for nothing.
    fn push(&mut self, data: &[u8], grow: impl FnOnce(u64) -> bool) -> bool {
        if self.count >= self.height || data.len() != self.row_bytes {
            return false;
        }
        if self.own.is_some() {
            self.count += 1;
            debug_assert!(
                self.row(self.count - 1) == Some(data),
                "row {} is not the stream's own",
                self.count - 1
            );
            return true;
        }
        let at = self.count as usize % self.per;
        if at == 0 {
            let rows = self.per.min((self.height - self.count) as usize);
            let bytes = rows.saturating_mul(self.row_bytes);
            if !grow(bytes as u64) {
                return false;
            }
            self.chunks.push(Vec::with_capacity(bytes));
        }
        let Some(chunk) = self.chunks.last_mut() else {
            return false;
        };
        chunk.extend_from_slice(data);
        self.count += 1;
        true
    }

    /// Row `y` of the record; none past its count, where a hook's buffer or the document's goes on.
    fn row(&self, y: u32) -> Option<&[u8]> {
        let flat: Option<(&[u8], usize)> = match (&self.read, &self.own) {
            (Some((buffer, at)), _) => Some(((**buffer).as_ref(), *at)),
            (None, Some((buffer, at))) => Some((buffer, *at)),
            (None, None) => None,
        };
        if let Some((bytes, at)) = flat {
            if y >= self.count {
                return None;
            }
            let start = (y as usize).checked_mul(self.row_bytes)?.checked_add(at)?;
            return bytes.get(start..start.checked_add(self.row_bytes)?);
        }
        let y = y as usize;
        let at = (y % self.per) * self.row_bytes;
        self.chunks.get(y / self.per)?.get(at..at + self.row_bytes)
    }

    /// A whole record of `rows` of `row_bytes` bytes with the warning `note`.
    #[cfg(test)]
    pub(crate) fn built(row_bytes: usize, rows: &[Vec<u8>], note: &str) -> Kept {
        let mut kept = Kept::new(row_bytes, rows.len() as u32, CHUNK);
        for row in rows {
            assert!(kept.push(row, |_| true), "a row of {row_bytes} bytes");
        }
        kept.notes.warnings.push(note.to_string());
        kept
    }

    /// The bytes of the record in the store: its rows and its notes. A hook's record counts its
    /// whole buffer as its rows; one that points into the document has none, for the buffer is the
    /// document's.
    pub(crate) fn bytes(&self) -> u64 {
        let notes = &self.notes;
        let texts: usize = [
            &notes.warnings,
            &notes.repairs,
            &notes.not_ready,
            &notes.standard,
        ]
        .iter()
        .flat_map(|list| list.iter())
        .map(String::len)
        .sum();
        let drawn: usize = notes
            .drawn
            .iter()
            .map(|note| note.text.len() + note.was.as_ref().map_or(0, String::len))
            .sum();
        let read = self
            .read
            .as_ref()
            .map_or(0, |(buffer, _)| (**buffer).as_ref().len());
        let rows: usize = self.chunks.iter().map(Vec::capacity).sum::<usize>() + read;
        (rows + texts + drawn) as u64
    }

    /// The bytes the store charges for the record: its row chunks as the allocator's blocks, its
    /// notes as [`Kept::bytes`] counts them. A hook's record: the rows of its buffer's length and its
    /// notes, as a decoded record of those rows. A record that points into the document: its own
    /// block and its notes.
    pub(crate) fn held(&self) -> u64 {
        let rows: usize = self.chunks.iter().map(Vec::capacity).sum();
        let chunks = self.chunks.iter().map(crate::kept::vec_block).sum::<u64>();
        let own = match self.own {
            Some(_) => crate::kept::arc_block::<Kept>(),
            None => 0,
        };
        self.bytes() - rows as u64 + chunks + own
    }
}

/// The image decompression cache of the page between the passes of `render_rows_measured`. It lives
/// in [`crate::Pass`] to the end of the page; the pass device sees its memory in `memory_now`. The
/// output does not depend on the cache: a record gives the same rows and notes as decompression,
/// and charges the same `image_work` count.
#[derive(Clone, Default)]
pub(crate) struct Cache {
    entries: std::collections::HashMap<Key, Arc<Kept>>,
    /// The memory of the records, bytes.
    memory: u64,
    /// The pass puts into the cache: by the pass plan there is more than one and this is not the
    /// last.
    filling: bool,
    /// After a `memory` refusal with the cache occupied: not filled until the end of the page.
    closed: bool,
    /// The cache held memory in this pass: a record or decompression into a record. A record that
    /// points into the document holds none.
    used: bool,
    /// The `image_work` count read from the cache during the pass (not decompressed anew).
    pub(crate) replayed: u64,
}

impl std::fmt::Debug for Cache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cache")
            .field("entries", &self.entries.len())
            .field("memory", &self.memory)
            .field("filling", &self.filling)
            .field("closed", &self.closed)
            .field("used", &self.used)
            .finish()
    }
}

impl Cache {
    /// The start of a pass: whether it puts into the cache.
    pub(crate) fn begin(&mut self, filling: bool) {
        self.filling = filling;
        self.used = false;
    }

    /// The cache held memory in the pass: a `memory` refusal — reset and repeat with the same R.
    /// By its memory, not its entries: where all of them point into the document, a repeat with
    /// the same R would be refused again.
    pub(crate) fn used(&self) -> bool {
        self.used || self.memory > 0
    }

    /// The reset after a `memory` refusal: the records entirely, not filled until the end of the
    /// page.
    pub(crate) fn close(&mut self) {
        self.entries.clear();
        self.memory = 0;
        self.closed = true;
        self.used = false;
    }
}

/// An opened image and its rows through the page cache: a stream in the cache — the rows from the
/// record; otherwise decompression, with a record when the cache is being filled.
pub(crate) struct Reader<'a> {
    opened: Opened<'a>,
    /// The live bytes at the last [`Reader::room`].
    used: u64,
    /// What the record that answered in place of the decode needs, with its W ([`Reader::spent`]).
    answered: Option<(Needs, u64)>,
    key: Option<Key>,
    ready: Option<Arc<Kept>>,
    /// The record being filled by decompression in [`Reader::rows`].
    record: Option<Kept>,
    /// A record read in full: only it goes into the cache. An image whose rows were not read (an
    /// early exit before [`Reader::rows`]) or were read not to the end is not taken by the cache.
    done: Option<Kept>,
    /// The memory of the record in `held` before its transfer to the cache.
    held: u64,
    replayed: u64,
    /// The key of the image in the store of kept page parts; `None` without a store.
    store: Option<crate::kept::ImageKey>,
    /// The store's record, served in place of the decode (a hit).
    stored: Option<Arc<Kept>>,
    /// The rows of a decode for the store when the pass record does not take them. Unlike the pass
    /// record it is not reserved before the decode: it grows by one chunk at the first row of each
    /// chunk, of at most the larger of [`CHUNK`] bytes and one row, charged to the store before it
    /// is allocated, so a broken file that declares a huge image and gives few rows allocates one
    /// chunk for it. An image past the store limit or `limits.image_bytes` is not captured. The
    /// capture of an image without a filter points into the document instead: no bound, no charge,
    /// any size, and no hook gets it, since the image is keyed by its object.
    ///
    capture: Option<Kept>,
    /// The capture's charge to the store: each chunk is charged before it is allocated. It stays
    /// beside the capture and goes to the put with it, never into the record.
    charge: Option<crate::kept::Charge>,
    /// A capture read in full.
    captured: Option<Kept>,
    /// The Flate restart index of the stream, found in the store after its record missed while
    /// no pass record is being filled: [`Reader::rows_wanted`] may serve from it.
    index: Option<Arc<crate::kept::Index>>,
    /// The index the decode built, with its notes and charge, for the store.
    built: Option<crate::kept::Index>,
    /// The draw was served from `index`.
    resumed: bool,
    /// The data, or a JBIG2 image's `/JBIG2Globals`, come from an external file (`/F`): no record
    /// stands for the reading.
    external: bool,
    /// The profile header's answer of the reading, settled ([`Reader::settle`]).
    header: Option<Header>,
    /// The store whose hook is asked for the record at the first draw that reads the image
    /// ([`Reader::ask`]): set where its memory missed, the image keyed by its content and its
    /// record keepable.
    ask: Option<crate::KeptDocument>,
}

impl<'a> std::ops::Deref for Reader<'a> {
    type Target = Opened<'a>;
    fn deref(&self) -> &Opened<'a> {
        &self.opened
    }
}

impl<'a> Reader<'a> {
    /// [`Opened::answer_numbers`]: the pairs are no part of a kept record.
    fn answer_numbers(&mut self, numbers: IccNumbers) {
        self.opened.answer_numbers(numbers);
    }

    /// The room of the next decode: the live bytes with this image's output held and the memory
    /// limit; kept for [`Reader::spent`].
    fn room(&mut self, dev: &Device<'_>) {
        let used = dev.memory_now().saturating_add(dev.images.held);
        self.used = used;
        self.opened.set_room(used, dev.limits.memory);
    }

    /// The codec's working memory W of the decode just run into `Spent::memory`: DCT checks it
    /// against the room inside the decode, outside `images.held`. A record served in its place
    /// leaves the same. W of a decode in bands goes into [`Device::bands`] with its charge, either
    /// way: what they are at any thread count. A decode asked for several threads that the work
    /// left took to one has the W of one decoder and no second charge.
    ///
    fn spent(&self, dev: &mut Device<'_>) {
        let (needs, working) = self
            .answered
            .unwrap_or_else(|| (Needs::of(&self.opened), self.opened.working()));
        let alone = self.opened.threads() > 1 && working == needs.set;
        if needs.bands {
            let again = needs.again && !alone;
            (dev.bands).charged(needs.charge, again, needs.bound.is_none());
        }
        match working {
            0 => {}
            _ if needs.bands && !alone => dev.bands.need(self.used, needs.set),
            _ => dev.spent.memory = dev.spent.memory.max(self.used.saturating_add(working)),
        }
    }

    /// An XObject stream without a codec (`src` — its object, not inline) — through the page cache;
    /// others — as is. A record — if the cache is being filled, 'cache + image' is no more than
    /// `image_bytes` and the record fits into `memory`.
    ///
    /// The records of a stream without a filter, of the pass and of the store, point into the
    /// document: they hold no rows, and no bound applies to them.
    ///
    /// With the store of kept page parts: an XObject stream with any codec and without `/F`,
    /// asked after the pass record missed; `mask` — the stream is decoded as a mask (the opacity
    /// channel of JPX data too: with its layout, whose space no `/SMask` has, it is told from
    /// the colour of the stream).
    fn new(
        dev: &mut Device<'_>,
        src: &Src,
        inline: bool,
        mask: bool,
        opened: Opened<'a>,
    ) -> Reader<'a> {
        let mut reader = Reader {
            opened,
            used: 0,
            answered: None,
            key: None,
            ready: None,
            record: None,
            done: None,
            held: 0,
            replayed: 0,
            store: None,
            stored: None,
            capture: None,
            charge: None,
            captured: None,
            index: None,
            built: None,
            resumed: false,
            external: false,
            header: None,
            ask: None,
        };
        // The pixels a coded key hides are not in the rows, which is all a record keeps: decoded on
        // every render.
        if reader.opened.color_key().is_some_and(|key| key.is_coded()) {
            return reader;
        }
        let layout = reader.opened.layout();
        let id = match src {
            Src::Value(value) if !inline => value.id(),
            _ => None,
        };
        let Some(id) = id else {
            return reader;
        };
        // A stream whose data come from an external file (`/F`, ISO 32000-2, 7.3.8.2) is decoded
        // on every render: the file may change while the store lives. The rows of a JBIG2 image
        // come from its `/JBIG2Globals` too.
        reader.external = match src {
            Src::Value(value) => value.dict().is_some_and(|dict| dict.get(b"F").is_some()),
            Src::Inline(_) => false,
        } || reader.opened.globals_outside();
        if layout.codec == ifpdf_image::Codec::None {
            reader.pass(dev, id, &layout);
            if reader.ready.is_some() {
                return reader;
            }
        }
        // The store, where the image would be decoded: after the pass record missed.
        if let Some(kept) = dev.kept.clone().filter(|_| !reader.external) {
            let need = (layout.row_bytes as u64).saturating_mul(u64::from(layout.height));
            let bound = kept.limit().min(dev.limits.image_bytes);
            // Kept by its object, so nothing is hashed and no hook is asked or offered.
            //
            let own = reader.opened.own_rows();
            let key = crate::kept::ImageKey {
                source: kept.source(id, own.is_none() && need <= bound),
                row_bytes: layout.row_bytes,
                height: layout.height,
                mask,
                image_bytes: dev.limits.image_bytes,
                codec_memory: dev.limits.codec_memory,
            };
            // An image whose checksum the document repaired is not kept, so no capture and no
            // index build start, and the hook is not asked.
            let repaired = reader.opened.repaired_checksum();
            match kept.image(&key, &layout, reader.opened.threads()) {
                Some(record) => reader.stored = Some(record),
                None if repaired => {}
                None => {
                    // The hook is asked at the first draw that reads the image, not here.
                    //
                    if need <= bound
                        && matches!(key.source, crate::kept_key::Source::Content(_))
                        && kept.records()
                    {
                        reader.ask = Some(kept.clone());
                    }
                    // The stream's Flate restart index, else its build by the decode.
                    match kept.index(&key, &layout) {
                        Some(index) if reader.record.is_none() => reader.index = Some(index),
                        Some(_) => {}
                        None => reader.opened.build_index(),
                    }
                    if reader.record.is_none() {
                        if let Some(own) = own {
                            reader.capture =
                                Some(Kept::pointing(layout.row_bytes, layout.height, own));
                        } else if need <= bound {
                            reader.capture =
                                Some(Kept::new(layout.row_bytes, layout.height, CHUNK));
                            reader.charge = Some(kept.charge());
                        }
                    }
                }
            }
            reader.store = Some(key);
        }
        reader
    }

    /// The pending ask of the store's hook, run once, outside every lock, at the first draw that
    /// reads the image: a valid record becomes the store's record, a memory hit (the capture and
    /// its charge dropped, the capture first; the index not used); else the image is decoded as
    /// without the hook.
    fn ask(&mut self) {
        let Some(kept) = self.ask.take() else {
            return;
        };
        let Some(key) = self.store.as_ref() else {
            return;
        };
        if let Some(record) = kept.ask(key, &self.opened.layout(), self.opened.threads()) {
            self.capture = None;
            self.charge = None;
            self.index = None;
            self.stored = Some(record);
        }
    }

    /// The record the next pass over the rows ([`Reader::rows`]) replays, the hook asked first;
    /// `None`: the pass decodes them, or the work left refuses the record.
    fn replay(&mut self, work: &Data) -> Option<Arc<Kept>> {
        self.ask();
        let kept = self.ready.as_ref().or(self.stored.as_ref())?;
        (self.serves(kept, work).is_some()).then(|| Arc::clone(kept))
    }

    /// W of the decode that `kept` stands for (0 for a codec without one), after
    /// [`Reader::room`], and its charge, both at the render's own thread count; `None` where that
    /// decode may refuse, by the work left or by the memory limit: the image is then decoded as
    /// without the store.
    fn serves(&self, kept: &Kept, work: &Data) -> Option<(u64, u64)> {
        let left = (work.left() as u64).checked_sub(kept.work)?;
        let Needs {
            set,
            bands,
            charge,
            again,
            ..
        } = kept.needs;
        // A second charge is covered: a decode falls to one thread where the work left is less.
        let (working, second) = self.opened.served((set, bands, charge), again, left)?;
        Some((working, kept.work.saturating_add(second)))
    }

    /// The pass record of a stream without a codec: its record (`ready`), or a record to fill
    /// by the decode.
    fn pass(&mut self, dev: &mut Device<'_>, id: ifpdf_model::ObjId, layout: &ifpdf_image::Layout) {
        let reader = self;
        let key = (id, layout.row_bytes, layout.height);
        let need = (layout.row_bytes as u64).saturating_mul(u64::from(layout.height));
        let fits = dev
            .memory_now()
            .saturating_add(dev.images.held)
            .saturating_add(need)
            <= dev.limits.memory;
        let image_bytes = dev.limits.image_bytes;
        let Some(cache) = dev.images.cache.as_deref_mut() else {
            return;
        };
        if let Some(kept) = cache.entries.get(&key) {
            reader.ready = Some(Arc::clone(kept));
            return;
        }
        if !cache.filling || cache.closed {
            return;
        }
        // A record that points into the document takes no memory, so it reserves none and leaves
        // `Cache::used` alone.
        if let Some(own) = reader.opened.own_rows().filter(|_| !reader.external) {
            reader.key = Some(key);
            reader.record = Some(Kept::pointing(layout.row_bytes, layout.height, own));
            return;
        }
        if !fits {
            return;
        }
        if cache.memory.saturating_add(need) > image_bytes {
            return;
        }
        if usize::try_from(need).is_err() {
            return;
        }
        cache.used = true;
        reader.key = Some(key);
        reader.record = Some(Kept::new(layout.row_bytes, layout.height, CHUNK));
        reader.held = need;
        dev.images.held = dev.images.held.saturating_add(need);
    }

    /// The rows of an image, as [`Opened::rows`]: from a cache record — the same rows, notes and
    /// `image_work` charge as decompression.
    pub(crate) fn rows(
        &mut self,
        work: &mut Data,
        mut row: impl FnMut(u32, &[u8]) -> Flow,
    ) -> Result<ifpdf_image::Notes, ifpdf_image::Error> {
        self.ask();
        if let Some(kept) = &self.ready {
            let left = work.left() as u64;
            if kept.work > left {
                return Err(ifpdf_image::Error::Limit {
                    what: "image_work",
                    need: kept.work,
                    limit: left,
                });
            }
            *work = Data::new(work.left().saturating_sub(kept.work as usize));
            self.replayed = self.replayed.saturating_add(kept.work);
            for y in 0..kept.count {
                let Some(data) = kept.row(y) else {
                    break;
                };
                if row(y, data) == Flow::Stop {
                    break;
                }
            }
            return Ok(kept.notes.clone());
        }
        // A store hit: the rows, notes and `image_work` charge of the decode, and the pass record
        // filled as by the decode. A charge over the work left, or a W over the memory left:
        // decoded as without the store, so the refusal is the decode's.
        if let Some(kept) = self.stored.take() {
            if let Some((working, charge)) = self.serves(&kept, work) {
                self.answered = Some((kept.needs, working));
                *work = Data::new(work.left().saturating_sub(charge as usize));
                self.replayed = self.replayed.saturating_add(charge);
                let mut record = self.record.take();
                let mut whole = true;
                for y in 0..kept.count {
                    let Some(data) = kept.row(y) else {
                        break;
                    };
                    // The pass record's chunks are granted: its reservation is in `images.held`.
                    if record
                        .as_mut()
                        .is_some_and(|record| !record.push(data, |_| true))
                    {
                        record = None;
                    }
                    if row(y, data) == Flow::Stop {
                        whole = false;
                        break;
                    }
                }
                if let Some(mut record) = record
                    && whole
                {
                    record.notes = kept.notes.clone();
                    record.work = kept.work;
                    record.answer = kept.answer;
                    self.done = Some(record);
                }
                let notes = kept.notes.clone();
                self.stored = Some(kept);
                return Ok(notes);
            }
            self.store = None;
        }
        let into_pass = self.record.is_some();
        // Taken first: a capture left behind frees its chunks before its charge releases them.
        let mut charge = self.charge.take();
        let Some(mut record) = self.record.take().or_else(|| self.capture.take()) else {
            let before = work.left();
            let result = self.opened.rows(work, row);
            self.take_built(&result, before.saturating_sub(work.left()));
            return result;
        };
        // Both records grow by chunks as rows arrive, never past the image's size: the pass
        // record's are granted, its reservation being in `images.held`; a capture's are charged
        // to the store before they are allocated (D2).
        let before = work.left();
        let mut whole = true;
        let result = self.opened.rows(work, |y, data| {
            if whole
                && !record.push(data, |bytes| {
                    into_pass || charge.as_mut().is_some_and(|charge| charge.grow(bytes))
                })
            {
                // A growth the store refused, or defensive (a decode gives at most `/Height` rows
                // of the row size): the record and its charge are dropped, the lock released, and
                // the decode goes on as without them.
                record.chunks = Vec::new();
                charge = None;
                whole = false;
            }
            let flow = row(y, data);
            whole &= flow == Flow::Continue;
            flow
        });
        self.take_built(&result, before.saturating_sub(work.left()));
        if let Ok(notes) = &result
            && whole
        {
            // The last chunk of data shorter than `/Height` to its rows.
            if let Some(last) = record.chunks.last_mut()
                && record.count < record.height
            {
                crate::kept::fit(last);
            }
            record.notes = notes.clone();
            record.needs = Needs::of(&self.opened);
            // The first charge alone: a second one is `needs`'.
            let second = match record.needs.again {
                true => record.needs.charge,
                false => 0,
            };
            record.work = (before.saturating_sub(work.left()) as u64).saturating_sub(second);
            // A store's record leaves out an answer that may change and one whose read warns.
            //
            record.answer =
                (self.header).filter(|_| self.store.is_none() || self.opened.answer_keeps());
            match into_pass {
                true => self.done = Some(record),
                false => {
                    self.captured = Some(record);
                    self.charge = charge;
                }
            }
        }
        result
    }

    /// The index a decode built and kept, with the decode's notes and `image_work` charge
    /// `work`, as a record holds them; its bytes are the index's and the notes'.
    fn take_built(&mut self, result: &Result<ifpdf_image::Notes, ifpdf_image::Error>, work: usize) {
        if let (Some(index), Ok(notes)) = (self.opened.take_index(), result) {
            let mut sized = Kept::new(0, 0, CHUNK);
            sized.notes = notes.clone();
            self.built = Some(crate::kept::Index {
                bytes: index.bytes().saturating_add(sized.bytes()),
                index,
                notes: notes.clone(),
                work: work as u64,
            });
        }
    }

    /// The rows of [`draw_opened`]'s loop. With the stream's Flate restart index and its charge
    /// within the work left, and `wanted` not all rows (`None`): the charge and notes of the decode
    /// that built it, and only the rows the loop acts on: the rows `[r0, r1]` of `wanted`, resumed
    /// from the latest point serving `r0` when that point lies past the row reached (else inflated
    /// on, delivering nothing); with no rows (`Some(None)`) it stops at once (no warm rows before
    /// them). `wanted` gets the whole rows the data hold (the index's), past which no row is
    /// delivered. Otherwise [`Reader::rows`].
    ///
    pub(crate) fn rows_wanted(
        &mut self,
        work: &mut Data,
        wanted: impl FnOnce(u64) -> Option<Option<(u32, u32)>>,
        mut row: impl FnMut(u32, &[u8]) -> Flow,
    ) -> Result<ifpdf_image::Notes, ifpdf_image::Error> {
        // The hook before the index.
        self.ask();
        let served = self
            .index
            .take()
            .filter(|entry| entry.work <= work.left() as u64)
            .and_then(|entry| Some((wanted(entry.index.rows())?, entry)));
        let Some((range, entry)) = served else {
            return self.rows(work, row);
        };
        *work = Data::new(work.left().saturating_sub(entry.work as usize));
        // A served draw captures nothing: the capture leaves before its charge releases.
        self.capture = None;
        self.charge = None;
        self.resumed = true;
        let index = &entry.index;
        let row_bytes = self.opened.layout().row_bytes as u64;
        // The rows inflated, from point 0 and then from the point serving `r0`.
        let mut rows = 0u64;
        let mut jump = false;
        let mut stopped = false;
        let mut result = self.opened.resumed_rows(index, 0, |y, data| {
            rows = u64::from(y) + 1;
            let Some((r0, r1)) = range else {
                return Flow::Stop;
            };
            if y > r1 {
                return Flow::Stop;
            }
            if y < r0 {
                jump = index.point_row(u64::from(r0)) > u64::from(y);
                return if jump { Flow::Stop } else { Flow::Continue };
            }
            let flow = row(y, data);
            stopped = flow == Flow::Stop;
            flow
        });
        if let (Ok(()), Some((r0, r1)), true, false) = (&result, range, jump, stopped) {
            let first = index.point_row(u64::from(r0));
            let mut last = None;
            result = self.opened.resumed_rows(index, r0, |y, data| {
                last = Some(u64::from(y));
                if y > r1 {
                    return Flow::Stop;
                }
                row(y, data)
            });
            rows += last.map_or(0, |last| (last + 1).saturating_sub(first));
        }
        let inflated = rows.saturating_mul(row_bytes);
        self.replayed = self
            .replayed
            .saturating_add(entry.work.saturating_sub(inflated));
        result.map(|()| entry.notes.clone())
    }

    /// From a record no header is read and its read's work is replayed, as the rows'
    /// ([`Reader::rows`]); without one, or where the work left does not hold it, the header is
    /// read, charged to `work`.
    ///
    ///
    fn settle(&mut self, kept: Option<Header>, work: &mut Data) {
        if !self.opened.header_pending() {
            return;
        }
        // The header is read for the draw; the hook first, unless the draw's own record
        // answers.
        if kept.is_none() {
            self.ask();
        }
        let recorded = kept
            .or_else(|| self.ready.as_ref().and_then(|record| record.answer))
            .or_else(|| self.stored.as_ref().and_then(|record| record.answer))
            .filter(|&(_, spent)| spent <= work.left() as u64);
        let left = work.left();
        match recorded {
            Some((lab, spent)) => {
                *work = Data::new(left.saturating_sub(spent as usize));
                self.replayed = self.replayed.saturating_add(spent);
                self.opened.settle(Some(lab), work);
            }
            None => self.opened.settle(None, work),
        }
        let spent = left.saturating_sub(work.left()) as u64;
        self.header = self.opened.header_answer().map(|lab| (lab, spent));
    }

    /// The reading is answered from its record `kept`: the charge of the pass that the put ran,
    /// none of it run here. False, nothing charged, where the pass runs as without the record: the
    /// charge is over the work left, or a codec that reads the memory limit inside its decode
    /// ([`Opened::reads_room`]) would decode, the store not holding the image or the decode's W not
    /// fitting the room. The charge of such an image is that of the store's record at the render's
    /// own thread count ([`Reader::serves`]).
    fn recorded(&mut self, dev: &Device<'_>, work: &mut Data, kept: &KeptReading) -> bool {
        let windowed = self.opened.reads_room();
        // Such an image the store misses would decode: the hook first.
        if windowed {
            self.ask();
            self.room(dev);
        }
        let charge = match &self.stored {
            _ if !windowed => (kept.work <= work.left() as u64).then_some(kept.work),
            Some(record) => self.serves(record, work).map(|(working, charge)| {
                self.answered = Some((record.needs, working));
                charge
            }),
            None => None,
        };
        let Some(charge) = charge else {
            return false;
        };
        *work = Data::new(work.left().saturating_sub(charge as usize));
        self.replayed = self.replayed.saturating_add(charge);
        true
    }

    /// The rows of an image as [`Opened::rows_padded`]: all `/Height` rows, the incomplete last row
    /// and the missing ones completed with `fill`. Past the page cache, no record and no replay: a
    /// record holds whole rows only and would lose the present part of the incomplete row.
    ///
    pub(crate) fn rows_padded(
        &mut self,
        work: &mut Data,
        fill: u8,
        row: impl FnMut(u32, &[u8]) -> Flow,
    ) -> Result<ifpdf_image::Notes, ifpdf_image::Error> {
        self.opened.rows_padded(work, fill, row)
    }

    /// The result of reading — into the page cache: a record read in full — into the cache record,
    /// the memory of the record — from `held` into the cache memory (the other record is
    /// discarded); the count read from the cache — into `Cache::replayed`.
    /// A whole record of a decode (not of a store hit) goes into the store of kept page parts,
    /// shared with the pass record; not one of data whose checksum was repaired, nor their index.
    ///
    fn keep(self, dev: &mut Device<'_>) {
        dev.images.held = dev.images.held.saturating_sub(self.held);
        let done = self.done.map(Arc::new);
        let repaired = self.opened.repaired_checksum();
        if self.stored.is_none()
            && !repaired
            && let (Some(kept), Some(key)) = (dev.kept.as_ref(), self.store.as_ref())
        {
            let record = done.clone().or(self.captured.map(Arc::new));
            if let Some(record) = record {
                kept.put_image(key, self.opened.layout(), Arc::clone(&record), self.charge);
                // The same record to the hook, outside the lock.
                kept.offer(key, &self.opened.layout(), &record);
            }
        }
        // The index a decode built, after its record; a draw served from one.
        if let (Some(kept), Some(key)) = (dev.kept.as_ref(), self.store.as_ref()) {
            if let Some(index) = self.built.filter(|_| !repaired) {
                kept.put_index(key, self.opened.layout(), index);
            }
            if self.resumed {
                kept.resumed();
            }
        }
        let Some(cache) = dev.images.cache.as_deref_mut() else {
            return;
        };
        cache.replayed = cache.replayed.saturating_add(self.replayed);
        if let (Some(key), Some(record)) = (self.key, done)
            && !cache.closed
        {
            // The pass record's reservation, `row_bytes × height`: a record of a decode that
            // ended short holds less, and the accounting of later passes stays as it was.
            //
            cache.memory = cache.memory.saturating_add(self.held);
            cache.entries.insert(key, record);
        }
    }
}

/// The images of the page: the decompression counter `image_work` (shared by all images of the
/// page, R13) and the kinds.
pub(crate) struct Page<'d> {
    /// The decompression cache between passes; `None` — without a cache.
    pub(crate) cache: Option<&'d mut Cache>,
    pub(crate) work: Data,
    limit: u64,
    pub(crate) notes: Notes,
    /// The memory of the image being drawn now, beyond `Device::memory_now`: the codec output, the
    /// `/Mask` raster, the rows of the filter input.
    pub(crate) held: u64,
    /// `/DefaultCMYK` applied to JPX `colr` 12 without `/ColorSpace`, once per space: the note
    /// `render.default_applied`.
    pub(crate) default_cmyk: Vec<Arc<ColorSpace>>,
    /// `/DefaultGray` applied to a 1-channel JPX without a supported `colr` box
    /// ([`ifpdf_image::JpxColor::Gray`]), once per space: the note
    /// `render.default_applied`.
    pub(crate) gray_default_spaces: Vec<Arc<ColorSpace>>,
    /// The ICCBased spaces of profiles the engine holds, one per profile (a JPX image drawn in
    /// its space by ISO 32000-2 §7.4.9, [`held_space`]): one `Arc` per page keeps the
    /// converter's preparation of the space.
    held_spaces: HeldSpaces,
    /// Whether a refusal or a note of `ifpdf-image` now is of the own data of a sampled image
    /// XObject: false for an inline image, an `/ImageMask true` image XObject and inside the
    /// `/Mask` and `/SMask` routes.
    own: bool,
    /// A draw by the greatest tint had several samples in a pixel since this was last
    /// cleared.
    folded: bool,
    /// The image being drawn lies under a mask of its own or of the state ([`composite`]).
    masked: bool,
    /// The open soft masks and form groups: whether a group is the innermost of what they opened
    /// ([`composite`]).
    grouped: Vec<bool>,
    /// The texts of [`ifpdf_image::Error::Drawn`] added to `notes.drawn` (gs does not draw the
    /// image): the `/SMask` route counts them, not the kinds drawn as gs.
    not_drawn: usize,
    /// The record of the image being drawn, its note aside: the context the
    /// callers of the `refused` funnel give it.
    pub(crate) at: Option<ifpdf_model::Omitted>,
    /// The image's record, the first site's: one per paint.
    born: Option<ifpdf_model::Omitted>,
    /// The repairs the image in hand is drawn with: the reason, the code and the page's note
    /// ([`Page::mend`]); [`draw`] hands them to the device.
    mended: Vec<(&'static str, &'static str, String)>,
    /// A 'draft' render (`Options::draft`): an `R7+` kind takes the draft's record.
    draft: bool,
}

impl<'d> Page<'d> {
    pub(crate) fn new(limits: &crate::Limits, draft: bool) -> Page<'d> {
        Page {
            cache: None,
            work: Data::new(usize::try_from(limits.image_work).unwrap_or(usize::MAX)),
            limit: limits.image_work,
            notes: Notes::default(),
            held: 0,
            default_cmyk: Vec::new(),
            gray_default_spaces: Vec::new(),
            held_spaces: HeldSpaces::default(),
            own: false,
            folded: false,
            masked: false,
            grouped: Vec::new(),
            not_drawn: 0,
            at: None,
            born: None,
            mended: Vec::new(),
            draft,
        }
    }

    /// The entry of `scope`; `opened`: it opened a level of the compositor. A group left out of the
    /// compositor changes nothing.
    pub(crate) fn enter(&mut self, scope: &Scope<'_>, opened: bool) {
        match scope {
            Scope::SoftMask { .. } => self.grouped.push(false),
            Scope::Form { group: Some(_), .. } => self.grouped.push(opened || self.in_group()),
            _ => {}
        }
    }

    /// The exit of `scope`, also of a skipped one.
    pub(crate) fn leave(&mut self, scope: &Scope<'_>) {
        if let Scope::SoftMask { .. } | Scope::Form { group: Some(_), .. } = scope {
            self.grouped.pop();
        }
    }

    /// Whether the image being drawn lies in a form group, and in no mask inside that group.
    fn in_group(&self) -> bool {
        self.grouped.last() == Some(&true)
    }

    /// Whether the image in hand has a record that leaves it out whole.
    pub(crate) fn left_whole(&self) -> bool {
        self.born.as_ref().is_some_and(|record| record.whole)
    }

    /// The record of the image being drawn, left out for `reason` with the note (`code`,
    /// `text`); the first per paint.
    fn omit(&mut self, reason: &'static str, code: &'static str, text: &str, whole: bool) {
        self.omit_by(reason, code, text, whole, None);
    }

    /// [`ImageState::omit`] with the clause of the rule its site applies where the note names
    /// two; None: the clause the note's text names.
    fn omit_by(
        &mut self,
        reason: &'static str,
        code: &'static str,
        text: &str,
        whole: bool,
        clause: Option<&'static str>,
    ) {
        if self.born.is_none()
            && let Some(at) = &self.at
        {
            self.born = Some(ifpdf_model::Omitted {
                reason,
                code,
                clause: clause.or_else(|| ifpdf_content::clause_of(text)),
                text: text.to_string(),
                whole,
                ..at.clone()
            });
        }
    }

    /// The image in hand left out by the draft where no note is: its record with the text of
    /// its kind in the page's list.
    /// The image in hand left out as a kind the engine does not draw yet: its record of reason
    /// `unmodelled`, the note [`crate::device::UNMODELLED`] born with it.
    pub(crate) fn unmodelled_out(&mut self, text: &str) {
        self.omit("unmodelled", crate::device::UNMODELLED, text, true);
    }

    /// The image in hand drawn with a repair, `reason`, under the page's note (`code`, `text`).
    fn mend(&mut self, reason: &'static str, code: &'static str, text: String) {
        if self.at.is_some() {
            self.mended.push((reason, code, text));
        }
    }

    pub(crate) fn take_notes(&mut self) -> Notes {
        std::mem::take(&mut self.notes)
    }

    fn add(&mut self, notes: ifpdf_image::Notes) {
        for text in notes.warnings {
            push(&mut self.notes.warnings, text);
        }
        for text in notes.repairs {
            // An image decoded with a repair note is not drawn; no measure shows such a
            // drawing equal to gs, so it is left out with its record.
            //
            if !self.draft {
                self.omit(
                    "image_data",
                    "pdf.gs_repair",
                    &format!("image: {text}"),
                    true,
                );
            }
            push(&mut self.notes.repairs, text);
        }
        // A drawn kind is reported on every image route (own data, `/Mask`, `/SMask`, inline); one
        // with `was` stands for its `not_ready` entry (DCT data that end early).
        for text in notes.not_ready {
            if !stands_for(&notes.drawn, &text) {
                self.r7_out(&text);
                push(&mut self.notes.not_ready, text);
            }
        }
        for text in notes.standard {
            push(&mut self.notes.standard, text);
        }
        for note in notes.drawn {
            // The page's note is this text after `image: ` (`run_attempt`).
            self.mend(
                "image_data",
                crate::GS_REPAIR,
                format!("image: {}", note.text),
            );
            push(&mut self.notes.drawn, note.text);
        }
    }

    fn not_ready(&mut self, kind: impl std::fmt::Display) {
        let text = kind.to_string();
        self.r7_out(&text);
        push(&mut self.notes.not_ready, text);
    }

    /// The image in hand left out for the `R7+` kind `text`: its record and note by the kind's
    /// class ([`r7_class`]); in a 'draft' the draft's record. The kind refuses no page (the
    /// draft's list names it).
    fn r7_out(&mut self, text: &str) {
        if self.draft {
            self.omit("draft", DRAFT, &draft_text(text), true);
            return;
        }
        match r7_class(text) {
            R7Class::Dict(clause) => {
                let note = format!("image: {text} ({clause}): not drawn");
                self.omit_by("image_dict", "pdf.content", &note, true, Some(clause));
                self.content(note);
            }
            R7Class::Data => {
                let note = format!("image: {text}");
                self.omit("image_data", "pdf.gs_repair", &note, true);
                push(&mut self.notes.drawn, text.to_string());
            }
            R7Class::Unmodelled => {
                let note = crate::device::unmodelled_text(&format!("image ({text})"));
                self.unmodelled_out(&note);
                push(&mut self.notes.unmodelled, note);
            }
        }
    }

    /// A forbidden image key ([`Notes::content`]).
    fn content(&mut self, text: String) {
        push(&mut self.notes.content, text);
    }

    /// A forbidden image key that leaves the image out ([`Page::content`]): its record, with
    /// the clause of the rule its site applies where the note names two.
    fn content_skip(&mut self, text: String, clause: Option<&'static str>) {
        self.omit_by("image_dict", "pdf.content", &text, true, clause);
        self.content(text);
    }

    fn used(&self, work: &Data) -> u64 {
        self.limit.saturating_sub(work.left() as u64)
    }

    /// The memory of the decompression cache — in `Device::memory_now`.
    pub(crate) fn cache_memory(&self) -> u64 {
        self.cache.as_ref().map_or(0, |cache| cache.memory)
    }
}

/// A refusal of `ifpdf-image`: a limit — a page refusal; G and R7+ — a kind, the image is not
/// drawn.
fn refused(dev: &mut Device<'_>, error: ifpdf_image::Error) -> Result<(), Error> {
    match error {
        ifpdf_image::Error::Limit { what, need, limit } => Err(match what {
            // The page counter: the remainder on refusal is no longer the page's; the result — in
            // the page numbers.
            "image_work" => Error::Limit {
                what,
                need: dev.images.limit.saturating_add(1),
                limit: dev.images.limit,
            },
            _ => Error::Limit { what, need, limit },
        }),
        ifpdf_image::Error::Pdf(error) => Err(Error::Pdf(error)),
        ifpdf_image::Error::Repair(text) => {
            // The page's note is this text after `image: ` (`run_attempt`).
            let note = format!("image: {text}");
            dev.images.omit("image_data", "pdf.gs_repair", &note, true);
            push(&mut dev.images.notes.repairs, text);
            Ok(())
        }
        ifpdf_image::Error::NotReady(text) => {
            dev.images.r7_out(&text);
            push(&mut dev.images.notes.not_ready, text);
            Ok(())
        }
        // a measured gs repair kind is drawn as gs: drawn on every path; a kind drawn only for
        // the own data of an image XObject (K9) keeps its former kind on a `/Mask` or an
        // `/SMask`.
        ifpdf_image::Error::Drawn { text, own_only, .. } if !own_only || dev.images.own => {
            let note = format!("image: {text}");
            dev.images.omit("image_data", "pdf.gs_repair", &note, true);
            let before = dev.images.notes.drawn.len();
            push(&mut dev.images.notes.drawn, text);
            dev.images.not_drawn += dev.images.notes.drawn.len() - before;
            Ok(())
        }
        ifpdf_image::Error::Drawn { was, .. } => refused(dev, *was),
        //
        //
        //
        //
        //
        ifpdf_image::Error::External { text, .. } => {
            let note = format!("Do: image: {text}: not drawn");
            dev.images
                .omit("external_file", "pdf.external_file", &note, true);
            // Each time, not by the growth of the list: it holds a text once, and the next image
            // under the same soft mask is not drawn either.
            push(&mut dev.images.notes.external, note);
            dev.images.not_drawn += 1;
            Ok(())
        }
        // A shape the standard forbids (a `/Mask` stream of more than 1 bit, Table 87), the
        // image left out; the record takes its clause from the note, as the check before the
        // decode gives it.
        ifpdf_image::Error::Forbidden { text, .. } => {
            dev.images.content_skip(text, None);
            Ok(())
        }
    }
}

/// The code of a `draft` record: that of the draft's notes.
pub(crate) const DRAFT: &str = "render.draft";

/// The text of the draft record of an image kind not drawn yet, `kind` (its entry of the page's
/// list keeps the bare kind): the words the list gives it, "not supported yet: image (<kind>)",
/// as the other draft records of the page.
fn draft_text(kind: &str) -> String {
    // The task key of the image kinds in `census::after_pass`.
    crate::census::kind_text("R7+", ifpdf_content::Feature::Image, Some(kind))
}

/// Drawing an image of the event; its record, where a site leaves it out.
/// In a records run (`records`) nothing is drawn: the keys are checked and the data read as
/// for an invisible image.
pub(crate) fn draw(
    dev: &mut Device<'_>,
    paint: &Paint<'_>,
    image: &Image,
    records: bool,
) -> Result<(), Error> {
    if !records {
        let object = match image.masks.stencil {
            true => limits::STENCIL,
            false => limits::IMAGE,
        };
        charge(dev, object)?;
    }
    dev.images.at = Some(paint.omitted(dev.media, "", "", String::new()));
    dev.images.born = None;
    let result = if records {
        records_only(dev, image)
    } else {
        draw_event(dev, paint, image)
    };
    dev.images.at = None;
    if let Some(record) = dev.images.born.take() {
        // An inline image left out for its data, whose end the content found by the syntax (the
        // first `EI` after `ID`, ISO 32000-2 8.9.7), leaves the content after it drawn: it is
        // valid by the standard, where gs paints nothing more of the stream.
        //
        if !records
            && !dev.images.draft
            && record.reason == "image_data"
            && image.inline_data().is_some()
        {
            push(&mut dev.images.notes.standard, INLINE_REST.to_string());
        }
        dev.omit(record);
    }
    for (reason, code, text) in std::mem::take(&mut dev.images.mended) {
        dev.mend(reason, code, text.into());
    }
    result
}

/// The `pdf.by_standard` note of an inline image left out for its data, the content after its
/// `EI` drawn.
const INLINE_REST: &str = "inline image not drawn for its data: the content after its EI is \
                           drawn (ISO 32000-2 8.9.7)";

/// The checks of an image in a records run: its keys and its data, nothing drawn; the image's
/// own data read as in a drawn paint (its measured repair kinds drawn).
fn records_only(dev: &mut Device<'_>, image: &Image) -> Result<(), Error> {
    dev.images.own = image.inline_data().is_none() && !image.masks.stencil;
    for forbidden in forbidden(dev.doc, image)? {
        if let Forbidden::Skip(text, clause) = forbidden {
            dev.images.content_skip(text, clause);
            return Ok(());
        }
    }
    let mut work = std::mem::replace(&mut dev.images.work, Data::new(0));
    let result = consume(dev, image, &mut work);
    dev.images.held = 0;
    dev.images.work = work;
    dev.spent.image_work = dev.images.used(&dev.images.work);
    result
}

/// [`draw`] of a drawn paint.
fn draw_event(dev: &mut Device<'_>, paint: &Paint<'_>, image: &Image) -> Result<(), Error> {
    // The keys the standard forbids: the image not drawn, or drawn as its twin.
    for forbidden in forbidden(dev.doc, image)? {
        match forbidden {
            Forbidden::Skip(text, clause) => {
                dev.images.content_skip(text, clause);
                return Ok(());
            }
            Forbidden::Twin(text) => dev.images.content(text),
            Forbidden::Unused(text) => {
                dev.images.mend("image_dict", "pdf.content", text.clone());
                dev.images.content(text);
            }
            Forbidden::Drawn(text) => dev.images.add(drawn_note(text)),
        }
    }
    // The spot colourant registration event: the image space is established at drawing, as `cs` —
    // also for one invisible by clipping.
    if !image.masks.stencil
        && let Some(space) = &image.space
        && let Some(converter) = dev.converter.as_mut()
    {
        let intent = image_intent(dev.doc, image, paint.state);
        converter.register(space, intent)?;
    }
    // Inside a Type 3 glyph — also the frame of its cache, as for a fill. A fact reader of the clip
    // (`visible`, the `consume` branch).
    //
    dev.frame_asks(paint.state, false);
    let area = dev.clip_of(&paint.state.clip)?;
    let area = dev.glyph_cut(area)?;
    dev.images.own = image.inline_data().is_none() && !image.masks.stencil;
    let page = PixelRect {
        x0: 0,
        y0: 0,
        x1: dev.width as i32,
        y1: dev.height as i32,
    };
    let visible = page.intersect(&area.outer());
    let mut work = std::mem::replace(&mut dev.images.work, Data::new(0));
    dev.images.held = 0;
    // A stencil mask with a tiling pattern: the region is what the stencil mask would paint (and
    // under the compositor — by the path without it: the samples are not painted); the tiles — by
    // interpreter cells after it.
    let tiled = image.masks.stencil && crate::device::tiling_color(&paint.state.fill);
    // A stencil mask with a shading pattern (ISO 32000-2 §8.9.6.2: painted with the current fill
    // colour, a pattern included): the region is what the stencil mask would paint, collected as
    // for a tile, and the shading paints it, as for a glyph. Under the compositor by the same
    // path, and in a `d1` glyph the cache does not collect. In a `d1` glyph the cache collects, a
    // stencil mask joins the glyph's union whatever the colour (ISO 32000-2 9.6.4: "an image mask
    // is acceptable"), collected the same way; a tiling colour keeps its own region.
    //
    let in_union = image.masks.stencil && !tiled && dev.glyph_collecting();
    let shaded = if image.masks.stencil && !dev.glyph_collecting() {
        crate::device::shading_fill_pattern(paint.state)
    } else {
        None
    };
    let collected = tiled || shaded.is_some() || in_union;
    let used_before = image.masks.stencil
        && paint
            .state
            .soft_mask
            .as_ref()
            .is_some_and(|holder| dev.compose_mask_used_before(holder));
    // The region of a stencil collected in the rows its pattern reads, beside its box.
    let mut boxed = false;
    let wide = match &shaded {
        _ if in_union => None,
        // The rows of a stencil turned by other than right angles are no bands: under a shading with
        // a `/BBox` its region is built whole.
        Some(pattern) => {
            boxed = crate::shading::boxed(dev.doc, pattern);
            match boxed && !upright(paint.state.ctm.gs) {
                true => None,
                false => (dev.region_rows(Some(&paint.state.clip))).map(|rows| (rows, None)),
            }
        }
        None if tiled => {
            (dev.tiling_rows(paint.state, false, false)?).map(|wide| (wide.rows, Some(wide)))
        }
        None => None,
    };
    // By right angles the spans go by bands before a clip known in H's rows, and its blocks tell
    // the box; a turned stencil takes the whole clip.
    let mut under = false;
    let area = match (collected, &*area, &wide) {
        (true, Area::Cut { .. }, Some((rows, _))) if upright(paint.state.ctm.gs) => {
            under = true;
            dev.wide_clip(&paint.state.clip, *rows)?
        }
        (true, Area::Cut { .. }, _) => {
            let whole = dev.area(&paint.state.clip)?;
            dev.glyph_cut(whole)?
        }
        _ => area,
    };
    if collected {
        dev.tiling_collect_begin();
        dev.gather = wide.map(|(rows, wide)| match wide {
            Some(wide) => Gather::tiled(wide),
            None => Gather::shaded(rows, dev.image_cut.path_cols(), boxed),
        });
        if under {
            dev.gather = (dev.gather.take()).map(|gather| gather.under(&paint.state.clip));
        }
    }
    let result = if area.is_empty() || visible.is_empty() {
        // A rough render decodes nothing of an image whose clip holds none of the window.
        if dev.image_cut.rough() && dev.cuttable() && !collected {
            dev.image_cut.mark_cut();
            dev.touch_mask(paint.state.soft_mask.as_ref());
            Ok(())
        } else {
            consume(dev, image, &mut work)
        }
    } else if dev.composing() && !collected {
        composed(dev, paint.state, image, &area, visible, &mut work)
    } else {
        draw_in(
            dev,
            paint.state,
            image,
            &area,
            visible,
            &mut work,
            true,
            used_before,
        )
    };
    let result = if tiled {
        let end = match wide {
            Some((_, Some(wide))) => {
                let taken = dev.tiling_collect_take();
                match (dev.gather.take(), taken) {
                    (Some(gather), Ok(runs)) => dev
                        .gathered_area((gather, wide), runs, paint.state)
                        .map(|area| {
                            dev.tiling_area(
                                false,
                                crate::device::fill_pattern(paint.state),
                                area,
                                paint.state,
                            )
                        }),
                    (_, taken) => taken.map(|_| ()),
                }
            }
            _ => dev.tiling_collect_end(crate::device::fill_pattern(paint.state), paint.state),
        };
        dev.tiling_region_stencil();
        result.and(end)
    } else {
        result
    };
    let region = if shaded.is_some() || in_union {
        let taken = dev.tiling_collect_take();
        let held = taken.as_ref().map_or(0, ifpdf_raster::Runs::memory);
        let gathered = dev.beside(held, |dev| dev.gathered_shaded(paint.state));
        result
            .and(taken)
            .and_then(|runs| gathered.map(|()| Some(runs)))
    } else {
        result.map(|()| None)
    };
    dev.images.held = 0;
    dev.images.work = work;
    dev.spent.image_work = dev.images.used(&dev.images.work);
    let Some(runs) = region? else {
        return Ok(());
    };
    match shaded {
        Some(pattern) => crate::shading::pattern_area(dev, runs, paint.state, &pattern, false),
        // The union: a shading pattern keeps its state for the glyph's end, a solid colour sets
        // the ink the union is painted in.
        None if crate::device::shading_fill_pattern(paint.state).is_some() => {
            dev.collect_shaded(runs, paint.state).map(|_| ())
        }
        None if dev.color(paint.state)? => dev.compose_marks(runs, paint.state),
        None => Ok(()),
    }
}

/// The matrix `m` keeps the sides of a rectangle parallel to the axes.
fn upright(m: [f32; 6]) -> bool {
    (m[1] == 0.0 && m[2] == 0.0) || (m[0] == 0.0 && m[3] == 0.0)
}

/// What an image key the standard forbids makes of the image, by the gs measure of its row of the
/// closed table: not drawn, or drawn as its allowed twin; each with a `pdf.content` note naming
/// the clause.
enum Forbidden {
    /// The note, and the clause of the rule the site applies where the note names two; None: the
    /// clause the note's text names.
    Skip(String, Option<&'static str>),
    Twin(String),
    /// Drawn with the key left unread: a repair of the image.
    Unused(String),
    /// Drawn as its twin, as gs draws a measured kind: `pdf.gs_repair`.
    Drawn(String),
}

/// A key of the image dictionary past a reference chain; an inline image by its long or short key.
fn key_of(
    doc: &Document,
    image: &Image,
    long: &[u8],
    short: &[u8],
) -> Result<Option<Object>, Error> {
    let found = match &image.dict {
        Src::Value(value) => value.dict().and_then(|d| d.get(long)).cloned(),
        Src::Inline(Object::Dict(dict)) => dict.get(long).or_else(|| dict.get(short)).cloned(),
        Src::Inline(_) => None,
    };
    Ok(match found {
        Some(Object::Ref(id)) => match doc.follow(id)? {
            ifpdf_model::Chain::End(end) => doc.value(end)?.and_then(|v| v.object().cloned()),
            ifpdf_model::Chain::Loop(_) => None,
        },
        other => other,
    })
}

/// Whether the image dictionary holds the key, whatever its value (a stream included).
fn has_key(image: &Image, long: &[u8], short: &[u8]) -> bool {
    match &image.dict {
        Src::Value(value) => value.dict().is_some_and(|d| d.get(long).is_some()),
        Src::Inline(Object::Dict(dict)) => dict.get(long).or_else(|| dict.get(short)).is_some(),
        Src::Inline(_) => false,
    }
}

/// The number of a key of the stream `id`, past a reference.
fn stream_number(doc: &Document, id: ifpdf_model::ObjId, key: &[u8]) -> Result<Option<f64>, Error> {
    let Some(value) = doc.value(id)? else {
        return Ok(None);
    };
    let Some(dict) = value.dict() else {
        return Ok(None);
    };
    Ok(match dict.get(key) {
        Some(Object::Int(n)) => Some(*n as f64),
        Some(Object::Real(r)) => Some(r.value()),
        Some(Object::Ref(r)) => match doc.value(*r)?.and_then(|v| v.object().cloned()) {
            Some(Object::Int(n)) => Some(n as f64),
            Some(Object::Real(r)) => Some(r.value()),
            _ => None,
        },
        _ => None,
    })
}

/// The image keys ISO 32000-2 forbids, Table 87 and 8.9.7, in order; a [`Forbidden::Skip`] ends
/// the list. The soft mask keys of Tables 143 and 144 are [`ifpdf_image::smask::read`]'s.
fn forbidden(doc: &Document, image: &Image) -> Result<Vec<Forbidden>, Error> {
    let mut out = Vec::new();
    let names: Vec<&[u8]> = image.filters.iter().map(|n| n.as_bytes()).collect();
    if image.inline() {
        // 8.9.7: "the JBIG2Decode filter shall not be used with inline images", nor JPXDecode.
        if names.contains(&&b"JPXDecode"[..]) {
            out.push(Forbidden::Skip(
                "BI: /JPXDecode in an inline image (ISO 32000-2 8.9.7): not drawn".into(),
                None,
            ));
            return Ok(out);
        }
        if names.contains(&&b"JBIG2Decode"[..]) {
            out.push(Forbidden::Twin(
                "BI: /JBIG2Decode in an inline image (ISO 32000-2 8.9.7): drawn as an image XObject"
                    .into(),
            ));
        }
    }
    // Table 87, BitsPerComponent: CCITTFaxDecode and JBIG2Decode deliver 1-bit samples,
    // RunLengthDecode and DCTDecode 8-bit ones.
    if !image.masks.stencil
        && let Some(bits) = image.bits
    {
        let delivers = match names.last().copied() {
            Some(b"CCITTFaxDecode" | b"CCF" | b"JBIG2Decode") => Some((1, false)),
            Some(b"DCTDecode" | b"DCT") => Some((8, false)),
            Some(b"RunLengthDecode" | b"RL") => Some((8, true)),
            _ => None,
        };
        if let Some((want, twin)) = delivers
            && bits != want
        {
            let name = String::from_utf8_lossy(names.last().copied().unwrap_or_default());
            let text = format!(
                "image: /BitsPerComponent {bits} with /{name}, whose samples are {want}-bit (ISO 32000-2 Table 87)"
            );
            if !twin {
                out.push(Forbidden::Skip(format!("{text}: not drawn"), None));
                return Ok(out);
            }
            out.push(Forbidden::Twin(format!(
                "{text}: the bytes are read as {bits}-bit samples"
            )));
        }
    }
    // 7.4.9 and Table 87: with SMaskInData other than 0 the SMask entry shall not be present.
    if smask::in_data(doc, image)? != 0 {
        if smask::is_stream(doc, image) {
            // gs draws the `/SMask` and leaves the opacity channel unread.
            //
            out.push(Forbidden::Drawn(
                "both /SMask and /SMaskInData (ISO 32000-2 7.4.9, Table 87): drawn by /SMask"
                    .into(),
            ));
        } else if image.masks.soft
            && matches!(
                key_of(doc, image, b"SMask", b"SMask")?,
                Some(Object::Name(_))
            )
        {
            // The note of [`Soft::Dropped`], which the opacity channel takes the place of.
            out.push(Forbidden::Unused(
                "image /SMask is a name (ISO 32000-2 Table 87: a stream): drawn by /SMaskInData"
                    .into(),
            ));
        }
    }
    if image.masks.stencil {
        // Table 87, Mask: "shall not be specified" with ImageMask true.
        if has_key(image, b"Mask", b"Mask") {
            out.push(Forbidden::Unused(
                "image: /ImageMask true with a /Mask (ISO 32000-2 Table 87): the /Mask has no effect"
                    .into(),
            ));
        }
    } else if image.masks.explicit
        && let Src::Value(value) = &image.dict
        && let Some(Object::Ref(id)) = value.dict().and_then(|d| d.get(b"Mask"))
        && let ifpdf_model::Chain::End(end) = doc.follow(*id)?
        && let Some(bits) = stream_number(doc, end, b"BitsPerComponent")?
        && bits != 1.0
    {
        // Table 87, Mask: a stream is an image mask, of 1-bit samples.
        out.push(Forbidden::Skip(ifpdf_image::mask_bits_text(bits), None));
        return Ok(out);
    }
    Ok(out)
}

/// The notes of a measured repair kind drawn as gs draws it, `text` alone.
fn drawn_note(text: String) -> ifpdf_image::Notes {
    ifpdf_image::Notes {
        drawn: vec![ifpdf_image::DrawnNote { text, was: None }],
        ..Default::default()
    }
}

/// Whether the colour samples of a JPX image are stored multiplied by its opacity channel and
/// divided by the decoder: `/SMaskInData 2` (ISO 32000-2, Table 87) with no `/SMask` stream beside
/// it. Not over Indexed, whose colour table is multiplied ([`dematted`]).
fn premultiplied(doc: &Document, image: &Image) -> Result<bool, Error> {
    Ok(
        !matches!(image.space.as_deref(), Some(ColorSpace::Indexed { .. }))
            && smask::in_data(doc, image)? == 2
            && !smask::is_stream(doc, image),
    )
}

/// The reading of the own samples of `image`: divided by the opacity channel where they are stored
/// so ([`premultiplied`]). With transparency switched off (`Force::opaque`) the image is drawn
/// undivided, as gs draws it, and past the store, whose key does not name the switch.
fn own_reader<'a>(
    dev: &mut Device<'_>,
    image: &Image,
    opened: Opened<'a>,
) -> Result<Reader<'a>, Error> {
    let divided = premultiplied(dev.doc, image)?;
    let opened = match divided && image.masks.soft {
        true => opened.divided_by_opacity(),
        false => opened,
    };
    let inline = image.inline_data().is_some() || (divided && !image.masks.soft);
    Ok(Reader::new(dev, &image.dict, inline, false, opened))
}

/// An image for the `ifpdf_image` parse: for a `/ColorSpace` DeviceGray, DeviceRGB or DeviceCMYK
/// replaced by a `/Default*` of the stream (ISO 32000-2 §8.6.5.6), the default `/Decode` is that of
/// a Device space, [0 1] (Table 90), not the `/Range` of the replacing ICCBased; it is drawn — in
/// the replacement (`image.space`).
fn as_declared(image: &Image) -> std::borrow::Cow<'_, Image> {
    if let Some(device) = &image.declared_device
        && !image.decode
    {
        let mut declared = image.clone();
        declared.space = Some(Arc::new(device.clone()));
        std::borrow::Cow::Owned(declared)
    } else {
        std::borrow::Cow::Borrowed(image)
    }
}

/// An invisible image (a clip without pixels): the data is decompressed without drawing — the kinds
/// are the same as for a visible one (short and broken data under a clip of zero area —
/// 'recoverable image error', as for a visible one). A `/Mask` stream mask is not read (not
/// measured).
fn consume(dev: &mut Device<'_>, image: &Image, work: &mut Data) -> Result<(), Error> {
    let limits = image_limits(dev);
    let declared = as_declared(image);
    let opened =
        match ifpdf_image::open_deferred(dev.doc, &declared, image.inline_data(), &limits, work) {
            Ok(opened) => opened.with_threads(dev.threads()),
            Err(error) => return refused(dev, error),
        };
    let mut opened = own_reader(dev, image, opened)?;
    let layout = opened.layout();
    let notes = match hold(dev, 0, codec_output(&layout)) {
        Ok(()) => {
            opened.room(dev);
            // The record of a decode keeps the header's answer for the draws it serves.
            opened.settle(None, work);
            let notes = opened.rows(work, |_, _| Flow::Continue);
            opened.spent(dev);
            notes
        }
        Err(error) => {
            opened.keep(dev);
            return Err(error);
        }
    };
    opened.keep(dev);
    finish(dev, notes, None, 0)
}

//
//
//
//
fn composed(
    dev: &mut Device<'_>,
    state: &GState<'_>,
    image: &Image,
    area: &Arc<Area>,
    visible: PixelRect,
    work: &mut Data,
) -> Result<(), Error> {
    // The mask of the state applies only to an image without a mask of its own.
    let masks = &image.masks;
    let masked = state.soft_mask.is_some() && !(masks.soft || masks.explicit || masks.color_key);
    let frame = dev.image_frame(&state.ctm.gs.map(f64::from), visible, masked);
    // An image in a Type 3 glyph: a `d1` glyph's is ignored before the render unless it is an
    // image mask (ISO 32000-2 8.6.8, 9.6.4), so it joins the glyph's shape; a `d0` glyph's composes
    // in the glyph's knockout group (9.3.8, [`Device::compose_glyph_group`]).
    if image.masks.stencil {
        // A stencil mask — with the fill colour, OPM as for a fill.
        if !dev.color(state)? {
            return consume(dev, image, work);
        }
        let opm1 = dev.converter.as_ref().is_some_and(|c| c.opm1());
        let space = state.fill.space.clone();
        let used_before = state
            .soft_mask
            .as_ref()
            .is_some_and(|holder| dev.compose_mask_used_before(holder));
        if !dev.compose_image_begin(state, &space, opm1, frame, None, false)? {
            return consume(dev, image, work);
        }
        // The fill colour of a stencil mask is a solid paint on the screen input.
        dev.compose_screen(ScreenValue::Solid);
        let result = draw_in(dev, state, image, area, visible, work, true, used_before);
        let end = (dev.image_beside(state)).and_then(|beside| dev.compose_image_end(beside));
        return result.and(end);
    }
    let space = image
        .space
        .clone()
        .unwrap_or_else(|| Arc::new(ColorSpace::DeviceGray));
    // Read as DeviceCMYK where [`crate::Options::icc_cmyk`] says so.
    let space = dev.read_space(space)?;
    // The `/Mask` of the image, read before a de-matte replaces the image by one without it.
    let image_mask = image.masks.explicit || image.masks.color_key;
    // Its own soft mask is the opacity channel of its JPX data.
    let mut in_data = false;
    // An image de-matted before the compositor ([`dematted`]) and its space.
    let plain;
    let mut image = image;
    let mut space = space;
    let own = if image.masks.soft {
        let mut soft = match ifpdf_image::smask::read(dev.doc, image) {
            Ok(soft) => soft,
            // Only an error reading objects ([`refused`] gives it back).
            Err(error) => return refused(dev, error),
        };
        // The opacity channel of the JPX data, a soft mask of the parent's size (ISO 32000-2,
        // Table 87), also beside an `/SMask` that is no stream.
        let mut opacity = None;
        let coded = match soft {
            Soft::Unmodeled(_) => true,
            Soft::Ignored | Soft::Dropped(_) => smask::in_data(dev.doc, image)? != 0,
            Soft::Forbidden(_) | Soft::Image(..) => false,
        };
        if coded {
            let limits = image_limits(dev);
            soft = match ifpdf_image::opacity(dev.doc, image, &limits, work) {
                Ok(Opacity::Channel(opened)) => {
                    opacity = Some(opened);
                    let event = ifpdf_image::smask::opacity_event(image);
                    Soft::Image(Box::new(event), table_matte(dev, image, work)?, Vec::new())
                }
                Ok(Opacity::Absent(text)) => {
                    dev.images.add(drawn_note(text));
                    Soft::Ignored
                }
                Err(ifpdf_image::Error::NotReady(kind)) => {
                    dev.compose_unmodeled(&kind);
                    return consume(dev, image, work);
                }
                Err(error) => return refused(dev, error),
            };
        }
        in_data = opacity.is_some();
        match soft {
            Soft::Ignored => None,
            Soft::Dropped(text) => {
                dev.images.omit("mask_dropped", "pdf.content", text, false);
                dev.images.content(text.into());
                None
            }
            Soft::Unmodeled(kind) => {
                // Read above.
                dev.compose_unmodeled(kind);
                return consume(dev, image, work);
            }
            Soft::Forbidden(text) => {
                dev.images.content_skip(text, None);
                return Ok(());
            }
            Soft::Image(smask, matte, notes) => {
                for (code, text) in notes {
                    if code == ifpdf_content::BY_STANDARD {
                        push(&mut dev.images.notes.standard, text);
                        continue;
                    }
                    // An entry read as absent is skipped; an absent one read by a rule is not.
                    if text != ifpdf_image::smask::SMASK_NO_BPC {
                        dev.images.mend("image_dict", "pdf.content", text.clone());
                    }
                    dev.images.content(text);
                }
                let mut matte = matte;
                if let Some(numbers) = matte.as_deref()
                    && let Some(text) = matte_forbidden(numbers, image, &smask, &space)
                {
                    dev.images.content_skip(text, None);
                    return Ok(());
                }
                // A drawn kind of the mask that gs does not draw counts too: gs does not draw the
                // image.
                let before = dev.images.notes.repairs.len()
                    + dev.images.notes.not_ready.len()
                    + dev.images.not_drawn;
                let greatest = dev.image_filter == ImageFilter::Greatest;
                charge(dev, limits::MASK)?;
                let target = dev.compose_smask_begin(frame)?;
                let own = std::mem::replace(&mut dev.images.own, false);
                if greatest {
                    dev.compose_own_light(Some(true));
                    dev.images.folded = false;
                }
                let open = match opacity {
                    Some(opened) => Open::Opacity(opened),
                    None => Open::Smask,
                };
                let held = dev.images.held;
                let drawn = draw_in_as(dev, state, &smask, area, visible, work, true, open, false);
                if in_data {
                    // The decode of the opacity is over before the one of the colour begins.
                    let own = dev.images.held.saturating_sub(held);
                    release(dev, own);
                }
                dev.images.own = own;
                dev.compose_own_light(None);
                let mask = dev.compose_smask_end(target)?;
                drawn?;
                let after = dev.images.notes.repairs.len()
                    + dev.images.notes.not_ready.len()
                    + dev.images.not_drawn;
                match mask {
                    // A mask with kind G or R7+ — the image is not drawn (as `/Mask`). Short data
                    // is in `drawn`, not counted: the rows the mask does not deliver stay at
                    // alpha 0 of the mask group, the image is not painted under them, as gs.
                    //
                    Some(mask) if after > before => {
                        if let Some(compose) = dev.compose.as_mut() {
                            mask.release(&mut compose.work);
                        }
                        return consume(dev, image, work);
                    }
                    _ => {}
                }
                let least = if greatest && dev.images.folded {
                    let of = (image, &*smask, in_data);
                    least_mask(dev, state, of, (frame, area, visible), work)?
                } else {
                    None
                };
                // The `/Matte` image group, or the de-matte, once the mask is known drawn: a mask
                // gs does not draw builds no group link (no `intent_do` event).
                let mut group = crate::device::compose::MatteGroup::Unneeded;
                if let Some(numbers) = matte.as_deref() {
                    let intent = image_intent(dev.doc, image, state);
                    // By the greatest tint it leaves each sample before they are reduced.
                    let held = match greatest {
                        true => None,
                        false => matte_in_group(dev, &space, intent)?,
                    };
                    if let Some(held) = held {
                        group = held;
                    } else {
                        let smask = (!in_data).then_some(&*smask);
                        let Some(dematted) = dematted(dev, image, smask, numbers, work)? else {
                            if let Some(compose) = dev.compose.as_mut() {
                                for mask in mask.into_iter().chain(least) {
                                    mask.release(&mut compose.work);
                                }
                            }
                            return Ok(());
                        };
                        plain = dematted;
                        image = &plain;
                        space = plain
                            .space
                            .clone()
                            .unwrap_or_else(|| Arc::new(ColorSpace::DeviceGray));
                        space = dev.read_space(space)?;
                        matte = None;
                    }
                }
                let matte = matte_of(&matte);
                mask.map(|mask| crate::device::compose::OwnMask {
                    mask,
                    least: least.map(Box::new),
                    matte,
                    group,
                })
            }
        }
    } else {
        None
    };
    // Its own `/SMask` cancels the `/Mask` of the image and the state mask, `ca` and `/BM` remain
    // (ISO 32000-1, Table 89, `SMask`). gs applies `/Mask` too — by the standard (decision of
    // 2026-11-29), a `pdf.by_standard` record. For the state mask the record is set by the
    // compositor: gs masks the following objects of the same state with the mask of the image
    // — there is a difference only if such an object comes.
    let masks = own.is_none();
    if own.is_some() && image_mask {
        let text = if in_data {
            OPACITY_OVER_MASK
        } else {
            SMASK_OVER_MASK
        };
        push(&mut dev.images.notes.standard, text.into());
    }
    // An image has OPM 0 for the time of drawing.
    if !dev.compose_image_begin(state, &space, false, frame, own, image_mask)? {
        return consume(dev, image, work);
    }
    let outer = std::mem::replace(&mut dev.images.masked, masked || !masks);
    let result = draw_in(dev, state, image, area, visible, work, masks, false);
    dev.images.masked = outer;
    let end = (dev.image_beside(state)).and_then(|beside| dev.compose_image_end(beside));
    result.and(end)
}

/// The own mask `smask` of `image` once more, by the least value of the samples in each pixel;
/// `in_data`: it is the opacity channel of the image's data. The notes of its samples are there
/// from the first time.
fn least_mask(
    dev: &mut Device<'_>,
    state: &GState<'_>,
    (image, smask, in_data): (&Image, &Image, bool),
    (frame, area, visible): (ifpdf_blend::Rect, &Arc<Area>, PixelRect),
    work: &mut Data,
) -> Result<Option<crate::device::compose::Mask>, Error> {
    let open = if in_data {
        let limits = image_limits(dev);
        match ifpdf_image::opacity(dev.doc, image, &limits, work) {
            Ok(Opacity::Channel(opened)) => Open::Opacity(opened),
            Ok(Opacity::Absent(_)) => return Ok(None),
            Err(error) => return refused(dev, error).map(|()| None),
        }
    } else {
        Open::Smask
    };
    let target = dev.compose_smask_begin(frame)?;
    let own = std::mem::replace(&mut dev.images.own, false);
    dev.compose_own_light(Some(false));
    let (held, mended) = (dev.images.held, dev.images.mended.len());
    let drawn = draw_in_as(dev, state, smask, area, visible, work, true, open, false);
    if in_data {
        let own = dev.images.held.saturating_sub(held);
        release(dev, own);
    }
    dev.images.mended.truncate(mended);
    dev.images.own = own;
    dev.compose_own_light(None);
    let mask = dev.compose_smask_end(target)?;
    drawn.map(|()| mask)
}

/// The 'by the standard' records of its own `/SMask`.
const SMASK_OVER_MASK: &str = "image: by the standard (ISO 32000-1, Table 89, SMask): its own /SMask cancels the /Mask of the image";

const OPACITY_OVER_MASK: &str = "image: by the standard (ISO 32000-2, 11.6.4.3): the opacity channel of the JPX data (/SMaskInData) cancels the /Mask of the image";

/// What the samples of an image in `space` stand for ([`Converter::image_numbers`]). `marked`:
/// [`Colors::default_in_mask`].
fn icc_numbers(
    dev: &mut Device<'_>,
    space: &ColorSpace,
    marked: bool,
) -> Result<IccNumbers, Error> {
    Ok(match (space, dev.converter.as_mut()) {
        (ColorSpace::IccBased { .. }, Some(converter)) => {
            converter.with_default_mark(marked, |converter| converter.image_numbers(space))?
        }
        _ => IccNumbers::Unit,
    })
}

/// The matte of a JPX image with `/SMaskInData 2` over Indexed: "the colour table (not the index
/// values themselves)" is multiplied (ISO 32000-2, 11.6.5.2), so the matte is what its byte 0 stands
/// for, the low ends of the default `/Decode` of the base; gs draws so. `None` for another image,
/// whose samples the decoder divides ([`premultiplied`]).
fn table_matte(
    dev: &mut Device<'_>,
    image: &Image,
    work: &mut Data,
) -> Result<Option<Vec<f64>>, Error> {
    let Some(ColorSpace::Indexed { base, .. }) = image.space.as_deref() else {
        return Ok(None);
    };
    if smask::in_data(dev.doc, image)? != 2 {
        return Ok(None);
    }
    match ifpdf_image::default_decode(dev.doc, base, work) {
        Ok(mut default) => {
            if default.asks() {
                default.answer(icc_numbers(dev, base, image.default_in_mask())?);
            }
            let lows = default.pairs().iter().map(|&(low, _)| f64::from(low));
            Ok(Some(lows.collect()))
        }
        Err(ifpdf_image::Error::Limit { what, need, limit }) => {
            Err(Error::Limit { what, need, limit })
        }
        Err(_) => Ok(None),
    }
}

/// m₁₆ of `/Matte` per buffer channel (§8.6, §19.13): ⌊65535·v + ½⌋ per component of the image
/// space, extra channels — 0; an 8-bit stack takes m₈ = m₁₆ ≫ 8.
fn matte_of(matte: &Option<Vec<f64>>) -> Option<Vec<u16>> {
    matte.as_ref().map(|numbers| {
        numbers
            .iter()
            .map(|&v| (65535.0 * v + 0.5).floor().clamp(0.0, 65535.0) as u16)
            .collect()
    })
}

/// The note of a `/Matte` the standard forbids, the image not drawn (D2; the gs measures
/// `matte_bad.count` and `matte_bad.size` draw no twin): a number of components other than that
/// of the parent space, of its base for an Indexed one (Table 144), or a mask whose size is not the
/// parent's (Table 143).
fn matte_forbidden(
    matte: &[f64],
    image: &Image,
    smask: &Image,
    space: &ColorSpace,
) -> Option<String> {
    let components = match space {
        ColorSpace::Indexed { base, .. } => base.components(),
        other => other.components(),
    };
    if matte.len() != components {
        return Some(format!(
            "image /SMask: /Matte of {} numbers over a parent space of {components} components (ISO 32000-2 Table 144): the image is not drawn",
            matte.len()
        ));
    }
    if (smask.width, smask.height) != (image.width, image.height) {
        return Some(
            "image /SMask: with /Matte its /Width and /Height are not the parent's (ISO 32000-2 Table 143): the image is not drawn"
                .into(),
        );
    }
    None
}

/// The image group of a `/Matte` the compositor holds in the parent's own space
/// ([`crate::device::Device::compose_image_begin`]): DeviceGray, DeviceRGB, DeviceCMYK, ICCBased
/// and a replaced DeviceGray, when the group and the link of its buffer build and the image is
/// not in the content of a soft mask ([`Device::matte_group`]). `None`: the parent is de-matted
/// before ([`dematted`]).
fn matte_in_group(
    dev: &mut Device<'_>,
    space: &ColorSpace,
    intent: ifpdf_color::Intent,
) -> Result<Option<crate::device::compose::MatteGroup>, Error> {
    let held = matches!(
        space,
        ColorSpace::DeviceGray
            | ColorSpace::DeviceRGB
            | ColorSpace::DeviceCMYK
            | ColorSpace::IccBased { .. }
    ) || dev.gray_replaced(space)?;
    if !held {
        return Ok(None);
    }
    dev.matte_group(space, intent)
}

/// The de-matte of ISO 32000-2 11.6.5.2 over a parent space the compositor holds no group of (Lab,
/// CalGray, CalRGB, CalCMYK, Separation, DeviceN, Indexed): c = m + (c′ − m)/α on the component
/// values after Filter and Decode, before any conversion, α the mask's value after its Decode (of
/// the same size, [`matte_forbidden`]); α = 0 gives m. The colour table of an Indexed parent is the
/// pre-blended one, so the de-matte runs on the base colours after the lookup and the image becomes
/// one in the base space. The values go by the default `/Decode` of that space, the matte too (the
/// de-matte commutes with that affine map), clipped to it. The result is a 16-bit image, drawn with
/// the same `/SMask` and no `/Matte`; `None` when a refusal of a reading took it (noted). The
/// memory is held till the end of [`draw`], that of a JPX decode till its end. `smask`: `None` for
/// the opacity channel of the JPX data of `image` itself.
fn dematted(
    dev: &mut Device<'_>,
    image: &Image,
    smask: Option<&Image>,
    matte: &[f64],
    work: &mut Data,
) -> Result<Option<Image>, Error> {
    let doc: &Document = dev.doc;
    let Some(space) = image.space.clone() else {
        return Ok(None);
    };
    let (target, table) = match &*space {
        ColorSpace::Indexed {
            base,
            hival,
            lookup,
        } => {
            let Some(table) = palette(dev, base, *hival, lookup, image.short_table())? else {
                return Ok(None);
            };
            ((**base).clone(), Some((table, *hival)))
        }
        other => (other.clone(), None),
    };
    let mut default = match ifpdf_image::default_decode(doc, &target, work) {
        Ok(default) => default,
        Err(error) => return refused(dev, error).map(|()| None),
    };
    if default.asks() {
        default.answer(icc_numbers(dev, &target, image.default_in_mask())?);
    }
    let pairs = default.pairs();
    let n = pairs.len();
    if n == 0 || matte.len() != n {
        return Ok(None);
    }
    let unit = |c: usize, v: f64| {
        let (d0, d1) = pairs.get(c).copied().unwrap_or((0.0, 1.0));
        let (d0, d1) = (f64::from(d0), f64::from(d1));
        if d1 == d0 { 0.0 } else { (v - d0) / (d1 - d0) }
    };
    let m: Vec<f64> = matte.iter().enumerate().map(|(c, &v)| unit(c, v)).collect();
    let (w, h) = (image.width as usize, image.height as usize);
    let pixels = w.saturating_mul(h);
    hold(dev, 0, (pixels as u64).saturating_mul(2 * n as u64 + 4))?;
    let limits = image_limits(dev);
    // α after the mask's Filter and Decode; a row the mask does not deliver stays 0.
    let mut alpha = vec![0f32; pixels];
    let own = std::mem::replace(&mut dev.images.own, false);
    let mask = match smask {
        Some(smask) => ifpdf_image::open(doc, smask, None, &limits, work)
            .map(|opened| Some(opened.marked_mask())),
        None => ifpdf_image::opacity(doc, image, &limits, work).map(|opacity| match opacity {
            Opacity::Channel(opened) => Some(*opened),
            Opacity::Absent(_) => None,
        }),
    };
    let read = match mask {
        Ok(Some(mut opened)) => {
            let decode = opened.decode().clone();
            let mut one = [0f32; 1];
            let codec = hold_decode(dev, &mut opened)?;
            let read = opened.rows(work, |y, row| {
                let at = y as usize * w;
                for (x, a) in alpha.iter_mut().skip(at).take(w).enumerate() {
                    decode.numbers(row, x as u32, &mut one);
                    *a = one[0].clamp(0.0, 1.0);
                }
                Flow::Continue
            });
            release_decode(dev, codec, &opened);
            read
        }
        Ok(None) => return Ok(None),
        Err(error) => Err(error),
    };
    dev.images.own = own;
    match read {
        Ok(notes) => dev.images.add(notes),
        Err(error) => return refused(dev, error).map(|()| None),
    }
    let declared = as_declared(image);
    let mut samples = vec![0u8; pixels.saturating_mul(n).saturating_mul(2)];
    let read = match ifpdf_image::open(doc, &declared, image.inline_data(), &limits, work) {
        Ok(mut opened) => {
            // The default pairs are those of `pairs`.
            if opened.asks_numbers() {
                opened.answer_numbers(icc_numbers(dev, &target, image.default_in_mask())?);
            }
            let codec = hold_decode(dev, &mut opened)?;
            let decode = opened.decode().clone();
            let mut numbers = vec![0f32; usize::from(opened.layout().components).max(1)];
            let mut value = vec![0f64; n];
            let read = opened.rows(work, |y, row| {
                let y = y as usize;
                if y >= h {
                    return Flow::Stop;
                }
                for x in 0..w {
                    decode.numbers(row, x as u32, &mut numbers);
                    match &table {
                        Some((table, hival)) => {
                            let index = numbers.first().copied().unwrap_or(0.0);
                            let i = index.round().clamp(0.0, f32::from(*hival)) as usize;
                            for (c, v) in value.iter_mut().enumerate() {
                                *v = table.get(i * n + c).map_or(0.0, |&b| f64::from(b) / 255.0);
                            }
                        }
                        None => {
                            for (c, v) in value.iter_mut().enumerate() {
                                *v = unit(c, f64::from(numbers.get(c).copied().unwrap_or(0.0)));
                            }
                        }
                    }
                    let a = f64::from(alpha.get(y * w + x).copied().unwrap_or(0.0));
                    for (c, (&v, &m)) in value.iter().zip(&m).enumerate() {
                        let v = if a > 0.0 { m + (v - m) / a } else { m };
                        let s = (v.clamp(0.0, 1.0) * 65535.0).round() as u16;
                        let at = ((y * w + x) * n + c) * 2;
                        if let Some(out) = samples.get_mut(at..at + 2) {
                            out.copy_from_slice(&s.to_be_bytes());
                        }
                    }
                }
                Flow::Continue
            });
            release_decode(dev, codec, &opened);
            read
        }
        Err(error) => Err(error),
    };
    match read {
        Ok(notes) => dev.images.add(notes),
        Err(error) => return refused(dev, error).map(|()| None),
    }
    Ok(Some(image.with_samples(Arc::new(target), samples.into())))
}

/// Gives back `held` of [`hold_decode`] after the rows of `opened`, whose working memory W was beside it
/// ([`Reader::spent`] of an image without a reader).
fn release_decode(dev: &mut Device<'_>, held: u64, opened: &Opened<'_>) {
    let working = opened.working();
    if working > 0 {
        let used = dev.memory_now().saturating_add(dev.images.held);
        dev.spent.memory = dev.spent.memory.max(used.saturating_add(working));
    }
    release(dev, held);
}

/// Holds the rows that the codec of an image without a reader decodes in full ([`codec_output`]), and
/// gives a decode that reads it the room left; the bytes to release after its rows.
fn hold_decode(dev: &mut Device<'_>, opened: &mut Opened<'_>) -> Result<u64, Error> {
    let need = codec_output(&opened.layout());
    hold(dev, 0, need)?;
    if opened.reads_room() {
        let used = dev.memory_now().saturating_add(dev.images.held);
        opened.set_room(used, dev.limits.memory);
    }
    Ok(need)
}

/// Where an image, its `/Mask` or a stencil mask is placed. By the standard it paints the pixels
/// whose centres lie inside it (ISO 32000-2, 10.7.4; [`Placed::centres`]) on the page, in a form,
/// an annotation and a group, under a soft mask, with its own `/SMask`, in the content of a mask
/// and in a tiling pattern cell. The placement that this function gives ([`Placed::kept`]) is the
/// other one, for three cases: the gs mode, which follows gs everywhere; a Type 3 glyph, whose scan
/// conversion the standard leaves open; an image that the `/Interpolate` filter draws, whose
/// rectangle comes from the rounded extent.
///
/// gs grows a stencil mask of one sample a side to whole pixels on the page; under a soft mask, with
/// its own `/SMask` and in the content of a mask it grows the images (all of them, or those of the
/// first object under the mask of the state; the gs mode grows them all) and such a stencil mask
/// where it is `later`, not the first object under the mask of the state. In a Type 3 glyph it
/// grows no stencil mask, on the page, under a used mask of the state and where the glyph meets a
/// cell, inside it or around it. In a cell see [`cell_context`]. `held`: a stencil mask collected
/// for a pattern under a mask of the state.
fn context(
    dev: &mut Device<'_>,
    kind: Drawn,
    unreduced: bool,
    held: bool,
    later: bool,
) -> Result<Placed, Error> {
    let gs_mode = dev.gs_mode();
    let glyph = dev.in_glyph();
    if held || dev.compose_fits_images(false) {
        let (at, gs) = match kind {
            Drawn::Stencil if later && !glyph => (Context::Glyph, Context::Page),
            Drawn::Stencil => (Context::Glyph, Context::Glyph),
            // An image of a `d0` glyph: gs draws it by the pixel centres, so the gs mode does
            // too.
            Drawn::Image | Drawn::Explicit if glyph_d0(dev) => (Context::Page, Context::Page),
            Drawn::Image | Drawn::Explicit => (Context::Page, Context::SoftMask),
        };
        return Ok(Placed {
            at: if gs_mode { gs } else { at },
            gs,
            record: Fit::Mask,
        });
    }
    let Some(masks) = dev.tile_masks() else {
        let at = match kind {
            Drawn::Stencil if glyph => Context::Glyph,
            _ => Context::Page,
        };
        return Ok(Placed {
            at,
            gs: at,
            record: Fit::Page,
        });
    };
    let gs = match (kind, cell_context(dev, kind, unreduced, masks)?) {
        (Drawn::Stencil, Context::Page) if glyph => Context::Glyph,
        (_, gs) => gs,
    };
    let page = !gs_mode
        && match kind {
            Drawn::Stencil => false,
            Drawn::Explicit => true,
            Drawn::Image => dev.cell_as_page(false)?,
        };
    Ok(Placed {
        at: if page { Context::Page } else { gs },
        gs,
        record: Fit::Cell,
    })
}

/// Whether the engine places an image by the pixel centres here ([`context`]).
fn by_centres(dev: &Device<'_>) -> bool {
    !dev.gs_mode() && !dev.in_glyph()
}

/// The record of an image placed elsewhere than gs places it.
#[derive(Clone, Copy, Debug)]
enum Fit {
    /// [`crate::device::compose::IMAGE_MASK_FIT`].
    Mask,
    /// [`CELL_FIT`].
    Cell,
    /// [`CENTRES`].
    Page,
}

/// The answer of [`context`].
#[derive(Clone, Copy, Debug)]
struct Placed {
    at: Context,
    /// Where gs places it.
    gs: Context,
    record: Fit,
}

impl Placed {
    /// The placement of [`context`].
    fn kept(self) -> Place {
        Place {
            at: self.at,
            gs: (self.gs != self.at).then_some((self.gs, self.record)),
        }
    }

    /// By the pixel centres.
    fn centres(self) -> Place {
        Place {
            at: Context::Centres,
            gs: Some((self.gs, self.record)),
        }
    }
}

/// Where an image is placed, and where gs places it, if elsewhere, with the record for that.
#[derive(Clone, Copy, Debug)]
struct Place {
    at: Context,
    gs: Option<(Context, Fit)>,
}

/// The placement of gs in the tiling pattern cell running: the pattern accumulator in a cell
/// without a transparency sign, else as on the page. A soft mask around the pattern (`masks`)
/// counts in two cases, with `unreduced` ([`unreduced`]): a cell with a blend mode among its signs
/// keeps the accumulator's placement, and an image with a `/Mask` stream and that mask are fitted
/// in a cell without a sign.
fn cell_context(
    dev: &mut Device<'_>,
    kind: Drawn,
    unreduced: bool,
    masks: crate::device::Masks,
) -> Result<Context, Error> {
    if !dev.cell_as_page(false)? {
        return Ok(match kind {
            //
            //
            Drawn::Explicit if unreduced && masks.state || dev.compose_fits_images(true) => {
                Context::SoftMask
            }
            _ => Context::Pattern,
        });
    }
    let pattern = match kind {
        Drawn::Image => true,
        Drawn::Explicit => false,
        // gs places a stencil mask as on the page on the devices with plates.
        Drawn::Stencil => !dev.samples.plates(),
    };
    Ok(
        if unreduced && masks.any && pattern && dev.cell_as_page(true)? {
            Context::Pattern
        } else {
            Context::Page
        },
    )
}

/// The record of an image that `place` puts elsewhere than gs, where the placement of gs paints other
/// pixels or takes other samples: `lay` places the image (its `/Mask` stream) by a context, `filter`
/// is the filter that draws it in a placement, asked with its context. `visible` is not cut to the
/// window, so that a call for a window has the records of the whole page. Asked while the page has
/// no such record; placements of equal numbers, the usual case, cost nothing more
/// ([`Placement::paints_as`]).
fn note_mask_fit(
    dev: &mut Device<'_>,
    place: Place,
    visible: &PixelRect,
    lay: impl Fn(Context) -> Placement,
    filter: impl Fn(Context, &Placement) -> Option<Interpolation>,
) {
    let Some((gs, record)) = place.gs else {
        return;
    };
    let differs = || {
        let (ours, theirs) = (lay(place.at), lay(gs));
        match (filter(place.at, &ours), filter(gs, &theirs)) {
            (None, None) => !ours.paints_as(&theirs, visible),
            (a, b) => {
                let paints = |p: &Placement| !p.bounds().intersect(visible).is_empty();
                a != b && (paints(&ours) || paints(&theirs))
            }
        }
    };
    let text = match record {
        Fit::Mask => return dev.compose_mask_fit_note(differs),
        Fit::Cell => CELL_FIT,
        Fit::Page => CENTRES,
    };
    if !dev.images.notes.standard.iter().any(|t| t == text) && differs() {
        push(&mut dev.images.notes.standard, text.into());
    }
}

/// The 'by the standard' record of an image or a stencil mask in a tiling pattern cell, where the
/// placement of gs (the pattern accumulator, its fit under a soft mask, the page) paints other
/// pixels or takes other samples.
pub(crate) const CELL_FIT: &str = "image: by the standard (ISO 32000-2 §10.7.4): in a tiling pattern cell an image or a stencil mask paints the pixels whose centres lie inside it";

/// The 'by the standard' record of an image or a stencil mask outside soft masks and cells, where
/// the placement of gs paints other pixels or takes other samples: a side of one sample, an edge on
/// a pixel centre.
pub(crate) const CENTRES: &str = "image: by the standard (ISO 32000-2 §10.7.4): an image or a stencil mask paints the pixels whose centres lie inside it, also where that is none";

/// A paint of a Type 3 glyph procedure without a cache (`d0`).
fn glyph_d0(dev: &Device<'_>) -> bool {
    dev.in_glyph() && !dev.glyph_collecting()
}

/// What [`context`] places.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Drawn {
    /// An image without a `/Mask` stream.
    Image,
    /// An image with a `/Mask` stream, and that mask.
    Explicit,
    /// A stencil mask.
    Stencil,
}

/// An image of `width` × `height` samples with the matrix `ctm` has no axis on which a sample is
/// smaller than a pixel, before any fit to the grid. A turned image has no fit, so the answer
/// changes nothing for it.
fn unreduced(ctm: &[f32; 6], width: u32, height: u32) -> bool {
    let [a, b, c, d, ..] = ctm.map(|v| f64::from(v.abs()));
    a.max(b) >= f64::from(width) && c.max(d) >= f64::from(height)
}

// The readers of `Image::interpolate`: the three functions below and no other place, so that
// [`crate::Options::image_filter`] holds for every image and stencil mask. `filter` is the option
// for an image, [`stencil_filter`] for a stencil mask.

/// The filter choice for a stencil mask where the device stands: in a tiling pattern cell, painted
/// with a tiling pattern and in a Type 3 glyph that the glyph cache takes, gs draws it by default
/// as with `-dNOINTERPOLATE`, with the key and without; in another Type 3 glyph as on the page. Own
/// drawing: in a cell over 10,000,000 bytes, or with a blend mode in its resources, gs filters a
/// mask with the key on some devices (`s241_borders`); here the cell's size and the device change
/// nothing.
fn stencil_filter(dev: &Device<'_>) -> ImageFilter {
    let unfiltered = dev.tiling_collecting() || dev.in_tile() || dev.draws_to_glyph_cache();
    match dev.image_filter {
        // On a 1-bit device everywhere.
        ImageFilter::Document if unfiltered || dev.samples.one_bit => ImageFilter::OffMasksSmoothed,
        filter => filter,
    }
}

/// Pixels a sample along an axis from which gs filters an image on a 1-bit device.
///
const ONE_BIT_ENLARGEMENT: u64 = 4;

/// The filter of a placement; `off` cancels `/Interpolate`: a colour key in effect, or a
/// combination the engine has no interpolation for ([`uninterpolated`]). Without
/// [`ImageFilter::Document`] there is none, the forced one of a reduction in a tiling pattern cell
/// included.
fn placement_filter(
    filter: ImageFilter,
    image: &Image,
    placement: &Placement,
    off: bool,
) -> Option<Interpolation> {
    match filter {
        ImageFilter::Document => placement.interpolates(image.interpolate && !off),
        ImageFilter::Off | ImageFilter::OffMasksSmoothed | ImageFilter::Greatest => None,
    }
}

/// Whether the engine has no interpolation for the image: a stream `/Mask` in effect, or an
/// Indexed space with a `/Decode` other than [0 2^bpc − 1] (the filter takes the sample as the
/// record number). `/Interpolate` is "only a hint, and a PDF processor may ignore it" (ISO 32000-2
/// 8.9.5.3): such an image is drawn without the filter, with no note.
fn uninterpolated(explicit: bool, space: &ColorSpace, bits: u8, decode: &Decode) -> bool {
    let full = ((1u32 << bits.min(16)) - 1) as f32;
    explicit || (matches!(space, ColorSpace::Indexed { .. }) && decode.pair(0) != Some((0.0, full)))
}

/// Whether a stencil mask goes through the smoothing enlargement into 4w × 4h samples (§4.3).
fn mask_smoothed(filter: ImageFilter, image: &Image, layout: &Layout, ctm: &[f32; 6]) -> bool {
    !matches!(filter, ImageFilter::Off | ImageFilter::Greatest)
        && image.interpolate
        && ifpdf_raster::image::mask_upscale_on(ctm, layout.width, layout.height)
}

/// The store site's eligibility of a draw by its colour space. It no longer decides the window
/// cut ([`tinted`] does); [`colour_cuttable`] stays for [`Device::image_site`] only.
///
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ColourCut {
    /// Not cut.
    No,
    /// No evaluation of a sample adds to the page's warnings, repairs or notes, or refuses other
    /// than by a limit, beyond the first evaluation of the draw.
    Plain,
    /// The evaluations add a union over the sample values the draw evaluates (the K = 1 − g count,
    /// the Indexed note, a short table's mark): the record keeps the values seen.
    Valued,
}

/// A Device or ICCBased space into a soft mask's gray is plain; into the plates of a CMYK device
/// outside any group with its own colour space other than a Device one (the CIE count of ISO
/// 32000-2 §11.7.2 counts evaluations) it is plain, gray valued (the K = 1 − g count follows the
/// values). An Indexed space over such a base is valued (its note and a short table's mark follow
/// the values); Separation, DeviceN, Lab and Cal spaces, and every space into a process space, are
/// not cut (their notes and counts follow more than one value, or count evaluations). This answer
/// only gives the store site ([`Device::image_site`]); the window cut follows [`tinted`].
///
fn colour_cuttable(dev: &Device<'_>, space: &ColorSpace) -> ColourCut {
    let (base, indexed) = match space {
        ColorSpace::Indexed { base, .. } => (&**base, true),
        space => (space, false),
    };
    let gray = match base {
        ColorSpace::DeviceGray => true,
        ColorSpace::DeviceRGB | ColorSpace::DeviceCMYK => false,
        ColorSpace::IccBased {
            n,
            alternate_dropped: false,
            ..
        } if matches!(n, 1 | 3 | 4) => *n == 1,
        _ => return ColourCut::No,
    };
    let Some(converter) = dev.converter.as_ref() else {
        return ColourCut::No;
    };
    let cut = match converter.target() {
        ifpdf_color::Target::MaskGray => ColourCut::Plain,
        ifpdf_color::Target::Planes
            if !converter.device_additive() && (!dev.composing() || dev.image_cut.spaced == 0) =>
        {
            if gray {
                ColourCut::Valued
            } else {
                ColourCut::Plain
            }
        }
        ifpdf_color::Target::Planes | ifpdf_color::Target::Process(_) => ColourCut::No,
    };
    match cut {
        ColourCut::Plain if indexed => ColourCut::Valued,
        cut => cut,
    }
}

/// Whether the conversion of `space` can evaluate a tint function (Separation, DeviceN, an
/// Indexed space over such a base, an ICCBased space whose `/Alternate` is one, at any depth). A
/// tint fault leaves the image out from that sample on, so samples outside the window decide
/// pixels inside it: such a draw is not cut.
fn tinted(space: &ColorSpace) -> bool {
    match space {
        ColorSpace::Separation { .. } | ColorSpace::DeviceN { .. } => true,
        ColorSpace::Indexed { base, .. } => tinted(base),
        ColorSpace::IccBased {
            alternate: Some(alternate),
            ..
        } => tinted(alternate),
        ColorSpace::Pattern { base: Some(base) } => tinted(base),
        _ => false,
    }
}

/// The `ifpdf-image` limits from the render limits.
fn image_limits(dev: &Device<'_>) -> ifpdf_image::Limits {
    ifpdf_image::Limits {
        image_bytes: dev.limits.image_bytes,
        codec_memory: dev.limits.codec_memory,
    }
}

/// `masks` — whether the `/Mask` stream and the colour key are in effect (its own `/SMask` cancels
/// them: ISO 32000-1, Table 89, `SMask`).
#[allow(clippy::too_many_arguments)]
fn draw_in(
    dev: &mut Device<'_>,
    state: &GState<'_>,
    image: &Image,
    area: &Arc<Area>,
    visible: PixelRect,
    work: &mut Data,
    masks: bool,
    used_before: bool,
) -> Result<(), Error> {
    draw_in_as(
        dev,
        state,
        image,
        area,
        visible,
        work,
        masks,
        Open::Own,
        used_before,
    )
}

/// What [`draw_in_as`] reads of its image.
enum Open<'a> {
    /// Its samples.
    Own,
    /// The samples of the image of an own `/SMask`, opened marked as a mask so that its decoding
    /// faults keep the refusing kinds.
    Smask,
    /// The opacity channel of its JPX data, opened already.
    Opacity(Box<Opened<'a>>),
}

/// [`draw_in`] of what `open` names.
#[allow(clippy::too_many_arguments)]
fn draw_in_as(
    dev: &mut Device<'_>,
    state: &GState<'_>,
    image: &Image,
    area: &Arc<Area>,
    visible: PixelRect,
    work: &mut Data,
    masks: bool,
    open: Open<'_>,
    used_before: bool,
) -> Result<(), Error> {
    let doc: &Document = dev.doc;
    let limits = image_limits(dev);
    let declared = as_declared(image);
    let part = match &open {
        Open::Own => Part::Colour,
        Open::Smask => Part::Smask,
        Open::Opacity(_) => Part::Opacity,
    };
    let mut opened = match open {
        Open::Opacity(opened) => Reader::new(dev, &image.dict, false, true, *opened),
        open => {
            let inline = image.inline_data();
            let opened = match ifpdf_image::open_deferred(doc, &declared, inline, &limits, work) {
                Ok(opened) => opened.with_threads(dev.threads()),
                Err(error) => return refused(dev, error),
            };
            match open {
                Open::Own => own_reader(dev, image, opened)?,
                _ => Reader::new(dev, &image.dict, false, true, opened.marked_mask()),
            }
        }
    };
    let result = draw_opened(
        dev,
        state,
        image,
        area,
        visible,
        work,
        masks,
        used_before,
        &mut opened,
        part,
    );
    opened.keep(dev);
    result
}

/// What an opened image is of the one the page paints: [`Open`] without the data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Part {
    Colour,
    Smask,
    Opacity,
}

/// [`draw_in`] of an opened image.
#[allow(clippy::too_many_arguments)]
fn draw_opened(
    dev: &mut Device<'_>,
    state: &GState<'_>,
    image: &Image,
    area: &Arc<Area>,
    visible: PixelRect,
    work: &mut Data,
    masks: bool,
    used_before: bool,
    opened: &mut Reader<'_>,
    part: Part,
) -> Result<(), Error> {
    let doc: &Document = dev.doc;
    let layout = opened.layout();
    let bytes = (layout.row_bytes as u64).saturating_mul(u64::from(layout.height));
    dev.spent.image_bytes = dev.spent.image_bytes.max(bytes);
    hold(dev, 0, codec_output(&layout))?;
    let ctm = state.ctm.gs;
    if layout.stencil {
        return stencil(
            dev,
            state,
            image,
            opened,
            &layout,
            &ctm,
            area,
            visible,
            work,
            used_before,
        );
    }
    let intent = image_intent(doc, image, state);
    let Some(space) = image_space(dev, image, &layout) else {
        return Ok(());
    };
    // The mark is of the dictionary's space, or of a default space taken for the data's.
    let marked = image.default_in_mask()
        && (image.space.is_some()
            || [
                &image.default_rgb,
                &image.default_cmyk,
                &image.gray_default_space,
            ]
            .into_iter()
            .flatten()
            .any(|default| Arc::ptr_eq(default, &space)));
    // After the lookup of the image's record, whose key keeps the file's space.
    let space = dev.read_space(space)?;
    // The `/Mask` stream mask (§5.2).
    let mask_src = if masks && image.masks.explicit {
        match mask_source(doc, image)? {
            Some(src) => Some(src),
            None => {
                dev.images.not_ready("/Mask: not a stream");
                return Ok(());
            }
        }
    } else {
        None
    };
    let kind = if mask_src.is_some() {
        Drawn::Explicit
    } else {
        Drawn::Image
    };
    let whole = unreduced(&ctm, layout.width, layout.height);
    let placed = context(dev, kind, whole, false, false)?;
    let offset = dev.offset();
    let [joint_x, joint_y] = dev.tile_joints();
    let branch = branch(dev, &layout, &space, image, part);
    let lay = |place: Context| {
        Placement::new(
            &ctm,
            layout.width,
            layout.height,
            branch,
            Kind::Image,
            place,
            &Rules::default(),
        )
        .with_offset(offset.0, offset.1)
        .with_joints(joint_x, joint_y)
    };
    let placement = lay(placed.at);
    let key = masks && opened.color_key().is_some();
    let filter = dev.image_filter;
    let off = key || uninterpolated(mask_src.is_some(), &space, layout.bits, opened.decode());
    let centres = by_centres(dev);
    // By the centres no reduction is averaged without the key.
    let asked = !centres || image.interpolate && !off;
    // On a 1-bit device, outside a tiling cell, gs filters only an enlargement to 4 pixels a sample
    // along an axis.
    let bound = match dev.samples.one_bit && !dev.in_tile() {
        true => ONE_BIT_ENLARGEMENT,
        false => 0,
    };
    let filters = |placement: &Placement| {
        placement_filter(filter, image, placement, off).filter(|i| {
            u64::from(i.wout) >= bound * u64::from(i.width)
                || u64::from(i.hout) >= bound * u64::from(i.height)
        })
    };
    let interp = filters(&placement).filter(|_| asked);
    // `/Interpolate` is a hint (ISO 32000-2 8.9.5.3, Table 87: a "should"): the kinds the filter
    // has no model for are drawn without it, by the standard: a 16-bit `Indexed` image.
    //
    let indexed16 = matches!(*space, ColorSpace::Indexed { .. }) && layout.bits > 8;
    // An `Indexed` image over a Lab or ICCBased base: a byte of an entry is scaled to the range of
    // the base component (ISO 32000-2, 8.6.6.3), and the filter output is in [0, 1], so the
    // converter takes it as an entry. `gray: KOnly` replaces such a base by DeviceGray, and
    // `Options::icc_cmyk` one by DeviceCMYK: their numbers are plain.
    let ranged_base = match (&interp, &*space) {
        (Some(_), ColorSpace::Indexed { base, .. })
            if matches!(**base, ColorSpace::Lab(_) | ColorSpace::IccBased { .. }) =>
        {
            !dev.gray_replaced(base)? && !dev.cmyk_replaced(base)?
        }
        _ => false,
    };
    let switched = interp.is_some() && indexed16;
    if switched {
        push(&mut dev.images.notes.standard, INTERPOLATE_OFF.into());
    }
    let interp = interp.filter(|_| !switched);
    let first = (interp.as_ref())
        .is_some_and(|i| converts_first(dev, &layout, &space, opened.decode(), i, part));
    // An image that the filter draws keeps its placement. By the greatest tint the image lies where
    // its matrix puts it, in a glyph too.
    let greatest = filter == ImageFilter::Greatest;
    let (place, placement) = if greatest || centres && interp.is_none() {
        (placed.centres(), lay(Context::Centres))
    } else {
        (placed.kept(), placement)
    };
    dev.tile_sampled(&placement, interp.as_ref());
    let gs_place = Place {
        // The caller chose the departure: no record.
        gs: place.gs.filter(|_| !greatest),
        ..place
    };
    note_mask_fit(dev, gs_place, &visible, lay, |at, placement| {
        // Without the filter by a record of its own: the placements alone.
        if at == Context::Centres || centres && switched {
            return None;
        }
        filters(placement)
    });
    // The area the loops sample, cut to the window's held area for an eligible draw (a colour key
    // is not cut; an output of it does not depend on the range it is asked in). A draw is cut
    // from its first row over `held` in any placement and with any number of components (no warm
    // evaluation, no values pass), unless its space can evaluate a tint function (D5 (c)). A tint
    // image whose function is proven fault-free on `[0, 1]^m` (`tint_safe`) is cut in exact mode
    // too; draws whose visible bounds miss `held` paint nothing and cut eagerly.
    //
    let bounds = match interp.as_ref() {
        // With the pixels of the joints of tiles, painted from the filter's last column or
        // row.
        Some(interp) => {
            let [over_x, over_y] = placement.filter_joints(interp, joint_x, joint_y);
            PixelRect {
                x1: interp.rect.x1.saturating_add(i32::from(over_x)),
                y1: interp.rect.y1.saturating_add(i32::from(over_y)),
                ..interp.rect
            }
        }
        None if greatest => placement.met_bounds(),
        None => placement.bounds(),
    };
    let vis = visible.intersect(&bounds);
    let guards = !key && dev.cuttable();
    let cut = if !guards {
        false
    } else if dev.image_cut.rough() || !tinted(&space) || dev.image_cut.misses(&vis) {
        true
    } else if !dev.image_cut.window()
        || vis.is_empty()
        || dev.image_cut.contains(&vis)
        || usize::from(layout.components) < space.components()
    {
        false
    } else {
        match dev.converter.as_mut() {
            Some(converter) => {
                converter.with_default_mark(marked, |converter| converter.tint_safe(&space))?
            }
            None => true,
        }
    };
    let upright = placement.orientation != Orientation::Skew;
    // The site of the reading, by today's eligibility. A `Skew` placement keeps no record, nor
    // does a stream with external data, nor a draw by the filter. The record holds the samples
    // of the centre rule, so a draw by the greatest tint has none.
    let site = if guards && interp.is_none() && !greatest {
        colour_cuttable(dev, &space)
    } else {
        ColourCut::No
    };
    let by_value = site == ColourCut::Valued && layout.components == 1 && upright;
    let (at, kept) = dev.image_site(
        (site == ColourCut::Plain || by_value) && upright && !opened.external,
        &vis,
    );
    // The default `/Decode` of an ICCBased `/N 3` image, from the record that serves the draw,
    // else by the profile header (the choices below read it).
    opened.settle(kept.as_ref().and_then(|kept| kept.answer), work);
    // A `/Range` other than [0 1] is the pairs only where the colour conversion takes the
    // space's `/Alternate`, not a Device space, for the profile.
    if opened.asks_numbers() {
        opened.answer_numbers(icc_numbers(dev, &space, marked)?);
    }
    // The sampled image reads each decoded number as the plain 8-bit sample ⌊f·255⌋ (the
    // `/Interpolate` filter keeps its input). Rule B is measured on Gray, RGB and CMYK samples.
    // It does not take the numbers of an ICCBased space with a Lab profile (ISO 32000-2 Table 66)
    // or with an `/Alternate`, not a Device space, for the profile. The profile is loaded only
    // where rule B would act.
    //
    let floors = (interp.is_none() || first)
        && floors(dev, &space, &layout, opened.decode())
        && icc_numbers(dev, &space, marked)? == IccNumbers::Unit;
    // The image gives the screen input the value of its depth and space.
    //
    let screen = screen_value(dev, &layout, &space, floors);
    // An 8-bit image on gs's 8-bit screen path gives the `tiffsep1` plates the code of its plate
    // byte.
    let screen = if first {
        // The filter gives 8-bit levels.
        ScreenValue::Eight
    } else if screen == ScreenValue::Eight
        && codes(dev, state, image, &layout, &space, opened, &ctm)
    {
        ScreenValue::Code
    } else {
        screen
    };
    if !dev.compose_in_mask() {
        dev.compose_screen(screen);
    }
    let held = if cut { dev.image_cut.take(vis) } else { vis };
    charge(dev, limits::clip_pieces(area, &held))?;
    let open = match &mask_src {
        Some(src) => match mask_raster(dev, src, &ctm, &layout, place, visible, held, work)? {
            Some(raster) => Some(raster),
            None => return Ok(()),
        },
        None => None,
    };
    if let Some(interp) = interp {
        if let ColorSpace::Indexed {
            base,
            hival,
            lookup,
        } = &*space
        {
            // The record number is the sample itself (§4.4 item 1, measured at the default
            // /Decode); another /Decode has no filter here ([`uninterpolated`]).
            let Some(palette) = palette(dev, base, *hival, lookup, image.short_table())? else {
                return Ok(());
            };
            // The palette before the filter: the numbers are the base components, over a Lab or
            // ICCBased base (`ranged_base` above) as an entry of the table has them.
            let mut colors = Colors::new(
                dev,
                match ranged_base {
                    true => Arc::clone(&space),
                    false => Arc::new((**base).clone()),
                },
                intent,
                state.overprint.fill,
                &layout,
                base.components(),
                false,
                marked,
            )?;
            colors.padded = ranged_base && image.short_table();
            colors.entry = ranged_base;
            colors.screen = screen;
            return interpolated(
                dev,
                opened,
                &layout,
                &interp,
                &mut colors,
                (Some(&palette), first, false),
                area,
                held,
                work,
            );
        }
        let mut colors = Colors::new(
            dev,
            space,
            intent,
            state.overprint.fill,
            &layout,
            usize::from(layout.components),
            false,
            marked,
        )?;
        colors.padded = image.short_table();
        colors.screen = screen;
        return interpolated(
            dev,
            opened,
            &layout,
            &interp,
            &mut colors,
            (None, first, floors),
            area,
            held,
            work,
        );
    }
    // A cut draw whose held area is empty evaluates no sample.
    let mut colors = Colors::new(
        dev,
        space,
        intent,
        state.overprint.fill,
        &layout,
        usize::from(layout.components),
        cut && held.is_empty(),
        marked,
    )?;
    colors.padded = image.short_table();
    colors.screen = screen;
    // An 8-bit `Indexed` DeviceRGB image on the 8-bit screen path converts each palette entry
    // as a DeviceRGB colour, its plate bytes round(u′/257).
    //
    if screen == ScreenValue::Code
        && let ColorSpace::Indexed {
            base,
            hival,
            lookup,
        } = &*colors.space
        && matches!(**base, ColorSpace::DeviceRGB)
    {
        let (base, hival, lookup) = (Arc::new((**base).clone()), *hival, lookup.clone());
        colors.palette =
            palette(dev, &base, hival, &lookup, image.short_table())?.map(|bytes| (bytes, base));
    }
    let decode = opened.decode().clone();
    let color_key = opened.color_key().cloned().filter(|_| masks);
    let comps = usize::from(layout.components);
    // The `Indexed` index — to the nearest whole of the number by `/Decode` in double (ISO
    // 32000-1 §8.6.6.3); where gs (§3.7) would decide differently — a record once per page
    // (decision of 2026-11-29 'the standard is stronger than gs'; X3, X4).
    let hival = match &*colors.space {
        ColorSpace::Indexed { hival, .. } => Some(*hival),
        _ => None,
    };
    // 16-bit samples in a soft mask of an 8-bit stack — to 8 bits ⌊255·v + ½⌋ before the conversion
    // (μ = ⌊s/257 + ½⌋ for 256 of 256). For a 16-bit stack — as is (M2).
    //
    let eight = layout.bits == 16 && dev.compose_in_mask() && !compose_sixteen(dev);
    // A 16-bit stack, the mask's gray, Gray, RGB, CMYK (M2, M2g, measurement M2d of step 6): the
    // mask value comes from the 16-bit sample s itself (the number by `/Decode` in double), not
    // from `frac` of §3.5 of the colour path (it loses the low bit of s).
    let exact16 = colors.mask16 == Some(16) && mask16_model(&colors.space).is_some();
    // On the screen input an image of 1, 2 or 4 bits (not `Indexed`) converts its decoded value
    // as a fill of that value does, not the byte of its decode table (an 8-bit reduction). An
    // image that rule B turns into bytes reads them instead.
    //
    let exact_low = layout.bits < 8 && hival.is_none() && dev.screen_input() && !floors;
    // The 16-bit sample read as the 8-bit sample round(v/257).
    let round16 = layout.bits == 16 && !exact16 && !eight && rounds16(dev, &colors.space, &decode);
    // The other 16-bit Device images of a gray or RGB device enter the transform with their
    // 16-bit sample, and the device byte comes from its 16-bit output.
    let raw16 =
        layout.bits == 16 && !exact16 && !eight && !round16 && takes16(dev, &colors.space, &decode);
    colors.exact = raw16;
    let mut sampler = Sampler {
        decode: &decode,
        key: color_key.as_ref(),
        steps: Steps {
            hival,
            exact16: exact16 || exact_low,
            eight,
            round16,
            raw16,
            floors: floors && !exact16,
            sample: match layout.bits {
                8 | 16 => comps * usize::from(layout.bits) / 8,
                _ => 0,
            },
        },
        numbers: vec![0f32; comps],
        memo: None,
        differs: false,
        log: at.map(|_| SampleLog::new(&layout, by_value)),
    };
    // The window misses the reading, which the put's record answers: the samples asked again in
    // their order, the notes and the charge, and no row.
    if let Some(kept) = kept.filter(|kept| opened.recorded(dev, work, kept)) {
        opened.spent(dev);
        dev.image_served();
        let failure = (0..kept.count)
            .try_for_each(|i| {
                // One row of samples: an image with a coded key has no reading ([`Reader::new`]).
                sampler
                    .outcome(dev, &mut colors, &kept.samples, i, 0)
                    .map(drop)
            })
            .err();
        return read(dev, &sampler, Ok(kept.notes.clone()), failure);
    }
    if greatest {
        let towards = dev.compose_towards(colors.planes);
        let place = greatest::Place {
            placement: &placement,
            held: match upright {
                true => held,
                false => dev.pass_part(held),
            },
            area,
            least: &towards.least,
            light: (!towards.whole).then_some(towards.light),
            bits: layout.bits,
            by_row: comps != 1
                || layout.bits > 8
                || color_key.as_ref().is_some_and(|key| key.is_coded()),
            open: open.as_ref(),
        };
        opened.room(dev);
        let with = (&mut colors, &mut sampler);
        let (notes, failure) = greatest::draw(dev, opened, work, &place, with);
        opened.spent(dev);
        return read(dev, &sampler, notes, failure);
    }
    // The image rows painted in phase B: a `Landscape` placement written to the fill list,
    // outside the compositor and the tiling region collection, without a `/Mask` stream.
    let taken = matches!(dev.target, crate::list::Target::List(_))
        && !dev.composing()
        && !dev.tiling_collecting()
        && open.is_none()
        && !by_span(dev);
    let mut rows = if taken {
        Rows::new(&placement, held, area, colors.planes)
    } else {
        None
    };
    // The paint order of a `Portrait` or `Landscape` row over `held`, where its rows paint after
    // W.
    let order = (placement.orientation != Orientation::Skew)
        .then(|| placement.row_samples(&held))
        .flatten();
    let len = order
        .as_ref()
        .and_then(|order| order.iter().max())
        .map_or(0, |&i| i as usize + 1);
    // One paint order for the rows of phase B and those by span: a row ahead serves both.
    debug_assert!(
        rows.as_ref()
            .is_none_or(|rows| rows.full.len() == order.as_deref().unwrap_or_default().len()),
        "`Rows` paints in another order"
    );
    // Under the compositor with the fill list, a `Portrait` or `Landscape` row goes to the bands
    // as one command; not with a `/Mask` stream or while a tiling region is collected.
    //
    let mut composed =
        if dev.composing() && !dev.tiling_collecting() && open.is_none() && !by_span(dev) {
            dev.compose_row_frame()
                .and_then(|frame| Composed::new(&placement, held, area, frame, order.as_deref()?))
        } else {
            None
        };
    let planes = colors.planes;
    let mut failure: Option<Error> = None;
    // The rows that may paint over `held`; another one charges and leaves nothing. A `Skew` row
    // outside them still calls `row_spans`, which answers without a walk (its work, no paint); in
    // a cut draw it is neither delivered nor decoded where the store serves the rows, its work
    // charged in row order (`next`, `owed`).
    let (j0, j1) = placement.rows_meeting(&held);
    let skew_cut = cut && !upright;
    let next = Cell::new(0u32);
    let owed = Cell::new(0u32);
    // With a Flate restart index of the image in the store, the rows after the warm row that act
    // over `held` (design "Skipped rows"); computed only once one is found, over the rows the
    // data hold; `examined` counts the rows looked at, for the store's test hook. A cut `Skew`
    // draw wants the rows of `rows_meeting(held)`; `owed` keeps the rows the data hold where the
    // rows are served so.
    let examined = Cell::new(0u64);
    let wanted = |rows: u64| {
        let rows = u32::try_from(rows).unwrap_or(u32::MAX).min(layout.height);
        if skew_cut {
            let range = skew_wanted((j0, j1), rows);
            if range.is_some() {
                owed.set(rows);
            }
            return range;
        }
        wanted_rows(&placement, held, rows, &examined)
    };
    opened.room(dev);
    let before = work.left();
    // Under the compositor with the fill list, the `Skew` rows go to the bands in blocks, one
    // command each; not with a `/Mask` stream or while a tiling region is collected.
    //
    let mut skew = if placement.orientation == Orientation::Skew
        && dev.composing()
        && !dev.tiling_collecting()
        && open.is_none()
        && !by_span(dev)
    {
        dev.compose_row_frame().and_then(|frame| {
            let held = (held, (j0, j1));
            SkewComposed::new(dev, &placement, held, area, frame, planes)
        })
    } else {
        None
    };
    // On the one-band target the walks of the per-span rows over `held` go ahead on workers; not
    // for a row command or a Flate restart index (its rows are skipped). On the fill list and
    // under a window `Skew` draws go too, per span or under the compositor (`skew`). The draw by
    // raw values. A turned one only under the compositor, where its rows go in blocks (D5): its
    // rows one by one as commands of values are so small that the list of a window stays short,
    // and one thread paints it all. The choice does not read the target, so a page counts its
    // colours alike with one thread and with all.
    //
    let raw = upright
        && comps == 1
        && layout.bits <= 8
        && !color_key.as_ref().is_some_and(|key| key.is_coded())
        && (dev.composing() || placement.orientation == Orientation::Portrait)
        && open.is_none()
        && !dev.tiling_collecting()
        && !by_span(dev);
    let raw_place = raw::Place {
        placement: &placement,
        vis: &held,
        area,
        order: order.as_deref().unwrap_or_default(),
        len,
    };
    let mut raw = (raw && order.is_some())
        .then(|| raw::ByValue::new(layout.bits, &raw_place, planes, composed.is_some()));
    let ahead_ok = rows.is_none() && composed.is_none() && opened.index.is_none();
    // The record whose rows the workers read, taken where the row colours of this draw may go
    // ahead, or its blocks of turned rows.
    let colors_ahead = upright && raw.is_none() && dev.ahead_workers() > 0 && !dev.ahead_band();
    let blocks_ahead = skew.is_some() && crate::ahead::in_blocks(dev, held, (j0, j1));
    let mut record = (colors_ahead || blocks_ahead)
        .then(|| opened.replay(work))
        .flatten();
    // A turned draw with a record may go in blocks: its walks wait for that answer.
    let mut ahead = (ahead_ok && !(blocks_ahead && record.is_some()))
        .then(|| crate::ahead::start(dev, &placement, held, (j0, j1)))
        .flatten();
    let mut painted: Option<crate::ahead::colors::Ahead<RowColors>> = None;
    let notes = opened.rows_wanted(work, wanted, |j, row| {
        // The records of the rows passed are freed, whatever path a row takes.
        if let Some(ahead) = ahead.as_mut() {
            ahead.pass(j);
        }
        let vis = held;
        if failure.is_some() || vis.is_empty() {
            return Flow::Continue;
        }
        // The cancel flag, once per source row: the rows of one image are one loop over a whole
        // plane in phase A, between two hand-overs of a window.
        if dev.cancel.is_cancelled() {
            failure = Some(Error::Cancelled);
            return Flow::Stop;
        }
        // The rows of a cut `Skew` draw before this one that were not delivered.
        if skew_cut {
            if let Err(error) = skew_owed(dev, &placement, &vis, next.get()..j) {
                failure = Some(error);
                return Flow::Stop;
            }
            next.set(j + 1);
        }
        if upright && (j < j0 || j >= j1) {
            return Flow::Continue;
        }
        // After the first row that converted a colour, the later ones go ahead.
        if colors.plain.is_some()
            && let Some(kept) = record.take()
        {
            if let Some(skew) = skew.as_mut() {
                // The blocks, or where they do not go the walks of the same rows.
                if !skew.start(dev, (&colors, &sampler), kept, (j, j1)) && ahead_ok {
                    ahead = crate::ahead::start(dev, &placement, held, (j, j1));
                }
            } else {
                let form = composed.as_ref().and_then(|_| dev.compose_entry_form());
                painted = RowColors::start(
                    dev,
                    &colors,
                    &sampler,
                    kept,
                    (order.clone().unwrap_or_default(), len),
                    form,
                    (Some((&placement, &vis)), (j, j1)),
                );
            }
        }
        let left = dev.limits.work.saturating_sub(dev.spent.work);
        // A row that paints, of a draw by raw values.
        if let Some(raw) = raw.as_mut()
            && placement.row_paints(j, &vis)
        {
            let with = (&mut colors, &mut sampler);
            let composed = composed.as_mut();
            if let Err(error) = raw.row(dev, with, (row, j), &raw_place, composed, left) {
                failure = Some(error);
                return Flow::Stop;
            }
            return Flow::Continue;
        }
        if let Some(rows) = rows.as_mut()
            && let Some(extent) = placement.row_extent(j, &vis)
            && rows.fits(dev, extent, left)
        {
            let order = order.as_deref().unwrap_or_default();
            let palette = match RowColors::take(dev, &mut sampler, painted.as_mut(), j) {
                Some(palette) => palette,
                None => Palette::build(
                    dev,
                    &mut colors,
                    &mut sampler,
                    (row, j),
                    order.iter().copied(),
                    len,
                    planes,
                ),
            };
            RowColors::met(&colors, painted.as_mut());
            if let Err(error) = rows.paint(dev, palette, &placement, order, j, extent, left) {
                failure = Some(error);
                return Flow::Stop;
            }
            return Flow::Continue;
        }
        // A `Portrait` or `Landscape` row paints over `held` (W) from its palette, each sample
        // evaluated once in the order of first paint; a `Skew` row evaluates per span.
        if let Some(order) = order.as_deref() {
            let order = if placement.row_paints(j, &vis) {
                order
            } else {
                &[]
            };
            let mut palette = match RowColors::take(dev, &mut sampler, painted.as_mut(), j) {
                Some(palette) => palette,
                None => Palette::build(
                    dev,
                    &mut colors,
                    &mut sampler,
                    (row, j),
                    order.iter().copied(),
                    len,
                    planes,
                ),
            };
            RowColors::met(&colors, painted.as_mut());
            // The row as one command where it can go so, else by span.
            let commanded = composed
                .as_mut()
                .and_then(|composed| palette.compose(dev, composed, j, left));
            let result = match commanded {
                Some(result) => result,
                None => {
                    // A row's walk from its record where it is ready.
                    let rec = ahead.as_mut().and_then(|ahead| ahead.take(j, left));
                    palette
                        .paint(dev, &placement, j, &vis, left, area, open.as_ref(), rec)
                        .and_then(|done| charge(dev, done))
                }
            };
            if let Err(error) = result {
                failure = Some(error);
                return Flow::Stop;
            }
            return Flow::Continue;
        }
        // A `Skew` row under the compositor's fill list, from a worker's block or into the open
        // one.
        if let Some(skew) = skew.as_mut() {
            let result = match skew.taken(dev, &mut sampler, (j, left)) {
                Ok(false) => {
                    // Its walk from its record where it is ready.
                    let rec = ahead.as_mut().and_then(|ahead| ahead.take(j, left));
                    skew.row(dev, (&mut colors, &mut sampler), (row, j), left, rec)
                }
                taken => taken.map(drop),
            };
            if let Err(error) = result {
                failure = Some(error);
                return Flow::Stop;
            }
            return Flow::Continue;
        }
        let mut inner: Option<Error> = None;
        // A row's walk from its record where it is ready.
        let rec = ahead.as_mut().and_then(|ahead| ahead.take(j, left));
        // The converter holds the space's record over the row, as over [`Palette::build`]'s: the
        // painting of a span takes its values and does not use the converter.
        if let Some(converter) = dev.converter.as_mut() {
            converter.image_row_begin();
        }
        let spans = crate::ahead::spans(&placement, rec, j, &vis, left, |y, x0, x1, i| {
            if inner.is_some() {
                return;
            }
            let outcome = match sampler.outcome(dev, &mut colors, row, i, j) {
                Ok((outcome, _)) => outcome,
                Err(error) => {
                    inner = Some(error);
                    return;
                }
            };
            if let Outcome::Slot(k) = outcome {
                let (values, mask) = colors.slot(k);
                if let Err(error) = span(dev, area, y, x0, x1, values, mask, None, open.as_ref()) {
                    inner = Some(error);
                }
            }
        });
        if let Some(converter) = dev.converter.as_mut() {
            converter.image_row_end();
        }
        let result = match (spans, inner) {
            (_, Some(error)) => Err(error),
            (Ok(done), None) => charge(dev, done),
            (Err(error), None) => Err(dev.raster_error(error)),
        };
        if let Err(error) = result {
            failure = Some(error);
            return Flow::Stop;
        }
        Flow::Continue
    });
    // The block still open, also after an error or a cancel.
    if let (Some(raw), Some(composed)) = (raw.as_mut(), composed.as_mut()) {
        raw.close(dev, composed);
    }
    if let Some(skew) = skew.as_mut() {
        skew.end(dev);
    }
    crate::ahead::end(dev, ahead, skew.is_some());
    crate::ahead::colors::end(dev, painted);
    // The served rows of a cut `Skew` draw after the last one delivered.
    if skew_cut
        && failure.is_none()
        && notes.is_ok()
        && !held.is_empty()
        && let Err(error) = skew_owed(dev, &placement, &held, next.get()..owed.get())
    {
        failure = Some(error);
    }
    opened.spent(dev);
    if examined.get() > 0
        && let Some(kept) = dev.kept.as_ref()
    {
        kept.scanned(examined.get());
    }
    // The record of a reading that came to its end.
    if let (Some(at), Some(log), Ok(notes), None) = (at, sampler.log.take(), &notes, &failure)
        && let Some((samples, count)) = log.packed()
    {
        let kept = KeptReading {
            samples,
            count,
            notes: notes.clone(),
            work: before.saturating_sub(work.left()) as u64,
            answer: opened.header,
        };
        dev.keep_image(at, kept);
    }
    read(dev, &sampler, notes, failure)
}

/// The end of an image reading in [`draw_opened`]: the note of the sampler, then [`finish`].
fn read(
    dev: &mut Device<'_>,
    sampler: &Sampler<'_>,
    notes: Result<ifpdf_image::Notes, ifpdf_image::Error>,
    failure: Option<Error>,
) -> Result<(), Error> {
    if sampler.differs {
        push(&mut dev.images.notes.standard, INDEX_NOTE.into());
    }
    finish(dev, notes, failure, 0)
}

/// What a reading, the pass of [`draw_opened`] over the rows of one image stream, leaves in every
/// window that its sampled area misses. A put keeps it in the prepared page
/// ([`Device::keep_image`]).
pub(crate) struct KeptReading {
    /// The samples the reading evaluates, in order, as one row of the image's own depth and
    /// components ([`SampleLog`]), and their number.
    samples: Box<[u8]>,
    count: u32,
    /// The decode's notes and its `image_work`.
    notes: ifpdf_image::Notes,
    work: u64,
    /// The profile header's answer of the reading and its read's work ([`Header`]): the served
    /// draw settles its default `/Decode` with it and reads no header.
    answer: Option<Header>,
}

impl KeptReading {
    /// The allocator's blocks of the record in an `Arc`.
    pub(crate) fn blocks(&self) -> u64 {
        use crate::kept::{arc_block, block, block_of, vec_block};
        let notes = &self.notes;
        let text = |text: &String| block(text.capacity() as u64);
        let lists = [
            &notes.warnings,
            &notes.repairs,
            &notes.not_ready,
            &notes.standard,
        ];
        let texts = (lists.iter())
            .map(|list| vec_block(list) + list.iter().map(text).sum::<u64>())
            .sum::<u64>();
        let drawn = (notes.drawn.iter())
            .map(|note| text(&note.text) + note.was.as_ref().map_or(0, text))
            .sum::<u64>();
        arc_block::<KeptReading>()
            + block_of::<u8>(self.samples.len())
            + texts
            + vec_block(&notes.drawn)
            + drawn
    }
}

/// The samples of a record at most: a smooth 16-bit image keeps none.
const SAMPLES: u32 = 4096;

/// The samples a reading evaluates in every window that its area misses, logged where it
/// evaluates them ([`Sampler::outcome`]): the first one of a plain reading, each raw value of a
/// valued one where it is first met. One packed row, which the code of a live row reads.
///
struct SampleLog {
    bits: u8,
    comps: usize,
    /// A valued reading: the values logged.
    seen: Option<Seen>,
    row: Vec<u8>,
    count: u32,
}

impl SampleLog {
    fn new(layout: &Layout, by_value: bool) -> SampleLog {
        SampleLog {
            bits: layout.bits,
            comps: usize::from(layout.components),
            seen: by_value.then(|| Seen::new(layout.bits)),
            row: Vec::new(),
            count: 0,
        }
    }

    /// Sample `i` of `row` is evaluated.
    fn sample(&mut self, decode: &Decode, row: &[u8], i: u32) {
        let new = match &mut self.seen {
            Some(seen) => seen.first(decode.sample(row, i, 0)),
            None => self.count == 0,
        };
        if !new || self.count > SAMPLES {
            return;
        }
        for c in 0..self.comps {
            let value = decode.sample(row, i, c);
            match self.bits {
                16 => self.row.extend_from_slice(&(value as u16).to_be_bytes()),
                8 => self.row.push(value as u8),
                bits => {
                    let bit = (self.count as usize * self.comps + c) * usize::from(bits) % 8;
                    if bit == 0 {
                        self.row.push(0);
                    }
                    if let Some(last) = self.row.last_mut() {
                        *last |= (value as u8) << (8 - usize::from(bits) - bit);
                    }
                }
            }
        }
        self.count += 1;
    }

    /// The packed row and the number of its samples; `None` over [`SAMPLES`].
    fn packed(self) -> Option<(Box<[u8]>, u32)> {
        (self.count <= SAMPLES).then(|| (crate::kept::boxed(self.row), self.count))
    }
}

/// The raw values met so far, one bit each: a valued space has one component of at most 16 bits.
struct Seen(Vec<u64>);

impl Seen {
    fn new(bits: u8) -> Seen {
        Seen(vec![0; (1usize << bits.clamp(1, 16)).div_ceil(64)])
    }

    /// `value` is met for the first time.
    fn first(&mut self, value: u32) -> bool {
        let (word, bit) = (value as usize / 64, 1u64 << (value % 64));
        match self.0.get_mut(word) {
            Some(w) if *w & bit != 0 => false,
            Some(w) => {
                *w |= bit;
                true
            }
            None => true,
        }
    }
}

/// The rows a cut `Skew` draw has delivered, those of `rows_meeting(held)` (`(j0, j1)`)
/// among the `rows` the data hold: `Some(None)` for none, `None` for every row.
fn skew_wanted((j0, j1): (u32, u32), rows: u32) -> Option<Option<(u32, u32)>> {
    let j1 = j1.min(rows);
    if j0 >= j1 {
        return Some(None);
    }
    (j0 > 0 || j1 < rows).then_some(Some((j0, j1 - 1)))
}

/// The work of the `Skew` rows `rows` of a cut draw that were not delivered, in row order: each
/// row's `row_spans` over `vis`, which answers without a walk and paints nothing (the rows lie
/// outside `rows_meeting(vis)`).
fn skew_owed(
    dev: &mut Device<'_>,
    placement: &Placement,
    vis: &PixelRect,
    rows: std::ops::Range<u32>,
) -> Result<(), Error> {
    for j in rows {
        let left = dev.limits.work.saturating_sub(dev.spent.work);
        match placement.row_spans(j, vis, left, |_, _, _, _| {}) {
            Ok(done) => charge(dev, done)?,
            Err(error) => return Err(dev.raster_error(error)),
        }
    }
    Ok(())
}

/// The image rows whose body in [`draw_opened`]'s loop acts over `held`: `[r0, r1]` from the first
/// to the last row whose spans over `held` paint or count work, or that the phase B rows take,
/// widened by one row on each side; `Some(None)` when no row does. `None` (all rows) for a skew
/// placement, whose every row counts work, and when the range holds every row. Only the first
/// `rows` rows are looked at: the `/Height` rows the data hold whole, the only ones delivered (a
/// forged `/Height` past the data costs no scan); `examined` grows by the rows looked at.
///
fn wanted_rows(
    placement: &Placement,
    held: PixelRect,
    rows: u32,
    examined: &Cell<u64>,
) -> Option<Option<(u32, u32)>> {
    if placement.orientation == Orientation::Skew {
        return None;
    }
    examined.set(examined.get().saturating_add(u64::from(rows)));
    let mut range: Option<(u32, u32)> = None;
    for j in 0..rows {
        let mut painted = false;
        let acts = placement.row_extent(j, &held).is_some()
            || match placement.row_spans(j, &held, u64::MAX, |_, _, _, _| painted = true) {
                Ok(done) => done > 0 || painted,
                Err(_) => true,
            };
        if acts {
            range = Some(range.map_or((j, j), |(r0, _)| (r0, j)));
        }
    }
    match range {
        Some((r0, r1)) => {
            let (r0, r1) = (r0.saturating_sub(1), r1.saturating_add(1).min(rows - 1));
            (r0 > 0 || r1 + 1 < rows).then_some(Some((r0, r1)))
        }
        None => Some(None),
    }
}

mod edges;
mod greatest;
mod raw;
mod skew;

pub(crate) use edges::Edges;
pub(crate) use greatest::paint_codes;
pub(crate) use raw::Table;
use skew::SkewComposed;

/// The draw takes the per-span path, by the test switch
/// (`crate::device::BY_SPAN`); phase A alone asks.
#[cfg(test)]
fn by_span(dev: &Device<'_>) -> bool {
    dev.by_span
}
#[cfg(not(test))]
fn by_span(_: &Device<'_>) -> bool {
    false
}

/// The colour outcome of one sample in the sample loop of [`draw_opened`].
#[derive(Clone, Copy)]
enum Outcome {
    /// Hidden by the colour key.
    Hidden,
    /// `Colors::get` gave no paint.
    Nothing,
    /// `Colors::get` gave slot k.
    Slot(usize),
}

/// The colour path of one sample in the sample loop of [`draw_opened`], one helper for the paints
/// by span and for the image rows of phase B: the colour key, the numbers with the `exact16`,
/// `eight` and Indexed steps, [`Colors::get`] and the memo by bytes.
struct Sampler<'a> {
    decode: &'a Decode,
    key: Option<&'a ifpdf_image::ColorKey>,
    steps: Steps,
    numbers: Vec<f32>,
    /// The colour outcome of the last sample that went the colour path, by its bytes: a sample
    /// with the same bytes reuses it. The colour key, the numbers and `differs` depend only on these
    /// bytes, and no other `Colors::get` runs before the reuse, so the slot is the same one.
    memo: Option<(Vec<u8>, Outcome)>,
    /// An `Indexed` index by the standard differs from gs's.
    differs: bool,
    /// The samples evaluated, for the reading's record.
    log: Option<SampleLog>,
}

/// How a [`Sampler`] reads the numbers of a sample, one answer for a draw.
#[derive(Clone, Copy, Debug)]
struct Steps {
    /// The highest index of an `Indexed` space.
    hival: Option<u8>,
    /// The numbers are the exact decoded values ([`ifpdf_image::Decode::exact`]): a 16-bit mask
    /// value, or a low-bit image on the screen input.
    exact16: bool,
    eight: bool,
    /// Each 16-bit sample v is read as the 8-bit sample round(v/257) with the identity
    /// `/Decode`.
    round16: bool,
    /// Each 16-bit sample v is read as the number (v + ½)/65535, whose transform input
    /// ⌊c·65535⌋ is v itself.
    raw16: bool,
    /// Each decoded number f is read as the 8-bit sample ⌊f·255⌋ with the identity
    /// `/Decode`.
    floors: bool,
    /// The bytes of a sample (8 or 16 bits); 0 — no memo.
    sample: usize,
}

impl Sampler<'_> {
    /// The outcome of sample `i` of `row`, the row `j` of the image, and whether the memo gave it.
    /// An error of `Colors::get` leaves the memo as it was.
    fn outcome<S: InkSource>(
        &mut self,
        source: &mut S,
        colors: &mut Colors,
        row: &[u8],
        i: u32,
        j: u32,
    ) -> Result<(Outcome, bool), S::Error> {
        let steps = self.steps;
        // A coded key depends on the place, not on the bytes: before the memo, which it leaves.
        let coded = self.key.filter(|key| key.is_coded());
        if coded.is_some_and(|key| key.hides_at(row, i, j)) {
            return Ok((Outcome::Hidden, false));
        }
        let at = (i as usize).saturating_mul(steps.sample);
        let bytes = (steps.sample > 0)
            .then(|| row.get(at..at.saturating_add(steps.sample)))
            .flatten();
        if let (Some((kept, outcome)), Some(bytes)) = (&self.memo, bytes)
            && kept.as_slice() == bytes
        {
            return Ok((*outcome, true));
        }
        if let Some(log) = self.log.as_mut() {
            log.sample(self.decode, row, i);
        }
        let outcome = if coded.is_none() && self.key.is_some_and(|k| k.hides(row, i)) {
            Outcome::Hidden
        } else {
            let decode = self.decode;
            decode.numbers(row, i, &mut self.numbers);
            if steps.round16 {
                for (c, n) in self.numbers.iter_mut().enumerate() {
                    *n = Decode::byte_number(Decode::round16(decode.sample(row, i, c)));
                }
            } else if steps.raw16 {
                for (c, n) in self.numbers.iter_mut().enumerate() {
                    *n = ((f64::from(decode.sample(row, i, c)) + 0.5) / 65535.0) as f32;
                }
            } else if steps.floors {
                for n in self.numbers.iter_mut() {
                    *n = Decode::byte_number(Decode::floor_byte(*n));
                }
            }
            if steps.exact16 {
                for (c, n) in self.numbers.iter_mut().enumerate() {
                    *n = decode.exact(row, i, c) as f32;
                }
            }
            if steps.eight {
                for n in self.numbers.iter_mut() {
                    *n = (*n * 255.0).round() / 255.0;
                }
            }
            if let (Some(hival), Some(first)) = (steps.hival, self.numbers.first_mut()) {
                let standard = indexed_index(decode.exact(row, i, 0), hival);
                self.differs |= standard != ifpdf_image::index(*first, hival);
                *first = f32::from(standard);
            }
            match colors.get(source, &self.numbers)? {
                Some(k) => Outcome::Slot(k),
                None => Outcome::Nothing,
            }
        };
        self.memo = bytes.map(|bytes| match self.memo.take() {
            Some((mut kept, _)) => {
                kept.clear();
                kept.extend_from_slice(bytes);
                (kept, outcome)
            }
            None => (bytes.to_vec(), outcome),
        });
        Ok((outcome, false))
    }
}

/// The outcome table of an image row in phase B: the sample has no palette entry (hidden by the
/// colour key, no paint from `Colors::get`, or not painted).
const NO_ENTRY: u32 = u32::MAX;

/// The palette of an image row: each sample of the row's paint order evaluated once by
/// [`Sampler::outcome`], its slot's values and mask copied (a later evaluation of the row may
/// overwrite the slot). One function for the per-span path of a `Portrait` or `Landscape`
/// placement, [`Rows`] and the row commands.
struct Palette {
    /// The entry of each sample; [`NO_ENTRY`] — no paint.
    index: Vec<u32>,
    /// `planes` values and drawn flags per entry.
    values: Vec<u16>,
    mask: Vec<bool>,
    planes: usize,
    /// `Colors::get` failed at this sample and was not called again: the entries before it are
    /// built.
    failed: Option<(u32, Error)>,
    /// What [`Palette::entries`] gives, where a worker made it.
    made: Option<(Vec<u32>, RowInks)>,
}

impl Palette {
    /// The palette of `row`, the row `j` of the image, over the samples of `order` (the order of first paint), `len` the
    /// largest of them + 1.
    ///
    /// The converter holds the space's record over the row ([`Converter::image_row_begin`]):
    /// nothing but the sampler uses it between two colours. JPX `colr` 17 asks with a space made
    /// anew per call, so there is nothing to hold.
    #[allow(clippy::too_many_arguments)]
    fn build(
        dev: &mut Device<'_>,
        colors: &mut Colors,
        sampler: &mut Sampler<'_>,
        row: (&[u8], u32),
        order: impl IntoIterator<Item = u32>,
        len: usize,
        planes: usize,
    ) -> Palette {
        if let Some(converter) = dev.converter.as_mut() {
            converter.image_row_begin();
        }
        let mut palette = Palette::empty(len, planes);
        palette.failed = palette.fill(dev, colors, sampler, row, order).err();
        if let Some(converter) = dev.converter.as_mut() {
            converter.image_row_end();
        }
        palette
    }

    /// The palette of a row of `len` samples, none evaluated.
    fn empty(len: usize, planes: usize) -> Palette {
        Palette {
            index: vec![NO_ENTRY; len],
            values: Vec::new(),
            mask: Vec::new(),
            planes,
            failed: None,
            made: None,
        }
    }

    /// The drawn flags of entry `k`.
    fn drawn(&self, k: usize) -> &[bool] {
        let planes = self.planes.max(1);
        self.mask
            .get(k * planes..(k + 1) * planes)
            .unwrap_or_default()
    }

    /// The entries of `row` with the inks of `source`; the error of [`Colors::get`] with its
    /// sample, the entries before it made.
    fn fill<S: InkSource>(
        &mut self,
        source: &mut S,
        colors: &mut Colors,
        sampler: &mut Sampler<'_>,
        (row, j): (&[u8], u32),
        order: impl IntoIterator<Item = u32>,
    ) -> Result<(), (u32, S::Error)> {
        let mut entries = 0u32;
        // The palette entry of the memo's outcome in this row (a memo hit reuses it).
        let mut memo_entry: Option<u32> = None;
        for i in order {
            match sampler.outcome(source, colors, row, i, j) {
                Ok((Outcome::Slot(k), hit)) => {
                    let entry = match memo_entry {
                        Some(entry) if hit => entry,
                        _ => {
                            let (v, m) = colors.slot(k);
                            self.values.extend_from_slice(v);
                            self.mask.extend_from_slice(m);
                            entries += 1;
                            entries - 1
                        }
                    };
                    memo_entry = Some(entry);
                    if let Some(slot) = self.index.get_mut(i as usize) {
                        *slot = entry;
                    }
                }
                Ok((_, hit)) => {
                    if !hit {
                        memo_entry = None;
                    }
                }
                Err(error) => return Err((i, error)),
            }
        }
        Ok(())
    }

    /// The values and drawn flags of sample `i`; `None` — no paint.
    fn entry(&self, i: u32) -> Option<(&[u16], &[bool])> {
        let k = *self.index.get(i as usize)?;
        if k == NO_ENTRY {
            return None;
        }
        let at = (k as usize).saturating_mul(self.planes);
        let end = at.saturating_add(self.planes);
        Some((self.values.get(at..end)?, self.mask.get(at..end)?))
    }

    /// The paints of image row `j` over `vis` by span, each from its sample's entry, as the
    /// per-span path makes them; the result is `row_spans`'s work, not charged. When the palette
    /// failed at sample s, the paints of the samples before it on the row's first device row, then
    /// the error, as the per-span path makes them; an error of a paint or of `row_spans` before s
    /// comes first, as there. With `rec` the walk is replayed from it.
    #[allow(clippy::too_many_arguments)]
    fn paint(
        &mut self,
        dev: &mut Device<'_>,
        placement: &Placement,
        j: u32,
        vis: &PixelRect,
        left: u64,
        area: &Area,
        open: Option<&MaskRaster>,
        rec: Option<&crate::ahead::Rec>,
    ) -> Result<u64, Error> {
        let stop = self.failed.as_ref().map(|&(s, _)| s);
        let mut inner: Option<Error> = None;
        let mut stopped = false;
        let spans = crate::ahead::spans(placement, rec, j, vis, left, |y, x0, x1, i| {
            if stopped || inner.is_some() {
                return;
            }
            if stop == Some(i) {
                stopped = true;
                return;
            }
            if let Some((values, mask)) = self.entry(i)
                && let Err(error) = span(dev, area, y, x0, x1, values, mask, None, open)
            {
                inner = Some(error);
            }
        });
        if let Some(error) = inner {
            return Err(error);
        }
        let failed = self.failed.take().map(|(_, error)| error);
        match (spans, failed) {
            (_, Some(error)) if stopped => Err(error),
            (Err(error), _) => Err(dev.raster_error(error)),
            (Ok(_), Some(error)) => Err(error),
            (Ok(done), None) => Ok(done),
        }
    }

    /// The objects of the entries, each given to `entry` with its values and drawn flags, and the
    /// index of the row's command: the command's entry of each painted sample, by the sample's
    /// place in the paint order `order`; [`NO_ENTRY`] where its object marks nothing. `None`
    /// where `entry` cannot keep one.
    fn entries(&self, order: &[u32], entry: &mut MakeEntry<'_>) -> Option<Vec<u32>> {
        let planes = self.planes.max(1);
        let entries = self.values.len() / planes;
        let mut kept = Vec::with_capacity(entries);
        for k in 0..entries {
            let values = self.values.get(k * planes..(k + 1) * planes)?;
            kept.push(entry(values, self.drawn(k))?.unwrap_or(NO_ENTRY));
        }
        Some(self.by_place(order, |k| kept.get(k as usize).copied().unwrap_or(NO_ENTRY)))
    }

    /// The index by the places of `order`: `entry` of the palette entry of each place's sample,
    /// [`NO_ENTRY`] where it has none.
    fn by_place(&self, order: &[u32], entry: impl Fn(u32) -> u32) -> Vec<u32> {
        let of = |&i: &u32| match self.index.get(i as usize) {
            None | Some(&NO_ENTRY) => NO_ENTRY,
            Some(&k) => entry(k),
        };
        order.iter().map(of).collect()
    }

    /// Image row `j` as one command under the compositor's fill list: its work charged, the
    /// recorder's state its marks would leave, the command. `None` — the row takes the per-span
    /// path: the palette failed, the row does not paint, its work would cross `left` (the refusal
    /// at the same paint), or under [`RowFrame::image_op`] its entries do not share one drawn
    /// set. The entries and the index are those a worker made, where it did.
    ///
    fn compose(
        &mut self,
        dev: &mut Device<'_>,
        composed: &mut Composed,
        j: u32,
        left: u64,
    ) -> Option<Result<(), Error>> {
        if self.failed.is_some() {
            return None;
        }
        let at = composed.at(j, left)?;
        let entries = self.values.len() / self.planes.max(1);
        if composed.frame.image_op && (1..entries).any(|k| self.drawn(k) != self.drawn(0)) {
            return None;
        }
        // The entries' objects into one ink buffer under the draw's templates, and the command's
        // index.
        let made = self.made.take();
        let made = made.and_then(|(index, inks)| composed.inks.adopt(inks).then_some(index));
        let index = made.or_else(|| {
            self.entries(&composed.order, &mut |values, drawn| {
                dev.compose_entry(values, drawn, &mut composed.inks)
            })
        });
        let Some(index) = index else {
            composed.inks.abandon();
            return None;
        };
        let (any, inside) = composed.marks(&at, &|k| {
            index.get(k as usize).is_some_and(|&k| k != NO_ENTRY)
        });
        if let Err(error) = charge(dev, at.work) {
            composed.inks.abandon();
            return Some(Err(error));
        }
        if !any {
            composed.inks.abandon();
            return Some(Ok(()));
        }
        let (inks, kept, fresh) = composed.inks.take();
        let bytes = (index.len() * 4).saturating_add(kept);
        let shared = composed.frame.image_op.then(|| self.drawn(0));
        let marks = RowMarks::Index(crate::kept::boxed(index));
        composed.send(dev, at, (marks, inks), (bytes, fresh), (shared, inside));
        Some(Ok(()))
    }
}

/// The first (`last` false) or the last piece [`clip_pieces`] gives on device row `y` for the spans
/// `spans` (in x order, not overlapping) whose sample `passes`, each cut to the columns `(lo, hi)`
/// (the edges of an image row's marks without walking its spans).
fn edge_piece(
    area: &Area,
    y: i32,
    spans: &[(i32, i32, u32)],
    (lo, hi): (i32, i32),
    passes: &dyn Fn(u32) -> bool,
    last: bool,
) -> Option<(i32, i32)> {
    if lo >= hi {
        return None;
    }
    let from = spans.partition_point(|&(_, x1, _)| x1 <= lo);
    let to = spans.partition_point(|&(x0, _, _)| x0 < hi).max(from);
    let within = spans.get(from..to)?;
    let piece = |&(x0, x1, i): &(i32, i32, u32)| {
        let (a, b) = (x0.max(lo), x1.min(hi));
        if a >= b || !passes(i) {
            return None;
        }
        edge_clip(area, y, a, b, last)
    };
    if last {
        within.iter().rev().find_map(piece)
    } else {
        within.iter().find_map(piece)
    }
}

/// The first (`last` false) or the last piece of [`clip_pieces`] for the run `[x0, x1)` of row `y`.
fn edge_clip(area: &Area, y: i32, x0: i32, x1: i32, last: bool) -> Option<(i32, i32)> {
    let cut = |a: i32, b: i32| {
        let (a, b) = (a.max(x0), b.min(x1));
        (a < b).then_some((a, b))
    };
    match area {
        Area::Rect(r) if y >= r.y0 && y < r.y1 => cut(r.x0, r.x1),
        Area::Rect(_) => None,
        Area::Runs(runs) | Area::Cut { runs, .. } => {
            let row = runs.row(y);
            if last {
                let end = row.partition_point(|&[a, _]| a < x1);
                row.get(..end)?
                    .iter()
                    .rev()
                    .take_while(|&&[_, b]| b > x0)
                    .find_map(|&[a, b]| cut(a, b))
            } else {
                let first = row.partition_point(|&[_, b]| b <= x0);
                row.get(first..)?
                    .iter()
                    .take_while(|&&[a, _]| a < x1)
                    .find_map(|&[a, b]| cut(a, b))
            }
        }
    }
}

/// The spans of an image row's device rows ([`row_marks`]): a `Portrait` row's plan spans, the same
/// on every device row; a `Landscape` row's one span over its columns `extent` with the sample of
/// device row `y`, `samples[y − y0]` (`None`: the row has no span).
#[derive(Clone, Copy)]
enum RowSpans<'a> {
    Shared(&'a [(i32, i32, u32)]),
    One {
        y0: i32,
        samples: &'a [Option<u32>],
        extent: (i32, i32),
    },
}

impl RowSpans<'_> {
    /// [`edge_piece`] over the spans of device row `y`; `None` where the row has none.
    fn piece(
        &self,
        area: &Area,
        y: i32,
        cols: (i32, i32),
        passes: &dyn Fn(u32) -> bool,
        last: bool,
    ) -> Option<(i32, i32)> {
        match *self {
            RowSpans::Shared(spans) => edge_piece(area, y, spans, cols, passes, last),
            RowSpans::One {
                y0,
                samples,
                extent,
            } => {
                let at = usize::try_from(i64::from(y) - i64::from(y0)).ok()?;
                let i = samples.get(at).copied().flatten()?;
                edge_piece(area, y, &[(extent.0, extent.1, i)], cols, passes, last)
            }
        }
    }

    /// The columns no piece over `cols` passes on any device row, the clip ignored: the start of
    /// the first span whose sample passes, cut to `cols`, and the end of the last one; a
    /// `Landscape` row's: its extent cut to `cols`, whatever the row's sample.
    fn bounds(&self, (lo, hi): (i32, i32), passes: &dyn Fn(u32) -> bool) -> Option<(i32, i32)> {
        match *self {
            RowSpans::Shared(spans) => {
                let from = spans.partition_point(|&(_, x1, _)| x1 <= lo);
                let to = spans.partition_point(|&(x0, _, _)| x0 < hi).max(from);
                let within = spans.get(from..to)?;
                let cut = |&(x0, x1, i): &(i32, i32, u32)| {
                    let (a, b) = (x0.max(lo), x1.min(hi));
                    (a < b && passes(i)).then_some((a, b))
                };
                Some((
                    within.iter().find_map(cut)?.0,
                    within.iter().rev().find_map(cut)?.1,
                ))
            }
            RowSpans::One { extent, .. } => Some((extent.0.max(lo), extent.1.min(hi))),
        }
    }
}

/// The marks of an image row command over its device rows `rows`: whether a piece of
/// [`edge_piece`] marks on a row `window` keeps, and the frame of the pieces inside the top
/// level's frame `top`. `window` (the object window's [`ObjectWindow::of`]) keeps one interval of
/// rows with the same columns `(lo, hi)` on each, so the columns inside `top` are one interval C.
/// The frame's first and last rows are searched from the ends of the kept rows inside `top`; its
/// least start from its first row down and its greatest end from its last row up, each until it
/// reaches a bound no piece passes ([`RowSpans::bounds`]). The values of a walk of every row
/// (`marks_equal_the_row_walk`).
fn row_marks(
    area: &Area,
    rows: (i32, i32),
    top: PixelRect,
    window: &dyn Fn(i32) -> Option<(i32, i32)>,
    spans: RowSpans<'_>,
    passes: &dyn Fn(u32) -> bool,
) -> (bool, Option<PixelRect>) {
    let Some(k0) = (rows.0..rows.1).find(|&y| window(y).is_some()) else {
        return (false, None);
    };
    let k1 = (k0..rows.1)
        .rev()
        .find(|&y| window(y).is_some())
        .unwrap_or(k0)
        + 1;
    let Some((lo, hi)) = window(k0) else {
        return (false, None);
    };
    let cols = (lo.max(top.x0), hi.min(top.x1));
    let (r0, r1) = (k0.max(top.y0), k1.min(top.y1));
    let first = |y: i32| spans.piece(area, y, cols, passes, false);
    let last = |y: i32| spans.piece(area, y, cols, passes, true);
    let inside = (r0..r1)
        .find_map(|y| first(y).map(|(a, _)| (y, a)))
        .and_then(|(y0, a)| {
            let (y_end, b) = (y0..r1).rev().find_map(|y| last(y).map(|(_, b)| (y, b)))?;
            let (floor, ceil) = spans.bounds(cols, passes).unwrap_or((i32::MIN, i32::MAX));
            let mut x0 = a;
            let mut y = y0;
            while x0 > floor && y < y_end {
                y += 1;
                if let Some((a, _)) = first(y) {
                    x0 = x0.min(a);
                }
            }
            let mut x1 = b;
            let mut y = y_end;
            while x1 < ceil && y > y0 {
                y -= 1;
                if let Some((_, b)) = last(y) {
                    x1 = x1.max(b);
                }
            }
            Some(PixelRect {
                x0,
                y0,
                x1,
                y1: y_end + 1,
            })
        });
    let any = inside.is_some()
        || (k0..k1).any(|y| spans.piece(area, y, (lo, hi), passes, false).is_some());
    (any, inside)
}

/// C2's state of a draw: the draw shared by its commands, the plan of its device rows, the
/// compositor's frame and its commands' entries.
struct Composed {
    draw: Arc<ImageDraw>,
    plan: ComposedPlan,
    /// The sample of each place: the paint order of a row ([`Placement::row_samples`]).
    order: Vec<u32>,
    frame: RowFrame,
    inks: EntryBuilder,
    /// A command of the draw is in the list (the clip runs are counted with the first one).
    sent: bool,
}

/// The places of a device row ([`Edges`]): a `Portrait` placement's are the same on every device
/// row of an image row; a `Landscape` one's are one span over the image row's columns with the
/// place of the device row.
enum ComposedPlan {
    Portrait(Vec<(i32, i32, u32)>),
    Landscape { y0: i32, places: Vec<Option<u32>> },
}

/// Where an image row's command marks: its device rows, the work [`Placement::row_spans`] charges
/// for it, the device columns of a `Landscape` one.
struct RowAt {
    rows: (i32, i32),
    work: u64,
    cols: (i32, i32),
}

impl Composed {
    /// `None` for a `Skew` placement or an empty `vis`; `order` — the paint order of a row over
    /// `vis` ([`Placement::row_samples`]).
    fn new(
        placement: &Placement,
        vis: PixelRect,
        area: &Arc<Area>,
        frame: RowFrame,
        order: &[u32],
    ) -> Option<Composed> {
        let edges = Edges::new(placement, &vis)?;
        debug_assert_eq!(edges.places(), order.len(), "a place a painted sample");
        let mut spans = Vec::new();
        let _ = edges.pieces::<()>((i32::MIN, i32::MAX), |a, b, k| {
            spans.push((a, b, k as u32));
            Ok(())
        });
        let plan = match placement.orientation {
            Orientation::Portrait => ComposedPlan::Portrait(spans),
            _ => ComposedPlan::Landscape {
                y0: edges.extent().0,
                places: (spans.iter())
                    .flat_map(|&(a, b, k)| (a..b).map(move |_| Some(k)))
                    .collect(),
            },
        };
        Some(Composed {
            draw: Arc::new(ImageDraw {
                placement: placement.clone(),
                vis,
                area: Arc::clone(area),
                window: frame.window,
                edges,
            }),
            plan,
            order: order.to_vec(),
            frame,
            inks: EntryBuilder::default(),
            sent: false,
        })
    }

    /// Image row `j`; `None`: it does not paint, or its work would cross `left`.
    fn at(&self, j: u32, left: u64) -> Option<RowAt> {
        let draw = &self.draw;
        let at = match &self.plan {
            ComposedPlan::Portrait(spans) => {
                let rows = draw.placement.portrait_rows(j, &draw.vis)?;
                let count = u64::from(rows.1.abs_diff(rows.0));
                RowAt {
                    rows,
                    work: (spans.len() as u64).saturating_mul(count),
                    cols: (0, 0),
                }
            }
            ComposedPlan::Landscape { places, .. } => RowAt {
                rows: draw.edges.extent(),
                work: places.len() as u64,
                cols: draw.placement.row_extent(j, &draw.vis)?,
            },
        };
        (at.work > 0 && at.work <= left).then_some(at)
    }

    /// The pieces that mark, of the places `passes` keeps, by device row: whether any does, and the
    /// frame of those inside the top level's frame (the 16-bit `bbox`, the base level's first
    /// event).
    fn marks(&self, at: &RowAt, passes: &dyn Fn(u32) -> bool) -> (bool, Option<PixelRect>) {
        let spans = match &self.plan {
            ComposedPlan::Portrait(spans) => RowSpans::Shared(spans),
            ComposedPlan::Landscape { y0, places } => RowSpans::One {
                y0: *y0,
                samples: places,
                extent: at.cols,
            },
        };
        let window = |y| self.draw.window.of(y);
        row_marks(
            &self.draw.area,
            at.rows,
            self.frame.top,
            &window,
            spans,
            passes,
        )
    }

    /// The command of a row that marks: `bytes` and `blocks` are those of its marks and inks, to
    /// which the draw's own come with its first command; `shared` and `inside` as
    /// [`Device::compose_image_row`] takes them.
    fn send(
        &mut self,
        dev: &mut Device<'_>,
        at: RowAt,
        (marks, inks): (RowMarks, EntryInks),
        (bytes, blocks): (usize, u64),
        (shared, inside): (Option<&[bool]>, Option<PixelRect>),
    ) {
        let draw = Arc::clone(&self.draw);
        // The draw's own data (the clip runs, the edges) counted with its first command, its clip
        // area's blocks apart.
        let (first, own) = match self.sent {
            true => (0, 0),
            false => {
                let runs = match &*draw.area {
                    Area::Runs(runs) | Area::Cut { runs, .. } => runs.memory() as usize,
                    Area::Rect(_) => 0,
                };
                (
                    runs + draw.edges.bytes(),
                    crate::kept::arc_block::<ImageDraw>() + draw.edges.block(),
                )
            }
        };
        let bytes = std::mem::size_of::<ImageRow>()
            .saturating_add(bytes)
            .saturating_add(first);
        let row = ImageRow {
            draw,
            rows: at.rows,
            cols: at.cols,
            marks,
            inks,
        };
        dev.compose_image_row(row, inside, shared, bytes, blocks + own, !self.sent);
        self.sent = true;
    }
}

/// The draw of the image row commands (one per draw).
pub(crate) struct ImageDraw {
    placement: Placement,
    /// The area the rows paint (the held area).
    vis: PixelRect,
    area: Arc<Area>,
    window: ObjectWindow,
    /// The plan of an upright draw's row; none of a `Skew` one.
    edges: Edges,
}

/// An image row under the compositor's fill list: phase A evaluated its samples, charged its work
/// and made the recorder's state; a band expands it into the per-span path's marks on its rows
/// ([`image_row_marks`]).
///
/// [`BlendCmd`]: crate::device::compose::BlendCmd
/// The allocator's blocks of a draw's clip area, its `Arc` included.
pub(crate) fn area_blocks(area: &Area) -> u64 {
    crate::kept::arc_block::<Area>()
        + match area {
            Area::Runs(runs) | Area::Cut { runs, .. } => crate::list::runs_blocks(runs),
            Area::Rect(_) => 0,
        }
}

impl ImageRow {
    /// The clip area of the row's draw.
    pub(crate) fn area(&self) -> &Arc<Area> {
        &self.draw.area
    }

    /// The allocator's blocks the row owns, its box included.
    pub(crate) fn blocks(&self) -> u64 {
        crate::kept::block(std::mem::size_of::<ImageRow>() as u64)
            + match &self.marks {
                RowMarks::Index(index) => crate::kept::block_of::<u32>(index.len()),
                // The table is counted by the row that made it.
                RowMarks::Values(bytes, _) => crate::kept::block_of::<u8>(bytes.len()),
                RowMarks::Block(bytes, cols, _) => {
                    crate::kept::block_of::<u8>(bytes.len())
                        + crate::kept::block_of::<(i32, i32)>(cols.len())
                }
                RowMarks::Paints(paints) => crate::kept::block_of::<SkewPaint>(paints.len()),
            }
            + self.inks.blocks()
    }
}

pub(crate) struct ImageRow {
    draw: Arc<ImageDraw>,
    /// Its own device rows, [start, end) (the routing to the bands).
    rows: (i32, i32),
    /// The device columns of a `Landscape` row.
    cols: (i32, i32),
    marks: RowMarks,
    /// The objects of the entries.
    inks: EntryInks,
}

/// What an [`ImageRow`] marks.
enum RowMarks {
    /// A `Portrait` or `Landscape` row: the entry of each place ([`Edges`]); [`NO_ENTRY`] — no
    /// paint, or its object marks nothing.
    Index(Box<[u32]>),
    /// A `Portrait` row of a draw by raw values: the value of each place and the table of the
    /// draw's values, whose entries it takes ([`ImageRow::inks`] is empty).
    Values(Box<[u8]>, Arc<Table<EntryInks>>),
    /// Rows of a turned draw by raw values: the values of the places of each, one row after
    /// another in either order of the columns, and the device columns of each.
    Block(Box<[u8]>, Box<[(i32, i32)]>, Arc<Table<EntryInks>>),
    /// A block of `Skew` rows: the paints of [`Placement::row_spans`] of each row, one row after
    /// another, whose object marks, each with its entry.
    ///
    Paints(Box<[SkewPaint]>),
}

/// A paint of a `Skew` image row: device row `y`, columns `[x0, x1)` and `k`, the sample in phase
/// A's buffer, then its colour, then its command's entry. 16 bytes (D4).
#[derive(Clone, Copy)]
pub(crate) struct SkewPaint {
    y: i32,
    x0: i32,
    x1: i32,
    k: u32,
}

impl ImageRow {
    /// The device rows, [start, end).
    pub(crate) fn rows(&self) -> (i64, i64) {
        (i64::from(self.rows.0), i64::from(self.rows.1))
    }
}

/// Phase B of an image row command: `mark(y, x, src)` for each piece the per-span path marks on
/// the device rows `[r0, r1)`, in its order (by device row, then x): the places of the draw
/// ([`Edges`]), their clip pieces, cut to the object's window. The first error stops.
///
/// The pieces of a `Portrait` row that touch and differ in their ink alone are one mark
/// ([`Joined`], which holds the open run's ink in `ink`), where the row's ink has the `channels` of
/// the top buffer; otherwise each is a mark. The plates and the work are the same either way.
pub(crate) fn image_row_marks(
    row: &ImageRow,
    (r0, r1): (u32, u32),
    (channels, ink): (usize, &mut JoinedInk),
    mut mark: impl FnMut(u32, (u32, u32), &Source<'_>) -> Result<(), Error>,
) -> Result<(), Error> {
    let draw = &row.draw;
    match &row.marks {
        RowMarks::Index(index) => {
            let entry = |k| (k != NO_ENTRY).then_some(k);
            row_pieces(
                row,
                (r0, r1),
                index,
                entry,
                &row.inks,
                (channels, ink),
                mark,
            )
        }
        RowMarks::Values(bytes, table) => {
            let (entry, inks) = (|v| table.entry(v), &table.entries);
            row_pieces(row, (r0, r1), bytes, entry, inks, (channels, ink), mark)
        }
        RowMarks::Block(bytes, cols, table) => {
            block_pieces(row, (r0, r1), (bytes, cols, table), (channels, ink), mark)
        }
        // The paints of `Skew` rows on the band's rows, in their order, each cut to the object's
        // window and through the clip pieces.
        RowMarks::Paints(paints) => {
            let rows = i64::from(r0)..i64::from(r1);
            for p in paints.iter().filter(|p| rows.contains(&i64::from(p.y))) {
                let Some(src) = row.inks.source(p.k) else {
                    continue;
                };
                let Some((lo, hi)) = draw.window.of(p.y) else {
                    continue;
                };
                let (a, b) = (p.x0.max(lo), p.x1.min(hi));
                if a >= b {
                    continue;
                }
                clip_pieces(&draw.area, p.y, a, b, |a, b| {
                    mark(p.y as u32, (a as u32, b as u32), &src)
                })?;
            }
            Ok(())
        }
    }
}

/// The pieces of a block of turned rows for [`image_row_marks`]: by device row, within it by
/// ascending column, so that the pieces of the image rows touch and [`Joined`] has them.
fn block_pieces(
    row: &ImageRow,
    (r0, r1): (u32, u32),
    (bytes, cols, table): (&[u8], &[(i32, i32)], &Table<EntryInks>),
    (channels, ink): (usize, &mut JoinedInk),
    mut mark: impl FnMut(u32, (u32, u32), &Source<'_>) -> Result<(), Error>,
) -> Result<(), Error> {
    let draw = &row.draw;
    let rows = (
        row.rows.0.max(i32::try_from(r0).unwrap_or(i32::MAX)),
        row.rows.1.min(i32::try_from(r1).unwrap_or(i32::MAX)),
    );
    let places = draw.edges.places();
    let back = cols.first() > cols.last();
    let mut joined = Joined::new(&table.entries, channels, ink);
    // The runs of equal values at a place, across the image rows.
    let mut runs: Vec<(i32, i32, u8)> = Vec::with_capacity(cols.len());
    draw.edges.pieces::<Error>(rows, |y0, y1, k| {
        runs.clear();
        for n in 0..cols.len() {
            let n = if back { cols.len() - 1 - n } else { n };
            let (Some(&v), Some(&(a, b))) = (bytes.get(n * places + k), cols.get(n)) else {
                continue;
            };
            match runs.last_mut() {
                Some((_, end, last)) if *last == v && *end == a => *end = b,
                _ => runs.push((a, b, v)),
            }
        }
        for y in y0..y1 {
            let Some((lo, hi)) = draw.window.of(y) else {
                continue;
            };
            for &(a, b, v) in &runs {
                let (a, b) = (a.max(lo), b.min(hi));
                if a < b
                    && let Some(k) = table.entry(v)
                {
                    clip_pieces(&draw.area, y, a, b, |p, q| {
                        joined.piece(y as u32, (p as u32, q as u32), k, &mut mark)
                    })?;
                }
            }
        }
        Ok(())
    })?;
    joined.end(&mut mark)
}

/// The pieces of an upright row command for [`image_row_marks`]: `samples` — what each place holds,
/// `entry` — its entry of `inks`, where it marks.
fn row_pieces<T: Copy + PartialEq>(
    row: &ImageRow,
    (r0, r1): (u32, u32),
    samples: &[T],
    entry: impl Fn(T) -> Option<u32>,
    inks: &EntryInks,
    (channels, ink): (usize, &mut JoinedInk),
    mut mark: impl FnMut(u32, (u32, u32), &Source<'_>) -> Result<(), Error>,
) -> Result<(), Error> {
    let draw = &row.draw;
    let rows = (
        row.rows.0.max(i32::try_from(r0).unwrap_or(i32::MAX)),
        row.rows.1.min(i32::try_from(r1).unwrap_or(i32::MAX)),
    );
    let mut joined = Joined::new(inks, channels, ink);
    let mut piece = |y: i32, a: i32, b: i32, v: T| match entry(v) {
        None => Ok(()),
        Some(k) => clip_pieces(&draw.area, y, a, b, |p, q| {
            joined.piece(y as u32, (p as u32, q as u32), k, &mut mark)
        }),
    };
    if draw.placement.orientation == Orientation::Portrait {
        for y in rows.0..rows.1 {
            if let Some(cut) = draw.window.of(y) {
                draw.edges.runs(cut, samples, |a, b, v| piece(y, a, b, v))?;
            }
        }
    } else {
        draw.edges.runs::<T, Error>(rows, samples, |y0, y1, v| {
            for y in y0..y1 {
                let Some((lo, hi)) = draw.window.of(y) else {
                    continue;
                };
                let (a, b) = (row.cols.0.max(lo), row.cols.1.min(hi));
                if a < b {
                    piece(y, a, b, v)?;
                }
            }
            Ok(())
        })?;
    }
    joined.end(&mut mark)
}

/// The image rows of a draw painted in phase B: phase A evaluates the samples of an image row once
/// and charges the row's work and exact pixels; the spans, their clip pieces and the writes go to
/// the bands as one [`SourceRow`] command. A row that would cross the `work` or `pixels` limit
/// takes the per-span path, which refuses at the same paint.
struct Rows {
    draw: Arc<RowDraw>,
    /// The visible pixels of the image.
    vis: PixelRect,
    /// The paints of an image row: the device rows of the plan.
    work: u64,
    /// The number of full clip rows of each place ([`Edges`]).
    full: Vec<u64>,
    /// The partial clip rows (not full, with at least one piece): the place and the device row, whose
    /// pieces are read from the clip.
    partial: Vec<(usize, i32)>,
    /// A command of the draw is in the list (the clip runs are counted with the first one).
    sent: bool,
}

impl Rows {
    /// The plan of a draw: `None` unless the placement is `Landscape` and `vis` is not empty. A
    /// device row of the plan is full when its clip pieces within the columns of `vis` are one piece
    /// equal to them (the columns of every image row lie within them).
    fn new(placement: &Placement, vis: PixelRect, area: &Arc<Area>, planes: usize) -> Option<Rows> {
        if placement.orientation != Orientation::Landscape {
            return None;
        }
        let edges = Edges::new(placement, &vis)?;
        let (mut full, mut partial) = (vec![0; edges.places()], Vec::new());
        let _ = edges.pieces::<Error>((i32::MIN, i32::MAX), |y0, y1, place| {
            for y in y0..y1 {
                // The first piece tells: where it is the whole row, there is no other.
                let mut first = None;
                let _ = clip_pieces(area, y, vis.x0, vis.x1, |a, b| {
                    first = Some((a, b));
                    Err(Error::Cancelled)
                });
                if first == Some((vis.x0, vis.x1)) {
                    if let Some(full) = full.get_mut(place) {
                        *full += 1;
                    }
                } else if first.is_some() {
                    partial.push((place, y));
                }
            }
            Ok(())
        });
        let (y0, y1) = edges.extent();
        Some(Rows {
            draw: Arc::new(RowDraw {
                edges,
                area: Arc::clone(area),
                planes,
            }),
            vis,
            work: u64::from(y1.abs_diff(y0)),
            full,
            partial,
            sent: false,
        })
    }

    /// Whether an image row with the columns `extent` goes to the bands; else it takes the per-span
    /// path (its work is above `left`, or its paints times its columns would cross the `pixels`
    /// limit).
    fn fits(&self, dev: &Device<'_>, (e0, e1): (i32, i32), left: u64) -> bool {
        let width = u64::from(e1.abs_diff(e0));
        let coarse = self.work.saturating_mul(width);
        self.work <= left && dev.spent.pixels.saturating_add(coarse) <= dev.limits.pixels
    }

    /// Image row `j` with the columns `extent` and its palette over the paint order `order`: its
    /// work, pixels and command.
    #[allow(clippy::too_many_arguments)]
    fn paint(
        &mut self,
        dev: &mut Device<'_>,
        mut palette: Palette,
        placement: &Placement,
        order: &[u32],
        j: u32,
        extent: (i32, i32),
        left: u64,
    ) -> Result<(), Error> {
        if palette.failed.is_some() {
            // `Colors::get` failed at sample s and is not called again: the paints of the samples
            // before s are made as the per-span path makes them, then the row stops with the error,
            // its work not charged.
            let draw = Arc::clone(&self.draw);
            return palette
                .paint(dev, placement, j, &self.vis, left, &draw.area, None, None)
                .map(|_| ());
        }
        let index = palette.by_place(order, |k| k);
        let exact = self.exact(extent, |place| {
            index.get(place).is_some_and(|&k| k != NO_ENTRY)
        });
        let Palette { values, mask, .. } = palette;
        let bytes = index.len() * 4 + values.len() * 2 + mask.len();
        let row = SourceRow {
            draw: Arc::clone(&self.draw),
            cols: extent,
            index: crate::kept::boxed(index),
            values: crate::kept::boxed(values),
            mask: crate::kept::boxed(mask),
        };
        self.send(dev, exact, row, bytes)
    }

    /// The pixels an image row with the columns `(e0, e1)` paints over the places `painted` keeps.
    fn exact(&self, (e0, e1): (i32, i32), painted: impl Fn(usize) -> bool) -> u64 {
        let width = u64::from(e1.abs_diff(e0));
        let mut exact = 0u64;
        for (place, &full) in self.full.iter().enumerate() {
            if painted(place) {
                exact = exact.saturating_add(width.saturating_mul(full));
            }
        }
        for &(place, y) in &self.partial {
            if !painted(place) {
                continue;
            }
            let _ = clip_pieces(&self.draw.area, y, e0, e1, |a, b| {
                limits::looked();
                exact = exact.saturating_add(u64::from(b.abs_diff(a)));
                Ok(())
            });
        }
        exact
    }

    /// The row's `exact` pixels and work charged, and its command of `bytes` bytes, the draw's own
    /// with the first one; a row without a pixel has none.
    fn send(
        &mut self,
        dev: &mut Device<'_>,
        exact: u64,
        row: SourceRow,
        bytes: usize,
    ) -> Result<(), Error> {
        if exact > 0 {
            pixels(dev, exact)?;
        }
        charge(dev, self.work)?;
        if exact == 0 {
            return Ok(());
        }
        let crate::list::Target::List(sink) = &mut dev.target else {
            return Ok(());
        };
        let mut own = 0;
        if !self.sent {
            own = self.draw.edges.bytes()
                + match &*self.draw.area {
                    Area::Rect(_) => 0,
                    Area::Runs(runs) | Area::Cut { runs, .. } => runs.memory() as usize,
                };
            // The draw's own blocks with its first command.
            let edges = self.draw.edges.block();
            sink.charge(0, crate::kept::arc_block::<RowDraw>() + edges);
            sink.charge_area(&self.draw.area);
        }
        sink.push(Cmd::SourceRow(Box::new(row)), bytes.saturating_add(own));
        self.sent = true;
        Ok(())
    }
}

/// Phase B of an image row: the paints of its places ([`Edges`]) on the rows of `band`, each with
/// its palette entry, through the clip pieces and the columns of [`write`] — the [`Band::span`]
/// calls of the per-span commands it replaces, in their order. The first error stops.
pub(crate) fn paint_rows(band: &mut Band, row: &SourceRow) -> Result<(), Error> {
    let draw = &row.draw;
    let rows = band.rows();
    let rows = (
        i32::try_from(rows.start).unwrap_or(i32::MAX),
        i32::try_from(rows.end).unwrap_or(i32::MAX),
    );
    let planes = draw.planes;
    let (x0, x1) = row.cols;
    draw.edges.pieces(rows, |y0, y1, place| {
        let Some(k) = row.index.get(place).copied().filter(|&k| k != NO_ENTRY) else {
            return Ok(());
        };
        let at = (k as usize).saturating_mul(planes);
        let end = at.saturating_add(planes);
        let (Some(values), Some(mask)) = (row.values.get(at..end), row.mask.get(at..end)) else {
            return Ok(());
        };
        for y in y0..y1 {
            clip_pieces(&draw.area, y, x0, x1, |a, b| match columns(y, a, b) {
                Some((a, b)) => band.span(y, a, b, values, mask, (None, false)),
                None => Ok(()),
            })?;
        }
        Ok(())
    })
}

/// The result of the image rows: a pass error — a page refusal; the kinds — into the page count.
fn finish(
    dev: &mut Device<'_>,
    notes: Result<ifpdf_image::Notes, ifpdf_image::Error>,
    failure: Option<Error>,
    memory: u64,
) -> Result<(), Error> {
    let now = dev
        .memory_now()
        .saturating_add(dev.images.held)
        .saturating_add(memory);
    dev.spent.memory = dev.spent.memory.max(now);
    if let Some(error) = failure {
        return Err(error);
    }
    match notes {
        Ok(notes) => {
            dev.images.add(notes);
            Ok(())
        }
        Err(error) => refused(dev, error),
    }
}

/// The sampling or filter work — into the page count.
pub(crate) fn charge(dev: &mut Device<'_>, work: u64) -> Result<(), Error> {
    dev.spent.work = dev.spent.work.saturating_add(work);
    if dev.spent.work > dev.limits.work {
        return Err(Error::Limit {
            what: "work",
            need: dev.spent.work,
            limit: dev.limits.work,
        });
    }
    Ok(())
}

/// The image memory `need` beyond the occupied (`memory_now`, `held` and the not yet taken `extra`)
/// — before the allocation against `limits.memory`, into `Spent::memory`; then — into `held`.
fn hold(dev: &mut Device<'_>, extra: u64, need: u64) -> Result<(), Error> {
    let total = dev
        .memory_now()
        .saturating_add(dev.images.held)
        .saturating_add(extra)
        .saturating_add(need);
    if total > dev.limits.memory {
        // Into the estimate — the occupied until the refusal (without `need`).
        dev.spent.memory = dev.spent.memory.max(total.saturating_sub(need));
        return Err(Error::Limit {
            what: "memory",
            need: total,
            limit: dev.limits.memory,
        });
    }
    dev.images.held = dev.images.held.saturating_add(need);
    dev.spent.memory = dev.spent.memory.max(total);
    Ok(())
}

/// Give back `n` bytes from `held`.
fn release(dev: &mut Device<'_>, n: u64) {
    dev.images.held = dev.images.held.saturating_sub(n);
}

/// The codec output (DCT, JPX, JBIG2, CCITT) — the whole image before the rows: row_bytes · H and
/// the codec memory by the headers (`Layout::codec_memory`).
fn codec_output(layout: &Layout) -> u64 {
    match layout.codec {
        ifpdf_image::Codec::None => 0,
        _ => (layout.row_bytes as u64)
            .saturating_mul(u64::from(layout.height))
            .saturating_add(layout.codec_memory),
    }
}

/// An input row of a filter — only the samples of [`Filter::columns`], by components one after
/// another: memory before the allocation, beyond `extra` (the colour cache, the filter).
fn filter_row(
    dev: &mut Device<'_>,
    filter: &Filter,
    comps: usize,
    extra: u64,
) -> Result<Vec<u16>, Error> {
    let len = filter.columns().len().saturating_mul(comps);
    hold(dev, extra, (len as u64).saturating_mul(2))?;
    Ok(vec![0u16; len])
}

/// Which of two samples of an image row takes a pixel whose centre lies on the edge between them
/// (the table is at [`Branch`]). A colour key in the dictionary keeps the rule of the plates on
/// every device, also beside an own `/SMask` that puts it out of effect; the own `/SMask` has no
/// key of its own. The greatest tint paints by the pixels an image meets, not by centres (D2).
///
fn branch(
    dev: &Device<'_>,
    layout: &Layout,
    space: &ColorSpace,
    image: &Image,
    part: Part,
) -> Branch {
    let composite = composite(dev, part)
        && (part == Part::Smask || !image.masks.color_key)
        && dev.image_filter != ImageFilter::Greatest;
    match layout.branch {
        ifpdf_image::Branch::Mono => Branch::Mono,
        ifpdf_image::Branch::Color if composite && !matches!(space, ColorSpace::DeviceN { .. }) => {
            Branch::Composite
        }
        ifpdf_image::Branch::Color => Branch::Color,
        ifpdf_image::Branch::Frac if composite => Branch::Color,
        ifpdf_image::Branch::Frac => Branch::Frac,
    }
}

/// Whether an image with `/Interpolate` is converted to the 8-bit levels of the space it is painted
/// into before the filter, and not after it: ISO 32000-2 8.9.5.3 names no order, and gs does so in
/// the class of [`composite`] where the filter gives more rows than the image has, up to 8 bits,
/// but for Separation and DeviceN. Not measured: a mask under a 16-bit compositor. A space that is
/// the one painted into takes the way of the filter alone, which gives it the same, but for a
/// `/Decode` that may cut.
fn converts_first(
    dev: &Device<'_>,
    layout: &Layout,
    space: &ColorSpace,
    decode: &Decode,
    interp: &Interpolation,
    part: Part,
) -> bool {
    let base = match space {
        ColorSpace::Indexed { base, .. } => base,
        _ => space,
    };
    let mask = (dev.converter.as_ref())
        .is_some_and(|c| matches!(c.target(), ifpdf_color::Target::MaskGray));
    let same = match mask {
        true => matches!(space, ColorSpace::DeviceGray),
        false => dev.samples.own && own_space(dev, space),
    };
    composite(dev, part)
        && layout.bits <= 8
        && interp.hout > layout.height
        && family(base) != Family::Spot
        && !(mask && compose_sixteen(dev))
        && !(same && decode.kind() != ifpdf_image::DecodeKind::Arbitrary)
}

/// Whether gs draws the image by the rules of its composite devices: on such a device; on the
/// plates too as an own `/SMask` and painted directly in the content of a luminosity mask: not in a
/// group inside it, nor with an `/SMask` of its own, nor under a soft mask of the state; a `/Mask`
/// stream changes nothing. The opacity in the data of a JPX image is not measured and keeps the
/// rules of the plates.
fn composite(dev: &Device<'_>, part: Part) -> bool {
    match part {
        Part::Colour => {
            let images = &dev.images;
            dev.samples.composite || (dev.compose_in_mask() && !images.masked && !images.in_group())
        }
        Part::Smask => true,
        Part::Opacity => false,
    }
}

/// The image space: the dictionary overrides; JPX without `/ColorSpace` — by `colr` (R11, M4): 12 —
/// DeviceCMYK, 16 — DeviceRGB under the recipe `sRGB.icc` (in gs equal to DeviceRGB with it, M4),
/// 14 — a `/Lab` space of D50 in the range of the box, 21 — ROMM RGB of a profile the engine holds,
/// 17 and elsewhere — its JPX space by ISO 32000-2 §7.4.9, an ICCBased of a profile the engine
/// holds ([`held_space`]): sRGB, the gray of the sRGB curve, the file's `colr` profile (method 2);
/// without a supported `colr` box (§7.4.9) DeviceGray, DeviceRGB or DeviceCMYK by the channel
/// count, each replaced by the `/Default*` of the stream (§8.6.5.6). Not ready — kind R7+ and
/// `None`.
fn image_space(dev: &mut Device<'_>, image: &Image, layout: &Layout) -> Option<Arc<ColorSpace>> {
    use ifpdf_image::JpxColor;
    let space = match (&image.space, &layout.jpx) {
        (Some(space), _) => return Some(space.clone()),
        // `colr` 12 — DeviceCMYK: `/DefaultCMYK` of the stream replaces it.
        //
        (None, Some(JpxColor::Cmyk)) => match &image.default_cmyk {
            Some(space) => {
                // A mask has no plates.
                let in_mask = dev.compose_in_mask();
                let images = &mut dev.images;
                if !in_mask && !images.default_cmyk.iter().any(|s| Arc::ptr_eq(s, space)) {
                    images.default_cmyk.push(space.clone());
                }
                return Some(space.clone());
            }
            None => ColorSpace::DeviceCMYK,
        },
        // DeviceRGB: `/DefaultRGB` of the stream replaces it, `colr` 16 — does not (gs measurement
        // Sh0.6).
        (None, Some(JpxColor::Rgb)) => match &image.default_rgb {
            Some(space) => return Some(space.clone()),
            None => ColorSpace::DeviceRGB,
        },
        // DeviceGray of ISO 32000-2 §7.4.9: `/DefaultGray` of the stream replaces it (§8.6.5.6),
        // as for DeviceCMYK; not for `colr` 17 below.
        (None, Some(JpxColor::Gray)) => match &image.gray_default_space {
            Some(space) => {
                let in_mask = dev.compose_in_mask();
                let images = &mut dev.images;
                if !in_mask
                    && !images
                        .gray_default_spaces
                        .iter()
                        .any(|s| Arc::ptr_eq(s, space))
                {
                    images.gray_default_spaces.push(space.clone());
                }
                return Some(space.clone());
            }
            None => ColorSpace::DeviceGray,
        },
        // `colr` 18 is sYCC, not DeviceRGB: `/DefaultRGB` does not replace it (§8.6.5.6), gs
        // does; then the `colr` 16 path.
        (None, Some(JpxColor::SYcc)) if image.default_rgb.is_some() => {
            push(&mut dev.images.notes.standard, JPX_SYCC_DEFAULT.into());
            return image_space_srgb(dev);
        }
        (None, Some(JpxColor::SRgb | JpxColor::SYcc)) => return image_space_srgb(dev),
        // gs departs from the 7.4.9 space (`m4_jpx` `c17w`, `m4_jpx2` `c17`).
        (None, Some(JpxColor::SGray)) => {
            push(&mut dev.images.notes.standard, JPX_GRAY_SPACE.into());
            return Some(held_space(dev, ifpdf_color::builtin_gray_profile(), 1));
        }
        // `colr` 14 under D50: its numbers are the /Lab ones of this /Range.
        (None, Some(JpxColor::Lab(range))) => {
            let white = [0.9642, 1.0, 0.8249];
            let range = range.get().map(f64::from);
            let entries = [(&b"WhitePoint"[..], &white[..]), (b"Range", &range[..])];
            ColorSpace::Lab(Src::Inline(numbers_dict(&entries)))
        }
        // `colr` 21: gs draws ROMM RGB too.
        (None, Some(JpxColor::RommRgb)) => {
            let profile = ifpdf_color::builtin_romm_rgb_profile();
            return Some(held_space(dev, profile, 3));
        }
        // The file profile: gs draws it so (`m4_jpx` `icc2`).
        (None, Some(JpxColor::Icc(profile))) => {
            return Some(held_space(dev, profile, layout.components));
        }
        (None, None) => {
            dev.images.not_ready("image without a space");
            return None;
        }
    };
    Some(Arc::new(space))
}

/// A dictionary of arrays of numbers; a number that is not finite is left out.
fn numbers_dict(entries: &[(&[u8], &[f64])]) -> Object {
    let mut dict = ifpdf_model::Dict::default();
    for (name, numbers) in entries {
        let array = numbers
            .iter()
            .filter_map(|v| ifpdf_model::Real::new(*v).ok().map(Object::Real))
            .collect();
        dict.insert(ifpdf_model::Name::new(*name), Object::Array(array));
    }
    Object::Dict(dict)
}

/// The space of JPX `colr` 16 (and 18 after its conversion): DeviceRGB under the recipe `sRGB.icc`,
/// else sRGB held by the engine; gs draws it so too.
fn image_space_srgb(dev: &mut Device<'_>) -> Option<Arc<ColorSpace>> {
    if dev.recipe.rgb {
        return Some(Arc::new(ColorSpace::DeviceRGB));
    }
    Some(held_space(dev, ifpdf_color::builtin_rgb_profile(), 3))
}

/// The ICCBased space of `n` components over the profile `bytes` the engine holds
/// ([`ifpdf_color::held_profile`]), one per profile and page; no `/Alternate`: a profile the
/// converter does not take goes to the device space of `n` (ISO 32000-2 §7.4.9).
fn held_space(dev: &mut Device<'_>, bytes: &[u8], n: u8) -> Arc<ColorSpace> {
    dev.images.held_spaces.space(bytes, n)
}

/// The profile bytes [`HeldSpaces`] keeps on one page at most; a profile past them gets on every
/// paint a new space with its own copy of the bytes, which the page does not keep. The converter's
/// cache keeps such a space in its record, charged with those bytes, and evicts it within the
/// cache's limit. The sRGB and gray profiles the engine builds are a few kilobytes, a JPX `colr`
/// profile at most the `profile_bytes` limit.
///
const HELD_SPACES_BYTES: usize = 16 << 20;

/// The ICCBased spaces of profiles the engine holds on one page ([`held_space`]): looked up by
/// a hash of the profile and `n`, the bytes compared only on a hash hit, the profile copied
/// into a space only on a miss; at most [`HELD_SPACES_BYTES`] of profiles kept.
///
#[derive(Default)]
struct HeldSpaces {
    spaces: std::collections::HashMap<(u64, u8), Arc<ColorSpace>>,
    /// The profile bytes the kept spaces hold.
    bytes: usize,
}

impl HeldSpaces {
    /// The ICCBased space of `n` components over `bytes`: the kept one, else a new one, kept while
    /// the page keeps less than [`HELD_SPACES_BYTES`] with it.
    fn space(&mut self, bytes: &[u8], n: u8) -> Arc<ColorSpace> {
        use std::hash::{Hash as _, Hasher as _};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        bytes.hash(&mut hasher);
        let key = (hasher.finish(), n);
        let held = |space: &ColorSpace| match space {
            ColorSpace::IccBased {
                profile: ifpdf_content::Src::Inline(ifpdf_model::Object::Str(held)),
                ..
            } => held.as_slice() == bytes,
            _ => false,
        };
        let found = self.spaces.get(&key);
        if let Some(space) = found.filter(|space| held(space)) {
            return space.clone();
        }
        let space = Arc::new(ColorSpace::IccBased {
            n,
            p: None,
            alternate: None,
            alternate_dropped: false,
            profile: ifpdf_color::held_profile(bytes),
        });
        // A hash shared with other bytes keeps the first space; the new one is not kept.
        if found.is_none() && self.bytes.saturating_add(bytes.len()) <= HELD_SPACES_BYTES {
            self.bytes += bytes.len();
            self.spaces.insert(key, space.clone());
        }
        space
    }
}

/// The Indexed table for `/Interpolate` (§4.4 item 1) — by reading of `ifpdf-color`
/// ([`Converter::indexed_table`]): a long one — the first (hival + 1)·m bytes, a short one — a gs
/// complaint of the same kind as in the colour conversion, and `None`; in a 'draft' — zeros; with
/// the image's mark `marked` zeros.
fn palette(
    dev: &mut Device<'_>,
    base: &ColorSpace,
    hival: u8,
    lookup: &Src,
    marked: bool,
) -> Result<Option<Vec<u8>>, Error> {
    match dev.converter.as_mut() {
        Some(converter) => Ok(converter.indexed_table(base, hival, lookup, marked)?),
        None => Ok(None),
    }
}

/// The `/Intent` of an image for the time of drawing (§8): a name of the four — its intent, another
/// name — RelativeColorimetric (§8.6.5.8; the interpreter noted `pdf.content`), without `/Intent` —
/// the intent of the state.
fn image_intent(doc: &Document, image: &Image, state: &GState<'_>) -> Intent {
    let dict = match &image.dict {
        Src::Value(value) => value.dict(),
        Src::Inline(object) => object.as_dict(),
    };
    let name = dict
        .and_then(|d| d.get(b"Intent"))
        .and_then(|object| match object {
            Object::Name(name) => Some(name.clone()),
            Object::Ref(id) => doc
                .value(*id)
                .ok()
                .flatten()
                .and_then(|v| match v.object() {
                    Some(Object::Name(name)) => Some(name.clone()),
                    _ => None,
                }),
            _ => None,
        });
    match name {
        Some(name)
            if matches!(
                name.as_bytes(),
                b"Perceptual" | b"RelativeColorimetric" | b"Saturation" | b"AbsoluteColorimetric"
            ) =>
        {
            intent_of(&name)
        }
        // An unknown name — RelativeColorimetric, not the intent of the state (ISO 32000-2
        // §8.6.5.8).
        Some(_) => Intent::RelativeColorimetric,
        None => intent_of(&state.intent),
    }
}

/// The `/Mask` stream of an image XObject.
fn mask_source(doc: &Document, image: &Image) -> Result<Option<Src>, Error> {
    let Src::Value(value) = &image.dict else {
        return Ok(None);
    };
    let Some(object) = value.dict().and_then(|d| d.get(b"Mask")) else {
        return Ok(None);
    };
    let Object::Ref(id) = object else {
        return Ok(None);
    };
    Ok(doc
        .value(*id)?
        .filter(|v| v.stream().is_some())
        .map(Src::Value))
}

// ---------- colour ----------

/// The image colour value cache (R6): the key — the numbers of a sample (float32 bits), the value —
/// the values of all planes and the drawn mask. A direct map by the hash of the key: eviction —
/// overwriting, the result does not depend on the order (the conversion is a pure function of the
/// numbers).
struct Colors {
    space: Arc<ColorSpace>,
    intent: Intent,
    flag: bool,
    comps: usize,
    planes: usize,
    ink: Ink,
    /// The keys (by `comps`), values (by `planes`), masks (by `planes`) and the outcome of the
    /// slots.
    keys: Vec<u32>,
    values: Vec<u16>,
    masks: Vec<bool>,
    state: Vec<u8>,
    scratch: Vec<f32>,
    /// A 16-bit stack, the target is a soft mask: a bit per sample (the mask value — [`mask16`]).
    mask16: Option<u8>,
    /// The image's mark of a short Indexed table ([`Converter::image`]).
    padded: bool,
    /// The space is an Indexed one and the numbers are the components of an entry, not an index
    /// ([`Converter::image_entry`]): the draw converts them on its own thread alone.
    entry: bool,
    /// The space is a default one applied in a soft mask ([`Image::default_in_mask`]): the
    /// converter works under [`Converter::with_default_mark`].
    default_in_mask: bool,
    /// The value the image gives the screen input ([`screen_value`], [`plate_screen`]).
    screen: ScreenValue,
    /// The 16-bit plates are that input ([`Device::plate_input`]).
    plates: bool,
    /// The palette of an `Indexed` DeviceRGB image on the 8-bit screen path and its base; each
    /// entry converts as a DeviceRGB colour to the plate bytes round(u′/257).
    palette: Option<(Vec<u8>, Arc<ColorSpace>)>,
    /// The values are the 16-bit transform output u′ (`Converter::image_exact`).
    exact: bool,
    /// A sample's tint function faulted: the image is left out whole from that sample on, no
    /// later sample painted.
    left: bool,
    /// Whether the converter gave each colour asked so far as an ink with no note; `None`: none
    /// asked yet.
    plain: Option<bool>,
}

/// The value an image gives the screen input of a 1-bit device, by the depth of the samples the
/// render reads and the image space: 1, 2, 4 and 16 bits (JPX at any other precision) the level of
/// its 16-bit colour, [`ScreenValue::Solid`]; 8 bits per component (DCT, JPX delivered at 8 bits)
/// its 8-bit sample, [`ScreenValue::Eight`], but the fill level of its number on the `tiffsep1`
/// plates ([`Process::Cmyk`]) for RGB, CMYK, Separation and DeviceN images and on `pngmono`,
/// `pbmraw` ([`Process::Gray`]) for Separation and DeviceN images. `Indexed` keeps its 8-bit
/// sample. An image that rule B turns into bytes (`floors`) takes the value of the 8-bit image of
/// its space. Outside the screen input the value has no effect.
///
fn screen_value(
    dev: &Device<'_>,
    layout: &Layout,
    space: &ColorSpace,
    floors: bool,
) -> ScreenValue {
    if layout.bits != 8 && !floors {
        return ScreenValue::Solid;
    }
    let screen = dev.screen_input();
    let solid = match family(space) {
        Family::Spot => screen,
        Family::Rgb | Family::Cmyk => screen && dev.samples.process == Process::Cmyk,
        Family::Gray | Family::Other => false,
    };
    if solid {
        ScreenValue::Solid
    } else {
        ScreenValue::Eight
    }
}

/// Whether an [`ScreenValue::Eight`] image is on gs's 8-bit screen path, its plate bytes screened
/// as bytes: the `tiffsep1` plates of a page without spot plates (`Device::codes`); an image of
/// one component per sample at 8 bits (DeviceGray, ICCBased of one component, `Indexed` with the
/// default `/Decode`; the bytes of rule B); no `/Mask`; the image axes along the device axes (b =
/// c = 0 or a = d = 0 of the CTM: gs keeps the path at 90°); the default transfer in effect (no
/// `/TR`, `/TR2` other than `/Identity`, `/Default`).
///
fn codes(
    dev: &Device<'_>,
    state: &GState<'_>,
    image: &Image,
    layout: &Layout,
    space: &ColorSpace,
    opened: &Reader<'_>,
    ctm: &[f32; 6],
) -> bool {
    let one = match space {
        ColorSpace::Indexed { .. } => opened.decode().pair(0) == Some((0.0, 255.0)),
        _ => family(space) == Family::Gray,
    };
    let masked = image.masks.color_key || image.masks.explicit || opened.color_key().is_some();
    let axes = (ctm[1] == 0.0 && ctm[2] == 0.0) || (ctm[0] == 0.0 && ctm[3] == 0.0);
    let device = &state.device;
    let transfer = [&device.transfer, &device.transfer2].into_iter().all(|t| {
        t.as_ref().is_none_or(|value| {
            matches!(value.object(), Some(Object::Name(name)) if matches!(name.as_bytes(), b"Identity" | b"Default"))
        })
    });
    dev.codes && layout.bits == 8 && layout.components == 1 && one && !masked && axes && transfer
}

//
//
//
//
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Family {
    Gray,
    Rgb,
    Cmyk,
    Spot,
    Other,
}

fn family(space: &ColorSpace) -> Family {
    match (space, space.components()) {
        (ColorSpace::DeviceGray, _) | (ColorSpace::IccBased { .. }, 1) => Family::Gray,
        (ColorSpace::DeviceRGB, _) | (ColorSpace::IccBased { .. }, 3) => Family::Rgb,
        (ColorSpace::DeviceCMYK, _) | (ColorSpace::IccBased { .. }, 4) => Family::Cmyk,
        (ColorSpace::Separation { .. } | ColorSpace::DeviceN { .. }, _) => Family::Spot,
        _ => Family::Other,
    }
}

/// The image sample rules of the device, from the render options.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SampleRules {
    /// [`crate::Options::contone_samples`].
    contone: bool,
    /// [`crate::Options::process`].
    process: Process,
    /// A composite device ([`composite`]): not CMYK, or
    /// [`crate::Options::glyph_bitmap_in_compositor`].
    composite: bool,
    /// Under `contone`: the Device space of the process (DeviceGray, DeviceRGB, DeviceCMYK) has
    /// the output profile and reaches the device without an ICC transform (no proof profile, no
    /// output profile of the image kind).
    identity: bool,
    /// [`SampleRules::identity`] without `contone`.
    own: bool,
    /// The output is a 1-bit device ([`crate::Options::screen`] as the caller gave it): also on a
    /// composed page, rendered with 8 bits for the screen after it.
    pub(crate) one_bit: bool,
}

impl SampleRules {
    /// The device gives plates, not a composite of them.
    fn plates(&self) -> bool {
        self.process == Process::Cmyk && !self.contone
    }

    pub(crate) fn new(options: &crate::Options) -> SampleRules {
        let set = options.profiles.bytes();
        let own = match options.process {
            Process::Gray => set.gray,
            Process::Rgb => set.rgb,
            Process::Cmyk => set.cmyk,
        };
        let keys = options.keys.color.as_deref();
        let changed = keys.is_some_and(|c| {
            c.proof.is_some() || c.kind(ifpdf_color::Kind::Image).output.is_some()
        });
        let own = own == set.output && !changed;
        SampleRules {
            contone: options.contone_samples,
            process: options.process,
            composite: options.process != Process::Cmyk || options.glyph_bitmap_in_compositor,
            identity: options.contone_samples && own,
            own,
            one_bit: options.screen,
        }
    }
}

/// Under `contone_samples` a 16-bit image with the identity `/Decode` whose space is the Device
/// space of the process and converts to the device by identity ([`SampleRules::identity`]; the
/// target is the device space, not a soft mask or another group space) reads each sample v as
/// the 8-bit sample round(v/257). A 16-bit image through an ICC link, or with another `/Decode`,
/// keeps `frac`.
///
fn rounds16(dev: &Device<'_>, space: &ColorSpace, decode: &Decode) -> bool {
    dev.samples.identity && own_space(dev, space) && decode.unit() && !dev.compose_in_mask()
}

/// The space is the Device space of the process, and the target is the device.
fn own_space(dev: &Device<'_>, space: &ColorSpace) -> bool {
    let own = matches!(
        (space, dev.samples.process),
        (ColorSpace::DeviceGray, Process::Gray)
            | (ColorSpace::DeviceRGB, Process::Rgb)
            | (ColorSpace::DeviceCMYK, Process::Cmyk)
    );
    let device = dev.converter.as_ref().is_some_and(|c| match c.target() {
        ifpdf_color::Target::Planes => true,
        ifpdf_color::Target::Process(group) => group.is_output(),
        ifpdf_color::Target::MaskGray => false,
    });
    own && device
}

/// Under `contone_samples` on a gray or RGB device a 16-bit DeviceGray, DeviceRGB or DeviceCMYK
/// image with the identity `/Decode` whose target is the device (not a soft mask or another group
/// space) enters the colour transform with its 16-bit sample, and the device byte is
/// round(u′/257) of the 16-bit output u′ (`quant::device_eight`), with no `frac` step before or
/// after the transform. Rule A ([`rounds16`]) is its identity case. Not on CMYK devices: gs's
/// byte there is not measured.
fn takes16(dev: &Device<'_>, space: &ColorSpace, decode: &Decode) -> bool {
    let rules = dev.samples;
    let device_space = matches!(
        space,
        ColorSpace::DeviceGray | ColorSpace::DeviceRGB | ColorSpace::DeviceCMYK
    );
    let device = dev.converter.as_ref().is_some_and(|c| match c.target() {
        ifpdf_color::Target::Planes => true,
        ifpdf_color::Target::Process(group) => group.is_output(),
        ifpdf_color::Target::MaskGray => false,
    });
    rules.contone
        && matches!(rules.process, Process::Gray | Process::Rgb)
        && device_space
        && device
        && decode.unit()
        && !dev.compose_in_mask()
}

/// Not `Indexed`, Lab, CalRGB, CalGray, Separation, DeviceN, nor Gray under `contone_samples`.
/// An ICCBased Gray image keeps its path: the rule is measured on DeviceGray only.
///
///
///
///
///
fn floors(dev: &Device<'_>, space: &ColorSpace, layout: &Layout, decode: &Decode) -> bool {
    if layout.bits > 8 || decode.kind() != ifpdf_image::DecodeKind::Arbitrary {
        return false;
    }
    let rules = dev.samples;
    let screen = dev.screen_input();
    match family(space) {
        Family::Rgb | Family::Cmyk => rules.contone || (screen && rules.process == Process::Gray),
        Family::Gray => layout.bits == 8 && screen && matches!(space, ColorSpace::DeviceGray),
        Family::Spot | Family::Other => false,
    }
}

/// A 16-bit compositor stack; not the screen input of a gray device, whose images convert as on
/// the 8-bit render.
fn compose_sixteen(dev: &Device<'_>) -> bool {
    dev.compose
        .as_ref()
        .is_some_and(|c| c.sixteen() && !c.screen_input())
}

/// The mask value of a 16-bit stack from an image sample (measurements M2 and M2g); `None` — as in
/// the colour conversion (8-bit gray — cv(frac₈(v)), that is the K path from v/255; other spaces
/// and bit depths are not measured).
/// - gray 16 bit — the sample s itself;
/// - RGB and CMYK 16 bit — the link by the auxiliary mask profile from s as is
///   (`mask::image_value16`);
/// - RGB and CMYK 8 bit — 257 · `mask::image_value` (the 8-bit mask value × 257).
///
/// The sample — from the number after `/Decode`: s = ⌊65535·n + ½⌋, b = ⌊255·n + ½⌋.
fn mask16(
    space: &ColorSpace,
    numbers: &[f32],
    bits: u8,
    intent: Intent,
) -> Result<Option<u16>, Error> {
    use ifpdf_color::Model;
    let Some(model) = mask16_model(space) else {
        return Ok(None);
    };
    let level = |n: f32, max: f32| (f64::from(n.clamp(0.0, 1.0)) * f64::from(max) + 0.5).floor();
    if model == Model::Gray {
        return Ok(
            (bits == 16).then(|| level(numbers.first().copied().unwrap_or(0.0), 65535.0) as u16)
        );
    }
    let failed = |e: ifpdf_color::LinkError| {
        Error::Pdf(ifpdf_model::Error::new(
            ifpdf_model::ErrorKind::Unsupported,
            format!("link of the 16-bit image mask: {e}"),
        ))
    };
    let link = ifpdf_color::mask::profiles()
        .and_then(|p| p.device(model, intent))
        .map_err(failed)?;
    let n = model.channels();
    match bits {
        16 => {
            let s: Vec<u16> = numbers
                .iter()
                .take(n)
                .map(|&v| level(v, 65535.0) as u16)
                .collect();
            Ok(Some(
                ifpdf_color::mask::image_value16(link, &s).map_err(failed)?,
            ))
        }
        8 => {
            let b: Vec<u8> = numbers
                .iter()
                .take(n)
                .map(|&v| level(v, 255.0) as u8)
                .collect();
            let m = ifpdf_color::mask::image_value(link, &b).map_err(failed)?;
            Ok(Some(u16::from(m) * 257))
        }
        _ => Ok(None),
    }
}

/// The model of the auxiliary mask profile for [`mask16`]: Gray, RGB, CMYK (Device and ICCBased).
fn mask16_model(space: &ColorSpace) -> Option<ifpdf_color::Model> {
    use ifpdf_color::Model;
    // An ICCBased space read with its profile's count has that many components.
    match (space, space.components()) {
        (ColorSpace::DeviceGray, _) | (ColorSpace::IccBased { .. }, 1) => Some(Model::Gray),
        (ColorSpace::DeviceRGB, _) | (ColorSpace::IccBased { .. }, 3) => Some(Model::Rgb),
        (ColorSpace::DeviceCMYK, _) | (ColorSpace::IccBased { .. }, 4) => Some(Model::Cmyk),
        _ => None,
    }
}

/// The slot is empty / paints / does not paint.
const EMPTY: u8 = 0;
const INK: u8 = 1;
const NONE: u8 = 2;

/// The slots of the image colour cache and its bytes (`keys` 4 bytes a slot and component,
/// `values` 2 and `masks` 1 a slot and plane, `state` 1 a slot), from the inputs of
/// [`Colors::new`] before any allocation.
fn colors_size(dev: &Device<'_>, layout: &Layout, comps: usize) -> (usize, u64) {
    let comps = comps.max(1);
    let planes = dev.ink_planes();
    // No more than 2^(bpc·n) inputs — for one component up to 8 bits the cache is a table.
    let inputs = 1u64
        .checked_shl(u32::from(layout.bits) * comps as u32)
        .unwrap_or(u64::MAX);
    let per = (comps * 4 + planes * 3 + 1) as u64;
    let budget = dev.limits.image_cache / per.max(1);
    // The sampling has no more different numbers than the image has samples: a small cache for
    // a small one (the filter has more numbers — no fewer than 4 096 places).
    let samples = (u64::from(layout.width) * u64::from(layout.height)).max(4096);
    let slots = inputs.min(1 << 16).min(budget).min(samples).max(1);
    (slots as usize, slots.saturating_mul(per))
}

impl Colors {
    /// The cache's bytes are held ([`hold`], in `images.held` to the draw's end) before it is
    /// made. `one`: the draw evaluates one sample, so one place is made; the bytes held stay
    /// the full cache's.
    #[allow(clippy::too_many_arguments)]
    fn new(
        dev: &mut Device<'_>,
        space: Arc<ColorSpace>,
        intent: Intent,
        flag: bool,
        layout: &Layout,
        comps: usize,
        one: bool,
        marked: bool,
    ) -> Result<Colors, Error> {
        let (slots, bytes) = colors_size(dev, layout, comps);
        hold(dev, 0, bytes)?;
        let slots = if one { 1 } else { slots };
        let comps = comps.max(1);
        let planes = dev.ink_planes();
        let ink = dev.ink.clone();
        // Only the mask's gray (in a mask group with `/CS` — the channels of its space, the rule of
        // the colour conversion).
        // It takes the space by the number of components, so not of a default space.
        let mask16 = compose_sixteen(dev)
            && !marked
            && dev
                .converter
                .as_ref()
                .is_some_and(|c| matches!(c.target(), ifpdf_color::Target::MaskGray))
            // Lab numbers and those of an `/Alternate` have no such value.
            && icc_numbers(dev, &space, false)? == IccNumbers::Unit;
        Ok(Colors {
            space,
            intent,
            flag,
            comps,
            planes,
            ink,
            keys: vec![0; slots * comps],
            values: vec![0; slots * planes],
            masks: vec![false; slots * planes],
            state: vec![EMPTY; slots],
            scratch: vec![0.0; comps],
            mask16: mask16.then_some(layout.bits),
            padded: false,
            entry: false,
            default_in_mask: marked,
            // Set by the caller: [`screen_value`] of the image.
            screen: ScreenValue::Solid,
            plates: dev.plate_input(),
            palette: None,
            exact: false,
            left: false,
            plain: None,
        })
    }

    /// An empty map of `slots` places with the settings of this one, for a draw whose colours
    /// go ahead: without the 8-bit `Indexed` screen palette.
    fn fresh(&self, slots: usize) -> Colors {
        let (comps, planes) = (self.comps, self.planes);
        Colors {
            space: Arc::clone(&self.space),
            intent: self.intent,
            flag: self.flag,
            comps,
            planes,
            ink: self.ink.clone(),
            keys: vec![0; slots * comps],
            values: vec![0; slots * planes],
            masks: vec![false; slots * planes],
            state: vec![EMPTY; slots],
            scratch: vec![0.0; comps],
            mask16: self.mask16,
            padded: self.padded,
            entry: self.entry,
            default_in_mask: self.default_in_mask,
            screen: self.screen,
            plates: self.plates,
            palette: None,
            exact: self.exact,
            left: false,
            plain: None,
        }
    }

    /// The bytes of the map ([`colors_size`]).
    fn bytes(&self) -> u64 {
        (self.keys.len() * 4 + self.values.len() * 2 + self.masks.len() + self.state.len()) as u64
    }

    fn slot(&self, k: usize) -> (&[u16], &[bool]) {
        let (p, a) = (self.planes, k * self.planes);
        (
            self.values.get(a..a + p).unwrap_or(&[]),
            self.masks.get(a..a + p).unwrap_or(&[]),
        )
    }

    /// The colour slot of the numbers `numbers`; `None` — not drawn (nothing, a cancelled 'draft',
    /// a gs complaint or a not-ready kind of the colour conversion — their kinds are held by the
    /// converter).
    fn get<S: InkSource>(
        &mut self,
        source: &mut S,
        numbers: &[f32],
    ) -> Result<Option<usize>, S::Error> {
        if self.left {
            return Ok(None);
        }
        let slots = self.state.len();
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for &n in numbers.iter().take(self.comps) {
            hash = (hash ^ u64::from(n.to_bits())).wrapping_mul(0x0100_0000_01b3);
        }
        let k = (hash ^ (hash >> 29)) as usize % slots;
        let at = k * self.comps;
        let same = self.state.get(k).is_some_and(|&s| s != EMPTY)
            && self
                .keys
                .get(at..at + self.comps)
                .is_some_and(|key| key.iter().zip(numbers).all(|(a, b)| *a == b.to_bits()));
        if !same {
            self.compute(source, numbers, k)?;
        }
        Ok((self.state.get(k) == Some(&INK)).then_some(k))
    }

    /// The slot `k` of the numbers: the ink of `source`, then what is the same for every source,
    /// the value of a 16-bit mask and the value of the screen input.
    fn compute<S: InkSource>(
        &mut self,
        source: &mut S,
        numbers: &[f32],
        k: usize,
    ) -> Result<(), S::Error> {
        for (slot, &n) in self.scratch.iter_mut().zip(numbers) {
            *slot = n;
        }
        let at = k * self.comps;
        for (slot, n) in self
            .keys
            .get_mut(at..at + self.comps)
            .unwrap_or_default()
            .iter_mut()
            .zip(numbers)
        {
            *slot = n.to_bits();
        }
        let ink = source.ink(self)?;
        if let Some(bits) = self.mask16
            && ink
            && let Some(m) = mask16(&self.space, &self.scratch, bits, self.intent)?
            && let Some(slot) = self.ink.values.first_mut()
        {
            *slot = m;
        }
        if let Some(state) = self.state.get_mut(k) {
            *state = if ink { INK } else { NONE };
        }
        let a = k * self.planes;
        if let (Some(values), Some(masks)) = (
            self.values.get_mut(a..a + self.planes),
            self.masks.get_mut(a..a + self.planes),
        ) {
            for (plane, (v, m)) in values.iter_mut().zip(masks.iter_mut()).enumerate() {
                *v = self.ink.values.get(plane).copied().unwrap_or(0);
                *m = ink && self.ink.is_drawn(plane);
            }
            // The plates that are the screen input take the image's value.
            if self.plates {
                plate_screen(values, self.screen);
            }
        }
        Ok(())
    }
}

/// What turns the numbers of a sample into its ink: the device by its converter on the calling
/// thread, a fork of that converter on a worker. The rest of a sample's way, from its bytes to
/// the entry of a row palette, is one body for both.
trait InkSource {
    type Error: From<Error>;

    /// The ink of `colors.scratch` in `colors.ink`: whether it paints.
    fn ink(&mut self, colors: &mut Colors) -> Result<bool, Self::Error>;
}

impl InkSource for Device<'_> {
    type Error = Error;

    fn ink(&mut self, colors: &mut Colors) -> Result<bool, Error> {
        let before = self
            .converter
            .as_ref()
            .and_then(Converter::last_note)
            .map(|note| note.0);
        if let Some(converter) = self.converter.as_mut() {
            converter.take_tint_fault();
        }
        let marked = colors.default_in_mask;
        let painted = match self.converter.as_mut() {
            Some(converter) if colors.palette.is_some() => {
                let (bytes, base) = colors
                    .palette
                    .as_ref()
                    .map_or((&[][..], None), |(b, s)| (b.as_slice(), Some(s)));
                let index = colors.scratch.first().copied().unwrap_or(0.0).max(0.0) as usize;
                let mut rgb = [0f32; 3];
                for (c, slot) in rgb.iter_mut().enumerate() {
                    let b = bytes.get(index * 3 + c).copied().unwrap_or(0);
                    *slot = Decode::byte_number(b);
                }
                let base = base
                    .cloned()
                    .unwrap_or_else(|| Arc::new(ColorSpace::DeviceRGB));
                let painted = converter.with_default_mark(marked, |converter| {
                    converter.image_exact(
                        &base,
                        &rgb,
                        colors.intent,
                        colors.flag,
                        0,
                        false,
                        &mut colors.ink,
                    )
                })?;
                for v in colors.ink.values.iter_mut().take(4) {
                    *v = 257 * u16::from(ifpdf_color::quant::device_eight(*v));
                }
                painted
            }
            Some(converter) if colors.exact => {
                converter.with_default_mark(marked, |converter| {
                    converter.image_exact(
                        &colors.space,
                        &colors.scratch,
                        colors.intent,
                        colors.flag,
                        0,
                        colors.padded,
                        &mut colors.ink,
                    )
                })?
            }
            Some(converter) if colors.entry => {
                converter.with_default_mark(marked, |converter| {
                    converter.image_entry(
                        &colors.space,
                        &colors.scratch,
                        colors.intent,
                        colors.flag,
                        0,
                        colors.padded,
                        &mut colors.ink,
                    )
                })?
            }
            Some(converter) => converter.with_default_mark(marked, |converter| {
                image_color(
                    converter,
                    &colors.space,
                    &colors.scratch,
                    colors.intent,
                    colors.flag,
                    colors.padded,
                    &mut colors.ink,
                )
            })?,
            None => Painted::Nothing,
        };
        if painted == Painted::Unready {
            self.unready.insert(space_feature(&colors.space));
        }
        // A sample's tint function faulted: the image is left out whole, its record takes the
        // drawn kind's note (gs paints nothing of it, measure `p4d` `fn_half_image`). The samples
        // painted before it stay painted, where gs paints none (measure `p4_late`; leaving them
        // out needs held-back paints or a pre-pass).
        if painted == Painted::Cancelled
            && self
                .converter
                .as_mut()
                .is_some_and(Converter::take_tint_fault)
        {
            colors.left = true;
            if let Some((_, code, text)) = self.converter.as_ref().and_then(Converter::last_note) {
                let text = text.to_string();
                self.images.omit("colour", code, &text, true);
            }
        }
        // A broken space paints nothing with its note: the image's record, its first such note;
        // a Pattern space is a fault of the image dictionary (Table 87), as where the
        // interpreter finds it.
        if painted == Painted::Nothing
            && crate::device::nothing_here(&colors.space)
            && let Some((_, code, text)) = self
                .converter
                .as_ref()
                .and_then(Converter::last_note)
                .filter(|note| Some(note.0) != before)
        {
            let text = text.to_string();
            let reason = match &*colors.space {
                ColorSpace::Pattern { .. } => "image_dict",
                _ => "colour",
            };
            self.images.omit(reason, code, &text, true);
        }
        let noted = (self.converter.as_ref())
            .and_then(Converter::last_note)
            .map(|note| note.0)
            != before;
        colors.plain = Some(colors.plain.unwrap_or(true) && painted == Painted::Ink && !noted);
        Ok(painted == Painted::Ink)
    }
}

/// A worker's row is the calling thread's: a fork's conversion was an event
/// ([`ifpdf_color::Event`]), or a colour failed.
struct GivenUp;

impl From<Error> for GivenUp {
    fn from(_: Error) -> GivenUp {
        GivenUp
    }
}

impl InkSource for ImageFork {
    type Error = GivenUp;

    fn ink(&mut self, colors: &mut Colors) -> Result<bool, GivenUp> {
        match self.image(&colors.scratch, &mut colors.ink) {
            Ok(()) => Ok(true),
            Err(ifpdf_color::Event) => Err(GivenUp),
        }
    }
}

/// What the workers of an upright draw build its row palettes from. A worker keeps a fork of
/// the converter and a colour map of its own.
struct RowColors {
    kept: Arc<Kept>,
    decode: Decode,
    key: Option<ifpdf_image::ColorKey>,
    steps: Steps,
    /// The paint order of a row and its largest sample + 1, the same on every path that takes it.
    order: Vec<u32>,
    len: usize,
    /// Of a draw whose rows go as commands of the compositor ([`Composed`]): what their entries
    /// and index are made from (V3).
    form: Option<EntryForm>,
    /// The settings of the draw's map, and its places.
    colors: Colors,
    slots: usize,
    /// The fork each worker clones.
    fork: std::sync::Mutex<ImageFork>,
}

/// A row a worker built, with what the calling thread unites when it takes the row (D5).
struct RowPalette {
    palette: Palette,
    /// [`ImageFork::take_marks`].
    marks: u16,
    /// [`Sampler::differs`].
    differs: bool,
}

impl RowColors {
    /// The rows of `rows` that paint over `vis` ahead, where the draw's colours may go so (D4):
    /// its colours so far are plain, and its converter gives a fork for the last of them.
    fn start(
        dev: &mut Device<'_>,
        colors: &Colors,
        sampler: &Sampler<'_>,
        kept: Arc<Kept>,
        (order, len): (Vec<u32>, usize),
        form: Option<EntryForm>,
        (painting, rows): (Option<(&Placement, &PixelRect)>, (u32, u32)),
    ) -> Option<crate::ahead::colors::Ahead<RowColors>> {
        if colors.plain != Some(true) || colors.palette.is_some() {
            return None;
        }
        // The log is kept where the window misses the image, and then no row paints (D5).
        debug_assert!(sampler.log.is_none(), "a logged reading paints");
        let samples = order.len() as u64;
        let measure = crate::ahead::colors::Measure {
            samples: Some(samples),
            // The palette; the inks of its entries, their numbers and the command's index.
            row: (len as u64)
                .saturating_mul(4)
                .saturating_add(samples.saturating_mul(3 * colors.planes as u64))
                .saturating_add(form.as_ref().map_or(0, |form| {
                    form.row_bytes(samples)
                        .saturating_add(samples.saturating_mul(8))
                })),
            worker: colors.bytes(),
        };
        let rows = (rows.0..rows.1.min(kept.count()))
            .filter(|&j| painting.is_none_or(|(placement, vis)| placement.row_paints(j, vis)));
        crate::ahead::colors::start(dev, measure, rows, |dev| {
            let converter = dev.converter.as_mut()?;
            let fork = converter.with_default_mark(colors.default_in_mask, |converter| {
                converter.image_fork(
                    &colors.space,
                    &colors.scratch,
                    colors.intent,
                    colors.flag,
                    0,
                    colors.padded,
                    colors.exact,
                    true,
                )
            })?;
            Some(RowColors {
                kept,
                decode: sampler.decode.clone(),
                key: sampler.key.cloned(),
                steps: sampler.steps,
                order,
                len,
                form,
                colors: colors.fresh(1),
                slots: colors.state.len(),
                fork: std::sync::Mutex::new(fork),
            })
        })
    }

    /// The palette of row `j` from a worker, its marks and note united with the draw's; `None`:
    /// the calling thread builds it.
    fn take(
        dev: &mut Device<'_>,
        sampler: &mut Sampler<'_>,
        ahead: Option<&mut crate::ahead::colors::Ahead<RowColors>>,
        j: u32,
    ) -> Option<Palette> {
        let row = ahead?.take(j)?;
        if let Some(converter) = dev.converter.as_mut() {
            converter.add_image_marks(row.marks);
        }
        sampler.differs |= row.differs;
        Some(row.palette)
    }

    /// The end of the rows ahead where the calling thread met what a worker calls an event.
    fn met(colors: &Colors, ahead: Option<&mut crate::ahead::colors::Ahead<RowColors>>) {
        if colors.plain == Some(false)
            && let Some(ahead) = ahead
        {
            ahead.give_up();
        }
    }
}

impl crate::ahead::colors::Make for RowColors {
    type Worker = (ImageFork, Colors);
    type Row = RowPalette;

    fn worker(&self) -> (ImageFork, Colors) {
        let fork = (self.fork.lock())
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        (fork, self.colors.fresh(self.slots))
    }

    fn row(&self, (fork, colors): &mut (ImageFork, Colors), j: u32) -> Option<RowPalette> {
        let row = self.kept.row(j)?;
        // The row alone: its note and marks are whole whichever rows the worker had before, since
        // the rows of a worker rise and the calling thread takes them in order.
        let mut sampler = Sampler {
            decode: &self.decode,
            key: self.key.as_ref(),
            steps: self.steps,
            numbers: vec![0f32; self.colors.comps],
            memo: None,
            differs: false,
            log: None,
        };
        let mut palette = Palette::empty(self.len, self.colors.planes);
        // Reserved to the row's bound in the window: they never grow.
        let entries = self.order.len().saturating_mul(self.colors.planes);
        palette.values.reserve_exact(entries);
        palette.mask.reserve_exact(entries);
        palette
            .fill(
                fork,
                colors,
                &mut sampler,
                (row, j),
                self.order.iter().copied(),
            )
            .ok()?;
        if let Some(form) = &self.form {
            let entries = palette.values.len() / self.colors.planes.max(1);
            palette.made = form.row(entries, |entry| palette.entries(&self.order, entry));
        }
        Some(RowPalette {
            palette,
            marks: fork.take_marks(),
            differs: sampler.differs,
        })
    }
}

/// The colour conversion of a sample: for an image OPM is 0 for the time of drawing (§8, M6, M7).
fn image_color(
    converter: &mut Converter<'_>,
    space: &Arc<ColorSpace>,
    numbers: &[f32],
    intent: Intent,
    flag: bool,
    padded: bool,
    ink: &mut Ink,
) -> Result<Painted, Error> {
    Ok(converter.image(space, numbers, intent, flag, 0, padded, ink)?)
}

// ---------- painting ----------

/// The run [x0, x1) of row y with the values `values` by the mask `mask`: the clip (§2.9) — to the
/// chosen pixels, the `/Mask` mask — to the run; the source of the 'smooth colour' — `source`.
#[allow(clippy::too_many_arguments)]
fn span(
    dev: &mut Device<'_>,
    area: &Area,
    y: i32,
    x0: i32,
    x1: i32,
    values: &[u16],
    mask: &[bool],
    source: Option<Smooth>,
    open: Option<&MaskRaster>,
) -> Result<(), Error> {
    // A stencil mask with a tiling pattern: the segment — into the region.
    if dev.tiling_collecting() {
        let outer = area.outer();
        if (outer.y0..outer.y1).contains(&y) {
            dev.tiling_uncut(y, x0.max(outer.x0), x1.min(outer.x1))?;
        }
        return match area {
            Area::Rect(r) => {
                if y >= r.y0 && y < r.y1 {
                    dev.tiling_span(y, x0.max(r.x0), x1.min(r.x1))?;
                }
                Ok(())
            }
            Area::Runs(runs) | Area::Cut { runs, .. } => {
                let row = runs.row(y);
                let first = row.partition_point(|&[_, b]| b <= x0);
                for &[a, b] in row.get(first..).unwrap_or_default() {
                    if a >= x1 {
                        break;
                    }
                    dev.tiling_span(y, a.max(x0), b.min(x1))?;
                }
                Ok(())
            }
        };
    }
    clip_pieces(area, y, x0, x1, |a, b| {
        masked(dev, y, a, b, values, mask, source, open)
    })
}

/// The clip pieces of the run [x0, x1) of row y (§2.9): `piece(a, b)` for each non-empty one, in
/// x order; the first error stops (shared by [`span`], [`Rows`] and [`paint_rows`]).
fn clip_pieces(
    area: &Area,
    y: i32,
    x0: i32,
    x1: i32,
    mut piece: impl FnMut(i32, i32) -> Result<(), Error>,
) -> Result<(), Error> {
    match area {
        Area::Rect(r) => {
            if y >= r.y0 && y < r.y1 {
                let (a, b) = (x0.max(r.x0), x1.min(r.x1));
                if a < b {
                    piece(a, b)?;
                }
            }
        }
        Area::Runs(runs) | Area::Cut { runs, .. } => {
            // The row segments — in ascending order, without intersections: the first that ends to
            // the right of x0 — by search, up to the first that starts not to the left of x1. Each is
            // read once, where [`ifpdf_raster::Runs::met`] would count them first: an image asks this
            // for each of its rows in each row of the page.
            let row = runs.row(y);
            let first = row.partition_point(|&[_, b]| b <= x0);
            for &[a, b] in row.get(first..).unwrap_or_default() {
                if a >= x1 {
                    break;
                }
                let (a, b) = (a.max(x0), b.min(x1));
                if a < b {
                    piece(a, b)?;
                }
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn masked(
    dev: &mut Device<'_>,
    y: i32,
    x0: i32,
    x1: i32,
    values: &[u16],
    mask: &[bool],
    source: Option<Smooth>,
    open: Option<&MaskRaster>,
) -> Result<(), Error> {
    let Some(open) = open else {
        return write(dev, y, x0, x1, values, mask, source);
    };
    let mut x = x0;
    while x < x1 {
        while x < x1 && !open.at(y, x) {
            x += 1;
        }
        let start = x;
        while x < x1 && open.at(y, x) {
            x += 1;
        }
        if start < x {
            write(dev, y, start, x, values, mask, source)?;
        }
    }
    Ok(())
}

/// Writing a run into the planes: a plane is allocated at the first non-0 value (R16).
fn write(
    dev: &mut Device<'_>,
    y: i32,
    x0: i32,
    x1: i32,
    values: &[u16],
    mask: &[bool],
    source: Option<Smooth>,
) -> Result<(), Error> {
    if dev.composing() {
        return dev.compose_image_span(y, x0, x1, values, mask);
    }
    let Some((x0, x1)) = columns(y, x0, x1) else {
        return Ok(());
    };
    let count = (x1 - x0) as u64;
    pixels(dev, count)?;
    dev.target.span(y, (x0, x1), values, mask, source)
}

/// The band columns of the run [x0, x1) of row y as [`write`] takes them: `None` — a coordinate is
/// negative, nothing is written (shared with [`paint_rows`]).
fn columns(y: i32, x0: i32, x1: i32) -> Option<(usize, usize)> {
    let (Ok(_), Ok(x0), Ok(x1)) = (usize::try_from(y), usize::try_from(x0), usize::try_from(x1))
    else {
        return None;
    };
    Some((x0, x1))
}

/// The samples per page ([`crate::Limits::pixels`]).
fn pixels(dev: &mut Device<'_>, count: u64) -> Result<(), Error> {
    let pixels = dev.spent.pixels.saturating_add(count);
    if pixels > dev.limits.pixels {
        return Err(Error::Limit {
            what: "pixels",
            need: pixels,
            limit: dev.limits.pixels,
        });
    }
    dev.spent.pixels = pixels;
    Ok(())
}

/// The pixel is in the clip region.
fn inside(area: &Area, y: i32, x: i32) -> bool {
    match area {
        Area::Rect(r) => y >= r.y0 && y < r.y1 && x >= r.x0 && x < r.x1,
        Area::Runs(runs) | Area::Cut { runs, .. } => {
            let row = runs.row(y);
            row.get(row.partition_point(|&[_, b]| b <= x))
                .is_some_and(|&[a, _]| a <= x)
        }
    }
}

/// Blending the `ImageMask` coverage at the pixel (x, y) (§4.4 item 7): for each drawn plane new =
/// [`blend`](old, C, a) in 16-bit values. The planes are the page's own, also while the compositor
/// or a tiling region takes the drawing, where the coverage would be lost: [`stencil`] comes here in
/// neither.
fn coverage(
    dev: &mut Device<'_>,
    area: &Area,
    y: i32,
    x: i32,
    a: u8,
    values: &[u16],
    mask: &[bool],
) -> Result<(), Error> {
    if a == 0 || !inside(area, y, x) {
        return Ok(());
    }
    let (Ok(_), Ok(xu)) = (usize::try_from(y), usize::try_from(x)) else {
        return Ok(());
    };
    pixels(dev, 1)?;
    dev.target.cover(y, xu, a, values, mask)
}

// ---------- /Mask mask ----------

/// The raster of the `/Mask` mask of the device resolution in the rectangle `rect` (§5.2): a pixel
/// is open if its centre is covered by an opening sample of the mask (branch 1 bit, [a, b), a shift
/// of 1 sample, without fit).
struct MaskRaster {
    rect: PixelRect,
    width: usize,
    bits: Vec<u64>,
    /// By the greatest tint: the pixels that every sample opens. `None`: all the open ones.
    ///
    whole: Option<Vec<u64>>,
}

impl MaskRaster {
    /// Whether every sample of the open pixel (x, y) opens it.
    fn whole(&self, y: i32, x: i32) -> bool {
        self.whole.as_ref().is_none_or(|bits| self.bit(bits, y, x))
    }

    fn set_whole(&mut self, y: i32, x: i32) {
        let r = self.rect;
        if y < r.y0 || y >= r.y1 || x < r.x0 || x >= r.x1 {
            return;
        }
        let i = (y - r.y0) as usize * self.width + (x - r.x0) as usize;
        if let Some(word) = self.whole.as_mut().and_then(|bits| bits.get_mut(i / 64)) {
            *word |= 1 << (i % 64);
        }
    }

    fn at(&self, y: i32, x: i32) -> bool {
        self.bit(&self.bits, y, x)
    }

    fn bit(&self, bits: &[u64], y: i32, x: i32) -> bool {
        let r = &self.rect;
        if y < r.y0 || y >= r.y1 || x < r.x0 || x >= r.x1 {
            return false;
        }
        let i = (y - r.y0) as usize * self.width + (x - r.x0) as usize;
        bits.get(i / 64)
            .is_some_and(|word| word >> (i % 64) & 1 == 1)
    }

    fn set(&mut self, y: i32, x0: i32, x1: i32) {
        let r = self.rect;
        let (x0, x1) = (x0.max(r.x0), x1.min(r.x1));
        if y < r.y0 || y >= r.y1 || x0 >= x1 {
            return;
        }
        let row = (y - r.y0) as usize * self.width;
        for x in x0..x1 {
            let i = row + (x - r.x0) as usize;
            if let Some(word) = self.bits.get_mut(i / 64) {
                *word |= 1 << (i % 64);
            }
        }
    }
}

/// The raster of the `/Mask` stream mask `src` of the image `layout` with the matrix `ctm`; `None`
/// — the mask is not drawn (the kind is recorded). `place` — the place of the image, `visible` —
/// what of the page is visible before the cut to the window, `rect` — the area of the raster.
#[allow(clippy::too_many_arguments)]
fn mask_raster(
    dev: &mut Device<'_>,
    src: &Src,
    ctm: &[f32; 6],
    layout: &Layout,
    place: Place,
    visible: PixelRect,
    rect: PixelRect,
    work: &mut Data,
) -> Result<Option<MaskRaster>, Error> {
    // The `/Mask` route: a drawn kind of `ifpdf-image` keeps its former kind.
    let own = std::mem::replace(&mut dev.images.own, false);
    let raster = mask_raster_in(dev, src, ctm, layout, place, visible, rect, work);
    dev.images.own = own;
    raster
}

#[allow(clippy::too_many_arguments)]
fn mask_raster_in(
    dev: &mut Device<'_>,
    src: &Src,
    ctm: &[f32; 6],
    layout: &Layout,
    place: Place,
    visible: PixelRect,
    rect: PixelRect,
    work: &mut Data,
) -> Result<Option<MaskRaster>, Error> {
    charge(dev, limits::MASK)?;
    let doc: &Document = dev.doc;
    let limits = image_limits(dev);
    let opened = match ifpdf_image::open_mask(doc, src, &limits, work) {
        Ok(opened) => opened.with_threads(dev.threads()),
        Err(error) => return refused(dev, error).map(|()| None),
    };
    let mut opened = Reader::new(dev, src, false, true, opened);
    let result = mask_rows(dev, ctm, layout, place, visible, rect, work, &mut opened);
    opened.keep(dev);
    result
}

/// [`mask_raster`] of an opened mask.
#[allow(clippy::too_many_arguments)]
fn mask_rows(
    dev: &mut Device<'_>,
    ctm: &[f32; 6],
    layout: &Layout,
    place: Place,
    visible: PixelRect,
    rect: PixelRect,
    work: &mut Data,
    opened: &mut Reader<'_>,
) -> Result<Option<MaskRaster>, Error> {
    let mask = opened.layout();
    let width = rect.x1.saturating_sub(rect.x0).max(0) as usize;
    let height = rect.y1.saturating_sub(rect.y0).max(0) as usize;
    // The mask raster lives to the end of the image; the mask codec output — to the end of its
    // rows.
    let greatest = dev.image_filter == ImageFilter::Greatest;
    let rasters = 1 + u64::from(greatest);
    let need = (width as u64 * height as u64).div_ceil(64) * 8 * rasters;
    hold(dev, 0, need)?;
    let output = codec_output(&mask);
    hold(dev, 0, output)?;
    let mut raster = MaskRaster {
        rect,
        width,
        bits: vec![0; (width * height).div_ceil(64)],
        whole: greatest.then(|| vec![0; (width * height).div_ceil(64)]),
    };
    let offset = dev.offset();
    let [joint_x, joint_y] = dev.tile_joints();
    let lay = |place: Context| {
        Placement::new(
            ctm,
            mask.width,
            mask.height,
            Branch::Mono,
            Kind::Mask {
                width: layout.width,
                height: layout.height,
            },
            place,
            &Rules::default(),
        )
        .with_offset(offset.0, offset.1)
        .with_joints(joint_x, joint_y)
    };
    let placement = lay(place.at);
    note_mask_fit(dev, place, &visible, lay, |_, _| None);
    let decode = opened.decode().clone();
    let vis = match greatest {
        true => rect.intersect(&placement.met_bounds()),
        false => rect.intersect(&placement.bounds()),
    };
    let mut failure: Option<Error> = None;
    let mut number = [0f32; 1];
    opened.room(dev);
    let mut each = |dev: &mut Device<'_>, opened: &mut Reader<'_>, work: &mut Data| {
        opened.rows(work, |j, row| {
            if failure.is_some() || vis.is_empty() {
                return Flow::Continue;
            }
            // The cancel flag, once per source row: the rows of one image are one loop over a whole
            // plane in phase A, between two hand-overs of a window.
            if dev.cancel.is_cancelled() {
                failure = Some(Error::Cancelled);
                return Flow::Stop;
            }
            let left = dev.limits.work.saturating_sub(dev.spent.work);
            let spans = placement.row_spans(j, &vis, left, |y, x0, x1, i| {
                decode.numbers(row, i, &mut number);
                if number[0] == 0.0 {
                    raster.set(y, x0, x1);
                }
            });
            let result = match spans {
                Ok(done) => charge(dev, done),
                Err(error) => Err(dev.raster_error(error)),
            };
            if let Err(error) = result {
                failure = Some(error);
                return Flow::Stop;
            }
            Flow::Continue
        })
    };
    let notes = if greatest {
        let area = Arc::new(Area::Rect(vis));
        let place = greatest::Place {
            placement: &placement,
            held: vis,
            area: &area,
            least: &[false],
            light: None,
            bits: mask.bits,
            by_row: false,
            open: None,
        };
        let to = (&decode, &mut raster);
        let (notes, error) = greatest::mask(dev, opened, work, &place, to);
        failure = error;
        notes
    } else {
        each(dev, opened, work)
    };
    opened.spent(dev);
    // A mask with kind G or R7+ (broken data) — the image is not drawn, rather than drawn
    // partially. Short data is in `drawn`, not here: the rows the mask does not deliver keep
    // their raster bits clear, the image is not painted under them, as gs. So is DCT data that
    // end early, whose drawn note stands for its `not_ready` entry.
    //
    let skip = notes.as_ref().map_or(true, |n| {
        !n.repairs.is_empty() || n.not_ready.iter().any(|text| !stands_for(&n.drawn, text))
    });
    finish(dev, notes, failure, 0)?;
    release(dev, output);
    Ok((!skip).then_some(raster))
}

// ---------- /Interpolate ----------

/// An image with `/Interpolate` (§4.4, variant (A) R9): the filter of the part `vis` of the output
/// (what is visible) by the components of the source space, then the number by `/Decode` (item 6)
/// and the colour; with `first` ([`converts_first`]) the filter of the levels its samples have in
/// the space painted into.
#[allow(clippy::too_many_arguments)]
fn interpolated(
    dev: &mut Device<'_>,
    opened: &mut Reader<'_>,
    layout: &Layout,
    interp: &Interpolation,
    colors: &mut Colors,
    (palette, first, floors): (Option<&[u8]>, bool, bool),
    area: &Area,
    vis: PixelRect,
    work: &mut Data,
) -> Result<(), Error> {
    // `Indexed` (1–8 bit, §4.4 item 1): the input — the bytes of a palette record, the number is
    // the sample itself; the filter — by the components of the base, the output — the number f32(v
    // / 32 760) of the base (item 6).
    let comps = match palette {
        Some(_) => colors.comps,
        None => usize::from(layout.components),
    };
    // The levels are those of the planes, before the value of the screen input.
    colors.plates &= !first;
    let levels = first.then(|| Levels::new(dev, opened.decode(), colors, layout, floors));
    let inputs = levels.as_ref().map_or(comps, |levels| levels.channels);
    let entries = palette.map_or(0, |p| p.len() / comps.max(1));
    // The 'smooth colour' mask — only for DeviceGray (R9, R14: the 16-bit threshold — the K-curve
    // path of DeviceGray on `psdcmyk16`).
    let source = (palette.is_none() && matches!(*colors.space, ColorSpace::DeviceGray))
        .then_some(Smooth::Interpolate);
    let spec = FilterSpec {
        x: Axis {
            n: layout.width,
            m: interp.wout,
        },
        y: Axis {
            n: layout.height,
            m: interp.hout,
        },
        components: inputs,
        depth: if layout.bits == 16 {
            Depth::Frac
        } else {
            Depth::Byte
        },
        target: Target::Image,
        reverse_row: interp.reverse_row,
    };
    // A part of the joints alone reads the column or the row it repeats. A part with no pixel reads
    // none, so that no colour leaves a note.
    let end = interp.rect;
    let (cols, rows) = interp.ranges(&match vis.is_empty() {
        true => vis,
        false => PixelRect {
            x0: vis.x0.min(end.x1.saturating_sub(1)),
            y0: vis.y0.min(end.y1.saturating_sub(1)),
            ..vis
        },
    });
    let paint = |dev: &mut Device<'_>, (x, y): (i32, i32), values: &[u16], mask: &[bool]| {
        let (xs, ys) = (
            repeated(x, end.x1, (vis.x0, vis.x1)),
            repeated(y, end.y1, (vis.y0, vis.y1)),
        );
        for y in ys {
            span(dev, area, y, xs.start, xs.end, values, mask, source, None)?;
        }
        Ok(())
    };
    let filter = new_filter(dev, &spec, cols.clone(), rows, 0)?;
    let decode = opened.decode().clone();
    let held = filter.memory();
    let ink = Arc::new(OnceLock::new());
    let by = match (palette, levels) {
        (Some(palette), None) => By::Tables(palette_tables(dev, palette, comps, entries, held)?),
        (Some(palette), Some(levels)) => {
            hold(dev, held, (inputs as u64).saturating_mul(256))?;
            By::Tables(levels.palette(dev, colors, (palette, comps, entries), &ink)?)
        }
        (None, None) => By::Decode(decode.clone()),
        (None, Some(levels)) => By::Levels(Box::new(levels)),
    };
    let planes = Planes {
        by,
        bits: layout.bits,
        pixel: usize::from(layout.components) * usize::from(layout.bits),
        columns: filter.columns(),
        ink: Arc::clone(&ink),
    };
    if first {
        return filtered_rows(
            dev,
            opened,
            filter,
            planes,
            Some(colors),
            work,
            |dev, out_row, out| {
                // No sample has an ink: the space gives none, by the note of its first one.
                let Some((values, mask)) = ink.get() else {
                    return Ok(());
                };
                let mut values = values.clone();
                filter_row_out(dev, &cols, |dev, n, col| {
                    let made = out.get(n * inputs..).unwrap_or_default();
                    for (slot, &v) in values.iter_mut().zip(made.iter().take(inputs)) {
                        *slot = quant::cmyk(f32::from(v) / 32760.0);
                    }
                    dev.plate_screen(
                        values.get_mut(..inputs).unwrap_or_default(),
                        ScreenValue::Eight,
                    );
                    paint(dev, interp.device(col, out_row), &values, mask)
                })
            },
        );
    }
    let mut numbers = vec![0f32; comps];
    filtered_rows(
        dev,
        opened,
        filter,
        planes,
        None,
        work,
        |dev, out_row, out| {
            filter_row_out(dev, &cols, |dev, n, col| {
                for (c, slot) in numbers.iter_mut().enumerate() {
                    let v = out.get(n * comps + c).copied().unwrap_or(0);
                    *slot = match palette {
                        Some(_) => f32::from(v) / 32760.0,
                        None => decode.filter_number(c, v),
                    };
                }
                match colors.get(dev, &numbers)? {
                    Some(k) => {
                        let (values, mask) = colors.slot(k);
                        paint(dev, interp.device(col, out_row), values, mask)
                    }
                    None => Ok(()),
                }
            })
        },
    )
}

/// The pixels along an axis that pixel `v` of a filter's output paints in the part `[from, to)`: the
/// last one, before `end`, also the joint of a tile past it.
fn repeated(v: i32, end: i32, (from, to): (i32, i32)) -> std::ops::Range<i32> {
    let next = v.saturating_add(1);
    let past = if next == end { to } else { next };
    v.max(from)..past.min(to)
}

/// How a row of an image's data becomes the samples of its filter by component
/// ([`Filter::push_planes`]).
struct Planes {
    by: By,
    /// The bits of a sample and of a pixel of the data. The components of the data are not those
    /// of the filter: an Indexed image has one.
    bits: u8,
    pixel: usize,
    /// [`Filter::columns`].
    columns: std::ops::Range<u32>,
    /// Of an image converted first: the values and the mask of the planes of its first ink. The
    /// planes beyond the levels, those of spot colourants, keep them.
    ink: Arc<OnceLock<(Vec<u16>, Vec<bool>)>>,
}

enum By {
    /// The `/Decode` of each component.
    Decode(Decode),
    /// Data of one component: the table of each component of the filter.
    Tables(Vec<[u8; 256]>),
    /// The colour of each sample ([`converts_first`]).
    Levels(Box<Levels>),
}

/// The samples of an image as the 8-bit levels of the process planes of the space it is painted
/// into, by the colours of the image drawn without `/Interpolate`.
struct Levels {
    decode: Decode,
    steps: Steps,
    /// The process planes, and the rounding to a level.
    channels: usize,
    eight: fn(u16) -> u8,
    /// The settings of the draw's map, and its places.
    colors: Colors,
    slots: usize,
    /// The fork each worker clones, once a row is converted.
    fork: OnceLock<Mutex<ImageFork>>,
}

impl Levels {
    fn new(
        dev: &Device<'_>,
        decode: &Decode,
        colors: &Colors,
        layout: &Layout,
        floors: bool,
    ) -> Levels {
        let (channels, eight): (usize, fn(u16) -> u8) =
            match dev.converter.as_ref().map(|c| (c.target(), c)) {
                Some((ifpdf_color::Target::MaskGray, _)) => (1, quant::eight),
                Some((ifpdf_color::Target::Process(group), _)) => {
                    (group.channels(), quant::device_eight)
                }
                Some((ifpdf_color::Target::Planes, c)) => {
                    (c.output_space().channels(), quant::device_eight)
                }
                None => (0, quant::eight),
            };
        Levels {
            decode: decode.clone(),
            steps: Steps {
                hival: None,
                exact16: false,
                eight: false,
                round16: false,
                raw16: false,
                floors,
                sample: match layout.bits {
                    8 => usize::from(layout.components),
                    _ => 0,
                },
            },
            channels: channels.min(colors.planes),
            eight,
            colors: colors.fresh(1),
            slots: colors.state.len(),
            fork: OnceLock::new(),
        }
    }

    /// The levels of the samples of `row` from number `first` on, by component into `out`; 0 at a
    /// sample without an ink.
    fn fill<S: InkSource>(
        &self,
        source: &mut S,
        colors: &mut Colors,
        (row, first): (&[u8], u32),
        ink: &OnceLock<(Vec<u16>, Vec<bool>)>,
        out: &mut [u16],
    ) -> Result<(), S::Error> {
        let mut sampler = Sampler {
            decode: &self.decode,
            key: None,
            steps: self.steps,
            numbers: vec![0f32; colors.comps],
            memo: None,
            differs: false,
            log: None,
        };
        let width = out.len() / self.channels.max(1);
        for n in 0..width {
            let i = first.saturating_add(n as u32);
            let (outcome, _) = sampler.outcome(source, colors, row, i, 0)?;
            let values = match outcome {
                Outcome::Slot(k) => {
                    let (values, mask) = colors.slot(k);
                    if ink.get().is_none() {
                        let _ = ink.set((values.to_vec(), mask.to_vec()));
                    }
                    values
                }
                _ => &[],
            };
            for c in 0..self.channels {
                if let Some(slot) = out.get_mut(c * width + n) {
                    *slot = values.get(c).map_or(0, |&v| u16::from((self.eight)(v)));
                }
            }
        }
        Ok(())
    }

    /// [`palette_tables`] of the levels of the entries.
    fn palette(
        &self,
        dev: &mut Device<'_>,
        colors: &mut Colors,
        (palette, comps, entries): (&[u8], usize, usize),
        ink: &OnceLock<(Vec<u16>, Vec<bool>)>,
    ) -> Result<Vec<[u8; 256]>, Error> {
        let mut tables = vec![[0u8; 256]; self.channels];
        let mut numbers = vec![0f32; comps];
        for v in 0..256usize {
            let entry = v.min(entries.saturating_sub(1));
            if entry == v {
                for (c, n) in numbers.iter_mut().enumerate() {
                    *n = Decode::byte_number(palette.get(v * comps + c).copied().unwrap_or(0));
                }
                let Some(k) = colors.get(dev, &numbers)? else {
                    continue;
                };
                let (values, mask) = colors.slot(k);
                if ink.get().is_none() {
                    let _ = ink.set((values.to_vec(), mask.to_vec()));
                }
                for (table, &value) in tables.iter_mut().zip(values) {
                    if let Some(level) = table.get_mut(v) {
                        *level = (self.eight)(value);
                    }
                }
            } else {
                for table in &mut tables {
                    table.copy_within(entry..=entry, v);
                }
            }
        }
        Ok(tables)
    }

    /// The bytes of a map of a worker.
    fn bytes(&self) -> u64 {
        let c = &self.colors;
        (self.slots as u64).saturating_mul((c.comps * 4 + c.planes * 3 + 1) as u64)
    }

    /// The fork of the workers, where the colours so far are plain ([`RowColors::start`]).
    fn send(&self, dev: &mut Device<'_>, colors: &Colors) -> bool {
        if colors.plain != Some(true) || dev.ahead_workers() == 0 {
            return false;
        }
        let fork = dev.converter.as_mut().and_then(|converter| {
            converter.with_default_mark(colors.default_in_mask, |converter| {
                converter.image_fork(
                    &colors.space,
                    &colors.scratch,
                    colors.intent,
                    colors.flag,
                    0,
                    colors.padded,
                    colors.exact,
                    true,
                )
            })
        });
        fork.is_some_and(|fork| self.fork.set(Mutex::new(fork)).is_ok())
    }
}

impl Planes {
    /// [`Planes::fill`] on the calling thread, which converts with the map `colors` of the draw.
    fn draw(
        &self,
        dev: &mut Device<'_>,
        colors: &mut Option<&mut Colors>,
        (row, first): (&[u8], u32),
        out: &mut [u16],
    ) -> Result<(), Error> {
        let (By::Levels(levels), Some(colors)) = (&self.by, colors) else {
            self.fill(row, first, out);
            return Ok(());
        };
        if let Some(converter) = dev.converter.as_mut() {
            converter.image_row_begin();
        }
        let done = levels.fill(dev, colors, (row, first), &self.ink, out);
        if let Some(converter) = dev.converter.as_mut() {
            converter.image_row_end();
        }
        done
    }

    /// The planes of [`Planes::columns`] of a row into `out`; the first of these samples is number
    /// `first` of `row`.
    fn fill(&self, row: &[u8], first: u32, out: &mut [u16]) {
        for (c, plane) in out.chunks_exact_mut(self.columns.len().max(1)).enumerate() {
            match &self.by {
                By::Decode(decode) => decode.filter_plane(row, first, c, plane),
                By::Tables(tables) => {
                    if let Some(table) = tables.get(c) {
                        table_plane(row, self.bits, first, table, plane);
                    }
                }
                // By a fork or the converter: [`Levels::fill`].
                By::Levels(_) => {}
            }
        }
    }

    /// The bytes of a row that hold the columns, from a whole pixel at a whole byte on.
    fn bytes(&self) -> std::ops::Range<usize> {
        let start = (self.columns.start / 8 * 8) as usize * self.pixel / 8;
        start..(self.columns.end as usize * self.pixel).div_ceil(8)
    }
}

/// The rows of an image or a stencil mask through its filter: `paint` gets each output row and its
/// number, in order. Where they go ahead ([`Batch`]), the pass along the rows is the workers'; all
/// that is counted is then counted at the same row as here. With `colors`, the map of an image
/// converted first, the first row is this thread's: it tells whether the colours may go ahead.
#[allow(clippy::too_many_arguments)]
fn filtered_rows(
    dev: &mut Device<'_>,
    opened: &mut Reader<'_>,
    mut filter: Filter,
    planes: Planes,
    mut colors: Option<&mut Colors>,
    work: &mut Data,
    mut paint: impl FnMut(&mut Device<'_>, u32, &[u16]) -> Result<(), Error>,
) -> Result<(), Error> {
    let comps = filter.along().components();
    let mut input = filter_row(dev, &filter, comps, filter.memory())?;
    opened.room(dev);
    let needs = filter.needs();
    let planes = Arc::new(planes);
    let mut later = matches!(planes.by, By::Levels(_));
    let mut batch = match later {
        true => None,
        false => Batch::new(dev, &filter, &planes),
    };
    let mut failure: Option<Error> = None;
    let notes = opened.rows_wanted(work, filter_wanted(&needs), |j, row| {
        // The cancel flag, once per source row, one the filter does not read too, and in
        // [`filter_row_out`].
        if dev.cancel.is_cancelled() {
            failure = Some(Error::Cancelled);
            return Flow::Stop;
        }
        if !needs.contains(&j) {
            return Flow::Continue;
        }
        let done = match &mut batch {
            Some(batch) => {
                batch.add(j, row);
                match batch.count == batch.go.rows || j + 1 == needs.end {
                    true => batch.draw(dev, &mut filter, &mut colors, &mut input, &mut paint),
                    false => Ok(()),
                }
            }
            None => {
                let from = (row, planes.columns.start);
                let done = planes
                    .draw(dev, &mut colors, from, &mut input)
                    .and_then(|()| push_row(dev, &mut filter, j, Row::Planes(&input), &mut paint));
                if std::mem::take(&mut later)
                    && done.is_ok()
                    && let (By::Levels(levels), Some(colors)) = (&planes.by, colors.as_deref())
                    && levels.send(dev, colors)
                {
                    batch = Batch::new(dev, &filter, &planes);
                }
                done
            }
        };
        if let Err(error) = done {
            failure = Some(error);
            return Flow::Stop;
        }
        Flow::Continue
    });
    // The rows of data that ended inside a batch.
    if failure.is_none()
        && let Some(batch) = &mut batch
    {
        failure = (batch.draw(dev, &mut filter, &mut colors, &mut input, &mut paint)).err();
    }
    opened.spent(dev);
    let done = filter.work();
    let memory = filter.memory() + batch.as_ref().map_or(0, Batch::memory);
    if failure.is_none()
        && let Err(error) = charge(dev, done)
    {
        failure = Some(error);
    }
    finish(dev, notes, failure, memory)
}

/// An input row of a filter.
enum Row<'a> {
    /// Its samples by component.
    Planes(&'a [u16]),
    /// What [`Along::row`] made of them.
    Made(&'a [u8]),
}

/// The input row `j` into the filter and each output row it completes to `paint`, up to an error.
fn push_row(
    dev: &mut Device<'_>,
    filter: &mut Filter,
    j: u32,
    row: Row<'_>,
    paint: &mut impl FnMut(&mut Device<'_>, u32, &[u16]) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut inner: Option<Error> = None;
    let emit = |out_row: u32, out: &[u16]| {
        inner = paint(dev, out_row, out).err();
        go_on(&inner)
    };
    let pushed = match row {
        Row::Planes(planes) => filter.push_planes(j, planes, emit),
        Row::Made(made) => filter.push_made(j, made, emit),
    };
    match inner {
        Some(error) => Err(error),
        None => pushed.map_err(|error| dev.raster_error(error)),
    }
}

/// Consecutive rows of a filtered image that go to the workers together: the bytes of the columns
/// the filter reads.
struct Batch {
    go: Batches,
    rows: Arc<BatchRows>,
    /// The row in the image of the first one held, and the rows held.
    first: u32,
    count: u32,
}

/// The rows of a [`Batch`], which the threads share.
struct BatchRows {
    planes: Arc<Planes>,
    along: Arc<Along>,
    /// The bytes of a row held, and the place of the first column in them.
    bytes: std::ops::Range<usize>,
    at: u32,
    data: RwLock<Vec<u8>>,
}

impl Batch {
    /// `None`: the rows go one by one ([`Batches::new`]).
    fn new(dev: &mut Device<'_>, filter: &Filter, planes: &Arc<Planes>) -> Option<Batch> {
        let along = filter.along();
        let bytes = planes.bytes();
        let columns = planes.columns.len() as u64;
        // A sample costs far less than one of a colour or a mesh: chunks of 65,536 of them. One
        // that is converted is a colour.
        let (samples, map) = match &planes.by {
            By::Levels(levels) => (columns * 8, levels.bytes()),
            _ => (columns, 0),
        };
        let measure = Measure {
            samples: Some((samples / 8).max(1)),
            row: along.len() as u64,
            worker: columns * along.components() as u64 * size_of::<u16>() as u64 + map,
        };
        let row = (bytes.len() as u64, samples);
        let go = Batches::new(
            dev,
            filter.needs().len() as u32,
            row,
            measure,
            filter.memory(),
        )?;
        let data = Vec::with_capacity(bytes.len() * go.rows as usize);
        let rows = BatchRows {
            planes: Arc::clone(planes),
            along,
            bytes,
            at: planes.columns.start % 8,
            data: RwLock::new(data),
        };
        Some(Batch {
            go,
            rows: Arc::new(rows),
            first: 0,
            count: 0,
        })
    }

    fn memory(&self) -> u64 {
        self.rows.bytes.len() as u64 * u64::from(self.go.rows)
    }

    /// Row `j` after those held; the bytes it misses are 0.
    fn add(&mut self, j: u32, row: &[u8]) {
        if self.count == 0 {
            self.first = j;
        }
        self.count += 1;
        let bytes = &self.rows.bytes;
        let there = row
            .get(bytes.start..bytes.end.min(row.len()))
            .unwrap_or_default();
        let mut data = (self.rows.data.write()).unwrap_or_else(PoisonError::into_inner);
        data.extend_from_slice(there);
        data.resize(self.count as usize * bytes.len(), 0);
    }

    /// The rows held through the filter, in order: from the workers, or made here.
    fn draw(
        &mut self,
        dev: &mut Device<'_>,
        filter: &mut Filter,
        colors: &mut Option<&mut Colors>,
        input: &mut [u16],
        paint: &mut impl FnMut(&mut Device<'_>, u32, &[u16]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let count = std::mem::take(&mut self.count);
        let mut ahead = self.go.start(dev, count, Arc::clone(&self.rows));
        let done = (0..count).try_for_each(|k| {
            if dev.cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            let made = ahead.as_mut().and_then(|ahead| ahead.take(k));
            let row = match &made {
                Some((made, marks)) => {
                    if let Some(converter) = dev.converter.as_mut()
                        && *marks != 0
                    {
                        converter.add_image_marks(*marks);
                    }
                    Row::Made(made)
                }
                None => {
                    let rows = Arc::clone(&self.rows);
                    rows.with(k, |row| {
                        rows.planes.draw(dev, colors, (row, rows.at), input)
                    })?;
                    // What a worker calls an event ([`RowColors::met`]).
                    if colors.as_ref().is_some_and(|c| c.plain == Some(false))
                        && let Some(ahead) = ahead.as_mut()
                    {
                        ahead.give_up();
                    }
                    Row::Planes(input)
                }
            };
            push_row(dev, filter, self.first + k, row, paint)
        });
        ahead::colors::end(dev, ahead);
        (self.rows.data.write())
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        done
    }
}

impl BatchRows {
    /// `make` of the bytes of row `k` of the batch.
    fn with<T>(&self, k: u32, make: impl FnOnce(&[u8]) -> T) -> T {
        let data = (self.data.read()).unwrap_or_else(PoisonError::into_inner);
        let start = k as usize * self.bytes.len();
        let row = data.get(start..start + self.bytes.len());
        make(row.unwrap_or_default())
    }
}

impl Make for Arc<BatchRows> {
    /// The samples of a row by component, and what converts them.
    type Worker = (Vec<u16>, Option<(ImageFork, Colors)>);
    /// What [`Along::row`] made, and [`ImageFork::take_marks`].
    type Row = (Vec<u8>, u16);

    fn worker(&self) -> Self::Worker {
        let input = vec![0; self.planes.columns.len() * self.along.components()];
        let fork = match &self.planes.by {
            By::Levels(levels) => levels.fork.get().map(|fork| {
                let fork = fork.lock().unwrap_or_else(PoisonError::into_inner);
                (fork.clone(), levels.colors.fresh(levels.slots))
            }),
            _ => None,
        };
        (input, fork)
    }

    fn row(&self, (input, fork): &mut Self::Worker, k: u32) -> Option<(Vec<u8>, u16)> {
        let marks = self.with(k, |row| match (&self.planes.by, fork) {
            (By::Levels(levels), Some((fork, colors))) => {
                (levels.fill(fork, colors, (row, self.at), &self.planes.ink, input)).ok()?;
                Some(fork.take_marks())
            }
            (By::Levels(_), None) => None,
            _ => {
                self.planes.fill(row, self.at, input);
                Some(0)
            }
        })?;
        let mut out = vec![0; self.along.len()];
        self.along.row(input, &mut out);
        Some((out, marks))
    }
}

/// The entries of the palette of an Indexed image as the inputs of the filter (§4.4 item 1): for
/// each component of the base, that of each number a sample may hold, the last one past the end.
/// Memory before the allocation, beyond `extra`.
fn palette_tables(
    dev: &mut Device<'_>,
    palette: &[u8],
    comps: usize,
    entries: usize,
    extra: u64,
) -> Result<Vec<[u8; 256]>, Error> {
    hold(dev, extra, (comps as u64).saturating_mul(256))?;
    let entry = |c: usize, v: usize| {
        let at = v.min(entries.saturating_sub(1)) * comps + c;
        palette.get(at).copied().unwrap_or(0)
    };
    Ok((0..comps)
        .map(|c| std::array::from_fn(|v| entry(c, v)))
        .collect())
}

/// The output columns of the filter painted between two looks at the cancel flag.
const CANCEL_COLUMNS: usize = 4096;

/// An output row of a filter, `paint` for each of its columns (its place in the row and its
/// number). The cancel flag is asked before every [`CANCEL_COLUMNS`] of them: one source row of an
/// enlargement gives many output rows, and a row of a sheet is long.
fn filter_row_out(
    dev: &mut Device<'_>,
    cols: &std::ops::Range<u32>,
    mut paint: impl FnMut(&mut Device<'_>, usize, u32) -> Result<(), Error>,
) -> Result<(), Error> {
    for (n, col) in cols.clone().enumerate() {
        if n % CANCEL_COLUMNS == 0 && dev.cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        paint(dev, n, col)?;
    }
    Ok(())
}

/// The push of a filter goes on while no output row failed.
fn go_on(failure: &Option<Error>) -> ControlFlow<()> {
    match failure {
        Some(_) => ControlFlow::Break(()),
        None => ControlFlow::Continue(()),
    }
}

/// The rows [`Reader::rows_wanted`] is to give a filter that reads the rows `needs`, of those
/// the data hold.
fn filter_wanted(
    needs: &std::ops::Range<u32>,
) -> impl FnOnce(u64) -> Option<Option<(u32, u32)>> + use<> {
    let needs = (needs.start, needs.end);
    move |rows| skew_wanted(needs, u32::try_from(rows).unwrap_or(u32::MAX))
}

/// The sample `x` of the row `row` at 1–8 bits (one component).
fn sample(row: &[u8], x: u32, bits: u8) -> u32 {
    let bits = u32::from(bits.clamp(1, 8));
    let bit = x as usize * bits as usize;
    let byte = u32::from(row.get(bit / 8).copied().unwrap_or(0));
    let shift = 8 - bits - (bit % 8) as u32;
    (byte >> shift) & ((1 << bits) - 1)
}

/// The filter within the remainder of the page work and memory (beyond the `held` bytes of the
/// image).
fn new_filter(
    dev: &Device<'_>,
    spec: &FilterSpec,
    cols: std::ops::Range<u32>,
    rows: std::ops::Range<u32>,
    held: u64,
) -> Result<Filter, Error> {
    let mut limits = dev.raster_limits();
    limits.memory = limits.memory.saturating_sub(held);
    Filter::new(spec, cols, rows, &FilterRules::default(), &limits).map_err(|e| dev.raster_error(e))
}

// ---------- ImageMask ----------

/// `ImageMask` (§5.1, §4.3): the fill colour of the state by the same conversion as for a path, OPM
/// from the state (M5); it paints a sample with the number 0 by `/Decode`.
#[allow(clippy::too_many_arguments)]
fn stencil(
    dev: &mut Device<'_>,
    state: &GState<'_>,
    image: &Image,
    opened: &mut Reader<'_>,
    layout: &Layout,
    ctm: &[f32; 6],
    area: &Arc<Area>,
    visible: PixelRect,
    work: &mut Data,
    used_before: bool,
) -> Result<(), Error> {
    // A tiling pattern: the samples are not painted but accumulate a region (`span`).
    let collecting = dev.tiling_collecting();
    if !collecting && !dev.color(state)? {
        return Ok(());
    }
    let mut values = dev.ink.values.clone();
    // The fill colour of a stencil mask is a solid paint on the screen input.
    dev.plate_screen(&mut values, ScreenValue::Solid);
    let mask = dev.mask.clone();
    let decode = opened.decode().clone();
    let paints = |row: &[u8], i: u32| -> bool {
        let mut number = [0f32; 1];
        decode.numbers(row, i, &mut number);
        number[0] == 0.0
    };
    let filter = stencil_filter(dev);
    let smoothed = mask_smoothed(filter, image, layout, ctm);
    let whole = unreduced(ctm, layout.width, layout.height);
    // Collected for a pattern, it opens no object of the compositor: the mask of the state, under
    // which the tiles are painted, is asked for here.
    let held = collecting
        && state
            .soft_mask
            .as_ref()
            .is_some_and(|holder| dev.compose_holds_mask(holder));
    // gs fits a 1-sample-wide/high stencil mask only when it is not the first object under
    // the state soft mask.
    let later = (layout.width == 1 || layout.height == 1) && used_before;
    let placed = context(dev, Drawn::Stencil, whole, held, later)?;
    let offset = dev.offset();
    let [joint_x, joint_y] = dev.tile_joints();
    let lay = |place: Context| {
        Placement::new(
            ctm,
            layout.width,
            layout.height,
            Branch::Mono,
            Kind::Stencil,
            place,
            &Rules::default(),
        )
        .with_offset(offset.0, offset.1)
        .with_joints(joint_x, joint_y)
    };
    let placement = lay(placed.at);
    let centres = by_centres(dev);
    // By the centres no reduction is averaged without the key.
    let asked = !centres || image.interpolate;
    let mut interp = placement_filter(filter, image, &placement, false).filter(|_| asked);
    // The stencil coverage by the filter (§4.4 item 7) under transparency has no description, and
    // [`coverage`] writes past the compositor: the gate is the filter itself, not the key, so that no
    // mask goes there without a note. `/Interpolate` is a hint (ISO 32000-2 8.9.5.3, Table 87): the
    // mask is drawn without the filter and without the smoothing enlargement, by the standard.
    //
    let mut smoothed = smoothed;
    let switched =
        dev.composing() && filter == ImageFilter::Document && (smoothed || interp.is_some());
    if switched {
        push(&mut dev.images.notes.standard, INTERPOLATE_OFF.into());
        interp = None;
        smoothed = false;
    }
    if smoothed {
        return draw_upscaled_mask(
            dev, filter, opened, layout, ctm, placed, &values, &mask, area, visible, work, &decode,
        );
    }
    // A mask that the filter draws keeps its placement.
    let greatest = filter == ImageFilter::Greatest;
    let (place, placement) = if greatest || centres && interp.is_none() {
        (placed.centres(), lay(Context::Centres))
    } else {
        (placed.kept(), placement)
    };
    dev.tile_sampled(&placement, interp.as_ref());
    let gs_place = Place {
        gs: place.gs.filter(|_| !greatest),
        ..place
    };
    note_mask_fit(dev, gs_place, &visible, lay, |at, placement| {
        // Without the filter by a record of its own: the placements alone.
        if at == Context::Centres || centres && switched {
            return None;
        }
        placement_filter(filter, image, placement, false)
    });
    if let Some(interp) = interp {
        let vis = window_part(dev, area, visible.intersect(&interp.rect))?;
        return mask_coverage(
            dev,
            opened,
            layout.width,
            layout.height,
            &interp,
            &values,
            &mask,
            area,
            vis,
            work,
            // 255 at a sample that paints.
            &std::array::from_fn(|v| match v {
                0 | 1 if paints(&[(v as u8) << 7], 0) => 255,
                _ => 0,
            }),
        );
    }
    if greatest {
        let vis = window_part(dev, area, visible.intersect(&placement.met_bounds()))?;
        // A region takes no ink: the colour in hand is that of an earlier object.
        let ink = match collecting {
            true => (&[0][..], &[true][..]),
            false => (&*values, &*mask),
        };
        let towards = dev.compose_towards(ink.0.len());
        let place = greatest::Place {
            placement: &placement,
            held: match placement.orientation {
                Orientation::Skew => dev.pass_part(vis),
                _ => vis,
            },
            area,
            least: &towards.least,
            light: (!towards.whole).then_some(towards.light),
            bits: layout.bits,
            by_row: false,
            open: None,
        };
        opened.room(dev);
        let (notes, failure) = greatest::stencil(dev, opened, work, &place, (&decode, ink));
        opened.spent(dev);
        return finish(dev, notes, failure, 0);
    }
    let vis = window_part(dev, area, visible.intersect(&placement.bounds()))?;
    // The runs of an upright mask; not while a tiling region is collected.
    let runs = (!collecting && !by_span(dev) && !vis.is_empty())
        .then(|| raw::MaskRuns::new(&placement, &vis, layout.bits, &decode))
        .flatten();
    let mut failure: Option<Error> = None;
    opened.room(dev);
    let notes = opened.rows(work, |j, row| {
        if failure.is_some() || vis.is_empty() {
            return Flow::Continue;
        }
        // The cancel flag, once per source row: the rows of one image are one loop over a whole
        // plane in phase A, between two hand-overs of a window.
        if dev.cancel.is_cancelled() {
            failure = Some(Error::Cancelled);
            return Flow::Stop;
        }
        let by_runs = runs.as_ref().and_then(|runs| {
            let at = (&placement, &vis, &**area);
            runs.row(dev, at, (row, j), (&values, &mask))
        });
        let result = by_runs.unwrap_or_else(|| {
            stencil_row(dev, &placement, j, &vis, area, &values, &mask, |i| {
                paints(row, i)
            })
        });
        if let Err(error) = result {
            failure = Some(error);
            return Flow::Stop;
        }
        Flow::Continue
    });
    opened.spent(dev);
    finish(dev, notes, failure, 0)
}

/// The part of a stencil's visible box `vis` that its loop samples: cut to the window. The fill
/// colour is evaluated once, before the rows. The pieces of the clip `area` in it are charged here,
/// for every way of drawing a stencil.
fn window_part(dev: &mut Device<'_>, area: &Area, vis: PixelRect) -> Result<PixelRect, Error> {
    let held = if dev.cuttable() {
        dev.image_cut.take(vis)
    } else {
        vis
    };
    charge(dev, limits::clip_pieces(area, &held))?;
    Ok(held)
}

/// A stencil row by the nearest neighbour.
#[allow(clippy::too_many_arguments)]
fn stencil_row(
    dev: &mut Device<'_>,
    placement: &Placement,
    j: u32,
    vis: &PixelRect,
    area: &Area,
    values: &[u16],
    mask: &[bool],
    paints: impl Fn(u32) -> bool,
) -> Result<(), Error> {
    let left = dev.limits.work.saturating_sub(dev.spent.work);
    let mut inner: Option<Error> = None;
    let mut line = None;
    let spans = placement.row_spans(j, vis, left, |y, x0, x1, i| {
        // One row of a small mask covers many device rows: the cancel flag at each.
        if line.replace(y) != Some(y) && dev.cancel.is_cancelled() {
            inner = Some(Error::Cancelled);
        }
        if inner.is_none() && paints(i) {
            inner = span(dev, area, y, x0, x1, values, mask, None, None).err();
        }
    });
    match (spans, inner) {
        (_, Some(error)) => Err(error),
        (Ok(done), None) => charge(dev, done),
        (Err(error), None) => Err(dev.raster_error(error)),
    }
}

/// The input row `j` of the coverage filter (its samples `input` from the number `start`) and the
/// output rows it completes, painted.
fn cover_row(
    dev: &mut Device<'_>,
    filter: &mut Filter,
    (interp, cols): (&Interpolation, &std::ops::Range<u32>),
    (j, start, input): (u32, u32, &[u16]),
    (values, mask): (&[u16], &[bool]),
    area: &Area,
) -> Result<(), Error> {
    let mut inner: Option<Error> = None;
    let pushed = filter.push_window(j, start, input, |out_row, out| {
        inner = cover_out(dev, (interp, cols), (out_row, out), (values, mask), area).err();
        go_on(&inner)
    });
    match inner {
        Some(error) => Err(error),
        None => pushed.map_err(|error| dev.raster_error(error)),
    }
}

/// An output row of the coverage filter, painted.
fn cover_out(
    dev: &mut Device<'_>,
    (interp, cols): (&Interpolation, &std::ops::Range<u32>),
    (out_row, out): (u32, &[u16]),
    (values, mask): (&[u16], &[bool]),
    area: &Area,
) -> Result<(), Error> {
    filter_row_out(dev, cols, |dev, n, col| {
        let (x, y) = interp.device(col, out_row);
        let a = out.get(n).copied().unwrap_or(0).min(255) as u8;
        coverage(dev, area, y, x, a, values, mask)
    })
}

/// The `ImageMask` coverage by the filter (§4.4 item 7): the input — 255 at a painting sample, the
/// output — the coverage a, blended with the fill colour, in the part `vis` of the output.
/// `table` — the input of a sample 0 and of a sample 1.
#[allow(clippy::too_many_arguments)]
fn mask_coverage(
    dev: &mut Device<'_>,
    opened: &mut Reader<'_>,
    width: u32,
    height: u32,
    interp: &Interpolation,
    values: &[u16],
    mask: &[bool],
    area: &Area,
    vis: PixelRect,
    work: &mut Data,
    table: &[u8; 256],
) -> Result<(), Error> {
    let spec = cover_spec(width, height, interp);
    let (cols, rows) = interp.ranges(&vis);
    let filter = new_filter(dev, &spec, cols.clone(), rows, 0)?;
    let planes = Planes {
        by: By::Tables(vec![*table]),
        bits: 1,
        pixel: 1,
        columns: filter.columns(),
        ink: Arc::default(),
    };
    filtered_rows(
        dev,
        opened,
        filter,
        planes,
        None,
        work,
        |dev, out_row, out| cover_out(dev, (interp, &cols), (out_row, out), (values, mask), area),
    )
}

/// An `ImageMask` with `/Interpolate` at s > 2 (§4.3): the whole mask, a smoothing enlargement into
/// 4w × 4h, then by §2 — by the nearest neighbour (skew, the output exactly 4w × 4h, a zero output;
/// where `filter`, the choice of [`stencil_filter`], is `OffMasksSmoothed` every placement, a
/// reduction included) or by the filter coverage; with the filter, a reduction of the mask 4w × 4h
/// (2 < s < 4) — R7+.
#[allow(clippy::too_many_arguments)]
fn draw_upscaled_mask(
    dev: &mut Device<'_>,
    filter: ImageFilter,
    opened: &mut Reader<'_>,
    layout: &Layout,
    ctm: &[f32; 6],
    placed: Placed,
    values: &[u16],
    mask: &[bool],
    area: &Area,
    visible: PixelRect,
    work: &mut Data,
    decode: &Decode,
) -> Result<(), Error> {
    let (w, h) = (layout.width, layout.height);
    let (big_w, big_h) = (u64::from(w) * 4, u64::from(h) * 4);
    let output = big_w.div_ceil(8).saturating_mul(big_h);
    // The ×16 enlargement — before the allocation (A5); of the whole mask, whatever part is made.
    if output > dev.limits.image_bytes || big_w > u64::from(u32::MAX) || big_h > u64::from(u32::MAX)
    {
        return Err(Error::Limit {
            what: "image_bytes",
            need: output,
            limit: dev.limits.image_bytes,
        });
    }
    let offset = dev.offset();
    let [joint_x, joint_y] = dev.tile_joints();
    let lay = |place: Context| {
        Placement::new(
            ctm,
            big_w as u32,
            big_h as u32,
            Branch::Mono,
            Kind::Stencil,
            place,
            &Rules::default(),
        )
        .with_offset(offset.0, offset.1)
        .with_joints(joint_x, joint_y)
    };
    let big = lay(placed.at);
    // Without a filter the 4w × 4h samples go to the nearest, at a reduction too, as gs.
    let filtered = |big: &Placement| match filter {
        ImageFilter::Document => big.interpolates(true),
        ImageFilter::Off | ImageFilter::OffMasksSmoothed | ImageFilter::Greatest => None,
    };
    let interp = filtered(&big);
    // A mask that the filter draws keeps its placement.
    let (place, big) = if by_centres(dev) && interp.is_none() {
        (placed.centres(), lay(Context::Centres))
    } else {
        (placed.kept(), big)
    };
    dev.tile_sampled(&big, interp.as_ref());
    note_mask_fit(dev, place, &visible, lay, |at, big| {
        filtered(big).filter(|_| at != Context::Centres)
    });
    if interp.as_ref().is_some_and(Interpolation::shrinks) {
        dev.images.not_ready(
            "mask downscale 4w × 4h (ImageMask with /Interpolate at 2 < s < 4, §4.4 'Not checked')",
        );
        return Ok(());
    }
    // The enlarged rows and columns that the paint reads, of the part of the page visible in the
    // window.
    let bounds = (interp.as_ref()).map_or_else(|| big.bounds(), |interp| interp.rect);
    let vis = window_part(dev, area, visible.intersect(&bounds))?;
    let cover = (interp.as_ref()).map(|interp| {
        let spec = cover_spec(big_w as u32, big_h as u32, interp);
        (spec, interp.ranges(&vis))
    });
    let (rows, columns) = match &cover {
        Some((spec, (cols, rows))) => spec.reads(cols, rows, &FilterRules::default()),
        None => {
            let (j0, j1) = big.rows_meeting(&vis);
            (j0..j1, 0..big_w as u32)
        }
    };
    let mut part = MaskPart::new((w, h, layout.row_bytes), &rows, &columns);
    let (input, output) = part.bytes();
    hold(dev, 0, input.saturating_add(output))?;
    // The work of the smoothing enlargement, 16 output samples for a sample, before
    // decompression.
    charge(dev, part.samples().saturating_mul(16))?;
    // Short data: gs uses the present part of the incomplete row (after the bytes before
    // `endstream`, rule T) and takes every missing sample as 1; drawn so, the E1 kind in `drawn`.
    //
    let mut cancelled = false;
    opened.room(dev);
    let notes = opened.rows_padded(work, 0xFF, |j, row| {
        cancelled = dev.cancel.is_cancelled();
        if cancelled {
            return Flow::Stop;
        }
        part.take(j, row);
        Flow::Continue
    });
    opened.spent(dev);
    if cancelled {
        return Err(Error::Cancelled);
    }
    let notes = match notes {
        Ok(notes) => notes,
        Err(error) => return refused(dev, error),
    };
    dev.images.add(notes);
    // The first block before the filter: a mask of one block gives its input back first, so the
    // two are never held beside the filter.
    let mut blocks = part.blocks();
    let mut first = blocks.next().map(|block| (part.enlarged(&block), block));
    if blocks.len() == 0 {
        part.bits = Vec::new();
        release(dev, input);
    }
    let mut cover = match cover {
        Some((spec, (cols, rows))) => {
            let filter = new_filter(dev, &spec, cols.clone(), rows, 0)?;
            let line = filter_row(dev, &filter, 1, filter.memory())?;
            let columns = filter.columns();
            Some((filter, cols, columns, line))
        }
        None => None,
    };
    let shift = part.shift();
    let paints = |row: &[u8], i: u32| -> bool {
        let mut number = [0f32; 1];
        decode.numbers(row, i - shift, &mut number);
        number[0] == 0.0
    };
    while let Some((scaled, block)) = first
        .take()
        .or_else(|| blocks.next().map(|block| (part.enlarged(&block), block)))
    {
        // The cancel flag at each block ([`MaskPart::blocks`]) and each of its rows.
        for (j, row) in (block.start * 4..).zip(scaled.chunks(part.out_row().max(1))) {
            if dev.cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            if !rows.contains(&j) {
                continue;
            }
            match (&interp, cover.as_mut()) {
                (Some(interp), Some((filter, cols, columns, line))) => {
                    for (i, slot) in (columns.start..).zip(line.iter_mut()) {
                        *slot = if paints(row, i) { 255 } else { 0 };
                    }
                    cover_row(
                        dev,
                        filter,
                        (interp, cols),
                        (j, columns.start, line),
                        (values, mask),
                        area,
                    )?;
                }
                _ => stencil_row(dev, &big, j, &vis, area, values, mask, |i| paints(row, i))?,
            }
        }
    }
    let Some((filter, ..)) = cover else {
        return Ok(());
    };
    let now = dev
        .memory_now()
        .saturating_add(dev.images.held)
        .saturating_add(filter.memory());
    dev.spent.memory = dev.spent.memory.max(now);
    charge(dev, filter.work())
}

/// The filter of a mask's coverage: `width` x `height` samples to the pixels of `interp`.
fn cover_spec(width: u32, height: u32, interp: &Interpolation) -> FilterSpec {
    FilterSpec {
        x: Axis {
            n: width,
            m: interp.wout,
        },
        y: Axis {
            n: height,
            m: interp.hout,
        },
        components: 1,
        depth: Depth::Byte,
        target: Target::Mask,
        reverse_row: interp.reverse_row,
    }
}

/// The part of a stencil mask that [`draw_upscaled_mask`] enlarges, by blocks of rows.
struct MaskPart {
    /// The mask's rows whose enlarged rows are read.
    rows: std::ops::Range<u32>,
    /// The mask's rows kept: `rows` and the [`MaskPart::REACH`] rows on each side.
    kept: std::ops::Range<u32>,
    /// The bytes of a mask's row kept: those of the enlarged columns that are read and one on each
    /// side, which holds the samples the outermost ones see. Whole bytes, as the enlargement of a
    /// sample depends on its place in its byte (§4.3).
    columns: std::ops::Range<usize>,
    /// The samples in the kept bytes of a row, without the padding bits of the mask's last byte.
    width: u32,
    bits: Vec<u8>,
}

impl MaskPart {
    /// The rows and columns of samples around one that decide its enlargement (§4.3: a window of
    /// 5 x 5).
    const REACH: u32 = 2;
    /// The samples of a block, at least [`MaskPart::ROWS`] rows of them.
    const BLOCK: u32 = 1 << 18;
    /// The least rows of a block: the rows of [`MaskPart::REACH`] around it are enlarged twice.
    const ROWS: u32 = 128;

    /// The part of a mask of `width` x `height` samples, `row_bytes` bytes a row, for the enlarged
    /// `rows` and `columns`.
    fn new(
        (width, height, row_bytes): (u32, u32, usize),
        rows: &std::ops::Range<u32>,
        columns: &std::ops::Range<u32>,
    ) -> MaskPart {
        if rows.is_empty() || columns.is_empty() {
            return MaskPart {
                rows: 0..0,
                kept: 0..0,
                columns: 0..0,
                width: 0,
                bits: Vec::new(),
            };
        }
        let rows = rows.start / 4..rows.end.div_ceil(4);
        let from = (columns.start as usize / 32).saturating_sub(1);
        let to = (columns.end.div_ceil(32) as usize + 1).min(row_bytes);
        MaskPart {
            kept: rows.start.saturating_sub(Self::REACH)
                ..rows.end.saturating_add(Self::REACH).min(height),
            rows,
            columns: from..to,
            width: width.min(to as u32 * 8) - from as u32 * 8,
            bits: Vec::new(),
        }
    }

    /// The bytes of the kept rows and those of the largest enlarged block.
    fn bytes(&self) -> (u64, u64) {
        let input = self.columns.len() as u64 * u64::from(self.kept.end - self.kept.start);
        let rows = self.blocks().map(|block| self.around(&block).len() as u64);
        (input, rows.max().unwrap_or(0) * 4 * self.out_row() as u64)
    }

    /// The samples enlarged, without those of the rows around a block.
    fn samples(&self) -> u64 {
        u64::from(self.width) * self.rows.len() as u64
    }

    /// The enlarged columns before the kept ones.
    fn shift(&self) -> u32 {
        self.columns.start as u32 * 32
    }

    /// The bytes of an enlarged row.
    fn out_row(&self) -> usize {
        (4 * self.width as usize).div_ceil(8)
    }

    /// The row `j` of the mask.
    fn take(&mut self, j: u32, row: &[u8]) {
        if self.kept.contains(&j) {
            self.bits
                .extend_from_slice(row.get(self.columns.clone()).unwrap_or_default());
        }
    }

    /// The blocks of rows enlarged at once: each a bounded cost between two looks at the cancel
    /// flag, and memory for one of them. A part under two blocks is one.
    fn blocks(&self) -> impl ExactSizeIterator<Item = std::ops::Range<u32>> + use<> {
        let rows = self.rows.clone();
        let count = (Self::BLOCK / self.width.max(1)).max(Self::ROWS);
        let step = match rows.len() as u32 / 2 < count {
            true => (rows.len() as u32).max(1),
            false => count,
        };
        (rows.clone().step_by(step as usize)).map(move |a| a..a.saturating_add(step).min(rows.end))
    }

    /// The rows of `block` and those around it that decide its enlargement.
    fn around(&self, block: &std::ops::Range<u32>) -> std::ops::Range<u32> {
        block.start.saturating_sub(Self::REACH).max(self.kept.start)
            ..block.end.saturating_add(Self::REACH).min(self.kept.end)
    }

    /// The enlarged rows of `block`. Past the rows handed to the enlargement every sample is 1, as
    /// past the mask (§4.3): within the mask only the rows around the block see that, and they are
    /// dropped.
    fn enlarged(&self, block: &std::ops::Range<u32>) -> Vec<u8> {
        let stride = self.columns.len();
        let around = self.around(block);
        let at = |j: u32| (j - self.kept.start) as usize * stride;
        let bits = self.bits.get(at(around.start)..at(around.end));
        let mut scaled = ifpdf_image::upscale_mask(
            bits.unwrap_or_default(),
            self.width,
            around.len() as u32,
            stride,
        );
        let row = 4 * self.out_row();
        scaled.truncate((block.end - around.start) as usize * row);
        scaled.drain(..(block.start - around.start) as usize * row);
        scaled
    }
}

/// The flags that the device met without a census — the type in `lib.rs`.
#[allow(dead_code)]
type Unexpected = Features;

#[cfg(test)]
mod sweep;

#[cfg(test)]
mod held_tests {
    use super::{HELD_SPACES_BYTES, HeldSpaces};
    use ifpdf_content::ColorSpace;
    use std::sync::Arc;

    /// The page's held spaces give the kept space for the same profile and `n` (one preparation
    /// per page), another for another `n` or profile, and keep at most [`HELD_SPACES_BYTES`] of
    /// profiles while every profile still gets its space. Catches the table growing with every
    /// profile of the page, and a lookup that misses.
    #[test]
    fn held_spaces_are_shared_and_capped() {
        let mut held = HeldSpaces::default();
        let profile = vec![7u8; 1000];
        let first = held.space(&profile, 3);
        assert!(Arc::ptr_eq(&first, &held.space(&profile.clone(), 3)));
        assert!(!Arc::ptr_eq(&first, &held.space(&profile, 1)));
        let size = 1 << 20;
        for index in 0..2 * HELD_SPACES_BYTES / size {
            let mut other = vec![0u8; size];
            other[..8].copy_from_slice(&(index as u64).to_le_bytes());
            let space = held.space(&other, 3);
            assert!(
                matches!(&*space, ColorSpace::IccBased { profile, .. }
                    if profile.object() == Some(&ifpdf_model::Object::Str(other.clone()))),
                "{index}"
            );
            assert!(held.bytes <= HELD_SPACES_BYTES, "{index}: {}", held.bytes);
        }
        assert!(held.spaces.len() < 2 * HELD_SPACES_BYTES / size);
    }
}

/// The chunk layout of a record.
#[cfg(test)]
mod chunk_tests {
    use super::Kept;

    /// Pushes `height` rows of distinct bytes into a record of chunks of `chunk` bytes, reads each
    /// row back and gives the chunks' capacities; each chunk is full and was granted its capacity.
    fn layout(row_bytes: usize, height: u32, chunk: usize) -> Vec<usize> {
        let mut kept = Kept::new(row_bytes, height, chunk);
        let rows: Vec<Vec<u8>> = (0..height as usize)
            .map(|y| (0..row_bytes).map(|x| (y * row_bytes + x) as u8).collect())
            .collect();
        let mut asked = Vec::new();
        for row in &rows {
            assert!(kept.push(row, |b| {
                asked.push(b as usize);
                true
            }));
        }
        assert_eq!(kept.count, height);
        for (y, row) in rows.iter().enumerate() {
            assert_eq!(kept.row(y as u32), Some(row.as_slice()), "row {y}");
        }
        let capacities: Vec<usize> = kept.chunks.iter().map(Vec::capacity).collect();
        let lengths: Vec<usize> = kept.chunks.iter().map(Vec::len).collect();
        assert_eq!(lengths, capacities, "spare capacity");
        assert_eq!(asked, capacities, "a chunk not of its grant");
        assert_eq!(kept.bytes(), (row_bytes * height as usize) as u64);
        capacities
    }

    #[test]
    fn chunk_layout() {
        // (a) Two rows of 3 bytes per chunk of 7: four chunks of 6 bytes and a last one of 3.
        assert_eq!(layout(3, 9, 7), [6, 6, 6, 6, 3]);
        // (b) A row of 5 bytes longer than the chunk of 4: one row per chunk.
        assert_eq!(layout(5, 3, 4), [5, 5, 5]);
    }
}

#[cfg(test)]
mod marks_tests {
    use ifpdf_raster::{Area, PixelRect, Runs};

    use super::{
        Arc, Branch, Context, Edges, EntryInks, ImageDraw, ImageRow, JoinedInk, Kind, NO_ENTRY,
        ObjectWindow, Placement, RowMarks, RowSpans, Rules, Table, edge_piece, image_row_marks,
        row_marks,
    };
    use crate::device::compose::{JOINED_PIECE, JOINED_PIXELS, Source};

    /// The raster's columns in the sweep: a bitmap row of 8 bytes.
    const WIDTH: i32 = 64;
    const HEIGHT: i32 = 40;

    /// A fixed-seed xorshift64* stream.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
        }

        /// A value in `[lo, hi)`.
        fn range(&mut self, lo: i32, hi: i32) -> i32 {
            lo + (self.next() % u64::from((hi - lo).max(1) as u32)) as i32
        }

        fn one_in(&mut self, n: u64) -> bool {
            self.next().is_multiple_of(n)
        }
    }

    /// Every device row of `rows` walked, two [`edge_piece`] calls a row inside `top`, the oracle
    /// of [`row_marks`].
    fn walk(
        area: &Area,
        rows: (i32, i32),
        top: PixelRect,
        window: &dyn Fn(i32) -> Option<(i32, i32)>,
        spans: RowSpans<'_>,
        passes: &dyn Fn(u32) -> bool,
    ) -> (bool, Option<PixelRect>) {
        let mut any = false;
        let mut inside: Option<PixelRect> = None;
        for y in rows.0..rows.1 {
            let single;
            let spans: &[(i32, i32, u32)] = match spans {
                RowSpans::Shared(spans) => spans,
                RowSpans::One {
                    y0,
                    samples,
                    extent,
                } => match samples.get((y - y0) as usize).copied().flatten() {
                    Some(i) => {
                        single = [(extent.0, extent.1, i)];
                        &single
                    }
                    None => continue,
                },
            };
            let Some((lo, hi)) = window(y) else {
                continue;
            };
            if y >= top.y0 && y < top.y1 {
                let cols = (lo.max(top.x0), hi.min(top.x1));
                if let Some((a, _)) = edge_piece(area, y, spans, cols, passes, false)
                    && let Some((_, b)) = edge_piece(area, y, spans, cols, passes, true)
                {
                    inside = Some(match inside {
                        None => PixelRect {
                            x0: a,
                            y0: y,
                            x1: b,
                            y1: y + 1,
                        },
                        Some(r) => PixelRect {
                            x0: r.x0.min(a),
                            y0: r.y0,
                            x1: r.x1.max(b),
                            y1: y + 1,
                        },
                    });
                    any = true;
                    continue;
                }
            }
            if !any && edge_piece(area, y, spans, (lo, hi), passes, false).is_some() {
                any = true;
            }
        }
        (any, inside)
    }

    /// A random rectangle inside the raster, at times the whole of it.
    fn rect(rng: &mut Rng) -> PixelRect {
        if rng.one_in(3) {
            return PixelRect {
                x0: 0,
                y0: 0,
                x1: WIDTH,
                y1: HEIGHT,
            };
        }
        let (x0, y0) = (rng.range(0, WIDTH), rng.range(0, HEIGHT));
        PixelRect {
            x0,
            y0,
            x1: rng.range(x0, WIDTH + 1),
            y1: rng.range(y0, HEIGHT + 1),
        }
    }

    /// A clip of 0–3 runs a row: random runs, or a band whose edges slant across the rows.
    fn runs(rng: &mut Rng) -> Runs {
        let slant = rng.one_in(2);
        let (l, r) = (rng.range(0, WIDTH / 2), rng.range(WIDTH / 2, WIDTH));
        let (sl, sr) = (rng.range(-3, 4), rng.range(-3, 4));
        let (start, stop) = (
            rng.range(0, HEIGHT / 3),
            rng.range(2 * HEIGHT / 3, HEIGHT + 1),
        );
        let mut bits = vec![0u8; (HEIGHT * WIDTH / 8) as usize];
        for y in start..stop {
            let mut row: Vec<(i32, i32)> = Vec::new();
            if slant {
                let t = y - start;
                row.push((l + sl * t / 2, r + sr * t / 2));
                if rng.one_in(4) {
                    // A gap inside the band.
                    let g = rng.range(0, WIDTH);
                    let (a, b) = row[0];
                    row = vec![(a, g.min(b)), ((g + 3).max(a), b)];
                }
            } else {
                let mut x = rng.range(0, WIDTH / 3);
                for _ in 0..rng.range(0, 4) {
                    let end = x + rng.range(1, WIDTH / 4);
                    row.push((x, end));
                    x = end + rng.range(1, WIDTH / 6);
                }
            }
            for (a, b) in row {
                for x in a.max(0)..b.min(WIDTH) {
                    bits[(y * WIDTH / 8 + x / 8) as usize] |= 0x80 >> (x % 8);
                }
            }
        }
        Runs::from_bitmap(0, 0, WIDTH as u32, HEIGHT as u32, (WIDTH / 8) as u32, &bits)
    }

    /// The samples' `passes`: false at the ends of the order and in a stretch, else at random.
    fn passing(rng: &mut Rng, n: usize) -> Vec<bool> {
        let head = rng.range(0, 6) as usize;
        let tail = rng.range(0, 6) as usize;
        let gap = rng.range(0, n as i32) as usize;
        let gap_len = rng.range(0, 8) as usize;
        let mixed = rng.one_in(3);
        (0..n)
            .map(|k| {
                k >= head
                    && k + tail < n
                    && !(k >= gap && k < gap + gap_len)
                    && !(mixed && rng.one_in(3))
            })
            .collect()
    }

    /// [`row_marks`] against the walk of every row over a sweep of image rows: the clip a
    /// rectangle or 0–3 runs a row, slanted across the extent; a `Landscape` row (a sample per
    /// device row, `None` gaps) or a `Portrait` one (shared spans); `passes` false at the ends and
    /// in stretches; the top level's frame and the window's cut cutting rows and columns.
    #[test]
    fn marks_equal_the_row_walk() {
        let mut rng = Rng(0x5137_7277_0000_0002);
        // Cases reaching: a frame, `any` without a frame, no mark; a `Landscape` and a
        // `Portrait` frame; a frame whose least start is not on its first row, and one whose last
        // row is before the end of the kept rows inside `top`.
        let mut seen = [0u32; 7];
        for case in 0..4000 {
            let area = if rng.one_in(4) {
                Area::Rect(rect(&mut rng))
            } else {
                Area::Runs(runs(&mut rng))
            };
            let top = rect(&mut rng);
            let cut = (!rng.one_in(3)).then(|| rect(&mut rng));
            let window = move |y: i32| -> Option<(i32, i32)> {
                if !(0..HEIGHT).contains(&y) {
                    return None;
                }
                match cut {
                    Some(f) if y < f.y0 || y >= f.y1 => None,
                    Some(f) => Some((f.x0.max(0), f.x1.min(WIDTH))),
                    None => Some((0, WIDTH)),
                }
            };
            let r0 = rng.range(-2, HEIGHT / 2);
            let rows = (r0, rng.range(r0, HEIGHT + 3));
            let landscape = rng.one_in(2);
            let (samples, shared, pass);
            let spans = if landscape {
                let y0 = rows.0;
                let n = (rows.1 - rows.0).max(0) as usize;
                samples = (0..n as u32)
                    .map(|k| (!rng.one_in(6)).then_some(k))
                    .collect::<Vec<_>>();
                pass = passing(&mut rng, n);
                let e0 = rng.range(-4, WIDTH);
                RowSpans::One {
                    y0,
                    samples: &samples,
                    extent: (e0, rng.range(e0 + 1, WIDTH + 5)),
                }
            } else {
                let mut list = Vec::new();
                let mut x = rng.range(-4, WIDTH / 4);
                while x < WIDTH && list.len() < 8 {
                    let end = x + rng.range(1, WIDTH / 3);
                    list.push((x, end, list.len() as u32));
                    x = end + if rng.one_in(2) { 0 } else { rng.range(1, 6) };
                }
                shared = list;
                pass = passing(&mut rng, shared.len());
                RowSpans::Shared(&shared)
            };
            let passes = |i: u32| pass.get(i as usize).copied().unwrap_or(false);
            let got = row_marks(&area, rows, top, &window, spans, &passes);
            let want = walk(&area, rows, top, &window, spans, &passes);
            assert_eq!(got, want, "case {case}");
            let (any, inside) = want;
            seen[0] += u32::from(inside.is_some());
            seen[1] += u32::from(any && inside.is_none());
            seen[2] += u32::from(!any);
            if let Some(f) = inside {
                seen[3] += u32::from(landscape);
                seen[4] += u32::from(!landscape);
                let cols = window(f.y0).map(|(lo, hi)| (lo.max(top.x0), hi.min(top.x1)));
                let first = cols.and_then(|c| spans.piece(&area, f.y0, c, &passes, false));
                seen[5] += u32::from(first.is_some_and(|(a, _)| a > f.x0));
                let end = rows
                    .1
                    .min(top.y1)
                    .min(cut.map_or(HEIGHT, |c| c.y1))
                    .min(HEIGHT);
                seen[6] += u32::from(f.y1 < end);
            }
        }
        assert!(seen.iter().all(|&n| n > 0), "a path not reached: {seen:?}");
    }

    /// A device row's pixel: row, column, the alpha that names its object, its ink.
    type Pixel = (u32, u32, u8, Vec<u16>);

    /// An image row placed `Portrait` at (0, 0): `rows` device rows, `scale` pixels a sample.
    struct Strip {
        scale: i32,
        rows: i32,
        area: Area,
        /// The alpha and the ink of each entry.
        entries: Vec<(u8, Vec<u16>)>,
        /// The entry of each sample.
        index: Vec<u32>,
        /// The channels of the top buffer.
        channels: usize,
    }

    impl Strip {
        /// One device row, a pixel a sample, no clip; entries 0 and 1 of one object.
        fn new(index: Vec<u32>) -> Strip {
            let ink = |i: u16| (0..4).map(|p| 40 * i + p + 1).collect::<Vec<u16>>();
            let (width, height) = (index.len() as i32, 2);
            Strip {
                scale: 1,
                rows: 1,
                area: Area::Rect(PixelRect {
                    x0: 0,
                    y0: 0,
                    x1: 4 * width.max(JOINED_PIECE as i32),
                    y1: height,
                }),
                entries: vec![(255, ink(0)), (255, ink(1))],
                index,
                channels: 4,
            }
        }

        /// The lengths of the marks and their pixels in order; `channels` is what the walk is told.
        fn marks(&self, sixteen: bool, channels: usize) -> (Vec<u32>, Vec<Pixel>) {
            let samples = self.index.len() as u32;
            let (width, height) = (samples as i32 * self.scale, self.rows);
            let (w, h) = (width as f32, height as f32);
            let placement = Placement::new(
                &[w, 0.0, 0.0, -h, 0.0, h],
                samples,
                1,
                Branch::Mono,
                Kind::Image,
                Context::Page,
                &Rules::default(),
            );
            let vis = PixelRect {
                x0: 0,
                y0: 0,
                x1: width,
                y1: height,
            };
            let edges = Edges::new(&placement, &vis).expect("a plan");
            let row = ImageRow {
                draw: Arc::new(ImageDraw {
                    placement,
                    vis,
                    area: Arc::new(self.area.clone()),
                    window: ObjectWindow::whole(width, height),
                    edges,
                }),
                rows: (0, height),
                cols: (0, 0),
                marks: RowMarks::Index(self.index.clone().into_boxed_slice()),
                inks: EntryInks::of_entries(sixteen, &self.entries),
            };
            let (mut lengths, mut pixels) = (Vec::new(), Vec::new());
            let mut ink = JoinedInk::default();
            let mark = |y: u32, (a, b): (u32, u32), src: &Source<'_>| {
                lengths.push(b - a);
                let values = src.pixels((b - a) as usize, self.channels);
                pixels.extend(
                    (a..b)
                        .zip(values)
                        .map(|(x, (alpha, ink))| (y, x, alpha, ink)),
                );
                Ok(())
            };
            image_row_marks(&row, (0, height as u32), (channels, &mut ink), mark).expect("marks");
            (lengths, pixels)
        }

        /// The joined walk marks the pixels of the walk piece by piece, which a channel count that
        /// fits no ink gives, in marks of the lengths `want`.
        fn check(&self, name: &str, want: &[u32]) {
            for sixteen in [false, true] {
                let (_, pieces) = self.marks(sixteen, 0);
                let (lengths, joined) = self.marks(sixteen, self.channels);
                assert_eq!(lengths, want, "{name}, 16 bits {sixteen}: marks");
                assert!(joined == pieces, "{name}, 16 bits {sixteen}: pixels");
            }
        }
    }

    /// Clip runs `[a, b)` by device row over 8 columns.
    fn clip(rows: &[&[(i32, i32)]]) -> Area {
        let bits: Vec<u8> = rows
            .iter()
            .map(|row| {
                (row.iter().flat_map(|&(a, b)| a..b)).fold(0, |bits, x| bits | (0x80u8 >> x))
            })
            .collect();
        Area::Runs(Runs::from_bitmap(0, 0, 8, rows.len() as u32, 1, &bits))
    }

    /// The marks of a flat block of rows turned by 90, either way, are one a device row: the pieces
    /// of the image rows touch.
    #[test]
    fn a_flat_block_is_a_mark_a_row() {
        let vis = PixelRect {
            x0: 0,
            y0: 0,
            x1: 12,
            y1: 20,
        };
        for ctm in [
            [0.0, 20.0, -12.0, 0.0, 12.0, 0.0],
            [0.0, -20.0, 12.0, 0.0, 0.0, 20.0],
        ] {
            let placement = Placement::new(
                &ctm,
                10,
                6,
                Branch::Mono,
                Kind::Image,
                Context::Page,
                &Rules::default(),
            );
            let edges = Edges::new(&placement, &vis).expect("a plan");
            let cols: Vec<_> = (0..6)
                .map(|j| placement.row_extent(j, &vis).expect("columns"))
                .collect();
            let bytes = vec![0; edges.places() * cols.len()];
            let inks = EntryInks::of_entries(false, &[(255, vec![1, 2, 3, 4])]);
            let row = ImageRow {
                draw: Arc::new(ImageDraw {
                    placement,
                    vis,
                    area: Arc::new(Area::Rect(vis)),
                    window: ObjectWindow::whole(12, 20),
                    edges,
                }),
                rows: (0, 20),
                cols: (0, 12),
                marks: RowMarks::Block(bytes.into(), cols.into(), Arc::new(Table::of([0], inks))),
                inks: EntryInks::none(),
            };
            let mut marks = Vec::new();
            let mut ink = JoinedInk::default();
            image_row_marks(&row, (0, 20), (4, &mut ink), |y, at, _| {
                marks.push((y, at));
                Ok(())
            })
            .expect("marks");
            let want: Vec<_> = (0..20).map(|y| (y, (0, 12))).collect();
            assert_eq!(marks, want, "{ctm:?}");
        }
    }

    /// The marks of joined pieces cover the pixels the pieces cover, in order, each with its
    /// object and ink. A case per condition of D1, red without it: (a) a run that ends on a device
    /// row where the next row's begins; (b) a hole in the clip, a sample without a paint; (c) two
    /// objects in turn; (d) an ink a channel short of the buffer. Then the bounds of D2.
    #[test]
    fn joined_marks_equal_the_pieces() {
        let turns = |n: u32| (0..n).map(|i| i % 2).collect::<Vec<u32>>();
        Strip::new(turns(8)).check("touching pieces", &[8]);
        Strip {
            rows: 2,
            area: clip(&[&[(0, 3)], &[(3, 8)]]),
            ..Strip::new(turns(8))
        }
        .check("(a) another device row", &[3, 5]);
        Strip {
            area: clip(&[&[(0, 3), (5, 8)]]),
            ..Strip::new(turns(8))
        }
        .check("(b) a hole in the clip", &[3, 3]);
        Strip::new(vec![0, 1, 0, NO_ENTRY, 1, 0]).check("(b) a sample without a paint", &[3, 2]);
        let mut objects = Strip::new(turns(8));
        objects.entries[1].0 = 128;
        objects.check("(c) two objects", &[1; 8]);
        Strip {
            channels: 5,
            ..Strip::new(turns(8))
        }
        .check("(d) a short ink", &[1; 8]);

        let mut flat = vec![0; 3000];
        flat.extend([1, 0, 1]);
        Strip::new(flat).check("a flat run has no bound", &[3000, 3]);
        let last = 2500 - 2 * JOINED_PIXELS;
        Strip::new(turns(2500)).check(
            "an ink per pixel has one",
            &[JOINED_PIXELS, JOINED_PIXELS, last],
        );
        // A pixel of the first sample, then the whole second one.
        for (scale, want) in [
            (JOINED_PIECE - 1, &[JOINED_PIECE][..]),
            (JOINED_PIECE, &[1, JOINED_PIECE][..]),
        ] {
            let scale = scale as i32;
            Strip {
                scale,
                area: Area::Rect(PixelRect {
                    x0: scale - 1,
                    y0: 0,
                    x1: 2 * scale,
                    y1: 1,
                }),
                ..Strip::new(turns(2))
            }
            .check("a piece beside a pixel", want);
        }
    }
}

#[cfg(test)]
mod rows_tests {
    use super::*;

    /// The pixels of an image row under 300 bars are those counted one by one, also where its
    /// columns begin and end inside a bar, and the pieces beside it are not walked.
    #[test]
    fn an_image_row_looks_at_its_own_pieces() {
        let (whole, bars): (Vec<_>, Vec<_>) = (
            vec![[0, 1200]],
            (0..300).map(|k| [4 * k, 4 * k + 3]).collect(),
        );
        let bands = &mut [((0, 10), &whole[..]), ((10, 90), &bars)];
        let runs = ifpdf_raster::Runs::from_bands(bands);
        let held = |y: i32, x: i32| runs.row(y).iter().any(|s| s[0] <= x && x < s[1]);
        let area = Arc::new(Area::Runs(runs.clone()));
        let vis = PixelRect {
            x0: 0,
            y0: 0,
            x1: 1200,
            y1: 100,
        };
        let placement = Placement::new(
            &[0.0, 100.0, -1200.0, 0.0, 1200.0, 0.0],
            10,
            40,
            Branch::Mono,
            Kind::Image,
            Context::Page,
            &Rules::default(),
        );
        let rows = Rows::new(&placement, vis, &area, 4).expect("a plan");
        let mut place_of = vec![0; 100];
        let edges = Edges::new(&placement, &vis).expect("a plan");
        let _ = edges.pieces::<()>((i32::MIN, i32::MAX), |a, b, place| {
            (a..b).for_each(|y| place_of[y as usize] = place);
            Ok(())
        });
        let painted = |place: usize| !place.is_multiple_of(3);
        let mut extents: Vec<_> = (0..40)
            .map(|j| placement.row_extent(j, &vis).expect("columns"))
            .collect();
        extents.push((0, 1200));
        for (e0, e1) in extents {
            limits::LOOKED.set(0);
            let exact = rows.exact((e0, e1), painted);
            let looked = limits::LOOKED.get();
            let ys = || (0..100).filter(|&y| painted(place_of[y as usize]));
            let count = ys()
                .flat_map(|y| (e0..e1).filter(move |&x| held(y, x)))
                .count();
            assert_eq!(exact, count as u64, "{e0}..{e1}");
            let met = |s: &[i32; 2]| s[0] < e1 && s[1] > e0;
            let pieces = ys().map(|y| runs.row(y).iter().filter(|s| met(s)).count());
            let most = 80 * 16 + pieces.sum::<usize>() as u64;
            assert!(looked <= most, "{e0}..{e1}: {looked} over {most}");
        }
    }
}

#[cfg(test)]
mod mask_part_tests {
    use super::MaskPart;
    use ifpdf_image::upscale_mask;

    /// The blocks of a part of a mask, enlarged one by one, are the rows and columns of the whole
    /// enlargement that the paint asked for: masks of 1 to 40 columns and rows, every part of the
    /// enlarged rows from a few starts, every length of a block.
    #[test]
    fn blocks_equal_the_whole_enlargement() {
        let mut state = 0x5323_u64;
        let mut below = |n: u32| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (state >> 33) as u32 % n
        };
        for _ in 0..400 {
            let (w, h) = (1 + below(40), 1 + below(40));
            let stride = w.div_ceil(8) as usize;
            let bits: Vec<u8> = (0..stride * h as usize).map(|_| below(256) as u8).collect();
            let whole = upscale_mask(&bits, w, h, stride);
            let whole_row = (4 * w as usize).div_ceil(8);
            let (c0, r0) = (below(4 * w), below(4 * h));
            let (columns, rows) = (
                c0..c0 + 1 + below(4 * w - c0),
                r0..r0 + 1 + below(4 * h - r0),
            );
            let mut part = MaskPart::new((w, h, stride), &rows, &columns);
            for (j, row) in bits.chunks(stride).enumerate() {
                part.take(j as u32, row);
            }
            assert_eq!(part.bits.len() as u64, part.bytes().0);
            let step = 1 + below(9);
            let (first, last) = (part.rows.start, part.rows.end);
            let mut seen = rows.start / 4;
            for a in (first..last).step_by(step as usize) {
                let block = a..(a + step).min(last);
                assert_eq!(block.start, seen);
                seen = block.end;
                let scaled = part.enlarged(&block);
                assert_eq!(scaled.len(), block.len() * 4 * part.out_row());
                for (j, row) in (block.start * 4..).zip(scaled.chunks(part.out_row())) {
                    for i in columns.clone().filter(|_| rows.contains(&j)) {
                        let bit = |row: &[u8], i: u32| row[i as usize / 8] >> (7 - i % 8) & 1;
                        assert_eq!(
                            bit(row, i - part.shift()),
                            bit(&whole[j as usize * whole_row..], i),
                            "{w} x {h}, {rows:?} {columns:?}, block {block:?}: ({i}, {j})"
                        );
                    }
                }
            }
            assert!(seen * 4 >= rows.end);
        }
    }

    /// The blocks follow on over the rows, each of a bounded cost, and what is held at once for a
    /// mask of many is less than the enlargement of the whole mask.
    #[test]
    fn blocks_are_bounded() {
        for (w, h) in [
            (1, 1),
            (8, 5_000_000),
            (300, 1747),
            (5000, 255),
            (5000, 256),
            (60_000, 999),
        ] {
            let stride = w as usize / 8 + 1;
            let part = MaskPart::new((w, h, stride), &(0..4 * h), &(0..4 * w));
            let mut seen = 0;
            for block in part.blocks() {
                assert_eq!(block.start, seen);
                seen = block.end;
                let samples = u64::from(w) * block.len() as u64;
                let most = u64::from(MaskPart::BLOCK).max(u64::from(w * MaskPart::ROWS));
                assert!(samples < 2 * most, "{w} x {h}: {block:?}");
            }
            assert_eq!(seen, h);
            let (input, output) = part.bytes();
            let whole = 4 * u64::from(h) * (4 * u64::from(w)).div_ceil(8);
            match part.blocks().len() {
                1 => assert_eq!(output, whole),
                _ => assert!(input + output < whole, "{w} x {h}: {input} + {output}"),
            }
        }
    }
}
