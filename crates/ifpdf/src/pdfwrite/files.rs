//! The output files of a `pdfwrite` run: each is written beside its target and takes its place at
//! the end of the run, all of them in page order (D2, D3). Any failure and any cancel before the
//! first rename leaves every target as it was.

use std::io::Write as _;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use ifpdf_host::{Cancel, Interrupts, OutputFile, Placement, cancel_on_signals, placement};
use ifpdf_model::{Bytes, ErrorKind, Spool, Spools};

use crate::CliError;
use crate::gs::exec::Report;

/// The files of a run. Dropped before [`Files::commit`], the new files are removed.
pub(super) struct Files {
    /// The finished files with their names, unmapped and closed: only the paths are kept.
    done: Vec<(String, OutputFile)>,
    /// After `done`: the handler stays while the files are removed.
    run: Arc<Run>,
}

/// The cancel of the run.
struct Run {
    cancel: Cancel,
    signals: bool,
    /// The handler of SIGINT and SIGTERM, from the first new file on (D7): before it there is
    /// nothing to clean, and a signal ends the process at once.
    interrupts: Mutex<Option<Interrupts>>,
}

/// The flag of the run is asked once for so many bytes of a long piece.
const ASK: usize = 1 << 20;

fn lock<T>(of: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

/// An `output.write` error about the file `path`.
fn failed(path: &str, error: impl std::fmt::Display) -> CliError {
    CliError::new(ErrorKind::Output.code(), format!("{path}: {error}"))
}

impl Run {
    /// The flag of the run, as an error.
    fn cancelled(&self) -> std::io::Result<()> {
        if self.cancel.is_cancelled() {
            return Err(std::io::Error::other("the run is cancelled"));
        }
        Ok(())
    }

    /// A new file beside the target `path`.
    fn create(&self, path: &str) -> std::io::Result<OutputFile> {
        if self.signals {
            lock(&self.interrupts).get_or_insert_with(|| cancel_on_signals(&self.cancel));
        }
        self.cancelled()?;
        OutputFile::create(Path::new(path))
    }

    /// Appends `bytes`, asking the flag before every [`ASK`] of them.
    fn append(&self, file: &mut OutputFile, bytes: &[u8]) -> std::io::Result<()> {
        for piece in bytes.chunks(ASK) {
            self.cancelled()?;
            file.append(piece)?;
        }
        Ok(())
    }
}

impl Files {
    pub(super) fn new(report: &Report) -> Files {
        Files {
            done: Vec::new(),
            run: Arc::new(Run {
                cancel: report.cancel.clone(),
                signals: report.signals,
                interrupts: Mutex::new(None),
            }),
        }
    }

    /// The document of `make` as the file `path`: `make` saves it into the spools it is given, or
    /// into the memory without them. A target of [`Placement::Direct`] has the bytes at once, the
    /// others at [`Files::commit`].
    pub(super) fn write(
        &mut self,
        path: &str,
        make: impl FnOnce(Option<Arc<dyn Spools>>) -> Result<Bytes, CliError>,
    ) -> Result<(), CliError> {
        let fail = |error: std::io::Error| failed(path, error);
        self.run.cancelled().map_err(fail)?;
        let file = match placement(Path::new(path)).map_err(fail)? {
            Placement::Direct => {
                let bytes = make(None)?;
                return std::fs::File::create(path)
                    .and_then(|mut file| file.write_all(&bytes))
                    .map_err(fail);
            }
            Placement::Replaced => {
                let bytes = make(None)?;
                self.copy(path, &bytes).map_err(fail)?
            }
            Placement::Mapped => {
                let target = Arc::new(Target {
                    path: path.to_owned(),
                    run: Arc::clone(&self.run),
                    file: Mutex::new(None),
                    failure: Mutex::new(None),
                });
                let made = make(Some(Arc::new(Beside(Arc::clone(&target)))));
                let file = lock(&target.file).take();
                match made {
                    // The text of the save names the input, and the failure is of the output.
                    Err(error) if error.code == ErrorKind::Output.code() => {
                        let failure = lock(&target.failure).take();
                        return Err(failure.map_or(error, |text| failed(path, text)));
                    }
                    // The bytes are the mapping: Windows renames no mapped file.
                    made => drop(made?),
                }
                file.ok_or_else(|| failed(path, "nothing was written"))?
            }
        };
        self.done.push((path.to_owned(), file));
        Ok(())
    }

    /// The finished `bytes` as a new file beside `path`.
    fn copy(&self, path: &str, bytes: &[u8]) -> std::io::Result<OutputFile> {
        let mut file = self.run.create(path)?;
        self.run.append(&mut file, bytes)?;
        file.finish()?;
        Ok(file)
    }

    /// Every file in the place of its target, in page order. The flag of the run is asked before
    /// the first rename only. A rename that fails: the files before it stay, since their old
    /// targets are gone, and those after it are removed.
    pub(super) fn commit(&mut self) -> Result<(), CliError> {
        if let Some((path, _)) = self.done.first() {
            self.run.cancelled().map_err(|error| failed(path, error))?;
        }
        for (path, file) in std::mem::take(&mut self.done) {
            file.commit().map_err(|error| failed(&path, error))?;
        }
        Ok(())
    }

    /// The signal that cancelled the run, if any.
    pub(super) fn received(&self) -> Option<i32> {
        lock(&self.run.interrupts)
            .as_ref()
            .and_then(Interrupts::received)
    }
}

/// The new file beside one target, as the spools of its save.
struct Target {
    path: String,
    run: Arc<Run>,
    /// The last finished file.
    file: Mutex<Option<OutputFile>>,
    /// The text of the last failure.
    failure: Mutex<Option<String>>,
}

impl Target {
    /// Notes the failure for the message of the run.
    fn noted<T>(&self, result: std::io::Result<T>) -> std::io::Result<T> {
        if let Err(error) = &result {
            *lock(&self.failure) = Some(error.to_string());
        }
        result
    }
}

/// The spools of a [`Target`]: a spool puts its finished file there.
struct Beside(Arc<Target>);

impl Spools for Beside {
    fn create(&self) -> std::io::Result<Box<dyn Spool>> {
        let target = &self.0;
        *lock(&target.file) = None;
        let file = target.noted(target.run.create(&target.path))?;
        Ok(Box::new(Piecewise {
            target: Arc::clone(target),
            file: Some(file),
        }))
    }
}

struct Piecewise {
    target: Arc<Target>,
    file: Option<OutputFile>,
}

impl Piecewise {
    fn file(&mut self) -> std::io::Result<&mut OutputFile> {
        self.file
            .as_mut()
            .ok_or_else(|| std::io::Error::other("the output is finished"))
    }

    fn append_piece(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        let run = Arc::clone(&self.target.run);
        run.append(self.file()?, bytes)
    }

    fn map(&mut self) -> std::io::Result<Bytes> {
        let mapping = self.file()?.map()?;
        *lock(&self.target.file) = self.file.take();
        Ok(Bytes::from_owner(mapping))
    }
}

impl Spool for Piecewise {
    fn append(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        let result = self.append_piece(bytes);
        self.target.noted(result)
    }

    fn finish(&mut self) -> std::io::Result<Bytes> {
        let result = self.map();
        self.target.noted(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(spools: Option<Arc<dyn Spools>>) -> Result<Bytes, CliError> {
        let write = |spools: Arc<dyn Spools>| {
            let mut spool = spools.create()?;
            spool.append(b"new")?;
            spool.finish()
        };
        write(spools.expect("a mapped target")).map_err(|error| failed("input", error))
    }

    /// A cancel after the last file is finished and before the first rename: every target is as it
    /// was and no new file is left; without the cancel both are replaced.
    #[test]
    fn a_cancel_before_the_first_rename_changes_nothing() {
        for cancel in [true, false] {
            let folder =
                std::env::temp_dir().join(format!("s395-files-{}-{cancel}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir(&folder).expect("folder");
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
            let mut left: Vec<(String, Vec<u8>)> = std::fs::read_dir(&folder)
                .expect("the folder")
                .map(|entry| entry.expect("an entry").path())
                .map(|path| {
                    let bytes = std::fs::read(&path).expect("a file");
                    let name = path.file_name().expect("a name").to_string_lossy();
                    (name.into_owned(), bytes)
                })
                .collect();
            left.sort();
            let is = |name: &str, bytes: &[u8]| (name.to_owned(), bytes.to_vec());
            let expected = if cancel {
                vec![is("1.pdf", b"old")]
            } else {
                vec![is("1.pdf", b"new"), is("2.pdf", b"new")]
            };
            assert_eq!(left, expected);
            std::fs::remove_dir_all(folder).expect("the folder removed");
        }
    }
}
