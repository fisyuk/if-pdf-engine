//! FreeType 2.15.0 of Homebrew through `dlopen` — the reference side in A4. It does not use the
//! facade's shim and hook: `FT_Init_FreeType`, `interpreter-version` 35 and the same calls the
//! facade makes. The structure fields are read through own `#[repr(C)]` mirrors of `freetype.h`,
//! `ftimage.h` 2.15.0; their layout is checked by the test against the bundled headers (the
//! shim's `pdfe_ft_layout`).
//!
//! The charstring operator `random`: Type 1 faces are seeded at each load as in the shim. The
//! generators of a CFF face lie in FreeType's internal structures, which have no mirror here, so
//! the shim's `generators_start` has no counterpart: they start as the shim's (the property
//! `random-seed` 0) and run on from load to load. Of a CFF face the two sides are comparable only
//! in the first load that uses `random`, and not at all where `initialRandomSeed` is negative in 5
//! bytes (the shim's `first_state`).

// `c_long` on macOS is `i64`; the casts are kept for the sake of the C types' meaning.
#![allow(clippy::unnecessary_cast)]

use std::ffi::{CStr, c_char, c_int, c_long, c_short, c_uint, c_ushort, c_void};

/// The reference library's path.
pub(crate) const DYLIB: &CStr = c"/opt/homebrew/opt/freetype/lib/libfreetype.6.dylib";

// <dlfcn.h> macOS SDK: RTLD_NOW 0x2, RTLD_LOCAL 0x4.
const RTLD_NOW: c_int = 0x2;
const RTLD_LOCAL: c_int = 0x4;

#[repr(C)]
struct DlInfo {
    dli_fname: *const c_char,
    dli_fbase: *mut c_void,
    dli_sname: *const c_char,
    dli_saddr: *mut c_void,
}

unsafe extern "C" {
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlerror() -> *const c_char;
    fn dladdr(addr: *const c_void, info: *mut DlInfo) -> c_int;
}

// ---- mirrors of FreeType 2.15.0 structures ------------------------------------

#[repr(C)]
pub(crate) struct Vector {
    pub x: c_long,
    pub y: c_long,
}

#[repr(C)]
pub(crate) struct BBox {
    pub x_min: c_long,
    pub y_min: c_long,
    pub x_max: c_long,
    pub y_max: c_long,
}

#[repr(C)]
pub(crate) struct Generic {
    data: *mut c_void,
    finalizer: *mut c_void,
}

#[repr(C)]
pub(crate) struct ListRec {
    head: *mut c_void,
    tail: *mut c_void,
}

#[repr(C)]
pub(crate) struct FaceRec {
    pub num_faces: c_long,
    pub face_index: c_long,
    pub face_flags: c_long,
    pub style_flags: c_long,
    pub num_glyphs: c_long,
    family_name: *mut c_char,
    style_name: *mut c_char,
    num_fixed_sizes: c_int,
    available_sizes: *mut c_void,
    pub num_charmaps: c_int,
    pub charmaps: *mut *mut CharMapRec,
    generic: Generic,
    pub bbox: BBox,
    pub units_per_em: c_ushort,
    ascender: c_short,
    descender: c_short,
    height: c_short,
    max_advance_width: c_short,
    max_advance_height: c_short,
    underline_position: c_short,
    underline_thickness: c_short,
    pub glyph: *mut GlyphSlotRec,
    pub size: *mut SizeRec,
    pub charmap: *mut CharMapRec,
    driver: *mut c_void,
    memory: *mut c_void,
    stream: *mut c_void,
    sizes_list: ListRec,
    autohint: Generic,
    extensions: *mut c_void,
    internal: *mut c_void,
}

#[repr(C)]
pub(crate) struct CharMapRec {
    face: *mut FaceRec,
    pub encoding: c_uint,
    pub platform_id: c_ushort,
    pub encoding_id: c_ushort,
}

#[repr(C)]
pub(crate) struct GlyphMetrics {
    pub width: c_long,
    pub height: c_long,
    pub hori_bearing_x: c_long,
    pub hori_bearing_y: c_long,
    pub hori_advance: c_long,
    pub vert_bearing_x: c_long,
    pub vert_bearing_y: c_long,
    pub vert_advance: c_long,
}

#[repr(C)]
pub(crate) struct Bitmap {
    pub rows: c_uint,
    pub width: c_uint,
    pub pitch: c_int,
    pub buffer: *mut u8,
    num_grays: c_ushort,
    pixel_mode: u8,
    palette_mode: u8,
    palette: *mut c_void,
}

#[repr(C)]
pub(crate) struct Outline {
    pub n_contours: c_ushort,
    pub n_points: c_ushort,
    points: *mut Vector,
    tags: *mut u8,
    contours: *mut c_ushort,
    flags: c_int,
}

#[repr(C)]
pub(crate) struct GlyphSlotRec {
    library: *mut c_void,
    face: *mut FaceRec,
    next: *mut GlyphSlotRec,
    glyph_index: c_uint,
    generic: Generic,
    pub metrics: GlyphMetrics,
    pub linear_hori_advance: c_long,
    pub linear_vert_advance: c_long,
    pub advance: Vector,
    pub format: c_uint,
    pub bitmap: Bitmap,
    pub bitmap_left: c_int,
    pub bitmap_top: c_int,
    pub outline: Outline,
    num_subglyphs: c_uint,
    subglyphs: *mut c_void,
    control_data: *mut c_void,
    control_len: c_long,
    lsb_delta: c_long,
    rsb_delta: c_long,
    other: *mut c_void,
    internal: *mut c_void,
}

#[repr(C)]
pub(crate) struct SizeMetrics {
    pub x_ppem: c_ushort,
    pub y_ppem: c_ushort,
    x_scale: c_long,
    y_scale: c_long,
    ascender: c_long,
    descender: c_long,
    height: c_long,
    max_advance: c_long,
}

#[repr(C)]
pub(crate) struct SizeRec {
    face: *mut FaceRec,
    generic: Generic,
    pub metrics: SizeMetrics,
    internal: *mut c_void,
}

#[repr(C)]
pub(crate) struct Matrix {
    pub xx: c_long,
    pub xy: c_long,
    pub yx: c_long,
    pub yy: c_long,
}

/// `FT_Parameter`.
#[repr(C)]
struct Parameter {
    tag: c_ulong_t,
    data: *mut c_void,
}

/// `FT_PARAM_TAG_RANDOM_SEED` (`ftparams.h`): `FT_MAKE_TAG('s', 'e', 'e', 'd')`.
const RANDOM_SEED_TAG: c_ulong_t = 0x7365_6564;

type MoveFn = unsafe extern "C" fn(*const Vector, *mut c_void) -> c_int;
type ConicFn = unsafe extern "C" fn(*const Vector, *const Vector, *mut c_void) -> c_int;
type CubicFn =
    unsafe extern "C" fn(*const Vector, *const Vector, *const Vector, *mut c_void) -> c_int;

#[repr(C)]
struct OutlineFuncs {
    move_to: MoveFn,
    line_to: MoveFn,
    conic_to: ConicFn,
    cubic_to: CubicFn,
    shift: c_int,
    delta: c_long,
}

/// The mirror layout is in the order of the shim's `pdfe_ft_layout`.
pub(crate) fn mirror_layout() -> [u64; crate::ffi::LAYOUT] {
    use std::mem::{offset_of, size_of};
    let v = |n: usize| n as u64;
    [
        v(size_of::<FaceRec>()),
        v(offset_of!(FaceRec, num_glyphs)),
        v(offset_of!(FaceRec, face_flags)),
        v(offset_of!(FaceRec, num_charmaps)),
        v(offset_of!(FaceRec, charmaps)),
        v(offset_of!(FaceRec, bbox)),
        v(offset_of!(FaceRec, units_per_em)),
        v(offset_of!(FaceRec, glyph)),
        v(offset_of!(FaceRec, size)),
        v(offset_of!(FaceRec, charmap)),
        v(size_of::<GlyphSlotRec>()),
        v(offset_of!(GlyphSlotRec, metrics)),
        v(offset_of!(GlyphSlotRec, linear_hori_advance)),
        v(offset_of!(GlyphSlotRec, linear_vert_advance)),
        v(offset_of!(GlyphSlotRec, advance)),
        v(offset_of!(GlyphSlotRec, format)),
        v(offset_of!(GlyphSlotRec, bitmap)),
        v(offset_of!(GlyphSlotRec, bitmap_left)),
        v(offset_of!(GlyphSlotRec, bitmap_top)),
        v(offset_of!(GlyphSlotRec, outline)),
        v(offset_of!(SizeRec, metrics)),
        v(size_of::<Bitmap>()),
        v(size_of::<Outline>()),
        v(size_of::<CharMapRec>()),
    ]
}

// ---- functions -------------------------------------------------------------

type InitFreeType = unsafe extern "C" fn(*mut *mut c_void) -> c_int;
type DoneFreeType = unsafe extern "C" fn(*mut c_void) -> c_int;
type PropertySet =
    unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, *const c_void) -> c_int;
type NewMemoryFace =
    unsafe extern "C" fn(*mut c_void, *const u8, c_long, c_long, *mut *mut FaceRec) -> c_int;
type DoneFace = unsafe extern "C" fn(*mut FaceRec) -> c_int;
type SetCharSize = unsafe extern "C" fn(*mut FaceRec, c_long, c_long, c_uint, c_uint) -> c_int;
type SetTransform = unsafe extern "C" fn(*mut FaceRec, *mut Matrix, *mut Vector);
type FaceProperties = unsafe extern "C" fn(*mut FaceRec, c_uint, *mut Parameter) -> c_int;
type LoadGlyph = unsafe extern "C" fn(*mut FaceRec, c_uint, i32) -> c_int;
type OutlineGetCBox = unsafe extern "C" fn(*const Outline, *mut BBox);
type OutlineDecompose =
    unsafe extern "C" fn(*mut Outline, *const OutlineFuncs, *mut c_void) -> c_int;
type RenderGlyph = unsafe extern "C" fn(*mut GlyphSlotRec, c_int) -> c_int;
type GetCharIndex = unsafe extern "C" fn(*mut FaceRec, c_ulong_t) -> c_uint;
type SetCharmap = unsafe extern "C" fn(*mut FaceRec, *mut CharMapRec) -> c_int;
type GetNameIndex = unsafe extern "C" fn(*mut FaceRec, *const c_char) -> c_uint;
type GetGlyphName = unsafe extern "C" fn(*mut FaceRec, c_uint, *mut c_void, c_uint) -> c_int;
type LibraryVersion = unsafe extern "C" fn(*mut c_void, *mut c_int, *mut c_int, *mut c_int);
type MatrixMultiply = unsafe extern "C" fn(*const Matrix, *mut Matrix);
type MulFix = unsafe extern "C" fn(c_long, c_long) -> c_long;

#[allow(non_camel_case_types)]
type c_ulong_t = std::ffi::c_ulong;

/// FreeType functions from the Homebrew dylib.
pub(crate) struct FreeType {
    init: InitFreeType,
    done: DoneFreeType,
    property_set: PropertySet,
    new_memory_face: NewMemoryFace,
    done_face: DoneFace,
    set_char_size: SetCharSize,
    set_transform: SetTransform,
    face_properties: FaceProperties,
    load_glyph: LoadGlyph,
    outline_get_cbox: OutlineGetCBox,
    outline_decompose: OutlineDecompose,
    render_glyph: RenderGlyph,
    get_char_index: GetCharIndex,
    set_charmap: SetCharmap,
    get_name_index: GetNameIndex,
    get_glyph_name: GetGlyphName,
    library_version: LibraryVersion,
    matrix_multiply: MatrixMultiply,
    mul_fix: MulFix,
}

fn last_dl_error() -> String {
    // SAFETY: `dlerror` returns NULL or a C string alive until the next dl* call.
    let text = unsafe { dlerror() };
    if text.is_null() {
        String::new()
    } else {
        // SAFETY: see above; the string is NUL-terminated.
        unsafe { CStr::from_ptr(text) }
            .to_string_lossy()
            .into_owned()
    }
}

/// The address of the function `name` in the library `handle`; checks that it is from the Homebrew
/// dylib.
fn symbol(handle: *mut c_void, name: &CStr) -> *mut c_void {
    // SAFETY: `handle` was obtained from `dlopen`, `name` is a C string.
    let ptr = unsafe { dlsym(handle, name.as_ptr()) };
    assert!(!ptr.is_null(), "dlsym {name:?}: {}", last_dl_error());
    let mut info = DlInfo {
        dli_fname: std::ptr::null(),
        dli_fbase: std::ptr::null_mut(),
        dli_sname: std::ptr::null(),
        dli_saddr: std::ptr::null_mut(),
    };
    // SAFETY: `ptr` is an address from `dlsym`, `info` is an own structure of the `Dl_info` layout.
    let found = unsafe { dladdr(ptr, &mut info) };
    assert!(found != 0 && !info.dli_fname.is_null(), "dladdr {name:?}");
    // SAFETY: `dli_fname` is a C string, alive while the library is loaded.
    let file = unsafe { CStr::from_ptr(info.dli_fname) }
        .to_string_lossy()
        .into_owned();
    assert!(
        file.contains("libfreetype"),
        "{name:?} was taken not from the Homebrew dylib but from {file}"
    );
    ptr
}

macro_rules! sym {
    ($handle:expr, $name:literal, $ty:ty) => {
        // SAFETY: the type signature is from the FreeType 2.15.0 headers; a function pointer has
        // the same size as `*mut c_void`.
        unsafe { std::mem::transmute::<*mut c_void, $ty>(symbol($handle, $name)) }
    };
}

impl FreeType {
    /// Loads the Homebrew dylib; on macOS without Homebrew — a test failure.
    pub(crate) fn open() -> FreeType {
        // SAFETY: the path is a C string; the library is loaded and not unloaded.
        let handle = unsafe { dlopen(DYLIB.as_ptr(), RTLD_NOW | RTLD_LOCAL) };
        assert!(!handle.is_null(), "dlopen {DYLIB:?}: {}", last_dl_error());
        FreeType {
            init: sym!(handle, c"FT_Init_FreeType", InitFreeType),
            done: sym!(handle, c"FT_Done_FreeType", DoneFreeType),
            property_set: sym!(handle, c"FT_Property_Set", PropertySet),
            new_memory_face: sym!(handle, c"FT_New_Memory_Face", NewMemoryFace),
            done_face: sym!(handle, c"FT_Done_Face", DoneFace),
            set_char_size: sym!(handle, c"FT_Set_Char_Size", SetCharSize),
            set_transform: sym!(handle, c"FT_Set_Transform", SetTransform),
            face_properties: sym!(handle, c"FT_Face_Properties", FaceProperties),
            load_glyph: sym!(handle, c"FT_Load_Glyph", LoadGlyph),
            outline_get_cbox: sym!(handle, c"FT_Outline_Get_CBox", OutlineGetCBox),
            outline_decompose: sym!(handle, c"FT_Outline_Decompose", OutlineDecompose),
            render_glyph: sym!(handle, c"FT_Render_Glyph", RenderGlyph),
            get_char_index: sym!(handle, c"FT_Get_Char_Index", GetCharIndex),
            set_charmap: sym!(handle, c"FT_Set_Charmap", SetCharmap),
            get_name_index: sym!(handle, c"FT_Get_Name_Index", GetNameIndex),
            get_glyph_name: sym!(handle, c"FT_Get_Glyph_Name", GetGlyphName),
            library_version: sym!(handle, c"FT_Library_Version", LibraryVersion),
            matrix_multiply: sym!(handle, c"FT_Matrix_Multiply", MatrixMultiply),
            mul_fix: sym!(handle, c"FT_MulFix", MulFix),
        }
    }

    /// `FT_Init_FreeType`, `interpreter-version` 35 and the CFF property `random-seed` 0: the
    /// generators start from the font's `initialRandomSeed`.
    pub(crate) fn library(&self) -> HbLibrary<'_> {
        let mut lib = std::ptr::null_mut();
        // SAFETY: the output is an own pointer.
        let error = unsafe { (self.init)(&mut lib) };
        assert_eq!(error, 0, "FT_Init_FreeType");
        let version: c_uint = 35;
        // SAFETY: a live library; the property value is `FT_UInt`.
        let error = unsafe {
            (self.property_set)(
                lib,
                c"truetype".as_ptr(),
                c"interpreter-version".as_ptr(),
                (&version as *const c_uint).cast(),
            )
        };
        assert_eq!(error, 0, "interpreter-version");
        let font_seed: i32 = 0;
        // SAFETY: a live library; the property value is `FT_Int32`.
        let error = unsafe {
            (self.property_set)(
                lib,
                c"cff".as_ptr(),
                c"random-seed".as_ptr(),
                (&font_seed as *const i32).cast(),
            )
        };
        assert_eq!(error, 0, "random-seed");
        HbLibrary { ft: self, lib }
    }

    pub(crate) fn matrix_multiply(&self, a: [i64; 4], b: [i64; 4]) -> [i64; 4] {
        let ma = Matrix {
            xx: a[0] as c_long,
            xy: a[1] as c_long,
            yx: a[2] as c_long,
            yy: a[3] as c_long,
        };
        let mut mb = Matrix {
            xx: b[0] as c_long,
            xy: b[1] as c_long,
            yx: b[2] as c_long,
            yy: b[3] as c_long,
        };
        // SAFETY: both matrices are own structures of the `FT_Matrix` layout.
        unsafe { (self.matrix_multiply)(&ma, &mut mb) };
        [mb.xx as i64, mb.xy as i64, mb.yx as i64, mb.yy as i64]
    }

    pub(crate) fn mul_fix(&self, a: i64, b: i64) -> i64 {
        // SAFETY: a pure function over numbers.
        unsafe { (self.mul_fix)(a as c_long, b as c_long) as i64 }
    }
}

/// The Homebrew library.
pub(crate) struct HbLibrary<'f> {
    ft: &'f FreeType,
    lib: *mut c_void,
}

impl Drop for HbLibrary<'_> {
    fn drop(&mut self) {
        // SAFETY: the library from `FT_Init_FreeType`; the faces are closed (they hold `&self`).
        unsafe { (self.ft.done)(self.lib) };
    }
}

impl HbLibrary<'_> {
    pub(crate) fn version(&self) -> [i32; 3] {
        let (mut a, mut b, mut c) = (0, 0, 0);
        // SAFETY: a live library, the outputs are own numbers.
        unsafe { (self.ft.library_version)(self.lib, &mut a, &mut b, &mut c) };
        [a, b, c]
    }

    /// `FT_New_Memory_Face`; `Err(code)` on an error.
    pub(crate) fn face<'b>(&'b self, bytes: &'b [u8]) -> Result<HbFace<'b>, i32> {
        let mut face = std::ptr::null_mut();
        // SAFETY: a live library; the bytes live at least as long as the face (`'b`).
        let error = unsafe {
            (self.ft.new_memory_face)(
                self.lib,
                bytes.as_ptr(),
                bytes.len() as c_long,
                0,
                &mut face,
            )
        };
        if error != 0 {
            return Err(error);
        }
        Ok(HbFace { ft: self.ft, face })
    }
}

/// The Homebrew face.
pub(crate) struct HbFace<'b> {
    ft: &'b FreeType,
    face: *mut FaceRec,
}

impl Drop for HbFace<'_> {
    fn drop(&mut self) {
        // SAFETY: a face from `FT_New_Memory_Face`.
        unsafe { (self.ft.done_face)(self.face) };
    }
}

/// A Homebrew raster: left, top, width, rows, |pitch|, bytes top to bottom.
pub(crate) type HbBitmap = (i32, i32, u32, u32, u32, Vec<u8>);

/// Homebrew outline segments: (kind, six numbers), as in the shim.
pub(crate) type HbSegment = (i32, [i64; 6]);

unsafe extern "C" fn hb_move(to: *const Vector, user: *mut c_void) -> c_int {
    // SAFETY: `user` is the `Vec<HbSegment>` from `outline`, `to` is a FreeType point.
    unsafe { push(user, 0, &[to]) }
}
unsafe extern "C" fn hb_line(to: *const Vector, user: *mut c_void) -> c_int {
    // SAFETY: as for `hb_move`.
    unsafe { push(user, 1, &[to]) }
}
unsafe extern "C" fn hb_conic(c: *const Vector, to: *const Vector, user: *mut c_void) -> c_int {
    // SAFETY: as for `hb_move`.
    unsafe { push(user, 2, &[c, to]) }
}
unsafe extern "C" fn hb_cubic(
    c1: *const Vector,
    c2: *const Vector,
    to: *const Vector,
    user: *mut c_void,
) -> c_int {
    // SAFETY: as for `hb_move`.
    unsafe { push(user, 3, &[c1, c2, to]) }
}

/// # Safety
/// `user` is a `*mut Vec<HbSegment>`, the points are live `FT_Vector`s.
unsafe fn push(user: *mut c_void, kind: i32, points: &[*const Vector]) -> c_int {
    // SAFETY: see the function's contract.
    let out = unsafe { &mut *user.cast::<Vec<HbSegment>>() };
    let mut values = [0i64; 6];
    for (i, p) in points.iter().enumerate() {
        // SAFETY: see the function's contract.
        let p = unsafe { &**p };
        values[2 * i] = p.x as i64;
        values[2 * i + 1] = p.y as i64;
    }
    out.push((kind, values));
    0
}

impl HbFace<'_> {
    fn rec(&self) -> &FaceRec {
        // SAFETY: a live FreeType face.
        unsafe { &*self.face }
    }

    fn slot(&self) -> &GlyphSlotRec {
        // SAFETY: a live face always has a slot.
        unsafe { &*self.rec().glyph }
    }

    pub(crate) fn num_glyphs(&self) -> i64 {
        self.rec().num_glyphs as i64
    }

    pub(crate) fn units_per_em(&self) -> u16 {
        self.rec().units_per_em
    }

    pub(crate) fn face_flags(&self) -> i64 {
        self.rec().face_flags as i64
    }

    pub(crate) fn bbox(&self) -> [i64; 4] {
        let b = &self.rec().bbox;
        [
            b.x_min as i64,
            b.y_min as i64,
            b.x_max as i64,
            b.y_max as i64,
        ]
    }

    /// (platform_id, encoding_id, encoding) of each cmap table.
    pub(crate) fn charmaps(&self) -> Vec<[i32; 3]> {
        let rec = self.rec();
        (0..rec.num_charmaps as usize)
            .map(|i| {
                // SAFETY: `charmaps` is an array of `num_charmaps` live pointers.
                let map = unsafe { &**rec.charmaps.add(i) };
                [
                    i32::from(map.platform_id),
                    i32::from(map.encoding_id),
                    map.encoding as i32,
                ]
            })
            .collect()
    }

    pub(crate) fn selected_charmap(&self) -> i32 {
        let rec = self.rec();
        for i in 0..rec.num_charmaps as usize {
            // SAFETY: as in `charmaps`.
            if unsafe { *rec.charmaps.add(i) } == rec.charmap {
                return i as i32;
            }
        }
        -1
    }

    pub(crate) fn select_charmap(&mut self, index: usize) -> i32 {
        // SAFETY: the index is less than `num_charmaps` (checked by the calling test).
        let map = unsafe { *self.rec().charmaps.add(index) };
        // SAFETY: a live face and its table.
        unsafe { (self.ft.set_charmap)(self.face, map) }
    }

    pub(crate) fn untrick(&mut self) {
        // SAFETY: a live face; gs also writes the `face_flags` field.
        unsafe { (*self.face).face_flags &= !(1 << 13) };
    }

    pub(crate) fn char_index(&mut self, code: u32) -> u32 {
        // SAFETY: a live face.
        unsafe { (self.ft.get_char_index)(self.face, c_ulong_t::from(code)) }
    }

    pub(crate) fn name_index(&mut self, name: &CStr) -> u32 {
        // SAFETY: a live face, the name is a C string.
        unsafe { (self.ft.get_name_index)(self.face, name.as_ptr()) }
    }

    pub(crate) fn glyph_name(&mut self, gid: u32) -> Option<String> {
        if self.face_flags() & (1 << 9) == 0 {
            return None;
        }
        let mut buf = [0u8; 256];
        // SAFETY: a live face, a 256-byte buffer.
        let error =
            unsafe { (self.ft.get_glyph_name)(self.face, gid, buf.as_mut_ptr().cast(), 256) };
        if error != 0 || buf[0] == 0 {
            return None;
        }
        let end = buf.iter().position(|&b| b == 0).unwrap_or(256);
        Some(String::from_utf8_lossy(&buf[..end]).into_owned())
    }

    pub(crate) fn set_size(&mut self, w: i64, h: i64, xres: u32, yres: u32) -> i32 {
        // SAFETY: a live face.
        unsafe { (self.ft.set_char_size)(self.face, w as c_long, h as c_long, xres, yres) }
    }

    pub(crate) fn set_transform(&mut self, m: [i64; 4]) {
        let mut matrix = Matrix {
            xx: m[0] as c_long,
            xy: m[1] as c_long,
            yx: m[2] as c_long,
            yy: m[3] as c_long,
        };
        // SAFETY: a live face; FreeType copies the matrix.
        unsafe { (self.ft.set_transform)(self.face, &mut matrix, std::ptr::null_mut()) }
    }

    /// `FT_Load_Glyph` with the shim's seed of the face (`RANDOM_SEED`); on success — the same fields
    /// as `pdfe_ft_loaded`.
    pub(crate) fn load(&mut self, gid: u32, flags: u32) -> Result<crate::ffi::RawLoaded, i32> {
        let mut seed: i32 = 987_654_321;
        let mut random = Parameter {
            tag: RANDOM_SEED_TAG,
            data: (&mut seed as *mut i32).cast(),
        };
        // SAFETY: a live face; FreeType copies the `FT_Int32` value.
        let error = unsafe { (self.ft.face_properties)(self.face, 1, &mut random) };
        assert_eq!(error, 0, "FT_Face_Properties");
        // SAFETY: a live face.
        let error = unsafe { (self.ft.load_glyph)(self.face, gid, flags as i32) };
        if error != 0 {
            return Err(error);
        }
        let slot = self.slot();
        let m = &slot.metrics;
        let mut out = crate::ffi::RawLoaded {
            format: slot.format as i32,
            linear_hori_advance: slot.linear_hori_advance as i64,
            linear_vert_advance: slot.linear_vert_advance as i64,
            advance: [slot.advance.x as i64, slot.advance.y as i64],
            metrics: [
                m.width as i64,
                m.height as i64,
                m.hori_bearing_x as i64,
                m.hori_bearing_y as i64,
                m.hori_advance as i64,
                m.vert_bearing_x as i64,
                m.vert_bearing_y as i64,
                m.vert_advance as i64,
            ],
            ..Default::default()
        };
        if slot.format as i32 == crate::ffi::GLYPH_FORMAT_OUTLINE {
            let mut b = BBox {
                x_min: 0,
                y_min: 0,
                x_max: 0,
                y_max: 0,
            };
            // SAFETY: the slot's outline is live.
            unsafe { (self.ft.outline_get_cbox)(&slot.outline, &mut b) };
            out.cbox = [
                b.x_min as i64,
                b.y_min as i64,
                b.x_max as i64,
                b.y_max as i64,
            ];
            out.n_points = i32::from(slot.outline.n_points);
            out.n_contours = i32::from(slot.outline.n_contours);
        }
        Ok(out)
    }

    /// `FT_Outline_Decompose` of the slot's outline.
    pub(crate) fn outline(&mut self) -> Result<Vec<HbSegment>, i32> {
        let funcs = OutlineFuncs {
            move_to: hb_move,
            line_to: hb_line,
            conic_to: hb_conic,
            cubic_to: hb_cubic,
            shift: 0,
            delta: 0,
        };
        let mut out: Vec<HbSegment> = Vec::new();
        // SAFETY: the slot's outline is live; `user` is an own vector for the duration of the call.
        let error = unsafe {
            (self.ft.outline_decompose)(
                &mut (*(*self.face).glyph).outline,
                &funcs,
                (&mut out as *mut Vec<HbSegment>).cast(),
            )
        };
        if error != 0 {
            return Err(error);
        }
        Ok(out)
    }

    /// `FT_Render_Glyph(MONO)` with the substitution `x_ppem = y_ppem = ppem`; (left, top, width,
    /// rows, |pitch|, bytes top to bottom).
    pub(crate) fn render_mono(&mut self, ppem: u16) -> Result<HbBitmap, i32> {
        // SAFETY: the face's size was set by `set_size` before the raster.
        let size = unsafe { &mut *(*self.face).size };
        let (x, y) = (size.metrics.x_ppem, size.metrics.y_ppem);
        size.metrics.x_ppem = ppem;
        size.metrics.y_ppem = ppem;
        // SAFETY: a live slot; 2 is `FT_RENDER_MODE_MONO` (`freetype.h`).
        let error = unsafe { (self.ft.render_glyph)((*self.face).glyph, 2) };
        // SAFETY: see above.
        let size = unsafe { &mut *(*self.face).size };
        size.metrics.x_ppem = x;
        size.metrics.y_ppem = y;
        if error != 0 {
            return Err(error);
        }
        let slot = self.slot();
        let bm = &slot.bitmap;
        let row = bm.pitch.unsigned_abs() as usize;
        let mut bits = Vec::with_capacity(row * bm.rows as usize);
        for r in 0..bm.rows as usize {
            let src = if bm.pitch >= 0 {
                r
            } else {
                bm.rows as usize - 1 - r
            };
            // SAFETY: the raster buffer is `rows` rows of |pitch| bytes.
            let line = unsafe { std::slice::from_raw_parts(bm.buffer.add(src * row), row) };
            bits.extend_from_slice(line);
        }
        Ok((
            slot.bitmap_left,
            slot.bitmap_top,
            bm.width,
            bm.rows,
            row as u32,
            bits,
        ))
    }
}
