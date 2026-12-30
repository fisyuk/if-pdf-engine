//! Where a save puts its output instead of the memory: the caller's [`Spool`], a new one from
//! [`Spools`] for each attempt to write.
use crate::bytes::Bytes;

/// Where a save puts its output: pieces in order, then the whole as bytes.
///
/// Not `std::io::Write`: its `write_all` repeats a write that fails with
/// `std::io::ErrorKind::Interrupted`, and here a failure of any kind ends the save, so a spool also
/// stops a save that is no longer wanted.
pub trait Spool {
    /// Takes all of `bytes`, or fails; a failure ends the save with
    /// [`ErrorKind::Output`](crate::ErrorKind::Output).
    fn append(&mut self, bytes: &[u8]) -> std::io::Result<()>;

    /// Everything is appended: the bytes of the output, for the check and for
    /// [`Saved::bytes`](crate::Saved::bytes). They may be a mapping of the written file
    /// ([`Bytes::from_owner`]).
    fn finish(&mut self) -> std::io::Result<Bytes>;
}

/// Gives a new, empty output for each attempt to write.
///
/// One save may take several: a layout that turns out too large is written again, and a guard of
/// PDF/X and PDF/A claims may save the document a second time. The last finished one is the result,
/// so `create` discards the one before.
pub trait Spools: Send + Sync {
    fn create(&self) -> std::io::Result<Box<dyn Spool>>;
}
