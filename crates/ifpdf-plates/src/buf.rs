//! An output buffer with a ceiling: growth through `try_reserve_exact`, refusal — [`Error::Cap`].

use crate::error::Error;

/// The smallest growth step.
const STEP: usize = 64 * 1024;

pub(crate) struct Capped {
    buf: Vec<u8>,
    cap: u64,
    over: bool,
    /// The write position of `Write` (writers write into `Write + Seek`): the end of the buffer,
    /// except an edit of what is already written after `Seek`.
    at: usize,
}

impl Capped {
    pub(crate) fn new(cap: u64) -> Self {
        Self {
            buf: Vec::new(),
            cap,
            over: false,
            at: 0,
        }
    }

    /// Room for `extra` bytes. Growth — doubling, but not above the ceiling.
    fn room(&mut self, extra: usize) -> Result<(), Error> {
        let len = self.buf.len();
        let need = len.checked_add(extra).ok_or(Error::Cap { cap: self.cap })?;
        if need as u64 > self.cap {
            self.over = true;
            return Err(Error::Cap { cap: self.cap });
        }
        if need <= self.buf.capacity() {
            return Ok(());
        }
        let ceiling = usize::try_from(self.cap).unwrap_or(usize::MAX);
        let grown = len
            .saturating_mul(2)
            .max(len.saturating_add(STEP))
            .min(ceiling);
        let target = grown.max(need);
        if self.buf.try_reserve_exact(target - len).is_err() {
            self.over = true;
            return Err(Error::Cap { cap: self.cap });
        }
        Ok(())
    }

    pub(crate) fn push(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.room(bytes.len())?;
        self.buf.extend_from_slice(bytes);
        Ok(())
    }

    #[inline]
    pub(crate) fn push_byte(&mut self, byte: u8) -> Result<(), Error> {
        if self.buf.len() >= self.buf.capacity() {
            self.room(1)?;
        } else if self.buf.len() as u64 >= self.cap {
            self.over = true;
            return Err(Error::Cap { cap: self.cap });
        }
        self.buf.push(byte);
        Ok(())
    }

    /// Bytes as they are, with a growth reserve (a TIFF strip buffer lives until it is written to
    /// the file).
    pub(crate) fn into_raw(self) -> Vec<u8> {
        self.buf
    }

    /// Bytes without a growth reserve: capacity = length (otherwise doubling holds up to 2× memory,
    /// while `output_bytes` counts the length).
    pub(crate) fn into_vec(mut self) -> Vec<u8> {
        self.buf.shrink_to_fit();
        self.buf
    }
}

/// A refusal of the ceiling or of the buffer memory — `OutOfMemory`: the writers
/// ([`crate::out::Out`]) turn it into [`Error::Cap`].
impl std::io::Write for Capped {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let len = self.buf.len();
        if self.at < len {
            let n = data.len().min(len - self.at);
            let (head, _) = data.split_at(n);
            if let Some(slot) = self.buf.get_mut(self.at..self.at + n) {
                slot.copy_from_slice(head);
            }
            self.at += n;
            return Ok(n);
        }
        self.push(data)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::OutOfMemory, err.to_string()))?;
        self.at = self.buf.len();
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl std::io::Seek for Capped {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        let len = self.buf.len() as u64;
        let target = match pos {
            std::io::SeekFrom::Start(at) => Some(at),
            std::io::SeekFrom::End(delta) => len.checked_add_signed(delta),
            std::io::SeekFrom::Current(delta) => (self.at as u64).checked_add_signed(delta),
        };
        match target {
            Some(at) if at <= len => {
                self.at = at as usize;
                Ok(at)
            }
            _ => Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "offset outside the buffer",
            )),
        }
    }
}
