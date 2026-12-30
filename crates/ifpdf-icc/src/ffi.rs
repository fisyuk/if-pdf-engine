//! Calls of the shim `csrc/shim.c`. The only place of the crate with `unsafe` (besides
//! `ffi::homebrew` in tests); outwards — safe wrappers.

use std::ffi::{c_char, c_int};
use std::ptr::NonNull;

#[cfg(all(test, target_os = "macos"))]
#[allow(unsafe_code)]
pub(crate) mod homebrew;

const STATUS_OK: c_int = 0;
const STATUS_LIMIT: c_int = 1;
const STATUS_LCMS: c_int = 2;
const STATUS_USAGE: c_int = 3;

const BUILTIN_NONE: c_int = 0;
const BUILTIN_LAB_D50: c_int = 1;

const TEXT: usize = 256;
/// The bytes of one name of `pdfe_icc_profile_colorants` (`PDFE_ICC_NAME`) and the most names it
/// gives (`cmsMAXCHANNELS`).
const NAME: usize = 33;
const NAMES: usize = 16;

#[repr(C)]
struct RawError {
    code: u32,
    text: [c_char; TEXT],
}

impl RawError {
    fn new() -> Self {
        RawError {
            code: 0,
            text: [0; TEXT],
        }
    }

    fn text(&self) -> String {
        let bytes: Vec<u8> = self
            .text
            .iter()
            .take_while(|&&c| c != 0)
            .map(|&c| c.to_ne_bytes()[0])
            .collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

#[repr(C)]
#[derive(Default)]
struct RawInfo {
    color_space: u32,
    pcs: u32,
    device_class: u32,
    channels: i32,
}

#[repr(C)]
struct RawSide {
    bytes: *const u8,
    len: usize,
    builtin: c_int,
    model: c_int,
}

/// An opaque transform of the shim.
#[repr(C)]
struct RawTransform {
    _private: [u8; 0],
}

unsafe extern "C" {
    #[cfg(test)]
    fn pdfe_icc_lcms_version() -> c_int;
    fn pdfe_icc_profile_info(
        bytes: *const u8,
        len: usize,
        builtin: c_int,
        budget: usize,
        info: *mut RawInfo,
        err: *mut RawError,
    ) -> c_int;
    fn pdfe_icc_profile_from_lab(
        bytes: *const u8,
        len: usize,
        builtin: c_int,
        budget: usize,
        has: *mut c_int,
        err: *mut RawError,
    ) -> c_int;
    fn pdfe_icc_profile_colorants(
        bytes: *const u8,
        len: usize,
        builtin: c_int,
        budget: usize,
        names: *mut c_char,
        count: *mut c_int,
        err: *mut RawError,
    ) -> c_int;
    fn pdfe_icc_transform_new(
        src: *const RawSide,
        dst: *const RawSide,
        intent: c_int,
        precalc: c_int,
        bpc: c_int,
        budget: usize,
        out: *mut *mut RawTransform,
        err: *mut RawError,
    ) -> c_int;
    fn pdfe_icc_transform_chain(
        sides: *const RawSide,
        count: c_int,
        in_model: c_int,
        out_model: c_int,
        intent: c_int,
        precalc: c_int,
        bpc: c_int,
        budget: usize,
        out: *mut *mut RawTransform,
        err: *mut RawError,
    ) -> c_int;
    fn pdfe_icc_transform_freeze(
        t: *mut RawTransform,
        bytes: *mut *mut u8,
        len: *mut usize,
        err: *mut RawError,
    ) -> c_int;
    fn pdfe_icc_bytes_free(bytes: *mut u8);
    fn pdfe_icc_transform_apply(
        t: *mut RawTransform,
        input: *const u16,
        output: *mut u16,
        pixels: u32,
    );
    fn pdfe_icc_transform_memory(t: *mut RawTransform) -> usize;
    fn pdfe_icc_transform_not_lcms(t: *const RawTransform) -> c_int;
    fn pdfe_icc_transform_free(t: *mut RawTransform);
}

/// A shim refusal.
#[derive(Debug)]
pub(crate) enum Failure {
    /// The memory plugin refused at least once.
    Limit,
    /// lcms2 returned NULL; the first code and text of the error handler.
    Lcms { code: u32, text: String },
    /// Wrong arguments of the shim.
    Usage,
}

fn failure(status: c_int, err: &RawError) -> Failure {
    match status {
        STATUS_LIMIT => Failure::Limit,
        STATUS_LCMS => Failure::Lcms {
            code: err.code,
            text: err.text(),
        },
        STATUS_USAGE => Failure::Usage,
        // An unknown shim outcome is a call error too.
        _ => Failure::Usage,
    }
}

/// A profile source for the shim.
#[derive(Clone, Copy)]
pub(crate) enum Source<'a> {
    Bytes(&'a [u8]),
    LabD50,
}

impl Source<'_> {
    fn raw(self, model: c_int) -> RawSide {
        match self {
            Source::Bytes(bytes) => RawSide {
                bytes: bytes.as_ptr(),
                len: bytes.len(),
                builtin: BUILTIN_NONE,
                model,
            },
            Source::LabD50 => RawSide {
                bytes: std::ptr::null(),
                len: 0,
                builtin: BUILTIN_LAB_D50,
                model,
            },
        }
    }
}

/// The profile header fields read by lcms2.
pub(crate) struct Info {
    pub color_space: u32,
    pub pcs: u32,
    pub device_class: u32,
    pub channels: i32,
}

/// `LCMS_VERSION` of the bundled `lcms2.h`.
#[cfg(test)]
pub(crate) fn lcms_version() -> i32 {
    // SAFETY: the shim function without arguments returns a constant.
    unsafe { pdfe_icc_lcms_version() }
}

/// Reads the profile header in a temporary context with the budget `budget`.
pub(crate) fn profile_info(source: Source<'_>, budget: usize) -> Result<Info, Failure> {
    let side = source.raw(0);
    let mut info = RawInfo::default();
    let mut err = RawError::new();
    // SAFETY: `side.bytes` points to `side.len` live bytes (or NULL for a built-in profile); the
    // shim only reads them and does not keep them after the return. `info` and `err` — own structs
    // with the C layout.
    let status = unsafe {
        pdfe_icc_profile_info(
            side.bytes,
            side.len,
            side.builtin,
            budget,
            &mut info,
            &mut err,
        )
    };
    if status == STATUS_OK {
        Ok(Info {
            color_space: info.color_space,
            pcs: info.pcs,
            device_class: info.device_class,
            channels: info.channels,
        })
    } else {
        Err(failure(status, &err))
    }
}

/// Whether Lab D50 → the profile builds at relative colorimetric, in a temporary context with the
/// budget `budget`.
pub(crate) fn profile_from_lab(source: Source<'_>, budget: usize) -> Result<bool, Failure> {
    let side = source.raw(0);
    let mut has: c_int = 0;
    let mut err = RawError::new();
    // SAFETY: `side.bytes` points to `side.len` live bytes (or NULL for a built-in profile); the
    // shim only reads them and does not keep them after the return. `has` and `err` — own values
    // with the C layout.
    let status = unsafe {
        pdfe_icc_profile_from_lab(
            side.bytes,
            side.len,
            side.builtin,
            budget,
            &mut has,
            &mut err,
        )
    };
    match status {
        STATUS_OK => Ok(has != 0),
        _ => Err(failure(status, &err)),
    }
}

/// The bytes of the names in the tag `clrt`, in a temporary context with the budget `budget`; empty
/// without the tag or with one that does not read.
pub(crate) fn profile_colorants(
    source: Source<'_>,
    budget: usize,
) -> Result<Vec<Vec<u8>>, Failure> {
    let side = source.raw(0);
    let mut names: [[c_char; NAME]; NAMES] = [[0; NAME]; NAMES];
    let mut count: c_int = 0;
    let mut err = RawError::new();
    // SAFETY: `side.bytes` points to `side.len` live bytes (or NULL for a built-in profile); the
    // shim only reads them and does not keep them after the return. It writes at most `NAMES` names
    // of `NAME` bytes into `names`; `count` and `err` are own values with the C layout.
    let status = unsafe {
        pdfe_icc_profile_colorants(
            side.bytes,
            side.len,
            side.builtin,
            budget,
            names.as_mut_ptr().cast(),
            &mut count,
            &mut err,
        )
    };
    if status != STATUS_OK {
        return Err(failure(status, &err));
    }
    let count = usize::try_from(count).unwrap_or(0);
    let text = |name: &[c_char; NAME]| -> Vec<u8> {
        let name = name.iter().take_while(|&&c| c != 0);
        name.map(|&c| c.to_ne_bytes()[0]).collect()
    };
    Ok(names.iter().take(count).map(text).collect())
}

/// A shim transform with its own lcms2 context.
pub(crate) struct Handle {
    raw: NonNull<RawTransform>,
    in_channels: usize,
    out_channels: usize,
}

// SAFETY: the transform and its context belong only to this `Handle`; `cmsDoTransform` is reentrant
// (lcms2 2.19 documentation, `cmsDoTransform`; the cache is copied into a local one, `cmsxform.c`),
// the counters of the memory plugin are atomic.
unsafe impl Send for Handle {}
// SAFETY: see `Send`; through `&Handle` only `apply`, `memory` and `freeze` are available. `freeze`
// only reads the transform (lcms2 copies its pipeline) and allocates through the memory plugin,
// whose counters are atomic.
unsafe impl Sync for Handle {}

/// A side of the transform: the profile source, the shim model, the number of channels.
pub(crate) struct Side<'a> {
    pub source: Source<'a>,
    pub model: c_int,
    pub channels: usize,
}

impl Handle {
    pub(crate) fn new(
        src: &Side<'_>,
        dst: &Side<'_>,
        intent: c_int,
        precalc: impl Into<c_int>,
        bpc: c_int,
        budget: usize,
    ) -> Result<Handle, Failure> {
        // The precalculation code of the shim; `false` and `true` are its codes
        // 0 (default grid) and 1 (high resolution).
        let precalc: c_int = precalc.into();
        let raw_src = src.source.raw(src.model);
        let raw_dst = dst.source.raw(dst.model);
        let mut out: *mut RawTransform = std::ptr::null_mut();
        let mut err = RawError::new();
        // SAFETY: the sides point to live profile bytes (or NULL for a built-in one); the shim
        // copies them into its context and does not keep the pointers after the return. `out` and
        // `err` — own variables.
        let status = unsafe {
            pdfe_icc_transform_new(
                &raw_src, &raw_dst, intent, precalc, bpc, budget, &mut out, &mut err,
            )
        };
        if status != STATUS_OK {
            return Err(failure(status, &err));
        }
        let raw = NonNull::new(out).ok_or(Failure::Usage)?;
        Ok(Handle {
            raw,
            in_channels: src.channels,
            out_channels: dst.channels,
        })
    }

    /// The multi-profile transform over `sources` in a row; `src` and `dst` give
    /// the models and channel counts of the data (their `source` is not read).
    pub(crate) fn chain(
        sources: &[Source<'_>],
        src: &Side<'_>,
        dst: &Side<'_>,
        intent: c_int,
        precalc: c_int,
        bpc: c_int,
        budget: usize,
    ) -> Result<Handle, Failure> {
        let sides: Vec<RawSide> = sources.iter().map(|source| source.raw(0)).collect();
        let count = c_int::try_from(sides.len()).map_err(|_| Failure::Usage)?;
        let mut out: *mut RawTransform = std::ptr::null_mut();
        let mut err = RawError::new();
        // SAFETY: `sides` holds `count` sides, each pointing to live profile bytes
        // (or NULL for the built-in one); the shim copies them into its own
        // context and keeps no pointer after it returns. `out` and `err` are own
        // variables.
        let status = unsafe {
            pdfe_icc_transform_chain(
                sides.as_ptr(),
                count,
                src.model,
                dst.model,
                intent,
                precalc,
                bpc,
                budget,
                &mut out,
                &mut err,
            )
        };
        if status != STATUS_OK {
            return Err(failure(status, &err));
        }
        let raw = NonNull::new(out).ok_or(Failure::Usage)?;
        Ok(Handle {
            raw,
            in_channels: src.channels,
            out_channels: dst.channels,
        })
    }

    /// The transform as the bytes of a device-link profile (version 3.4, the
    /// flags of the transform).
    pub(crate) fn freeze(&self) -> Result<Vec<u8>, Failure> {
        let mut bytes: *mut u8 = std::ptr::null_mut();
        let mut len: usize = 0;
        let mut err = RawError::new();
        // SAFETY: the transform lives as long as `Handle`; the shim only reads it
        // and writes the block pointer and its length into own variables.
        let status =
            unsafe { pdfe_icc_transform_freeze(self.raw.as_ptr(), &mut bytes, &mut len, &mut err) };
        if status != STATUS_OK {
            return Err(failure(status, &err));
        }
        if bytes.is_null() {
            return Err(Failure::Usage);
        }
        // SAFETY: on success the shim returns a malloc block of exactly `len`
        // initialized bytes; it is copied and freed once, here.
        let copy = unsafe {
            let copy = std::slice::from_raw_parts(bytes, len).to_vec();
            pdfe_icc_bytes_free(bytes);
            copy
        };
        Ok(copy)
    }

    /// Transforms `pixels` pixels. The lengths are checked here so that the shim does not go beyond
    /// the buffers; `false` — the lengths do not agree.
    pub(crate) fn apply(&self, input: &[u16], output: &mut [u16], pixels: u32) -> bool {
        let n = pixels as usize;
        if self.in_channels.checked_mul(n) != Some(input.len())
            || self.out_channels.checked_mul(n) != Some(output.len())
        {
            return false;
        }
        // SAFETY: the buffer lengths are exactly `pixels` pixels of the input and output format
        // (checked above), the buffers do not overlap (`&` and `&mut`); `cmsDoTransform` is
        // reentrant.
        unsafe {
            pdfe_icc_transform_apply(
                self.raw.as_ptr(),
                input.as_ptr(),
                output.as_mut_ptr(),
                pixels,
            )
        };
        true
    }

    /// Live bytes of the context pool by the memory plugin counter. The ISO 18619 link of mode 2
    /// uses its own matrix, not the lcms one.
    pub(crate) fn not_lcms(&self) -> bool {
        // SAFETY: the transform lives as long as `Handle`; the call reads one field.
        unsafe { pdfe_icc_transform_not_lcms(self.raw.as_ptr()) != 0 }
    }

    pub(crate) fn memory(&self) -> usize {
        // SAFETY: the transform is alive while the `Handle` is alive; the function reads an atomic
        // counter.
        unsafe { pdfe_icc_transform_memory(self.raw.as_ptr()) }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the pointer was obtained from `pdfe_icc_transform_new` and is freed once.
        unsafe { pdfe_icc_transform_free(self.raw.as_ptr()) }
    }
}
