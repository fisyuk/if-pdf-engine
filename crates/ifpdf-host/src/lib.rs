//! Machine information: physical memory — for the default of the operation memory limit, free space
//! of the destination volume — for `output_bytes` (R4), peak RSS of the process — for the report of
//! the test stand. The only place of platform code (`unsafe`, `#[cfg]`) outside the codec shims;
//! the `libc` and `windows-sys` types do not leak out. If it cannot be found out — `None`: the
//! caller decides (a default and a warning).
//!
//! Here also is what the mechanism and the product share without product concepts: run resources
//! ([`Resources`]), the output file name ([`check_output_name`]) and the output sink
//! ([`OutputSink`]: a file by name, a streamed write, batch commit [`commit_all`], an in-memory
//! sink [`MemorySink`]).
//!
//! Sources of the calls: Unix — `sysconf(_SC_PHYS_PAGES)`, `sysconf(_SC_PAGESIZE)`,
//! `statvfs`/`statfs` (`f_bavail` — available to an unprivileged user), `getrusage` (`ru_maxrss`:
//! Linux — KiB, macOS — bytes; man getrusage of both systems); Linux also `/proc/self/cgroup`,
//! `/proc/self/mountinfo` and the cgroup memory limit files (the sources are in `cgroup.rs`);
//! Windows — `GlobalMemoryStatusEx`, `GetDiskFreeSpaceExW`, `GetProcessMemoryInfo`
//! (`PeakWorkingSetSize`), the Win32 API documentation.
//!
//! The real path of an opened file and of a folder: [`open_read`], [`real_path`],
//! [`real_folder`]; the calls per platform are in their documentation.
//!
//! The files an input may read: the permits of whoever runs the engine ([`Permit`]) and the
//! gate a file is opened through ([`open_permitted`], [`open_regular`]).
//!
//! The cancel of a run: the flag [`Cancel`] in [`Resources::cancel`], and for the command line
//! on Unix the handler of SIGINT and SIGTERM ([`cancel_on_signals`], [`end_by_signal`]).
//!
//!
//! An output file put in the place of its target when it is complete:
//! [`OutputFile`], [`placement`].
//!
//! The priority class of the engine's worker threads: [`ThreadClass`] — each worker a call spawns
//! takes the calling thread's class (macOS: `qos_class_self()`, `pthread_set_qos_class_self_np`,
//! the SDK headers `sys/qos.h` and `pthread/qos.h`).
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing,
        clippy::unreachable,
        clippy::todo,
        clippy::unimplemented
    )
)]

use std::path::{Path, PathBuf};

mod access;
mod cancel;
#[cfg(any(target_os = "linux", test))]
mod cgroup;
mod class;
mod file;
mod name;
mod output;
mod resources;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
use unix as sys;
#[cfg(windows)]
use windows as sys;

pub use access::{AccessError, Permit, open_permitted, open_regular, plain_path};
pub use cancel::{Cancel, Interrupts, cancel_on_signals, end_by_signal};
pub use class::ThreadClass;
pub use file::{OutputFile, Placement, placement};
pub use name::{NAME_MAX_BYTES, check_output_name, is_device_name};
pub use output::{CommitError, Error, HostFile, MemorySink, OutputSink, SinkKind, commit_all};
pub use resources::{LIBRARY_MEMORY, MACHINE_SHARE, MAX_THREADS, Resources};

/// Physical memory of the machine, in bytes; on Linux the least of it and the memory limit of the
/// process's cgroup, so that a container's limit is not taken for the host's memory.
///
pub fn physical_memory() -> Option<u64> {
    #[cfg(any(unix, windows))]
    {
        sys::physical_memory().filter(|&bytes| bytes > 0)
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}

/// Free space on the volume that holds `path` (the path must exist), in bytes — available to the
/// process without administrator rights.
pub fn free_space(path: &Path) -> Option<u64> {
    #[cfg(any(unix, windows))]
    {
        sys::free_space(path)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        None
    }
}

/// The largest RSS of the process since its start, in bytes.
pub fn peak_rss() -> Option<u64> {
    #[cfg(any(unix, windows))]
    {
        sys::peak_rss().filter(|&bytes| bytes > 0)
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}

/// Open the file at `path` for reading without blocking on the open: on Unix with `O_NONBLOCK`
/// (`open(2)`), so that a FIFO or a device opened in place of a regular file returns at once; on
/// Windows a plain open. The caller checks the handle before reading from it.
pub fn open_read(path: &Path) -> std::io::Result<std::fs::File> {
    #[cfg(unix)]
    {
        sys::open_read(path)
    }
    #[cfg(not(unix))]
    {
        std::fs::File::open(path)
    }
}

/// The real path of the opened `file`, as the system resolves it for the handle (symbolic links
/// included): Linux — `readlink` of `/proc/self/fd/<fd>` (proc(5)); macOS —
/// `fcntl(F_GETPATH)` (fcntl(2) of macOS); Windows — `GetFinalPathNameByHandleW` with
/// `FILE_NAME_NORMALIZED | VOLUME_NAME_DOS` (the Win32 API documentation), the form
/// `std::fs::canonicalize` gives. `None` where the system gives none (`/proc` not mounted, a
/// handle with no path, another platform): the caller refuses.
pub fn real_path(file: &std::fs::File) -> Option<PathBuf> {
    #[cfg(any(target_os = "linux", target_vendor = "apple", windows))]
    {
        sys::real_path(file)
    }
    #[cfg(not(any(target_os = "linux", target_vendor = "apple", windows)))]
    {
        let _ = file;
        None
    }
}

/// The real path of the folder at `path`, in the form of [`real_path`]: on Unix [`real_path`] of
/// the folder's own handle ([`open_read`]), not `realpath(3)`, which on macOS keeps a firmlink
/// prefix (`/System/Volumes/Data`) that `F_GETPATH` drops; on Windows `std::fs::canonicalize`,
/// which opens the folder and calls `GetFinalPathNameByHandleW` with the flags of [`real_path`];
/// `None` where the folder cannot be opened or the platform gives no real path.
pub fn real_folder(path: &Path) -> Option<PathBuf> {
    #[cfg(any(target_os = "linux", target_vendor = "apple"))]
    {
        sys::open_read(path)
            .ok()
            .and_then(|folder| sys::real_path(&folder))
    }
    #[cfg(windows)]
    {
        std::fs::canonicalize(path).ok()
    }
    #[cfg(not(any(target_os = "linux", target_vendor = "apple", windows)))]
    {
        let _ = path;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The memory and the peak RSS are present and plausible: the peak is not less than the
    /// allocated and touched buffer, the physical memory is more than the peak.
    #[test]
    fn memory_and_peak_are_plausible() {
        let memory = physical_memory().unwrap();
        assert!(memory >= 256 << 20, "physical memory {memory}");
        let buffer = vec![1u8; 64 << 20];
        assert_eq!(buffer.iter().map(|&b| u64::from(b)).sum::<u64>(), 64 << 20);
        let peak = peak_rss().unwrap();
        assert!(peak >= 64 << 20, "peak {peak}");
        assert!(
            peak < memory,
            "peak {peak} is more than the memory {memory}"
        );
        drop(buffer);
    }

    /// The free space of the temporary folder is present; no path: `None`.
    #[test]
    fn free_space_of_temp_dir() {
        let free = free_space(&std::env::temp_dir()).unwrap();
        assert!(free > 0);
        assert!(free_space(Path::new("/нет/такого/пути/s136")).is_none());
    }
}
