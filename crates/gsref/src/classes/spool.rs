//! Spool of differing pixels: one file a unit in the caller's folder.
//!
//! A record: index delta from the previous record (the first from −1, so never 0) as a
//! varint, one byte of class and source, then Δ = A − B per channel as a zigzag varint.
//! The file is removed after its handle is closed: on completion, on error and in `Drop`.
use std::fs::{File, OpenOptions};
use std::io::{BufReader, BufWriter, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::smooth::Source;

/// Prefix of spool file names: `gsref-spool-<pid>-<n>`.
pub const PREFIX: &str = "gsref-spool-";

/// Buffer of a spool writer or reader.
pub(crate) const BUFFER: usize = 1 << 16;

static NEXT: AtomicU64 = AtomicU64::new(0);

/// A differing pixel.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Record {
    /// y · width + x in the common part.
    pub(crate) index: u64,
    pub(crate) class: u8,
    /// The M source of `ABOVE`, the owner of `CRACK`.
    pub(crate) source: Option<Source>,
    /// A − B per channel; `channels` of them are used.
    pub(crate) delta: [i32; 4],
}

impl Record {
    /// Largest per-channel |Δ| and Σ Δ over `channels`.
    pub(crate) fn sums(&self, channels: usize) -> (u32, i64) {
        let used = self.delta.get(..channels).unwrap_or(&self.delta);
        let max = used.iter().map(|d| d.unsigned_abs()).max().unwrap_or(0);
        (max, used.iter().map(|&d| i64::from(d)).sum())
    }
}

fn source_code(source: Option<Source>) -> u8 {
    match source {
        None => 0,
        Some(Source::Shade) => 1,
        Some(Source::Patch) => 2,
        Some(Source::Interpolate) => 3,
    }
}

fn source_of(code: u8) -> Option<Option<Source>> {
    match code {
        0 => Some(None),
        1 => Some(Some(Source::Shade)),
        2 => Some(Some(Source::Patch)),
        3 => Some(Some(Source::Interpolate)),
        _ => None,
    }
}

fn varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn zigzag(v: i32) -> u64 {
    u64::from(((v << 1) ^ (v >> 31)) as u32)
}

fn unzigzag(v: u64) -> Option<i32> {
    let v = u32::try_from(v).ok()?;
    Some(((v >> 1) as i32) ^ -((v & 1) as i32))
}

/// An open spool: written in index order, then read back in order.
#[derive(Debug)]
pub(crate) struct Spool {
    path: PathBuf,
    writer: Option<BufWriter<File>>,
    channels: usize,
    last: Option<u64>,
    records: u64,
    scratch: Vec<u8>,
}

impl Spool {
    /// A new spool file in `dir` (created if missing); an existing name is an error.
    pub(crate) fn create(dir: &Path, channels: usize) -> std::io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("{PREFIX}{}-{n}", std::process::id()));
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)?;
        Ok(Self {
            path,
            writer: Some(BufWriter::with_capacity(BUFFER, file)),
            channels: channels.clamp(1, 4),
            last: None,
            records: 0,
            scratch: Vec::with_capacity(32),
        })
    }

    /// Append a record; indices grow strictly. Returns the bytes it took.
    pub(crate) fn write(&mut self, record: &Record) -> std::io::Result<u64> {
        let delta = match self.last {
            Some(last) if record.index > last => record.index - last,
            None => record.index + 1,
            Some(_) => {
                return Err(std::io::Error::new(
                    ErrorKind::InvalidInput,
                    "spool records out of order",
                ));
            }
        };
        self.scratch.clear();
        varint(&mut self.scratch, delta);
        self.scratch
            .push(record.class | (source_code(record.source) << 4));
        for &d in record.delta.iter().take(self.channels) {
            varint(&mut self.scratch, zigzag(d));
        }
        let writer = self
            .writer
            .as_mut()
            .ok_or_else(|| std::io::Error::other("spool is closed for writing"))?;
        writer.write_all(&self.scratch)?;
        self.last = Some(record.index);
        self.records += 1;
        Ok(self.scratch.len() as u64)
    }

    /// Read the records back in order; `limit` is one past the largest valid index.
    pub(crate) fn reader(&mut self, limit: u64) -> std::io::Result<SpoolReader<'_>> {
        let file = match self.writer.take() {
            Some(writer) => writer.into_inner().map_err(|e| e.into_error())?,
            None => File::open(&self.path)?,
        };
        let mut file = file;
        file.seek(SeekFrom::Start(0))?;
        Ok(SpoolReader {
            input: BufReader::with_capacity(BUFFER, file),
            channels: self.channels,
            last: None,
            left: self.records,
            limit,
            _spool: std::marker::PhantomData,
        })
    }

    /// Bytes of the buffers held.
    pub(crate) fn held_bytes(&self) -> u64 {
        self.writer.as_ref().map_or(0, |w| w.capacity() as u64) + self.scratch.capacity() as u64
    }
}

impl Drop for Spool {
    fn drop(&mut self) {
        // Close the handle before removing the file (Windows).
        drop(self.writer.take());
        let _ = std::fs::remove_file(&self.path);
    }
}

fn corrupt(what: &str) -> std::io::Error {
    std::io::Error::new(ErrorKind::InvalidData, format!("spool corrupt: {what}"))
}

/// Records of a spool in order; a broken file is `InvalidData`.
pub(crate) struct SpoolReader<'a> {
    input: BufReader<File>,
    channels: usize,
    last: Option<u64>,
    left: u64,
    limit: u64,
    _spool: std::marker::PhantomData<&'a ()>,
}

impl SpoolReader<'_> {
    fn byte(&mut self) -> std::io::Result<u8> {
        let mut b = [0u8; 1];
        match self.input.read_exact(&mut b) {
            Ok(()) => Ok(b[0]),
            Err(e) if e.kind() == ErrorKind::UnexpectedEof => Err(corrupt("cut short")),
            Err(e) => Err(e),
        }
    }

    fn varint(&mut self) -> std::io::Result<u64> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let b = self.byte()?;
            v |= u64::from(b & 0x7F) << shift;
            if b & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err(corrupt("varint too long"))
    }

    /// The next record, `None` after the last one written.
    pub(crate) fn next_record(&mut self) -> std::io::Result<Option<Record>> {
        if self.left == 0 {
            let mut probe = [0u8; 1];
            return match self.input.read(&mut probe)? {
                0 => Ok(None),
                _ => Err(corrupt("bytes after the last record")),
            };
        }
        let delta = self.varint()?;
        let index = match self.last {
            Some(last) if delta > 0 => last.checked_add(delta),
            None if delta > 0 => Some(delta - 1),
            _ => None,
        }
        .filter(|&i| i < self.limit)
        .ok_or_else(|| corrupt("index"))?;
        let head = self.byte()?;
        let class = head & 0x0F;
        let source = source_of(head >> 4).ok_or_else(|| corrupt("source"))?;
        if class == 0 || class > 9 {
            return Err(corrupt("class"));
        }
        let mut delta = [0i32; 4];
        for slot in delta.iter_mut().take(self.channels) {
            *slot = unzigzag(self.varint()?).ok_or_else(|| corrupt("delta"))?;
        }
        self.last = Some(index);
        self.left -= 1;
        Ok(Some(Record {
            index,
            class,
            source,
            delta,
        }))
    }
}
