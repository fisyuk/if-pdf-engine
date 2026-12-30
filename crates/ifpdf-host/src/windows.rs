//! Windows: `GlobalMemoryStatusEx`, `GetDiskFreeSpaceExW`, `GetProcessMemoryInfo`,
//! `GetFinalPathNameByHandleW`; the mapping of a file and `GetDriveTypeW`.
#![allow(unsafe_code)]

use std::os::windows::ffi::{OsStrExt, OsStringExt as _};
use std::os::windows::io::AsRawHandle as _;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_NAME_NORMALIZED, GetDiskFreeSpaceExW, GetDriveTypeW, GetFinalPathNameByHandleW,
    GetVolumePathNameW, VOLUME_NAME_DOS,
};
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, PAGE_READONLY,
    UnmapViewOfFile,
};
use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::GetCurrentProcess;
use windows_sys::Win32::System::WindowsProgramming::{DRIVE_FIXED, DRIVE_RAMDISK};

pub(crate) fn physical_memory() -> Option<u64> {
    let mut status = MEMORYSTATUSEX {
        dwLength: u32::try_from(std::mem::size_of::<MEMORYSTATUSEX>()).ok()?,
        dwMemoryLoad: 0,
        ullTotalPhys: 0,
        ullAvailPhys: 0,
        ullTotalPageFile: 0,
        ullAvailPageFile: 0,
        ullTotalVirtual: 0,
        ullAvailVirtual: 0,
        ullAvailExtendedVirtual: 0,
    };
    // SAFETY: `status` is a structure with `dwLength` filled, as the call requires.
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    (ok != 0).then_some(status.ullTotalPhys)
}

pub(crate) fn free_space(path: &Path) -> Option<u64> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut available = 0u64;
    // SAFETY: `wide` is a zero-terminated UTF-16 string; the result is in `available`, the other
    // pointers are null (the call allows it).
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(available)
}

pub(crate) fn peak_rss() -> Option<u64> {
    let size = u32::try_from(std::mem::size_of::<PROCESS_MEMORY_COUNTERS>()).ok()?;
    // SAFETY: a zeroed structure of numbers is a valid value.
    let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
    counters.cb = size;
    // SAFETY: the pseudo-handle of its own process and a buffer of size `size`.
    let ok = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) };
    (ok != 0).then_some(counters.PeakWorkingSetSize as u64)
}

/// `GetFinalPathNameByHandleW` with `FILE_NAME_NORMALIZED | VOLUME_NAME_DOS`: the result is the
/// length without the terminating zero, or the size needed with it where the buffer is short, or
/// 0 on failure (the Win32 API documentation).
pub(crate) fn real_path(file: &std::fs::File) -> Option<PathBuf> {
    let handle = file.as_raw_handle();
    let mut buffer = vec![0u16; 512];
    for _ in 0..2 {
        let size = u32::try_from(buffer.len()).ok()?;
        // SAFETY: `handle` is open for the lifetime of `file`; `buffer` holds `size` UTF-16 units.
        let length = unsafe {
            GetFinalPathNameByHandleW(
                handle,
                buffer.as_mut_ptr(),
                size,
                FILE_NAME_NORMALIZED | VOLUME_NAME_DOS,
            )
        };
        let length = usize::try_from(length).ok()?;
        if length == 0 {
            return None;
        }
        if length < buffer.len() {
            buffer.truncate(length);
            let path = PathBuf::from(std::ffi::OsString::from_wide(&buffer));
            return path.is_absolute().then_some(path);
        }
        buffer = vec![0u16; length];
    }
    None
}

/// Whether the volume that holds `path` is known to be local: `DRIVE_FIXED` or `DRIVE_RAMDISK` of
/// `GetDriveTypeW` for the root `GetVolumePathNameW` gives.
pub(crate) fn local_volume(path: &Path) -> bool {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut root = vec![0u16; wide.len() + 2];
    let Ok(size) = u32::try_from(root.len()) else {
        return false;
    };
    // SAFETY: `wide` is a zero-terminated UTF-16 string, `root` holds `size` UTF-16 units.
    if unsafe { GetVolumePathNameW(wide.as_ptr(), root.as_mut_ptr(), size) } == 0 {
        return false;
    }
    // SAFETY: the call has filled `root` with a zero-terminated string.
    let kind = unsafe { GetDriveTypeW(root.as_ptr()) };
    kind == DRIVE_FIXED || kind == DRIVE_RAMDISK
}

/// Sends what is written to `file` to its volume and tells the errors that were put off
/// (`FlushFileBuffers`).
pub(crate) fn sync(file: &std::fs::File) -> std::io::Result<()> {
    file.sync_all()
}

/// The bytes of a file mapped for reading.
pub(crate) struct Mapping {
    at: MEMORY_MAPPED_VIEW_ADDRESS,
    length: usize,
}

// SAFETY: the view is only read, from any thread, and lives until the drop.
unsafe impl Send for Mapping {}
// SAFETY: the same.
unsafe impl Sync for Mapping {}

impl Mapping {
    /// The first `length` bytes of `file`, more than none. The view outlives the handles.
    pub(crate) fn new(file: &std::fs::File, length: usize) -> std::io::Result<Mapping> {
        let handle = file.as_raw_handle();
        // SAFETY: `handle` is open for the lifetime of `file`; no attributes and no name.
        let mapping = unsafe {
            CreateFileMappingW(
                handle,
                std::ptr::null(),
                PAGE_READONLY,
                0,
                0,
                std::ptr::null(),
            )
        };
        if mapping.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `mapping` is the open handle of the call above.
        let at = unsafe { MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, length) };
        let error = std::io::Error::last_os_error();
        // SAFETY: the handle is closed once; a view keeps the mapping alive.
        unsafe { CloseHandle(mapping) };
        if at.Value.is_null() {
            return Err(error);
        }
        Ok(Mapping { at, length })
    }
}

impl AsRef<[u8]> for Mapping {
    fn as_ref(&self) -> &[u8] {
        // SAFETY: `length` bytes are mapped at `at` until the drop, and the process does not write
        // the file once it is mapped.
        unsafe { std::slice::from_raw_parts(self.at.Value.cast_const().cast(), self.length) }
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: the view of `new`, unmapped once.
        unsafe { UnmapViewOfFile(self.at) };
    }
}
