//! The byte sink of a file: the caller's `Write + Seek` with a ceiling shared by the page. The
//! ceiling is the sum of the bytes of all files of the page, the count is atomic: files are
//! written from several threads. An excess is [`Error::Cap`] with the ceiling (not with the sum at
//! the moment of the excess: it depends on the thread schedule, but the fact of the excess does
//! not).

use std::io::{Seek, SeekFrom, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::Error;

/// The page's byte ceiling and the count of what is written.
#[derive(Debug)]
pub(crate) struct Budget {
    cap: u64,
    used: AtomicU64,
}

impl Budget {
    pub(crate) fn new(cap: u64) -> Arc<Budget> {
        Arc::new(Budget {
            cap,
            used: AtomicU64::new(0),
        })
    }

    /// Take `n` bytes; over the ceiling — a refusal.
    fn take(&self, n: u64) -> Result<(), Error> {
        let before = self.used.fetch_add(n, Ordering::Relaxed);
        if before.saturating_add(n) > self.cap {
            return Err(Error::Cap { cap: self.cap });
        }
        Ok(())
    }
}

/// A sink error: lack of memory of an in-memory buffer is the ceiling, anything else is a write.
pub(crate) fn io_error(err: &std::io::Error, budget: &Budget) -> Error {
    match err.kind() {
        std::io::ErrorKind::OutOfMemory => Error::Cap { cap: budget.cap },
        _ => Error::Io(err.to_string()),
    }
}

/// A file: the sink, the length of what is written and the page ceiling.
pub(crate) struct Out<W> {
    w: W,
    pos: u64,
    budget: Arc<Budget>,
}

impl<W: Write + Seek> Out<W> {
    pub(crate) fn new(w: W, budget: Arc<Budget>) -> Self {
        Out { w, pos: 0, budget }
    }

    /// Bytes written (the file length).
    pub(crate) fn len(&self) -> u64 {
        self.pos
    }

    pub(crate) fn write(&mut self, data: &[u8]) -> Result<(), Error> {
        if data.is_empty() {
            return Ok(());
        }
        self.budget.take(data.len() as u64)?;
        self.w
            .write_all(data)
            .map_err(|err| io_error(&err, &self.budget))?;
        self.pos += data.len() as u64;
        Ok(())
    }

    /// Write `data` at `at` (PSD planes): past the end of the file — with growth of the length, the
    /// gap up to `at` is the sink's zeros; the ceiling is by the growth of the length. The sink
    /// position is the end again.
    pub(crate) fn write_at(&mut self, at: u64, data: &[u8]) -> Result<(), Error> {
        if data.is_empty() {
            return Ok(());
        }
        let end = at.saturating_add(data.len() as u64);
        if end > self.pos {
            self.budget.take(end - self.pos)?;
        }
        let io = |err: std::io::Error| io_error(&err, &self.budget);
        self.w.seek(SeekFrom::Start(at)).map_err(io)?;
        self.w.write_all(data).map_err(io)?;
        self.pos = self.pos.max(end);
        if end != self.pos {
            self.w.seek(SeekFrom::Start(self.pos)).map_err(io)?;
        }
        Ok(())
    }

    /// Rewrite the already written bytes from `at` (the IFD offset in the TIFF header).
    pub(crate) fn patch(&mut self, at: u64, data: &[u8]) -> Result<(), Error> {
        let io = |err: std::io::Error| io_error(&err, &self.budget);
        if at.saturating_add(data.len() as u64) > self.pos {
            return Err(Error::Codec(format!(
                "edit {at} is outside what was written"
            )));
        }
        self.w.seek(SeekFrom::Start(at)).map_err(io)?;
        self.w.write_all(data).map_err(io)?;
        self.w.seek(SeekFrom::Start(self.pos)).map_err(io)?;
        Ok(())
    }

    /// The sink after the write (flushed) and the file length.
    pub(crate) fn finish(mut self) -> Result<(W, u64), Error> {
        self.w.flush().map_err(|err| io_error(&err, &self.budget))?;
        Ok((self.w, self.pos))
    }
}
