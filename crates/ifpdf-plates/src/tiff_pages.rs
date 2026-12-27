//! One TIFF of several pages, joined from the files of the page writers.
//!
//! - Layout: bytes 0–15 are the header area, written at the end of the run: until then the first
//!   IFD offset is 0, and no reader takes the file for a finished one. A page is a file of its own
//!   (offset `p` of it lies at `base + p`) from an 8-byte boundary, without its first 8 bytes.
//! - The page's IFD is read back, the strip offsets move by `base`, NewSubfileType (254) = 2 "a
//!   single page of a multi-page image" (TIFF 6.0, p. 36) and PageNumber (297) = (n − 1, total)
//!   (p. 55) are added, and the IFD is written again at its place, linked from the page before.
//!   Over 65,535 pages PageNumber cannot hold them and is left out of the whole file. Every page
//!   keeps its own copy of the profile: "No data should be referenced from more than one place"
//!   (p. 26).
//! - The file is classic while its length is at most 2³² − 1. At the first page that does not fit,
//!   or that is a BigTIFF itself, the IFDs before it are written again in the BigTIFF form at the
//!   end of the file; the old ones stay as unused bytes. The form depends on the output bytes only.
//! - Memory: one IFD with its values and a write buffer; of the pages before, only the offset of
//!   the first IFD and the place of the last link are kept.

use std::borrow::Cow;
use std::io::{Read, Seek, SeekFrom, Write};

use crate::error::Error;
use crate::size::TIFF_MAX;
use crate::tiff::{
    CLASSIC, Entry, STRIP_BYTE_COUNTS, STRIP_OFFSETS, classic_directory, directory, kind_bytes, le,
    parts,
};

/// The header area: a BigTIFF header.
const HEADER: u64 = 16;
/// The part of a page file that is not in the joined file: the signature and a classic IFD offset.
const HEAD: u64 = 8;
/// The signature of a BigTIFF with 8-byte offsets.
const BIG: &[u8; 8] = b"II\x2b\x00\x08\x00\x00\x00";
const SUBFILE_TYPE: u16 = 254;
const PAGE_NUMBER: u16 = 297;
/// Writes are gathered up to this size: a page at 1200 ppi has about 14,000 strips of one row.
const BUFFER: usize = 64 * 1024;

/// One TIFF of several pages, joined from the files of the page writers.
///
/// Between [`TiffPages::begin`] and [`TiffPages::end`] it is the sink (`Write + Seek`) of the open
/// page, with offsets as in a file of its own; a seek past the end of the page is refused. The
/// page must be a file of this crate: little-endian, the IFD and its values after the strips.
pub struct TiffPages<F> {
    file: F,
    total: u32,
    big: bool,
    /// Pages closed.
    done: u32,
    /// The file length without the open page.
    end: u64,
    /// The offset of the first IFD.
    first: u64,
    /// The place of the "next IFD" field of the last page; 0 without pages.
    next: u64,
    open: Option<Page>,
    /// Bytes not yet written, for the place `pending_at`.
    pending: Vec<u8>,
    pending_at: u64,
}

/// The open page.
struct Page {
    base: u64,
    head: [u8; HEAD as usize],
    pos: u64,
    len: u64,
}

/// An IFD in the file: its offset and the place of its "next IFD" field.
struct Place {
    at: u64,
    next: u64,
}

fn io(error: std::io::Error) -> Error {
    Error::Io(error.to_string())
}

fn broken(what: &str) -> Error {
    Error::Codec(format!("page of a multi-page TIFF: {what}"))
}

impl<F: Read + Write + Seek> TiffPages<F> {
    /// The header area into the empty `file`; `total` pages follow.
    pub fn new(mut file: F, total: u32) -> Result<Self, Error> {
        if total == 0 {
            return Err(Error::Usage("a TIFF without pages".into()));
        }
        let mut header = CLASSIC.to_vec();
        header.resize(HEADER as usize, 0);
        file.seek(SeekFrom::Start(0)).map_err(io)?;
        file.write_all(&header).map_err(io)?;
        Ok(TiffPages {
            file,
            total,
            big: false,
            done: 0,
            end: HEADER,
            first: 0,
            next: 0,
            open: None,
            pending: Vec::new(),
            pending_at: 0,
        })
    }

    /// The next page is open: write its file.
    pub fn begin(&mut self) -> Result<(), Error> {
        if self.open.is_some() || self.done >= self.total {
            return Err(Error::Usage(format!(
                "a page after {} of {} pages, the last one {}",
                self.done,
                self.total,
                if self.open.is_some() {
                    "open"
                } else {
                    "closed"
                }
            )));
        }
        let start = self.end.next_multiple_of(HEAD);
        let filler = [0; HEAD as usize];
        let filler = filler.get(..(start - self.end) as usize);
        self.put(self.end, filler.unwrap_or_default()).map_err(io)?;
        self.open = Some(Page {
            base: start - HEAD,
            head: [0; HEAD as usize],
            pos: 0,
            len: 0,
        });
        Ok(())
    }

    /// The page is written: its IFD, moved to the joined file, is linked from the page before.
    pub fn end(&mut self) -> Result<(), Error> {
        let page = self
            .open
            .take()
            .ok_or_else(|| Error::Usage("no page is open".into()))?;
        if page.len < HEADER {
            return Err(broken("no file"));
        }
        self.end = page.base + page.len;
        let own_big = page.head == *BIG;
        let at = if own_big {
            le(&self.read(page.base + HEAD, 8)?)
        } else {
            match page.head.split_first_chunk() {
                Some((CLASSIC, at)) => le(at),
                _ => return Err(broken("no TIFF header")),
            }
        };
        let at = page.base.saturating_add(at);
        let (entries, _) = self.entries(at, own_big, page.base)?;
        let classic = if self.big || own_big || at > TIFF_MAX {
            None
        } else {
            self.place(&self.paged(&entries, page.base, false)?, false, at)?
        };
        let place = match classic {
            Some(place) => place,
            None => {
                let place = self.place(&self.paged(&entries, page.base, true)?, true, at)?;
                drop(entries);
                self.grow()?;
                place.ok_or_else(|| broken("no room"))?
            }
        };
        self.link(place).map_err(io)?;
        self.done += 1;
        Ok(())
    }

    /// The next page, a whole file in memory.
    pub fn add(&mut self, page: &[u8]) -> Result<(), Error> {
        self.begin()?;
        self.write_all(page).map_err(io)?;
        self.end()
    }

    /// All `total` pages are in: the header, the last write of the file.
    pub fn finish(mut self) -> Result<F, Error> {
        if self.open.is_some() || self.done != self.total {
            return Err(Error::Usage(format!(
                "pages written {} of {}",
                self.done, self.total
            )));
        }
        let mut header = if self.big {
            BIG.to_vec()
        } else {
            CLASSIC.to_vec()
        };
        header.extend_from_slice(&self.first.to_le_bytes());
        header.resize(HEADER as usize, 0);
        self.put(0, &header).map_err(io)?;
        self.send().map_err(io)?;
        self.file.flush().map_err(io)?;
        Ok(self.file)
    }

    /// The joined file becomes a BigTIFF: the IFDs of the pages before are read along the chain,
    /// one at a time, and written again at the end of the file.
    fn grow(&mut self) -> Result<(), Error> {
        if std::mem::replace(&mut self.big, true) {
            return Ok(());
        }
        let mut at = std::mem::take(&mut self.first);
        self.next = 0;
        for _ in 0..self.done {
            let (entries, next) = self.entries(at, false, 0)?;
            let place = self.place(&moved(&entries, 0, true)?, true, self.end)?;
            self.link(place.ok_or_else(|| broken("no room"))?)
                .map_err(io)?;
            at = next;
        }
        Ok(())
    }

    /// The entries of the page's IFD in the form `big`, the strips moved by `base`, with the tags
    /// of a page of a multi-page file.
    fn paged<'e>(
        &self,
        entries: &'e [Entry<'_>],
        base: u64,
        big: bool,
    ) -> Result<Vec<Entry<'e>>, Error> {
        let mut out = moved(entries, base, big)?;
        out.retain(|entry| !matches!(entry.tag, SUBFILE_TYPE | PAGE_NUMBER));
        out.push(Entry::long(SUBFILE_TYPE, 2));
        if let (Ok(n), Ok(total)) = (u16::try_from(self.done), u16::try_from(self.total)) {
            out.push(Entry::short(PAGE_NUMBER, &[n, total]));
        }
        out.sort_by_key(|entry| entry.tag);
        Ok(out)
    }

    /// Writes an IFD with its values from `at` on, which is the end of the file or lies before it;
    /// `None`: a classic file would be too long, nothing is written.
    fn place(&mut self, entries: &[Entry<'_>], big: bool, at: u64) -> Result<Option<Place>, Error> {
        let made = if big {
            Some(directory(entries, true, at)?)
        } else {
            classic_directory(entries, at)?
        };
        let Some((data, ifd)) = made else {
            return Ok(None);
        };
        let end = self.end.max(at + data.len() as u64);
        if !big && end > TIFF_MAX {
            return Ok(None);
        }
        self.put(at, &data).map_err(io)?;
        self.end = end;
        let (head, size, ..) = parts(big);
        Ok(Some(Place {
            at: ifd,
            next: ifd + head + size * entries.len() as u64,
        }))
    }

    /// Links an IFD of the file's form after the last one.
    fn link(&mut self, place: Place) -> std::io::Result<()> {
        let at = place.at.to_le_bytes();
        let last = std::mem::replace(&mut self.next, place.next);
        if last == 0 {
            self.first = place.at;
            return Ok(());
        }
        let len = if self.big { 8 } else { 4 };
        self.put(last, at.get(..len).unwrap_or(&at))
    }

    /// The entries of the IFD at `at` with their values, whose offsets count from `base`, and the
    /// offset of the next IFD.
    fn entries(
        &mut self,
        at: u64,
        big: bool,
        base: u64,
    ) -> Result<(Vec<Entry<'static>>, u64), Error> {
        let (head, size, tail, room) = parts(big);
        let count = le(&self.read(at, head)?);
        let table = self.read(at + head, count.saturating_mul(size).saturating_add(tail))?;
        let (table, next) = table
            .split_at_checked(table.len() - tail as usize)
            .ok_or_else(|| broken("the IFD"))?;
        let mut entries = Vec::new();
        for bytes in table.chunks_exact(size as usize) {
            let (tag, bytes) = bytes.split_at(2);
            let (kind, bytes) = bytes.split_at(2);
            let (count, slot) = bytes.split_at(bytes.len() - room);
            let (tag, kind, count) = (le(tag) as u16, le(kind) as u16, le(count));
            let len = kind_bytes(kind)
                .and_then(|width| width.checked_mul(count))
                .ok_or_else(|| broken("the type of a value"))?;
            let data = match slot.get(..usize::try_from(len).unwrap_or(usize::MAX)) {
                Some(data) => data.to_vec(),
                None => self.read(base.saturating_add(le(slot)), len)?,
            };
            entries.push(Entry {
                tag,
                kind,
                count,
                data: Cow::Owned(data),
            });
        }
        Ok((entries, le(next)))
    }

    /// `len` bytes from `at`, inside the file.
    fn read(&mut self, at: u64, len: u64) -> Result<Vec<u8>, Error> {
        if at.checked_add(len).is_none_or(|end| end > self.end) {
            return Err(broken("an offset outside the file"));
        }
        self.send().map_err(io)?;
        self.file.seek(SeekFrom::Start(at)).map_err(io)?;
        let mut out = vec![0; len as usize];
        self.file.read_exact(&mut out).map_err(io)?;
        Ok(out)
    }

    /// Writes `data` at `at` through the buffer; a write that does not follow the last one sends
    /// the buffer first.
    fn put(&mut self, at: u64, data: &[u8]) -> std::io::Result<()> {
        if self.pending_at + self.pending.len() as u64 != at
            || self.pending.len() + data.len() > BUFFER
        {
            self.send()?;
            self.pending_at = at;
        }
        if data.len() < BUFFER {
            self.pending.extend_from_slice(data);
            return Ok(());
        }
        self.file.seek(SeekFrom::Start(at))?;
        self.file.write_all(data)?;
        self.pending_at = at + data.len() as u64;
        Ok(())
    }

    /// The buffer into the file.
    fn send(&mut self) -> std::io::Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        self.file.seek(SeekFrom::Start(self.pending_at))?;
        self.file.write_all(&self.pending)?;
        self.pending_at += self.pending.len() as u64;
        self.pending.clear();
        Ok(())
    }

    fn page(&mut self) -> std::io::Result<&mut Page> {
        self.open
            .as_mut()
            .ok_or_else(|| std::io::Error::other("no page is open"))
    }
}

/// The entries in the form `big`, the strips moved by `base`; the values of other tags as they are.
fn moved<'e>(entries: &'e [Entry<'_>], base: u64, big: bool) -> Result<Vec<Entry<'e>>, Error> {
    let numbers = |entry: &Entry<'_>, base: u64| -> Result<Vec<u64>, Error> {
        let width = kind_bytes(entry.kind).unwrap_or(1) as usize;
        entry
            .data
            .chunks(width)
            .map(|value| le(value).checked_add(base))
            .collect::<Option<_>>()
            .ok_or_else(|| broken("a strip offset"))
    };
    entries
        .iter()
        .map(|entry| match entry.tag {
            STRIP_OFFSETS => Entry::strips(entry.tag, &numbers(entry, base)?, big),
            STRIP_BYTE_COUNTS => Entry::strips(entry.tag, &numbers(entry, 0)?, big),
            _ => Ok(Entry {
                tag: entry.tag,
                kind: entry.kind,
                count: entry.count,
                data: Cow::Borrowed(&entry.data),
            }),
        })
        .collect()
}

impl<F: Read + Write + Seek> Write for TiffPages<F> {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let page = self.page()?;
        let (base, pos) = (page.base, page.pos);
        let mut n = data.len();
        if pos < HEAD {
            let slot = page.head.iter_mut().skip(pos as usize);
            n = slot.zip(data).map(|(to, from)| *to = *from).count();
        } else {
            self.put(base + pos, data)?;
        }
        let page = self.page()?;
        page.pos = pos + n as u64;
        page.len = page.len.max(page.pos);
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.send()
    }
}

impl<F: Read + Write + Seek> Seek for TiffPages<F> {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        let page = self.page()?;
        let target = match pos {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::End(delta) => page.len.checked_add_signed(delta),
            SeekFrom::Current(delta) => page.pos.checked_add_signed(delta),
        };
        match target {
            Some(at) if at <= page.len => {
                page.pos = at;
                Ok(at)
            }
            _ => Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "offset outside the page",
            )),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
