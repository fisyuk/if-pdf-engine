//! The spools of `pdfwrite` over the files of a run ([`Files`]): a document is saved into its new
//! file and checked there by a mapping.

use std::path::Path;
use std::sync::{Arc, Mutex};

use ifpdf_host::{OutputFile, Placement, placement};
use ifpdf_model::{Bytes, ErrorKind, Spool, Spools};

use crate::CliError;
pub(super) use crate::files::Files;
use crate::files::{Run, failed, lock, write_target};

impl Files {
    /// The document of `make` as the file `path`: `make` saves it into the spools it is given, or
    /// into the memory without them. A target of [`Placement::Direct`] has the bytes at once, the
    /// others at [`Files::commit`].
    pub(crate) fn write(
        &mut self,
        path: &str,
        make: impl FnOnce(Option<Arc<dyn Spools>>) -> Result<Bytes, CliError>,
    ) -> Result<(), CliError> {
        let fail = |error: std::io::Error| failed(path, error);
        self.run.cancelled().map_err(fail)?;
        let file = match placement(Path::new(path)).map_err(fail)? {
            Placement::Direct => {
                let bytes = make(None)?;
                return write_target(path, &bytes).map_err(fail);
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
        self.push(path, file);
        Ok(())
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
