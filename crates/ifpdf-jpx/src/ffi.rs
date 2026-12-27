//! Calls of the `csrc/shim.c` shim. The only place with `unsafe` and with a choice by target in
//! Rust: a CPU check before any C call: the x86_64 build puts VEX code (`-mfma`, for MSVC
//! `/arch:AVX2`) in the header parse too.

use std::ffi::{c_char, c_int, c_void};

use crate::{Error, ErrorKind};

pub(crate) const KIND_OK: u32 = 0;
pub(crate) const KIND_MALFORMED: u32 = 1;
pub(crate) const KIND_UNSUPPORTED: u32 = 2;
pub(crate) const KIND_LIMIT: u32 = 3;
pub(crate) const KIND_USAGE: u32 = 4;

const WARNINGS: usize = 16;
const TEXT: usize = 256;
#[repr(C)]
pub(crate) struct Report {
    kind: u32,
    warnings_len: u32,
    warning_count: u64,
    peak: u64,
    message: [c_char; 512],
    warnings: [[c_char; TEXT]; WARNINGS],
}

impl Report {
    fn new() -> Box<Self> {
        Box::new(Report {
            kind: KIND_OK,
            warnings_len: 0,
            warning_count: 0,
            peak: 0,
            message: [0; 512],
            warnings: [[0; TEXT]; WARNINGS],
        })
    }

    pub(crate) fn kind(&self) -> u32 {
        self.kind
    }

    pub(crate) fn message(&self) -> String {
        text(&self.message)
    }

    pub(crate) fn warnings(&self) -> Vec<String> {
        let len = (self.warnings_len as usize).min(WARNINGS);
        self.warnings.iter().take(len).map(|w| text(w)).collect()
    }

    pub(crate) fn warning_count(&self) -> u64 {
        self.warning_count
    }

    pub(crate) fn peak(&self) -> u64 {
        self.peak
    }
}

fn text(raw: &[c_char]) -> String {
    let bytes: Vec<u8> = raw
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Info {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
    pub numcomps: u32,
    pub color_space: i32,
    pub icc_len: u32,
    /// The nominal tile size and the tiles across and down; by [`read_header`] only.
    pub tdx: u32,
    pub tdy: u32,
    pub tw: u32,
    pub th: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Comp {
    pub dx: u32,
    pub dy: u32,
    pub w: u32,
    pub h: u32,
    pub x0: u32,
    pub y0: u32,
    pub prec: u32,
    pub sgnd: u32,
    pub alpha: u32,
}

/// The alignment of an OpenJPEG block (`csrc/alloc.c` aligns the user pointer to 16 or 32
/// inside it).
const BLOCK_ALIGN: usize = 16;

fn block_layout(size: usize) -> Option<std::alloc::Layout> {
    std::alloc::Layout::from_size_align(size.max(1), BLOCK_ALIGN).ok()
}

/// An OpenJPEG block from the Rust global allocator (`csrc/alloc.c`): so a counting global
/// allocator sees OpenJPEG's memory. `zero` — zeroed. NULL — no memory.
#[unsafe(no_mangle)]
pub extern "C" fn ifpdf_jpx_raw_alloc(size: usize, zero: c_int) -> *mut c_void {
    match block_layout(size) {
        // SAFETY: the layout's size is at least 1.
        Some(layout) if zero != 0 => unsafe { std::alloc::alloc_zeroed(layout) }.cast(),
        // SAFETY: as above.
        Some(layout) => unsafe { std::alloc::alloc(layout) }.cast(),
        None => std::ptr::null_mut(),
    }
}

/// Gives back a block of [`ifpdf_jpx_raw_alloc`].
///
/// # Safety
///
/// `raw` comes from [`ifpdf_jpx_raw_alloc`] with the same `size`, and is given back once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ifpdf_jpx_raw_free(raw: *mut c_void, size: usize) {
    if let (false, Some(layout)) = (raw.is_null(), block_layout(size)) {
        // SAFETY: the caller's contract: the block and its layout are those of the allocation.
        unsafe { std::alloc::dealloc(raw.cast(), layout) }
    }
}

unsafe extern "C" {
    fn pdfe_jpx_read_header(
        data: *const u8,
        len: usize,
        is_jp2: c_int,
        budget: u64,
        info: *mut Info,
        comps: *mut Comp,
        cap: u32,
        report: *mut Report,
    ) -> c_int;
    fn pdfe_jpx_decode(
        data: *const u8,
        len: usize,
        is_jp2: c_int,
        budget: u64,
        raw_palette: c_int,
        strict: c_int,
        component: *const u32,
        info: *mut Info,
        comps: *mut Comp,
        cap: u32,
        report: *mut Report,
    ) -> *mut c_void;
    fn pdfe_jpx_plane(handle: *const c_void, comp: u32, len: usize) -> *const i32;
    fn pdfe_jpx_release(handle: *mut c_void);
    #[cfg(test)]
    fn pdfe_jpx_alloc_begin(budget: u64);
    #[cfg(test)]
    fn pdfe_jpx_alloc_used() -> u64;
}

/// Whether the CPU has what the `build.rs` build puts into the code: on x86_64 FMA3 and AVX, for
/// MSVC with `/arch:AVX2` also AVX2.
pub(crate) fn cpu_check() -> Result<(), Error> {
    #[cfg(target_arch = "x86_64")]
    {
        let avx2 = env!("PDFE_JPX_NEEDS_AVX2") == "1";
        let ok = std::arch::is_x86_feature_detected!("fma")
            && std::arch::is_x86_feature_detected!("avx")
            && (!avx2 || std::arch::is_x86_feature_detected!("avx2"));
        if !ok {
            return Err(Error::new(
                ErrorKind::Unsupported,
                if avx2 {
                    "processor without FMA3, AVX or AVX2: the JPEG 2000 decoder build requires them"
                } else {
                    "processor without FMA3 or AVX: the JPEG 2000 decoder build requires them"
                },
            ));
        }
    }
    Ok(())
}

/// The header: the information and the components (at most `cap`; `info.numcomps` is all).
pub(crate) fn read_header(
    data: &[u8],
    is_jp2: bool,
    budget: u64,
    cap: usize,
) -> Result<(Info, Vec<Comp>, Box<Report>), Box<Report>> {
    let mut report = Report::new();
    let mut info = Info::default();
    let mut comps = vec![Comp::default(); cap];
    // SAFETY: `data` lives for the whole call; `info`, `comps` (capacity `cap`) and `report` are
    // its own buffers; the shim writes no further than `cap`.
    let rc = unsafe {
        pdfe_jpx_read_header(
            data.as_ptr(),
            data.len(),
            c_int::from(is_jp2),
            budget,
            &mut info,
            comps.as_mut_ptr(),
            u32::try_from(cap).unwrap_or(u32::MAX),
            &mut *report,
        )
    };
    if rc != 0 {
        return Err(report);
    }
    comps.truncate((info.numcomps as usize).min(cap));
    Ok((info, comps, report))
}

/// What [`decode`] decompresses and how.
pub(crate) struct Request<'a> {
    pub data: &'a [u8],
    pub is_jp2: bool,
    /// The OpenJPEG memory.
    pub budget: u64,
    pub raw_palette: bool,
    pub strict: bool,
    /// One codestream component alone.
    pub component: Option<u32>,
    /// The largest number of components.
    pub cap: usize,
}

/// Decompression; `view` gets the information, the components, their planes in OpenJPEG's own
/// memory, without a copy, and the report. The image is freed after it.
pub(crate) fn decode<R>(
    request: &Request<'_>,
    view: impl FnOnce(&Info, &[Comp], &[&[i32]], &Report) -> Result<R, Error>,
) -> Result<R, Result<Box<Report>, Error>> {
    let cap = request.cap;
    let mut report = Report::new();
    let mut info = Info::default();
    let mut comps = vec![Comp::default(); cap];
    let component = request.component;
    // SAFETY: as in `read_header`; `component` lives for the call; the result is an OpenJPEG image
    // or NULL.
    let handle = unsafe {
        pdfe_jpx_decode(
            request.data.as_ptr(),
            request.data.len(),
            c_int::from(request.is_jp2),
            request.budget,
            c_int::from(request.raw_palette),
            c_int::from(request.strict),
            component.as_ref().map_or(std::ptr::null(), |c| c),
            &mut info,
            comps.as_mut_ptr(),
            u32::try_from(cap).unwrap_or(u32::MAX),
            &mut *report,
        )
    };
    if handle.is_null() {
        return Err(Ok(report));
    }
    let image = Release(handle);
    if info.numcomps as usize > cap {
        return Err(Err(Error::new(
            ErrorKind::Limit,
            format!(
                "JPX: {} components after decompression, limit {cap}",
                info.numcomps
            ),
        )));
    }
    comps.truncate(info.numcomps as usize);
    let mut planes = Vec::with_capacity(comps.len());
    for (index, comp) in comps.iter().enumerate() {
        planes.push(image.plane(index as u32, comp).map_err(Err)?);
    }
    view(&info, &comps, &planes, &report).map_err(Err)
}

/// An OpenJPEG image, freed on drop.
struct Release(*mut c_void);

impl Release {
    /// The samples of the component `index`, described by `comp`; they live as long as the image.
    fn plane(&self, index: u32, comp: &Comp) -> Result<&[i32], Error> {
        let len = (comp.w as usize)
            .checked_mul(comp.h as usize)
            .filter(|len| isize::try_from(len.saturating_mul(size_of::<i32>())).is_ok())
            .ok_or_else(|| {
                Error::new(ErrorKind::Limit, "JPX components exceed the address space")
            })?;
        // SAFETY: the image is alive; the shim checks the index and w·h == len.
        let samples = unsafe { pdfe_jpx_plane(self.0, index, len) };
        if samples.is_null() {
            return Err(Error::new(
                ErrorKind::Malformed,
                format!("JPX component {index} has no data"),
            ));
        }
        // SAFETY: `len` samples of an aligned OpenJPEG block, written by the decode, which nothing
        // writes to or frees before the drop of `self`, whose borrow the slice holds.
        Ok(unsafe { std::slice::from_raw_parts(samples, len) })
    }
}

impl Drop for Release {
    fn drop(&mut self) {
        // SAFETY: the pointer is the result of `pdfe_jpx_decode`, freed once.
        unsafe { pdfe_jpx_release(self.0) }
    }
}

/// The allocator: begin a session with a budget and read the counter (tests A7).
#[cfg(test)]
pub(crate) fn alloc_session(budget: u64) {
    // SAFETY: only the shim's thread-local counters.
    unsafe { pdfe_jpx_alloc_begin(budget) }
}

#[cfg(test)]
pub(crate) fn alloc_used() -> u64 {
    // SAFETY: only the shim's thread-local counters.
    unsafe { pdfe_jpx_alloc_used() }
}
