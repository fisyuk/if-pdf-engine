//! Calls of the shim `csrc/shim.c`. The only place of the crate with `unsafe` (except
//! `ffi::homebrew` in tests); outward — safe wrappers.

use std::ffi::{CString, c_char, c_int};
use std::ptr::NonNull;

#[cfg(all(test, target_os = "macos"))]
#[allow(unsafe_code)]
pub(crate) mod homebrew;

pub(crate) const STATUS_OK: c_int = 0;
pub(crate) const STATUS_MALFORMED: c_int = 1;
pub(crate) const STATUS_LOAD: c_int = 2;
pub(crate) const STATUS_LIMIT: c_int = 3;
pub(crate) const STATUS_USAGE: c_int = 4;

/// A shim refusal: status and error.
pub(crate) type Fail = (c_int, Box<RawError>);

pub(crate) const SEGMENT_MOVE: i32 = 0;
pub(crate) const SEGMENT_LINE: i32 = 1;
pub(crate) const SEGMENT_CONIC: i32 = 2;
pub(crate) const SEGMENT_CUBIC: i32 = 3;

/// `FT_GLYPH_FORMAT_OUTLINE` (`ftimage.h`): `FT_IMAGE_TAG('o','u','t','l')`.
pub(crate) const GLYPH_FORMAT_OUTLINE: i32 = 0x6f75_746c;

/// The number of fields of `pdfe_ft_layout`.
#[cfg(all(test, target_os = "macos"))]
pub(crate) const LAYOUT: usize = 24;

#[repr(C)]
pub(crate) struct RawError {
    pub code: i32,
    text: [c_char; 128],
}

impl RawError {
    pub fn new() -> Self {
        RawError {
            code: 0,
            text: [0; 128],
        }
    }

    pub fn text(&self) -> String {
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
pub(crate) struct RawStats {
    pub live: usize,
    pub peak: usize,
    pub opcodes: u64,
    pub runs: u64,
    pub call_opcodes: u64,
    pub call_runs: u64,
    pub remembered: u64,
    pub outline_work: u64,
    pub call_outline_work: u64,
}

#[repr(C)]
pub(crate) struct RawInfo {
    pub num_glyphs: i64,
    pub face_flags: i64,
    pub bbox: [i64; 4],
    pub units_per_em: i32,
    pub num_charmaps: i32,
    format: [c_char; 32],
}

impl RawInfo {
    pub fn format(&self) -> String {
        let bytes: Vec<u8> = self
            .format
            .iter()
            .take_while(|&&c| c != 0)
            .map(|&c| c.to_ne_bytes()[0])
            .collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

#[repr(C)]
#[derive(Default)]
pub(crate) struct RawLoaded {
    pub cbox: [i64; 4],
    pub linear_hori_advance: i64,
    pub linear_vert_advance: i64,
    pub advance: [i64; 2],
    pub metrics: [i64; 8],
    pub format: i32,
    pub n_points: i32,
    pub n_contours: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct RawSegment {
    pub kind: i32,
    pub points: [i64; 6],
}

#[repr(C)]
#[derive(Default)]
pub(crate) struct RawBitmap {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub rows: u32,
    pub pitch: i32,
}

/// The shim's opaque structures.
#[repr(C)]
pub(crate) struct RawLibrary {
    _private: [u8; 0],
}

#[repr(C)]
pub(crate) struct RawFace {
    _private: [u8; 0],
}

unsafe extern "C" {
    fn pdfe_ft_library_new(
        budget: usize,
        call_opcodes: u64,
        opcodes: u64,
        call_outline_work: u64,
        outline_work: u64,
        stepping: c_int,
        out: *mut *mut RawLibrary,
        err: *mut RawError,
    ) -> c_int;
    fn pdfe_ft_library_done(lib: *mut RawLibrary);
    fn pdfe_ft_library_stats(lib: *const RawLibrary, out: *mut RawStats);
    fn pdfe_ft_library_version(lib: *const RawLibrary, out: *mut i32);
    fn pdfe_ft_face_new(
        lib: *mut RawLibrary,
        bytes: *const u8,
        len: usize,
        out: *mut *mut RawFace,
        err: *mut RawError,
    ) -> c_int;
    fn pdfe_ft_face_done(face: *mut RawFace);
    fn pdfe_ft_face_info(face: *const RawFace, out: *mut RawInfo);
    fn pdfe_ft_face_untrick(face: *mut RawFace);
    fn pdfe_ft_charmap(face: *const RawFace, index: i32, out: *mut i32) -> c_int;
    fn pdfe_ft_charmap_selected(face: *const RawFace) -> i32;
    fn pdfe_ft_select_charmap(face: *mut RawFace, index: i32, err: *mut RawError) -> c_int;
    fn pdfe_ft_char_index(
        face: *mut RawFace,
        code: u32,
        out: *mut u32,
        err: *mut RawError,
    ) -> c_int;
    fn pdfe_ft_name_index(
        face: *mut RawFace,
        name: *const c_char,
        out: *mut u32,
        err: *mut RawError,
    ) -> c_int;
    fn pdfe_ft_glyph_name(
        face: *mut RawFace,
        gid: u32,
        buf: *mut c_char,
        len: u32,
        found: *mut c_int,
        err: *mut RawError,
    ) -> c_int;
    fn pdfe_ft_sfnt_table(face: *mut RawFace, tag: u32, out: *mut i64, err: *mut RawError)
    -> c_int;
    fn pdfe_ft_set_size(
        face: *mut RawFace,
        width: i64,
        height: i64,
        xres: u32,
        yres: u32,
        err: *mut RawError,
    ) -> c_int;
    fn pdfe_ft_set_transform(face: *mut RawFace, m: *const i64);
    fn pdfe_ft_load(
        face: *mut RawFace,
        gid: u32,
        flags: i32,
        out: *mut RawLoaded,
        err: *mut RawError,
    ) -> c_int;
    fn pdfe_ft_outline(
        face: *mut RawFace,
        buf: *mut RawSegment,
        cap: usize,
        len: *mut usize,
        err: *mut RawError,
    ) -> c_int;
    fn pdfe_ft_render_mono(
        face: *mut RawFace,
        ppem: u16,
        out: *mut RawBitmap,
        err: *mut RawError,
    ) -> c_int;
    fn pdfe_ft_bitmap_copy(face: *const RawFace, buf: *mut u8, len: usize) -> c_int;
    fn pdfe_ft_matrix_multiply(a: *const i64, b: *mut i64);
    fn pdfe_ft_mul_fix(a: i64, b: i64) -> i64;
    fn pdfe_ft_long_bits() -> i32;
    #[cfg(all(test, target_os = "macos"))]
    fn pdfe_ft_layout(out: *mut u64);
}

/// An owning pointer to the shim's library. FreeType keeps no global state: the library can be
/// passed to another thread but not shared between threads (`Library` is `Send`, not `Sync`).
pub(crate) struct LibraryHandle(NonNull<RawLibrary>);

// SAFETY: the shim and FreeType keep no global mutable state; all the library's state is in its
// structure. It can be used from any thread in turn; simultaneous access is excluded by `Library:
// !Sync`.
unsafe impl Send for LibraryHandle {}

impl Drop for LibraryHandle {
    fn drop(&mut self) {
        // SAFETY: the pointer was obtained from `pdfe_ft_library_new`, the library's faces are
        // already closed (each `Face` borrows `&Library`).
        unsafe { pdfe_ft_library_done(self.0.as_ptr()) }
    }
}

pub(crate) fn library_new(limits: &crate::Limits, stepping: bool) -> Result<LibraryHandle, Fail> {
    let mut out = std::ptr::null_mut();
    let mut err = RawError::new();
    // SAFETY: the output pointers point to own variables.
    let status = unsafe {
        pdfe_ft_library_new(
            limits.memory,
            limits.call_opcodes,
            limits.opcodes,
            limits.call_outline_work,
            limits.outline_work,
            c_int::from(stepping),
            &mut out,
            &mut err,
        )
    };
    match NonNull::new(out) {
        Some(ptr) if status == STATUS_OK => Ok(LibraryHandle(ptr)),
        _ => Err((status, Box::new(err))),
    }
}

impl LibraryHandle {
    pub fn stats(&self) -> RawStats {
        let mut out = RawStats::default();
        // SAFETY: a live library, the output is an own structure.
        unsafe { pdfe_ft_library_stats(self.0.as_ptr(), &mut out) };
        out
    }

    pub fn version(&self) -> [i32; 3] {
        let mut out = [0i32; 3];
        // SAFETY: a live library, the output is an array of three numbers.
        unsafe { pdfe_ft_library_version(self.0.as_ptr(), out.as_mut_ptr()) };
        out
    }

    /// A new face from bytes; the bytes must live as long as the face.
    pub fn face_new(&self, bytes: &[u8]) -> Result<FaceHandle, Fail> {
        let mut out = std::ptr::null_mut();
        let mut err = RawError::new();
        // SAFETY: a live library; the bytes live at least as long as the face — they are held by
        // the `Face` in an `Arc<[u8]>` beside the `FaceHandle`.
        let status = unsafe {
            pdfe_ft_face_new(
                self.0.as_ptr(),
                bytes.as_ptr(),
                bytes.len(),
                &mut out,
                &mut err,
            )
        };
        match NonNull::new(out) {
            Some(ptr) if status == STATUS_OK => Ok(FaceHandle(ptr)),
            _ => Err((status, Box::new(err))),
        }
    }
}

/// An owning pointer to the shim's face.
pub(crate) struct FaceHandle(NonNull<RawFace>);

impl Drop for FaceHandle {
    fn drop(&mut self) {
        // SAFETY: the pointer was obtained from `pdfe_ft_face_new`, the library is alive (the face
        // borrows `&Library`).
        unsafe { pdfe_ft_face_done(self.0.as_ptr()) }
    }
}

/// The result of a shim call: `Ok` or (status, error).
pub(crate) type Status = Result<(), Fail>;

fn status(code: c_int, err: RawError) -> Status {
    if code == STATUS_OK {
        Ok(())
    } else {
        Err((code, Box::new(err)))
    }
}

impl FaceHandle {
    fn ptr(&self) -> *mut RawFace {
        self.0.as_ptr()
    }

    pub fn info(&self) -> RawInfo {
        let mut out = RawInfo {
            num_glyphs: 0,
            face_flags: 0,
            bbox: [0; 4],
            units_per_em: 0,
            num_charmaps: 0,
            format: [0; 32],
        };
        // SAFETY: a live face, the output is an own structure.
        unsafe { pdfe_ft_face_info(self.ptr(), &mut out) };
        out
    }

    pub fn untrick(&mut self) {
        // SAFETY: a live face.
        unsafe { pdfe_ft_face_untrick(self.ptr()) }
    }

    pub fn charmap(&self, index: i32) -> Option<[i32; 3]> {
        let mut out = [0i32; 3];
        // SAFETY: a live face; the shim checks the index; the output is three numbers.
        let code = unsafe { pdfe_ft_charmap(self.ptr(), index, out.as_mut_ptr()) };
        (code == STATUS_OK).then_some(out)
    }

    pub fn charmap_selected(&self) -> i32 {
        // SAFETY: a live face.
        unsafe { pdfe_ft_charmap_selected(self.ptr()) }
    }

    pub fn select_charmap(&mut self, index: i32) -> Status {
        let mut err = RawError::new();
        // SAFETY: a live face; the shim checks the index.
        let code = unsafe { pdfe_ft_select_charmap(self.ptr(), index, &mut err) };
        status(code, err)
    }

    pub fn char_index(&mut self, code: u32) -> Result<u32, Fail> {
        let mut out = 0u32;
        let mut err = RawError::new();
        // SAFETY: a live face; the output and the error are own variables.
        let code = unsafe { pdfe_ft_char_index(self.ptr(), code, &mut out, &mut err) };
        status(code, err).map(|()| out)
    }

    pub fn name_index(&mut self, name: &str) -> Result<u32, Fail> {
        let Ok(name) = CString::new(name) else {
            return Ok(0);
        };
        let mut out = 0u32;
        let mut err = RawError::new();
        // SAFETY: a live face; the name is a C string for the duration of the call; the output and
        // the error are own.
        let code = unsafe { pdfe_ft_name_index(self.ptr(), name.as_ptr(), &mut out, &mut err) };
        status(code, err).map(|()| out)
    }

    pub fn glyph_name(&mut self, gid: u32) -> Result<Option<String>, Fail> {
        let mut buf = [0 as c_char; 256];
        let mut found: c_int = 0;
        let mut err = RawError::new();
        // SAFETY: a live face; a 256-byte buffer, the length is passed; the output and the error
        // are own.
        let code = unsafe {
            pdfe_ft_glyph_name(self.ptr(), gid, buf.as_mut_ptr(), 256, &mut found, &mut err)
        };
        status(code, err)?;
        if found == 0 {
            return Ok(None);
        }
        let bytes: Vec<u8> = buf
            .iter()
            .take_while(|&&c| c != 0)
            .map(|&c| c.to_ne_bytes()[0])
            .collect();
        Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
    }

    pub fn sfnt_table(&mut self, tag: u32) -> Result<Option<u64>, Fail> {
        let mut len = -1i64;
        let mut err = RawError::new();
        // SAFETY: a live face; the output and the error are own variables.
        let code = unsafe { pdfe_ft_sfnt_table(self.ptr(), tag, &mut len, &mut err) };
        status(code, err).map(|()| u64::try_from(len).ok())
    }

    pub fn set_size(&mut self, width: i64, height: i64, xres: u32, yres: u32) -> Status {
        let mut err = RawError::new();
        // SAFETY: a live face, the error is an own structure.
        let code = unsafe { pdfe_ft_set_size(self.ptr(), width, height, xres, yres, &mut err) };
        status(code, err)
    }

    pub fn set_transform(&mut self, m: [i64; 4]) {
        // SAFETY: a live face; the matrix is four numbers.
        unsafe { pdfe_ft_set_transform(self.ptr(), m.as_ptr()) }
    }

    pub fn load(&mut self, gid: u32, flags: i32) -> Result<RawLoaded, Fail> {
        let mut out = RawLoaded::default();
        let mut err = RawError::new();
        // SAFETY: a live face, the outputs are own structures.
        let code = unsafe { pdfe_ft_load(self.ptr(), gid, flags, &mut out, &mut err) };
        status(code, err).map(|()| out)
    }

    pub fn outline(&mut self, cap: usize) -> Result<Vec<RawSegment>, Fail> {
        let mut buf = vec![RawSegment::default(); cap];
        let mut len = 0usize;
        let mut err = RawError::new();
        // SAFETY: a live face; a buffer for `cap` segments, the length is passed.
        let code =
            unsafe { pdfe_ft_outline(self.ptr(), buf.as_mut_ptr(), cap, &mut len, &mut err) };
        status(code, err)?;
        buf.truncate(len);
        Ok(buf)
    }

    pub fn render_mono(&mut self, ppem: u16) -> Result<(RawBitmap, Vec<u8>), Fail> {
        let mut out = RawBitmap::default();
        let mut err = RawError::new();
        // SAFETY: a live face, the outputs are own structures.
        let code = unsafe { pdfe_ft_render_mono(self.ptr(), ppem, &mut out, &mut err) };
        status(code, err)?;
        let row = out.pitch.unsigned_abs() as usize;
        let len = row.saturating_mul(out.rows as usize);
        let mut bits = vec![0u8; len];
        // SAFETY: a live face; the buffer is exactly |pitch| × rows bytes — that is how much the
        // shim copies, otherwise it returns USAGE without writing.
        let code = unsafe { pdfe_ft_bitmap_copy(self.ptr(), bits.as_mut_ptr(), len) };
        let mut err = RawError::new();
        err.code = 0;
        status(code, err)?;
        Ok((out, bits))
    }
}

pub(crate) fn matrix_multiply(a: [i64; 4], b: [i64; 4]) -> [i64; 4] {
    let mut out = b;
    // SAFETY: both matrices are four numbers each.
    unsafe { pdfe_ft_matrix_multiply(a.as_ptr(), out.as_mut_ptr()) };
    out
}

pub(crate) fn mul_fix(a: i64, b: i64) -> i64 {
    // SAFETY: a pure function over numbers.
    unsafe { pdfe_ft_mul_fix(a, b) }
}

pub(crate) fn long_bits() -> u32 {
    // SAFETY: a pure function.
    unsafe { pdfe_ft_long_bits() }.unsigned_abs()
}

#[cfg(all(test, target_os = "macos"))]
pub(crate) fn layout() -> [u64; LAYOUT] {
    let mut out = [0u64; LAYOUT];
    // SAFETY: an array of exactly `PDFE_FT_LAYOUT` numbers.
    unsafe { pdfe_ft_layout(out.as_mut_ptr()) };
    out
}
