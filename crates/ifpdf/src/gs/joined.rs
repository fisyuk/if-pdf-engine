//! One TIFF for all pages of the run: `-sOutputFile` without a page number on the TIFF devices
//! whose page is one file. The page writers stay as they are; `ifpdf_plates` ([`TiffPages`])
//! puts their files into one, as gs writes it.

use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ifpdf_host::{HostFile, OutputSink, SinkKind};
use ifpdf_plates::{Error, TiffPages};

use super::output::Output;
use super::raster::split;
use crate::CliError;

/// Where the pages of `device` go when they go into one file (D1); `None`: a page is a file of its
/// own, or the stream of the device. Before the render. One page in all or a number in the name is
/// never joined. `output.template`: a device whose page is several files or a PSD (gs writes page 1
/// and an error line for every other page), and a path that is not a regular file, `/dev/null`: an
/// IFD is linked by reading back (gs: "must be seekable").
pub(super) fn path(
    device: &str,
    output: &Output,
    total: usize,
) -> Result<Option<PathBuf>, CliError> {
    if total < 2 {
        return Ok(None);
    }
    let psd = matches!(device, "psdcmyk" | "psdcmyk16");
    let (raw, path) = match output {
        Output::File(t) if t.number.is_none() => (t.raw.as_str(), PathBuf::from(t.name(1))),
        Output::Stdout if psd => ("-", PathBuf::new()),
        _ => return Ok(None),
    };
    let joins = match device {
        "tiff32nc" | "tiff64nc" | "tiffscaled32" | "tiffscaled4" | "tiff24nc" | "tiffgray"
        | "tiffscaled24" | "tiffscaled8" | "tiffscaled" => {
            std::fs::metadata(&path).map_or(true, |found| found.is_file())
        }
        "tiffsep" | "tiffsep1" => false,
        _ if psd => false,
        _ => return Ok(None),
    };
    if joins {
        return Ok(Some(path));
    }
    Err(CliError::new(
        "output.template",
        format!("{raw}: use %d in the output file name to write more than one page with {device}"),
    ))
}

type Pages = Arc<Mutex<Option<TiffPages<File>>>>;

fn lock(pages: &Pages) -> MutexGuard<'_, Option<TiffPages<File>>> {
    pages.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The file of all pages: a sink for `separate`, whose file is the next page, and
/// [`Joined::add`] for a page in memory. It is created with the first page and goes to the list
/// of the run's files (R10).
pub(super) struct Joined<'a> {
    path: PathBuf,
    total: u32,
    created: &'a Mutex<Vec<PathBuf>>,
    pages: Pages,
}

impl<'a> Joined<'a> {
    pub(super) fn new(path: PathBuf, total: usize, created: &'a Mutex<Vec<PathBuf>>) -> Self {
        Joined {
            path,
            total: u32::try_from(total).unwrap_or(u32::MAX),
            created,
            pages: Arc::default(),
        }
    }

    /// The next page is open.
    fn begin(&self) -> Result<(), CliError> {
        let mut pages = lock(&self.pages);
        let open = match pages.as_mut() {
            Some(open) => open,
            None => {
                let file = File::options()
                    .read(true)
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .open(&self.path)
                    .map_err(|e| self.fail(Error::Io(e.to_string())))?;
                self.created
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(self.path.clone());
                let joined = TiffPages::new(file, self.total).map_err(|e| self.fail(e))?;
                pages.insert(joined)
            }
        };
        open.begin().map_err(|e| self.fail(e))
    }

    /// The next page, a whole file in memory.
    pub(super) fn add(&self, page: &[u8]) -> Result<(), CliError> {
        self.begin()?;
        let mut file = PageFile(Arc::clone(&self.pages));
        file.write_all(page)
            .and_then(|()| file.end())
            .map_err(|e| self.fail(Error::Io(e.to_string())))
    }

    /// All pages are written.
    pub(super) fn finish(self) -> Result<(), CliError> {
        let Some(pages) = lock(&self.pages).take() else {
            return Ok(());
        };
        pages.finish().map(drop).map_err(|e| self.fail(e))
    }

    fn fail(&self, error: Error) -> CliError {
        let (code, text) = match error {
            Error::Io(text) => ("output.write", text),
            other => ("internal.encode", other.to_string()),
        };
        CliError::new(code, format!("{}: {text}", self.path.display()))
    }
}

impl OutputSink for Joined<'_> {
    fn create(&self, _name: &str) -> Result<Box<dyn HostFile>, ifpdf_host::Error> {
        self.begin()
            .map_err(|e| ifpdf_host::Error::new(e.code, e.text))?;
        Ok(Box::new(PageFile(Arc::clone(&self.pages))))
    }

    fn free_space(&self) -> Option<u64> {
        ifpdf_host::free_space(&split(&self.path.to_string_lossy()).0)
    }

    fn kind(&self) -> SinkKind {
        SinkKind::Disk
    }
}

/// The open page as a file of its own.
struct PageFile(Pages);

impl PageFile {
    fn with<T>(
        &self,
        act: impl FnOnce(&mut TiffPages<File>) -> std::io::Result<T>,
    ) -> std::io::Result<T> {
        match lock(&self.0).as_mut() {
            Some(pages) => act(pages),
            None => Err(std::io::Error::other("the file is closed")),
        }
    }

    fn end(&self) -> std::io::Result<()> {
        self.with(|pages| {
            pages.end().map_err(|e| match e {
                Error::Io(text) => std::io::Error::other(text),
                other => std::io::Error::other(other),
            })
        })
    }
}

impl Write for PageFile {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.with(|pages| pages.write(data))
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.with(Write::flush)
    }
}

impl Seek for PageFile {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.with(|pages| pages.seek(pos))
    }
}

impl HostFile for PageFile {
    fn commit(self: Box<Self>) -> std::io::Result<()> {
        self.end()
    }
}

#[cfg(test)]
mod tests {
    use super::super::output;
    use super::*;

    /// D1 for its thirteen devices: one file for nine, a refusal for the four whose page is more
    /// than one TIFF; a number in the name or one page leaves every device as it was.
    #[test]
    fn pages_go_into_one_file_by_device() {
        let name = std::env::temp_dir().join(format!("ifpdf-joined-{}.tif", std::process::id()));
        let name = name.to_str().expect("a UTF-8 folder");
        let rule = |device: &str, name: &str, total: usize| {
            path(device, &output::parse(name).expect("a name"), total).map_err(|e| e.code)
        };
        let numbered = format!("{name}-%d.tif");
        let one = [
            "tiff32nc",
            "tiff64nc",
            "tiffscaled32",
            "tiffscaled4",
            "tiff24nc",
            "tiffgray",
            "tiffscaled24",
            "tiffscaled8",
            "tiffscaled",
        ];
        let refused = ["tiffsep", "tiffsep1", "psdcmyk", "psdcmyk16"];
        for device in one {
            assert_eq!(rule(device, name, 2), Ok(Some(name.into())), "{device}");
        }
        for device in refused {
            assert_eq!(rule(device, name, 2), Err("output.template"), "{device}");
        }
        for device in one.into_iter().chain(refused) {
            assert_eq!(rule(device, name, 1), Ok(None), "{device}, one page");
            assert_eq!(rule(device, &numbered, 2), Ok(None), "{device}, a number");
        }
    }
}
