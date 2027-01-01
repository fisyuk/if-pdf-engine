//! An output file that takes the place of its target only when it is complete: written beside the
//! target, checked by a mapping of the own new file, then renamed.
//!
//! The calls: Unix — `mmap`, `munmap`, `fsync`, `statfs` (POSIX.1-2024, `mmap`; statfs(2) of macOS and
//! Linux); Windows — `CreateFileMappingW`, `MapViewOfFile`, `UnmapViewOfFile`, `GetDriveTypeW`
//! (the Win32 API documentation).

use std::fs::{File, OpenOptions};
use std::io::{Error, ErrorKind, Read, Result, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(any(unix, windows))]
use crate::sys;

/// A platform without volumes and mappings: nothing is known to be local.
#[cfg(not(any(unix, windows)))]
mod sys {
    pub(super) fn local_volume(_path: &std::path::Path) -> bool {
        false
    }

    pub(super) fn sync(file: &std::fs::File) -> std::io::Result<()> {
        file.sync_all()
    }

    pub(super) struct Mapping;

    impl Mapping {
        pub(super) fn new(_file: &std::fs::File, _length: usize) -> std::io::Result<Mapping> {
            Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
        }
    }

    impl AsRef<[u8]> for Mapping {
        fn as_ref(&self) -> &[u8] {
            &[]
        }
    }
}

/// Pieces are gathered up to this length before they go to the file.
const BUFFER: usize = 1 << 20;
/// The same for the pieces of [`Write`]: a run holds many such files open at once.
const PIECE: usize = 64 << 10;
/// So many names of the new file are tried: the file of another run under a name is not touched.
const NAMES: u32 = 1000;
/// So many symbolic links are followed from a target (Linux and macOS allow 40 and 32).
const LINKS: usize = 40;

/// The number in the name of the next new file of this process.
static NEXT: AtomicU64 = AtomicU64::new(0);

/// How an output reaches its target ([`placement`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Placement {
    /// Through [`OutputFile`], and the new file may be mapped.
    Mapped,
    /// Through [`OutputFile`], without a mapping: the volume is not known to be local, and a lost
    /// connection under a mapping ends the process by a signal.
    Replaced,
    /// The finished bytes are written to the target itself: it is not a regular file, or its path
    /// names a descriptor of the process. A rename would put a file in the place of the pipe.
    Direct,
}

/// Whether an output at `target` can go through [`OutputFile`] and be mapped. The folder of the
/// target must exist. A folder as the target is left to [`OutputFile::create`], which refuses it.
pub fn placement(target: &Path) -> Result<Placement> {
    let Some(real) = resolve(target)? else {
        return Ok(Placement::Direct);
    };
    if std::fs::metadata(&real).is_ok_and(|found| !found.is_file() && !found.is_dir()) {
        return Ok(Placement::Direct);
    }
    let local = real.parent().is_some_and(sys::local_volume);
    Ok(if local {
        Placement::Mapped
    } else {
        Placement::Replaced
    })
}

/// The path `target` leads to: its folder resolved, then its symbolic links one by one, also when
/// the last one leads to a file that does not exist yet. `None`: the path, or a link on the way,
/// names a descriptor of the process.
fn resolve(target: &Path) -> Result<Option<PathBuf>> {
    let mut path = std::path::absolute(target)?;
    for _ in 0..=LINKS {
        if descriptor(&path) {
            return Ok(None);
        }
        let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(Error::from(ErrorKind::IsADirectory));
        };
        let folder = std::fs::canonicalize(folder)?;
        let real = folder.join(name);
        if descriptor(&real) {
            return Ok(None);
        }
        match std::fs::read_link(&real) {
            Ok(next) => path = std::path::absolute(folder.join(next))?,
            Err(_) => return Ok(Some(real)),
        }
    }
    Err(Error::other("too many levels of symbolic links"))
}

/// Whether the absolute `path` names a descriptor of the process. Such a path may lead to a regular
/// file, when the shell has redirected the descriptor: no file can be created beside it on macOS,
/// and on Linux a rename would take the file from under the open descriptor.
#[cfg(unix)]
fn descriptor(path: &Path) -> bool {
    let standard = ["/dev/stdin", "/dev/stdout", "/dev/stderr"];
    standard.iter().any(|name| path == Path::new(name))
        || path.starts_with("/dev/fd")
        || path.starts_with("/proc")
}

/// A name of a device (`NUL`, `CON`): `std::path::absolute` gives it the prefix `\\.\`.
#[cfg(windows)]
fn descriptor(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    matches!(
        path.components().next(),
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::DeviceNS(_))
    )
}

#[cfg(not(any(unix, windows)))]
fn descriptor(_path: &Path) -> bool {
    false
}

/// A file written beside its target and put in its place when it is complete.
///
/// Dropped without [`OutputFile::commit`], it is removed and the target is untouched. The mapping
/// of [`OutputFile::map`] is dropped first: Windows removes and renames no mapped file.
///
/// It is `Read`, `Write` and `Seek` too, for a writer that goes back to patch what it wrote; a read
/// and a seek write the gathered bytes out first.
#[derive(Debug)]
pub struct OutputFile {
    /// The target past its symbolic links.
    target: PathBuf,
    path: PathBuf,
    /// Open while pieces are taken.
    file: Option<File>,
    buffer: Vec<u8>,
    /// The volume is known to be local.
    local: bool,
    committed: bool,
}

impl OutputFile {
    /// Creates the new file `.ifpdf-<pid>-<n>.part` in the folder of `target`, past the symbolic
    /// links of `target`, with the permission bits of an existing target. A target that is no
    /// regular file or cannot be written is an error here, before anything is written.
    pub fn create(target: &Path) -> Result<OutputFile> {
        let target = resolve(target)?.ok_or_else(|| Error::from(ErrorKind::InvalidInput))?;
        let mode = match std::fs::metadata(&target) {
            Ok(found) if found.is_dir() => return Err(Error::from(ErrorKind::IsADirectory)),
            Ok(found) if !found.is_file() => return Err(Error::from(ErrorKind::InvalidInput)),
            Ok(found) => {
                // Opened without a change: a rename asks no permission of the file it replaces.
                OpenOptions::new().write(true).open(&target)?;
                Some(found.permissions())
            }
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        let (file, path) = beside(&target)?;
        let new = OutputFile {
            local: target.parent().is_some_and(sys::local_volume),
            target,
            path,
            file: Some(file),
            buffer: Vec::new(),
            committed: false,
        };
        if let Some(mode) = mode {
            std::fs::set_permissions(&new.path, mode)?;
        }
        Ok(new)
    }

    /// Takes all of `bytes`, or fails.
    pub fn append(&mut self, bytes: &[u8]) -> Result<()> {
        self.gather(bytes, BUFFER)
    }

    /// Keeps `bytes`, or writes them out once there are more than `most` of them.
    fn gather(&mut self, bytes: &[u8], most: usize) -> Result<()> {
        if self.buffer.len() + bytes.len() <= most {
            self.buffer.extend_from_slice(bytes);
            return Ok(());
        }
        self.write_out()?;
        if bytes.len() < most {
            self.buffer.extend_from_slice(bytes);
            return Ok(());
        }
        self.open()?.write_all(bytes)
    }

    fn open(&mut self) -> Result<&mut File> {
        self.file
            .as_mut()
            .ok_or_else(|| Error::other("the output file is already finished"))
    }

    fn write_out(&mut self) -> Result<()> {
        let buffer = std::mem::take(&mut self.buffer);
        if buffer.is_empty() {
            return Ok(());
        }
        self.open()?.write_all(&buffer)
    }

    /// Everything is written: the file is closed, only its path is kept. On a volume not known to be
    /// local the system is asked to write the file out first: a network volume may tell of a full
    /// disk only then, and an error of the close itself is lost (close(2) of Linux, "Dealing with
    /// error returns from close()"). On a local one it is not asked: a run may write hundreds of
    /// files, and each would wait for the disk.
    pub fn finish(&mut self) -> Result<()> {
        self.write_out()?;
        if let Some(file) = self.file.take()
            && !self.local
        {
            sys::sync(&file)?;
        }
        Ok(())
    }

    /// As [`OutputFile::finish`], with the file mapped for reading; only for a target of
    /// [`Placement::Mapped`]. The mapping holds no descriptor.
    pub fn map(&mut self) -> Result<Arc<dyn AsRef<[u8]> + Send + Sync>> {
        self.write_out()?;
        let file = self.open()?;
        let length = usize::try_from(file.metadata()?.len())
            .map_err(|_| Error::from(ErrorKind::FileTooLarge))?;
        let mapping: Arc<dyn AsRef<[u8]> + Send + Sync> = if length == 0 {
            Arc::new([0u8; 0]) // an empty file has no mapping
        } else {
            Arc::new(sys::Mapping::new(file, length)?)
        };
        self.file = None;
        Ok(mapping)
    }

    /// Puts the file in the place of the target. Windows: only after every mapping is dropped.
    pub fn commit(mut self) -> Result<()> {
        self.finish()?;
        std::fs::rename(&self.path, &self.target)?;
        self.committed = true;
        Ok(())
    }
}

impl Write for OutputFile {
    fn write(&mut self, bytes: &[u8]) -> Result<usize> {
        self.gather(bytes, PIECE)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> Result<()> {
        self.write_out()
    }
}

impl Read for OutputFile {
    fn read(&mut self, into: &mut [u8]) -> Result<usize> {
        self.write_out()?;
        self.open()?.read(into)
    }
}

impl Seek for OutputFile {
    fn seek(&mut self, to: SeekFrom) -> Result<u64> {
        self.write_out()?;
        self.open()?.seek(to)
    }
}

impl Drop for OutputFile {
    fn drop(&mut self) {
        if !self.committed {
            self.file = None; // Windows removes no open file
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// A new file in the folder of `target`, readable for the mapping.
fn beside(target: &Path) -> Result<(File, PathBuf)> {
    let mut last = Error::from(ErrorKind::AlreadyExists);
    for _ in 0..NAMES {
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!(".ifpdf-{}-{number}.part", std::process::id());
        let path = target.with_file_name(name);
        match OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => return Ok((file, path)),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => last = error,
            Err(error) => return Err(error),
        }
    }
    Err(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A new empty folder of the test.
    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("s395-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir(&folder).unwrap();
        folder
    }

    /// The names in `folder`, ascending.
    fn names(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// Pieces shorter and longer than the buffer replace the old target in order; the mapping has
    /// the same bytes, and the old bytes stand until the commit.
    #[test]
    fn commit_replaces_the_target() {
        let folder = folder("commit");
        let target = folder.join("x.pdf");
        std::fs::write(&target, b"old").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::Permissions::from_mode(0o604);
            std::fs::set_permissions(&target, mode).unwrap();
        }
        let long = vec![7u8; BUFFER + 1];
        let mut file = OutputFile::create(&target).unwrap();
        for piece in [&b"head"[..], &long, b"tail"] {
            file.append(piece).unwrap();
        }
        let whole = [&b"head"[..], &long, b"tail"].concat();
        let mapping = file.map().unwrap();
        assert!((*mapping).as_ref() == whole, "the mapping differs");
        drop(mapping);
        assert_eq!(std::fs::read(&target).unwrap(), b"old");
        file.commit().unwrap();
        assert!(std::fs::read(&target).unwrap() == whole, "the file differs");
        assert_eq!(names(&folder), ["x.pdf"]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&target).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o604);
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    /// A writer that goes back: the file holds what a `Cursor` holds after the same calls, with a
    /// patch across the end of the first piece, a read across the patch, and more at the end.
    ///
    #[test]
    fn a_patch_lands_where_it_was_sought() {
        fn write(to: &mut (impl Read + Write + Seek)) -> [u8; 24] {
            let long: Vec<u8> = (0..PIECE + 99).map(|i| (i % 251) as u8).collect();
            to.write_all(b"head").unwrap();
            to.write_all(&long).unwrap();
            to.write_all(b"still gathered").unwrap();
            let patch = SeekFrom::Start(PIECE as u64 - 3);
            to.seek(patch).unwrap();
            to.write_all(b"a patch").unwrap();
            to.seek(SeekFrom::Current(-12)).unwrap();
            let mut read = [0; 24];
            to.read_exact(&mut read).unwrap();
            assert_eq!(to.seek(SeekFrom::End(0)).unwrap(), (long.len() + 18) as u64);
            to.write_all(b"tail").unwrap();
            read
        }
        let folder = folder("seek");
        let target = folder.join("x.tif");
        let mut file = OutputFile::create(&target).unwrap();
        let mut cursor = std::io::Cursor::new(Vec::new());
        assert_eq!(write(&mut file), write(&mut cursor));
        file.commit().unwrap();
        assert!(std::fs::read(&target).unwrap() == cursor.into_inner());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn drop_leaves_the_target() {
        let folder = folder("drop");
        let target = folder.join("x.pdf");
        std::fs::write(&target, b"old").unwrap();
        let mut file = OutputFile::create(&target).unwrap();
        file.append(b"new").unwrap();
        file.finish().unwrap();
        drop(file);
        assert_eq!(std::fs::read(&target).unwrap(), b"old");
        assert_eq!(names(&folder), ["x.pdf"]);
        std::fs::remove_dir_all(folder).unwrap();
    }

    /// A link stays a link, also one whose target does not exist yet.
    #[cfg(unix)]
    #[test]
    fn a_link_stays_a_link() {
        let folder = folder("link");
        std::fs::create_dir(folder.join("real")).unwrap();
        let link = folder.join("x.pdf");
        std::os::unix::fs::symlink("real/y.pdf", &link).unwrap();
        for bytes in [&b"first"[..], b"second"] {
            let mut file = OutputFile::create(&link).unwrap();
            file.append(bytes).unwrap();
            file.commit().unwrap();
            assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
            assert_eq!(std::fs::read(folder.join("real/y.pdf")).unwrap(), bytes);
        }
        assert_eq!(names(&folder.join("real")), ["y.pdf"]);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_folder_is_no_target() {
        let folder = folder("folder");
        let error = OutputFile::create(&folder).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::IsADirectory);
        std::fs::remove_dir_all(folder).unwrap();
    }

    /// The names the process would take next are taken, as by a killed run of a container with the
    /// same pid: the file gets another name, and theirs are untouched.
    #[test]
    fn a_taken_name_is_left() {
        let folder = folder("name");
        let target = folder.join("x.pdf");
        // The other tests of the process take numbers too.
        let next = NEXT.load(Ordering::Relaxed);
        let taken: Vec<PathBuf> = (next..next + 50)
            .map(|number| folder.join(format!(".ifpdf-{}-{number}.part", std::process::id())))
            .collect();
        for path in &taken {
            std::fs::write(path, b"another run").unwrap();
        }
        let mut file = OutputFile::create(&target).unwrap();
        file.append(b"new").unwrap();
        file.commit().unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        for path in &taken {
            assert_eq!(std::fs::read(path).unwrap(), b"another run");
        }
        std::fs::remove_dir_all(folder).unwrap();
    }
}
