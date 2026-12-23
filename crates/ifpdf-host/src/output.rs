//! The engine's output sink: files by name are written as a stream and committed as a batch. There
//! is no port here: the port is a product notion, the product adapter puts its prefix on the error
//! texts.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::io::{Cursor, Seek, SeekFrom, Write};
use std::sync::{Arc, Mutex, PoisonError};

/// An error of a sink or of a file name: a code and a text; the codes are the same as in the
/// product report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    /// The code, for example `output.name`.
    pub code: Cow<'static, str>,
    /// The text for a human.
    pub text: String,
}

impl Error {
    /// Build an error from a code and a text.
    pub fn new(code: impl Into<Cow<'static, str>>, text: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            text: text.into(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.text)
    }
}

impl std::error::Error for Error {}

/// An output file opened by the sink: written as a stream, then committed ([`HostFile::commit`] — a
/// flush to the medium). A file dropped without `commit` is incomplete (an error or a cancel), and a
/// sink on disk removes it or never shows it under its name.
pub trait HostFile: Write + Seek + Send {
    /// The file is complete: flush buffers and data to the medium.
    fn commit(self: Box<Self>) -> std::io::Result<()>;
}

/// The kind of sink: the byte limit of the operation's outputs depends on it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SinkKind {
    /// Files are held in the process memory.
    Memory,
    /// Files are written to the destination volume.
    Disk,
}

/// The output sink: a new file by name.
pub trait OutputSink: Send + Sync {
    /// A new file `name`.
    fn create(&self, name: &str) -> Result<Box<dyn HostFile>, Error>;

    /// Free space on the destination volume in bytes; `None` — cannot be found out (or the files
    /// are in memory).
    fn free_space(&self) -> Option<u64> {
        None
    }

    /// The kind of sink.
    fn kind(&self) -> SinkKind;
}

/// The committed files of the sink in memory: name → bytes.
type Stored = Arc<Mutex<BTreeMap<String, Vec<u8>>>>;

/// An in-memory sink: a file is a buffer; on commit the buffer becomes the bytes of the file, taken
/// by [`MemorySink::take`]. Without copying the bytes.
#[derive(Clone, Default)]
pub struct MemorySink {
    files: Stored,
}

impl MemorySink {
    /// An empty sink.
    pub fn new() -> Self {
        Self::default()
    }

    /// Take the bytes of the committed file `name`; if there is none — `None`.
    pub fn take(&self, name: &str) -> Option<Vec<u8>> {
        self.files
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(name)
    }
}

impl fmt::Debug for MemorySink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self
            .files
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len();
        f.debug_struct("MemorySink").field("files", &count).finish()
    }
}

impl OutputSink for MemorySink {
    fn create(&self, name: &str) -> Result<Box<dyn HostFile>, Error> {
        Ok(Box::new(MemoryFile {
            name: name.to_string(),
            cursor: Cursor::new(Vec::new()),
            files: Arc::clone(&self.files),
        }))
    }

    fn kind(&self) -> SinkKind {
        SinkKind::Memory
    }
}

/// A sink file in memory.
struct MemoryFile {
    name: String,
    cursor: Cursor<Vec<u8>>,
    files: Stored,
}

impl Write for MemoryFile {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.cursor.write(data)
    }

    fn write_all(&mut self, data: &[u8]) -> std::io::Result<()> {
        self.cursor.write_all(data)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.cursor.flush()
    }
}

impl Seek for MemoryFile {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.cursor.seek(pos)
    }
}

impl HostFile for MemoryFile {
    fn commit(self: Box<Self>) -> std::io::Result<()> {
        let MemoryFile {
            name,
            cursor,
            files,
        } = *self;
        // Without growth reserve: the outputs are held until the write, doubling would hold 2×.
        let mut bytes = cursor.into_inner();
        bytes.shrink_to_fit();
        files
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(name, bytes);
        Ok(())
    }
}

/// A failure of the batch commit [`commit_all`].
#[derive(Debug)]
pub enum CommitError<L> {
    /// The file with label `L` is not committed: an I/O error.
    Write(L, std::io::Error),
    /// The file flush was not performed.
    NotRun,
}

/// Commit files as a batch: up to `threads` threads (at least one), each takes the next file;
/// waiting for one file does not wait for another. The error is the first in file order, with the
/// file label.
pub fn commit_all<L: Send>(
    files: Vec<(L, Box<dyn HostFile>)>,
    threads: usize,
) -> Result<(), CommitError<L>> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    type Slot<L> = Mutex<Option<(L, Box<dyn HostFile>)>>;
    type Done<L> = Mutex<Option<Result<(), (L, std::io::Error)>>>;
    let workers = threads.max(1).min(files.len());
    let slots: Vec<Slot<L>> = files.into_iter().map(|f| Mutex::new(Some(f))).collect();
    let results: Vec<Done<L>> = slots.iter().map(|_| Mutex::new(None)).collect();
    let next = AtomicUsize::new(0);
    let work = || {
        loop {
            let index = next.fetch_add(1, Ordering::Relaxed);
            let Some(slot) = slots.get(index) else {
                break;
            };
            let taken = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
            let Some((label, file)) = taken else {
                continue;
            };
            let result = file.commit().map_err(|err| (label, err));
            if let Some(cell) = results.get(index) {
                *cell.lock().unwrap_or_else(PoisonError::into_inner) = Some(result);
            }
        }
    };
    if workers <= 1 {
        work();
    } else {
        // The helpers take the calling thread's priority class.
        let class = crate::ThreadClass::current();
        let helper = || {
            class.apply();
            work();
        };
        std::thread::scope(|scope| {
            let helpers: Vec<_> = (1..workers)
                .filter_map(|_| std::thread::Builder::new().spawn_scoped(scope, helper).ok())
                .collect();
            work();
            for helper in helpers {
                let _ = helper.join();
            }
        });
    }
    for cell in results {
        match cell.into_inner().unwrap_or_else(PoisonError::into_inner) {
            Some(Ok(())) => {}
            Some(Err((label, err))) => return Err(CommitError::Write(label, err)),
            None => return Err(CommitError::NotRun),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file in memory: what was written by the stream is the bytes of the file after the commit;
    /// a repeated `take` is `None`.
    #[test]
    fn memory_sink_keeps_committed_bytes() {
        let sink = MemorySink::new();
        assert_eq!(sink.kind(), SinkKind::Memory);
        assert_eq!(sink.free_space(), None);
        let mut a = sink.create("a.tif").unwrap();
        let mut b = sink.create("b.tif").unwrap();
        a.write_all(b"alpha").unwrap();
        b.write_all(b"beta").unwrap();
        a.seek(SeekFrom::Start(0)).unwrap();
        a.write_all(b"A").unwrap();
        assert_eq!(sink.take("a.tif"), None, "no bytes before the commit");
        commit_all(vec![("a", a), ("b", b)], 4).unwrap();
        assert_eq!(sink.take("a.tif").as_deref(), Some(&b"Alpha"[..]));
        assert_eq!(sink.take("b.tif").as_deref(), Some(&b"beta"[..]));
        assert_eq!(sink.take("a.tif"), None);
    }

    /// A file that is not committed.
    struct Broken(Cursor<Vec<u8>>, std::io::ErrorKind);

    impl Write for Broken {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            self.0.write(data)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Seek for Broken {
        fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
            self.0.seek(pos)
        }
    }

    impl HostFile for Broken {
        fn commit(self: Box<Self>) -> std::io::Result<()> {
            Err(std::io::Error::from(self.1))
        }
    }

    /// The batch error is the first in file order, at any number of threads; the other files of the
    /// batch are committed.
    #[test]
    fn first_failure_by_file_order() {
        for threads in [0, 1, 2, 8] {
            let sink = MemorySink::new();
            let files: Vec<(usize, Box<dyn HostFile>)> = vec![
                (0, sink.create("0").unwrap()),
                (
                    1,
                    Box::new(Broken(Cursor::default(), std::io::ErrorKind::StorageFull)),
                ),
                (2, sink.create("2").unwrap()),
                (
                    3,
                    Box::new(Broken(Cursor::default(), std::io::ErrorKind::Other)),
                ),
            ];
            match commit_all(files, threads) {
                Err(CommitError::Write(label, err)) => {
                    assert_eq!(label, 1, "threads {threads}");
                    assert_eq!(err.kind(), std::io::ErrorKind::StorageFull);
                }
                other => panic!("threads {threads}: {other:?}"),
            }
            assert_eq!(sink.take("2").as_deref(), Some(&b""[..]));
        }
        assert!(commit_all(Vec::<((), Box<dyn HostFile>)>::new(), 4).is_ok());
    }

    /// A file whose commit notes its thread and class, then waits until all 4 files of the batch
    /// are in a commit: each of the 4 threads of [`commit_all`] takes one file.
    #[cfg(target_os = "macos")]
    struct Waiting {
        barrier: Arc<std::sync::Barrier>,
        seen: Arc<Mutex<Vec<(std::thread::ThreadId, crate::ThreadClass)>>>,
    }

    #[cfg(target_os = "macos")]
    impl Write for Waiting {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            Ok(data.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[cfg(target_os = "macos")]
    impl Seek for Waiting {
        fn seek(&mut self, _: SeekFrom) -> std::io::Result<u64> {
            Ok(0)
        }
    }

    #[cfg(target_os = "macos")]
    impl HostFile for Waiting {
        fn commit(self: Box<Self>) -> std::io::Result<()> {
            let entry = (std::thread::current().id(), crate::ThreadClass::current());
            self.seen.lock().unwrap().push(entry);
            self.barrier.wait();
            Ok(())
        }
    }

    /// 4 files at 4 threads from a thread set to `QOS_CLASS_UTILITY`; each thread commits one
    /// file (the barrier) at the caller's class. Rollback: drop `class.apply()` of the helpers —
    /// 3 commits run at `QOS_CLASS_DEFAULT`, the test fails.
    ///
    #[cfg(target_os = "macos")]
    #[test]
    fn helpers_take_the_caller_class() {
        use crate::ThreadClass;
        let utility = ThreadClass::utility();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let shared = Arc::clone(&seen);
        std::thread::spawn(move || {
            utility.apply();
            assert_eq!(ThreadClass::current(), utility, "the caller's class");
            let barrier = Arc::new(std::sync::Barrier::new(4));
            let files: Vec<(usize, Box<dyn HostFile>)> = (0..4)
                .map(|k| {
                    let file = Waiting {
                        barrier: Arc::clone(&barrier),
                        seen: Arc::clone(&shared),
                    };
                    (k, Box::new(file) as Box<dyn HostFile>)
                })
                .collect();
            commit_all(files, 4).unwrap();
        })
        .join()
        .unwrap();
        let seen = seen.lock().unwrap();
        let threads: std::collections::HashSet<_> = seen.iter().map(|entry| entry.0).collect();
        assert_eq!(threads.len(), 4, "4 threads, one file each: {seen:?}");
        let off: Vec<_> = seen.iter().filter(|entry| entry.1 != utility).collect();
        assert!(off.is_empty(), "not at the caller's class: {off:?}");
    }
}
