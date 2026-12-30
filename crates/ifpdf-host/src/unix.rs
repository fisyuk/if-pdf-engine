//! Unix: `sysconf`, `statvfs` (macOS: `statfs`, since `statvfs` has 32-bit block counters there),
//! `getrusage`; Linux: the cgroup memory limit files (`cgroup.rs`); the open with `O_NONBLOCK` and
//! the real path of a handle (Linux `/proc/self/fd/<fd>`, macOS `fcntl(F_GETPATH)`).
#![allow(unsafe_code)]

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;
#[cfg(any(target_os = "linux", target_vendor = "apple"))]
use std::path::PathBuf;

pub(crate) fn physical_memory() -> Option<u64> {
    // SAFETY: `sysconf` has no pointers; a negative result means 'no information'.
    let pages = unsafe { libc::sysconf(libc::_SC_PHYS_PAGES) };
    // SAFETY: the same.
    let size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    let physical = u64::try_from(pages)
        .ok()
        .zip(u64::try_from(size).ok())
        .and_then(|(pages, size)| pages.checked_mul(size));
    #[cfg(target_os = "linux")]
    {
        let read = |path: &Path| std::fs::read_to_string(path).ok();
        let cgroup = read(Path::new("/proc/self/cgroup"));
        let mountinfo = read(Path::new("/proc/self/mountinfo"));
        let limit = cgroup
            .zip(mountinfo)
            .and_then(|(cgroup, mountinfo)| crate::cgroup::memory_limit(&cgroup, &mountinfo, read));
        if let Some(limit) = limit {
            return Some(physical.map_or(limit, |physical| physical.min(limit)));
        }
    }
    physical
}

fn c_path(path: &Path) -> Option<CString> {
    CString::new(path.as_os_str().as_bytes()).ok()
}

#[cfg(target_vendor = "apple")]
pub(crate) fn free_space(path: &Path) -> Option<u64> {
    let stat = filled_statfs(path)?;
    stat.f_bavail.checked_mul(u64::from(stat.f_bsize))
}

#[cfg(not(target_vendor = "apple"))]
pub(crate) fn free_space(path: &Path) -> Option<u64> {
    let path = c_path(path)?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
    // SAFETY: `path` is a zero-terminated C string, `stat` is a buffer for `struct statvfs`.
    let code = unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) };
    if code != 0 {
        return None;
    }
    // SAFETY: at code 0 the structure is filled.
    let stat = unsafe { stat.assume_init() };
    #[allow(clippy::useless_conversion)]
    let (avail, size) = (u64::from(stat.f_bavail), u64::from(stat.f_frsize));
    avail.checked_mul(size)
}

pub(crate) fn peak_rss() -> Option<u64> {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
    // SAFETY: `usage` is a buffer for `struct rusage`.
    let code = unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) };
    if code != 0 {
        return None;
    }
    // SAFETY: at code 0 the structure is filled.
    let usage = unsafe { usage.assume_init() };
    let max = u64::try_from(usage.ru_maxrss).ok()?;
    // macOS is in bytes, the other Unix systems in KiB.
    if cfg!(target_vendor = "apple") {
        Some(max)
    } else {
        max.checked_mul(1024)
    }
}

pub(crate) fn open_read(path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
}

/// Linux: the link `/proc/self/fd/<fd>` names the path the descriptor was opened by, resolved
/// (proc(5)); a descriptor with no path in the tree (a pipe, a socket) gives a text that is not an
/// absolute path, and so `None`.
#[cfg(target_os = "linux")]
pub(crate) fn real_path(file: &std::fs::File) -> Option<PathBuf> {
    use std::os::fd::AsRawFd as _;
    let link = std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())).ok()?;
    link.is_absolute().then_some(link)
}

/// macOS: `fcntl(F_GETPATH)` fills a buffer of `MAXPATHLEN` bytes with the path of the descriptor
/// (fcntl(2) of macOS).
#[cfg(target_vendor = "apple")]
pub(crate) fn real_path(file: &std::fs::File) -> Option<PathBuf> {
    use std::os::fd::AsRawFd as _;
    use std::os::unix::ffi::OsStringExt as _;
    let mut buffer = vec![0u8; usize::try_from(libc::MAXPATHLEN).ok()?];
    // SAFETY: `buffer` holds `MAXPATHLEN` bytes, the size `F_GETPATH` writes at most; the
    // descriptor is open for the lifetime of `file`.
    let code = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, buffer.as_mut_ptr()) };
    if code == -1 {
        return None;
    }
    let length = buffer.iter().position(|&byte| byte == 0)?;
    buffer.truncate(length);
    let path = PathBuf::from(std::ffi::OsString::from_vec(buffer));
    path.is_absolute().then_some(path)
}

// --- Output files ---

/// Whether the volume that holds `path` is known to be local (statfs(2) of macOS: `MNT_LOCAL`).
#[cfg(target_vendor = "apple")]
pub(crate) fn local_volume(path: &Path) -> bool {
    filled_statfs(path).is_some_and(|stat| stat.f_flags & (libc::MNT_LOCAL as u32) != 0)
}

/// Whether the volume that holds `path` is known to be local: the types of statfs(2) of Linux that
/// are never a network's. The value of ext4 is that of ext2 and ext3 too.
#[cfg(target_os = "linux")]
pub(crate) fn local_volume(path: &Path) -> bool {
    #[allow(clippy::unnecessary_cast)]
    let local = [
        libc::EXT4_SUPER_MAGIC as i64,
        libc::XFS_SUPER_MAGIC as i64,
        libc::BTRFS_SUPER_MAGIC as i64,
        libc::F2FS_SUPER_MAGIC as i64,
        libc::TMPFS_MAGIC as i64,
        libc::OVERLAYFS_SUPER_MAGIC as i64,
    ];
    #[allow(clippy::unnecessary_cast)]
    filled_statfs(path).is_some_and(|stat| local.contains(&(stat.f_type as i64)))
}

#[cfg(not(any(target_os = "linux", target_vendor = "apple")))]
pub(crate) fn local_volume(_path: &Path) -> bool {
    false
}

/// `statfs` of the volume that holds `path`.
#[cfg(any(target_os = "linux", target_vendor = "apple"))]
fn filled_statfs(path: &Path) -> Option<libc::statfs> {
    let path = c_path(path)?;
    let mut stat = std::mem::MaybeUninit::<libc::statfs>::zeroed();
    // SAFETY: `path` is a zero-terminated C string, `stat` is a buffer for `struct statfs`.
    let code = unsafe { libc::statfs(path.as_ptr(), stat.as_mut_ptr()) };
    // SAFETY: at code 0 the structure is filled.
    (code == 0).then(|| unsafe { stat.assume_init() })
}

/// Sends what is written to `file` to its volume and tells the errors that were put off. Not
/// `File::sync_all`: on macOS that is `F_FULLFSYNC`, which an SMB mount refuses.
pub(crate) fn sync(file: &std::fs::File) -> std::io::Result<()> {
    use std::os::fd::AsRawFd as _;
    loop {
        // SAFETY: the descriptor is open; the call has no pointers.
        if unsafe { libc::fsync(file.as_raw_fd()) } == 0 {
            return Ok(());
        }
        let error = std::io::Error::last_os_error();
        if error.kind() != std::io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// The bytes of a file mapped for reading.
pub(crate) struct Mapping {
    at: std::ptr::NonNull<libc::c_void>,
    length: usize,
}

// SAFETY: the mapping is only read, from any thread, and lives until the drop.
unsafe impl Send for Mapping {}
// SAFETY: the same.
unsafe impl Sync for Mapping {}

impl Mapping {
    /// The first `length` bytes of `file`, more than none. The mapping outlives the descriptor.
    pub(crate) fn new(file: &std::fs::File, length: usize) -> std::io::Result<Mapping> {
        use std::os::fd::AsRawFd as _;
        // SAFETY: a new mapping at an address of the system's choice; the descriptor is open.
        let at = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                length,
                libc::PROT_READ,
                libc::MAP_SHARED,
                file.as_raw_fd(),
                0,
            )
        };
        if at == libc::MAP_FAILED {
            return Err(std::io::Error::last_os_error());
        }
        let at = std::ptr::NonNull::new(at).ok_or_else(|| std::io::Error::other("mmap gave 0"))?;
        Ok(Mapping { at, length })
    }
}

impl AsRef<[u8]> for Mapping {
    fn as_ref(&self) -> &[u8] {
        // SAFETY: `length` bytes are mapped at `at` until the drop, and the process does not write
        // the file once it is mapped.
        unsafe { std::slice::from_raw_parts(self.at.as_ptr().cast(), self.length) }
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: the mapping of `new`, unmapped once.
        unsafe { libc::munmap(self.at.as_ptr(), self.length) };
    }
}

// --- Signals ---

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicPtr, Ordering};

/// The flag the handler sets: a clone leaked for the life of the process (`Arc::into_raw`).
static FLAG: AtomicPtr<AtomicBool> = AtomicPtr::new(std::ptr::null_mut());
/// The signal the handler received since the install; 0 — none.
static RECEIVED: AtomicI32 = AtomicI32::new(0);
/// Whether SIGINT, SIGTERM carry the handler now.
static INT_ON: AtomicBool = AtomicBool::new(false);
static TERM_ON: AtomicBool = AtomicBool::new(false);

/// The previous actions of the signals the install replaced.
pub(crate) struct Installed {
    previous: Vec<(libc::c_int, libc::sigaction)>,
}

impl std::fmt::Debug for Installed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let signals: Vec<libc::c_int> = self.previous.iter().map(|(signal, _)| *signal).collect();
        f.debug_struct("Installed")
            .field("signals", &signals)
            .finish()
    }
}

fn installed_flag(signal: libc::c_int) -> Option<&'static AtomicBool> {
    match signal {
        libc::SIGINT => Some(&INT_ON),
        libc::SIGTERM => Some(&TERM_ON),
        _ => None,
    }
}

fn default_action(signal: libc::c_int) {
    // SAFETY: a zeroed `sigaction` is a valid value; `sigemptyset` and `sigaction` get pointers to
    // live locals, and both are async-signal-safe (POSIX.1-2024, 2.4.3), so this runs in the
    // handler too.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = libc::SIG_DFL;
        libc::sigemptyset(&mut action.sa_mask);
        libc::sigaction(signal, &action, std::ptr::null_mut());
    }
}

extern "C" fn on_signal(signal: libc::c_int) {
    RECEIVED.store(signal, Ordering::Relaxed);
    let flag = FLAG.load(Ordering::Acquire);
    if !flag.is_null() {
        // SAFETY: the pointer comes from `Arc::into_raw` and is never released.
        unsafe { (*flag).store(true, Ordering::Relaxed) };
    }
    // The delivered signal is reset by `SA_RESETHAND`; the other one is reset here.
    for other in [libc::SIGINT, libc::SIGTERM] {
        if other != signal && installed_flag(other).is_some_and(|on| on.load(Ordering::Relaxed)) {
            default_action(other);
        }
    }
}

pub(crate) fn install(cancel: &crate::Cancel) -> Installed {
    let leaked = std::sync::Arc::into_raw(cancel.shared()).cast_mut();
    FLAG.store(leaked, Ordering::Release);
    RECEIVED.store(0, Ordering::Relaxed);
    let mut previous = Vec::new();
    for signal in [libc::SIGINT, libc::SIGTERM] {
        // SAFETY: zeroed `sigaction` values are valid; the calls get pointers to live locals.
        unsafe {
            let mut old: libc::sigaction = std::mem::zeroed();
            if libc::sigaction(signal, std::ptr::null(), &mut old) != 0 {
                continue;
            }
            if old.sa_sigaction == libc::SIG_IGN {
                continue; // an inherited "ignore" stays
            }
            let mut action: libc::sigaction = std::mem::zeroed();
            let handler: extern "C" fn(libc::c_int) = on_signal;
            action.sa_sigaction = handler as libc::sighandler_t;
            action.sa_flags = libc::SA_RESETHAND | libc::SA_RESTART;
            libc::sigemptyset(&mut action.sa_mask);
            libc::sigaddset(&mut action.sa_mask, libc::SIGINT);
            libc::sigaddset(&mut action.sa_mask, libc::SIGTERM);
            if let Some(on) = installed_flag(signal) {
                on.store(true, Ordering::Relaxed);
            }
            if libc::sigaction(signal, &action, std::ptr::null_mut()) == 0 {
                previous.push((signal, old));
            } else if let Some(on) = installed_flag(signal) {
                on.store(false, Ordering::Relaxed);
            }
        }
    }
    Installed { previous }
}

impl Drop for Installed {
    fn drop(&mut self) {
        for (signal, old) in &self.previous {
            if let Some(on) = installed_flag(*signal) {
                on.store(false, Ordering::Relaxed);
            }
            // SAFETY: `old` is the action `sigaction` returned at the install.
            unsafe { libc::sigaction(*signal, old, std::ptr::null_mut()) };
        }
    }
}

pub(crate) fn received() -> Option<i32> {
    match RECEIVED.load(Ordering::Relaxed) {
        0 => None,
        signal => Some(signal),
    }
}

pub(crate) fn raise_default(signal: i32) {
    default_action(signal);
    // SAFETY: the set is a live local; `pthread_sigmask` and `raise` take a signal number only.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, signal);
        libc::pthread_sigmask(libc::SIG_UNBLOCK, &set, std::ptr::null_mut());
        libc::raise(signal);
    }
}

// --- The priority class of a thread ---

#[cfg(target_os = "macos")]
unsafe extern "C" {
    /// The requested QoS class of the calling thread: one of the `qos_class_t` values of the
    /// macOS SDK header `sys/qos.h` (libSystem; the `libc` crate does not bind it). Taken as a
    /// plain number, so that a value outside the enumeration is not undefined behaviour.
    safe fn qos_class_self() -> libc::c_uint;
}

/// macOS: `qos_class_self()` (`sys/qos.h` of the SDK).
#[cfg(target_os = "macos")]
pub(crate) fn thread_class() -> u32 {
    qos_class_self()
}

/// macOS: `pthread_set_qos_class_self_np(class, 0)` (`pthread/qos.h` of the SDK) for one of the
/// five classes it accepts; any other value (`QOS_CLASS_UNSPECIFIED`: a thread out of the QoS
/// system) — nothing. A refusal (`EPERM` for a thread opted out of the QoS system) is ignored: only
/// the scheduling depends on it.
#[cfg(target_os = "macos")]
pub(crate) fn set_thread_class(raw: u32) {
    use libc::qos_class_t::{
        QOS_CLASS_BACKGROUND, QOS_CLASS_DEFAULT, QOS_CLASS_USER_INITIATED,
        QOS_CLASS_USER_INTERACTIVE, QOS_CLASS_UTILITY,
    };
    let known = [
        QOS_CLASS_USER_INTERACTIVE,
        QOS_CLASS_USER_INITIATED,
        QOS_CLASS_DEFAULT,
        QOS_CLASS_UTILITY,
        QOS_CLASS_BACKGROUND,
    ];
    if let Some(class) = known.into_iter().find(|&class| class as u32 == raw) {
        // SAFETY: no pointers; `class` is a value the call accepts, the relative priority 0 is in
        // its range (0 down to `QOS_MIN_RELATIVE_PRIORITY`).
        let _ = unsafe { libc::pthread_set_qos_class_self_np(class, 0) };
    }
}

/// The classes of `sys/qos.h` that [`crate::ThreadClass`] names: the two below
/// `QOS_CLASS_DEFAULT` a worker takes, the default and `QOS_CLASS_USER_INTERACTIVE` (test hooks).
#[cfg(target_os = "macos")]
pub(crate) const UTILITY: u32 = libc::qos_class_t::QOS_CLASS_UTILITY as u32;
#[cfg(target_os = "macos")]
pub(crate) const BACKGROUND: u32 = libc::qos_class_t::QOS_CLASS_BACKGROUND as u32;
#[cfg(target_os = "macos")]
pub(crate) const DEFAULT: u32 = libc::qos_class_t::QOS_CLASS_DEFAULT as u32;
#[cfg(target_os = "macos")]
pub(crate) const USER_INTERACTIVE: u32 = libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE as u32;
