//! The output files of a run, on every device: each is written beside its target and takes its
//! place at the end of the run, all of them in page order. Any failure and any cancel before the
//! first rename leaves every target as it was and no new file.
//!
//! A target that is no regular file, or a descriptor of the process ([`Placement::Direct`]), has no
//! file beside it: it takes the finished bytes at once and is never removed.

use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use ifpdf_host::{
    Cancel, HostFile, Interrupts, OutputFile, Placement, cancel_on_signals, placement,
};
use ifpdf_model::ErrorKind;

use crate::CliError;
use crate::gs::exec::Report;

/// The files of a run. Dropped before [`Files::commit`], the new files are removed.
pub(crate) struct Files {
    /// In the order the files were created: the plates of a page are finished by several threads.
    slots: Slots,
    /// After `slots`: the handler stays while the files are removed.
    pub(crate) run: Arc<Run>,
}

/// A target and its file, unmapped and closed: only the paths are kept. `None` until it is finished.
type Slots = Arc<Mutex<Vec<(String, Option<OutputFile>)>>>;

/// The cancel of the run.
pub(crate) struct Run {
    cancel: Cancel,
    signals: bool,
    /// The handler of SIGINT and SIGTERM, from the first new file on: before it there is nothing
    /// to clean, and a signal ends the process at once.
    interrupts: Mutex<Option<Interrupts>>,
}

/// The flag of the run is asked once for so many bytes of a long piece.
const ASK: usize = 1 << 20;

pub(crate) fn lock<T>(of: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

/// An `output.write` error about the file `path`.
pub(crate) fn failed(path: &str, error: impl std::fmt::Display) -> CliError {
    CliError::new(ErrorKind::Output.code(), format!("{path}: {error}"))
}

impl Run {
    /// The flag of the run, as an error.
    pub(crate) fn cancelled(&self) -> std::io::Result<()> {
        if self.cancel.is_cancelled() {
            return Err(std::io::Error::other("the run is cancelled"));
        }
        Ok(())
    }

    /// A new file beside the target `path`.
    pub(crate) fn create(&self, path: &str) -> std::io::Result<OutputFile> {
        if self.signals {
            lock(&self.interrupts).get_or_insert_with(|| cancel_on_signals(&self.cancel));
        }
        self.cancelled()?;
        OutputFile::create(Path::new(path))
    }

    /// Appends `bytes`, asking the flag before every [`ASK`] of them.
    pub(crate) fn append(&self, file: &mut OutputFile, bytes: &[u8]) -> std::io::Result<()> {
        for piece in bytes.chunks(ASK) {
            self.cancelled()?;
            file.append(piece)?;
        }
        Ok(())
    }
}

impl Files {
    /// The files of a run that installs the handler of the signals itself, with its first new file.
    pub(crate) fn new(report: &Report) -> Files {
        Files::of(&report.cancel, report.signals)
    }

    /// The files of a raster run, whose handler stands around the whole run: one handler at a time.
    pub(crate) fn handled(report: &Report) -> Files {
        Files::of(&report.cancel, false)
    }

    fn of(cancel: &Cancel, signals: bool) -> Files {
        Files {
            slots: Slots::default(),
            run: Arc::new(Run {
                cancel: cancel.clone(),
                signals,
                interrupts: Mutex::new(None),
            }),
        }
    }

    /// A finished file and its name.
    pub(crate) fn push(&self, path: &str, file: OutputFile) {
        lock(&self.slots).push((path.to_owned(), Some(file)));
    }

    /// A new file for the target `path`, for a writer that goes back in it.
    pub(crate) fn create(&self, path: &str) -> std::io::Result<NewFile> {
        let to = match placement(Path::new(path))? {
            Placement::Direct => To::Target(Cursor::default()),
            Placement::Mapped | Placement::Replaced => {
                let file = self.run.create(path)?;
                let mut slots = lock(&self.slots);
                slots.push((path.to_owned(), None));
                To::Beside(slots.len() - 1, file)
            }
        };
        Ok(NewFile {
            path: path.to_owned(),
            to,
            slots: Arc::clone(&self.slots),
        })
    }

    /// The finished `bytes` as the file `path`.
    pub(crate) fn put(&self, path: &str, bytes: &[u8]) -> Result<(), CliError> {
        let write = || match placement(Path::new(path))? {
            Placement::Direct => write_target(path, bytes),
            Placement::Mapped | Placement::Replaced => {
                self.push(path, self.copy(path, bytes)?);
                Ok(())
            }
        };
        write().map_err(|error| failed(path, error))
    }

    /// The finished `bytes` as a new file beside `path`.
    pub(crate) fn copy(&self, path: &str, bytes: &[u8]) -> std::io::Result<OutputFile> {
        let mut file = self.run.create(path)?;
        self.run.append(&mut file, bytes)?;
        file.finish()?;
        Ok(file)
    }

    /// Every file in the place of its target, in page order. The flag of the run is asked before
    /// the first rename only. A rename that fails: the files before it stay, since their old
    /// targets are gone, and those after it are removed.
    pub(crate) fn commit(&mut self) -> Result<(), CliError> {
        if let Some((path, _)) = lock(&self.slots).first() {
            self.run.cancelled().map_err(|error| failed(path, error))?;
        }
        self.rename()
    }

    /// The end of a run that returned `result`, on the raster devices and `txtwrite`: a run whose
    /// cancel flag is set before the first rename is cancelled, whatever it returned.
    ///
    pub(crate) fn end(&mut self, result: Result<(), CliError>) -> Result<(), CliError> {
        if self.run.cancelled().is_err() {
            return Err(CliError::new("render.cancelled", "the run is cancelled"));
        }
        result?;
        self.rename()
    }

    fn rename(&mut self) -> Result<(), CliError> {
        let slots = std::mem::take(&mut *lock(&self.slots));
        let mut files = Vec::with_capacity(slots.len());
        for (path, file) in slots {
            let file = file.ok_or_else(|| failed(&path, "the file was not finished"))?;
            files.push((path, file));
        }
        for (path, file) in files {
            file.commit().map_err(|error| failed(&path, error))?;
        }
        Ok(())
    }

    /// The signal that cancelled the run, if any.
    pub(crate) fn received(&self) -> Option<i32> {
        lock(&self.run.interrupts)
            .as_ref()
            .and_then(Interrupts::received)
    }
}

/// The whole `bytes` to the target `path` itself.
pub(crate) fn write_target(path: &str, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::File::create(path)?.write_all(bytes)
}

/// Whether the target `path` takes the finished bytes at once. A path that cannot be resolved does
/// not: [`Files::create`] gives its error.
pub(crate) fn direct(path: &Path) -> bool {
    matches!(placement(path), Ok(Placement::Direct))
}

/// A file of [`Files::create`]. Dropped before [`NewFile::done`], it is removed, and its slot stays
/// empty.
pub(crate) struct NewFile {
    path: String,
    to: To,
    slots: Slots,
}

enum To {
    /// The slot and the new file.
    Beside(usize, OutputFile),
    /// The bytes for a target of [`Placement::Direct`]: a pipe cannot be sought.
    Target(Cursor<Vec<u8>>),
}

impl NewFile {
    /// The file is complete: it is closed and goes into its slot, or its bytes go to the target.
    pub(crate) fn done(self) -> std::io::Result<()> {
        match self.to {
            To::Beside(slot, mut file) => {
                file.finish()?;
                if let Some((_, place)) = lock(&self.slots).get_mut(slot) {
                    *place = Some(file);
                }
                Ok(())
            }
            To::Target(bytes) => write_target(&self.path, bytes.get_ref()),
        }
    }
}

impl Read for NewFile {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        match &mut self.to {
            To::Beside(_, file) => file.read(into),
            To::Target(bytes) => bytes.read(into),
        }
    }
}

impl Write for NewFile {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        match &mut self.to {
            To::Beside(_, file) => file.write(bytes),
            To::Target(kept) => kept.write(bytes),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match &mut self.to {
            To::Beside(_, file) => file.flush(),
            To::Target(_) => Ok(()),
        }
    }
}

impl Seek for NewFile {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        match &mut self.to {
            To::Beside(_, file) => file.seek(to),
            To::Target(bytes) => bytes.seek(to),
        }
    }
}

impl HostFile for NewFile {
    fn commit(self: Box<Self>) -> std::io::Result<()> {
        self.done()
    }
}

#[cfg(test)]
mod tests {
    use ifpdf_model::{Bytes, Spools};

    use super::*;

    fn saved(spools: Option<Arc<dyn Spools>>) -> Result<Bytes, CliError> {
        let write = |spools: Arc<dyn Spools>| {
            let mut spool = spools.create()?;
            spool.append(b"new")?;
            spool.finish()
        };
        write(spools.expect("a mapped target")).map_err(|error| failed("input", error))
    }

    /// A new empty folder of the test.
    fn folder(name: &str) -> std::path::PathBuf {
        let folder = std::env::temp_dir().join(format!("s438-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir(&folder).expect("folder");
        folder
    }

    /// The names in `folder` and the bytes, `None` for a folder.
    fn left(folder: &Path) -> Vec<(String, Option<Vec<u8>>)> {
        let mut left: Vec<_> = std::fs::read_dir(folder)
            .expect("the folder")
            .map(|entry| entry.expect("an entry").path())
            .map(|path| {
                let name = path.file_name().expect("a name").to_string_lossy();
                (name.into_owned(), std::fs::read(&path).ok())
            })
            .collect();
        left.sort();
        left
    }

    fn is(name: &str, bytes: &[u8]) -> (String, Option<Vec<u8>>) {
        (name.to_owned(), Some(bytes.to_vec()))
    }

    /// A cancel after the last file is finished and before the first rename: every target is as it
    /// was and no new file is left; without the cancel both are replaced.
    #[test]
    fn a_cancel_before_the_first_rename_changes_nothing() {
        for cancel in [true, false] {
            let folder = folder(&format!("cancel-{cancel}"));
            let name = |n: u8| folder.join(format!("{n}.pdf"));
            std::fs::write(name(1), b"old").expect("the old target");
            let report = Report::default();
            let mut files = Files::new(&report);
            for n in [1, 2] {
                let path = name(n);
                files
                    .write(path.to_str().expect("UTF-8"), saved)
                    .expect("a finished file");
            }
            assert_eq!(std::fs::read(name(1)).expect("the target"), b"old");
            if cancel {
                report.cancel.cancel();
            }
            assert_eq!(files.commit().is_err(), cancel);
            drop(files);
            let expected = if cancel {
                vec![is("1.pdf", b"old")]
            } else {
                vec![is("1.pdf", b"new"), is("2.pdf", b"new")]
            };
            assert_eq!(left(&folder), expected);
            std::fs::remove_dir_all(folder).expect("the folder removed");
        }
    }

    /// Three files finished in another order than they were made, the second target turned into a
    /// folder before the commit: the first target is new, the third old, no new file is left.
    ///
    #[test]
    fn renames_go_in_the_order_of_the_slots() {
        let folder = folder("slots");
        let name = |n: u8| folder.join(format!("{n}.tif"));
        for n in [1, 3] {
            std::fs::write(name(n), b"old").expect("the old target");
        }
        let mut files = Files::new(&Report::default());
        let made = [1, 2, 3].map(|n| {
            let path = name(n);
            let made = files.create(path.to_str().expect("UTF-8"));
            made.expect("a new file")
        });
        std::fs::create_dir(name(2)).expect("a folder in the place of a target");
        for mut file in made.into_iter().rev() {
            file.write_all(b"new").expect("written");
            file.done().expect("finished");
        }
        let error = files.commit().expect_err("a rename over a folder").text;
        assert!(error.contains("2.tif"), "{error}");
        let second = ("2.tif".to_owned(), None);
        let expected = [is("1.tif", b"new"), second, is("3.tif", b"old")];
        assert_eq!(left(&folder), expected);
        std::fs::remove_dir_all(folder).expect("the folder removed");
    }
}
