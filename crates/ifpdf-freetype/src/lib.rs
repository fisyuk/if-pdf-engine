//! Facade of FreeType 2.15.0: a face from memory, cmap selection, size and transform, glyph
//! loading, outline and a monochrome bitmap — the same calls that Ghostscript 10.08.0 makes. The
//! facade knows nothing about PDF: the gs rules are in `ifpdf-font`.
//!
//!
//! FreeType is built from the embedded slice `vendor/freetype-2.15.0` with the Homebrew settings
//! (the gs reference is linked with the Homebrew FreeType), except external libraries and
//! `FT_CONFIG_OPTION_ENVIRONMENT_PROPERTIES` (`build.rs`).
//!
//! **The library** ([`Library`]) is its own `FT_Library` with its own allocator: a memory budget,
//! an atomic count of live bytes and of the peak. TrueType bytecode is executed by the shim's debug
//! hook one instruction at a time, counting runs and opcodes per call and per library. A budget
//! refusal even once per call is [`ErrorKind::Limit`], whatever FreeType returned. There is no
//! global state; the library is `Send`, not `Sync`; a face [`Face`] lives no longer than the
//! library.
//!
//! FreeType types do not leak out.
#![deny(unsafe_code)]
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

#[allow(unsafe_code)]
mod ffi;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod vendor_check;

use std::cell::Cell;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

/// Limits of the FreeType library.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The FreeType memory budget per library, in bytes (default 256 MiB).
    pub memory: usize,
    /// The largest font program, in bytes (default 64 MiB); more gives [`ErrorKind::Limit`] before
    /// FreeType.
    pub program_bytes: usize,
    /// Bytecode opcodes per facade call (default 10⁷).
    pub call_opcodes: u64,
    /// Bytecode opcodes per library (default 10⁹).
    pub opcodes: u64,
    /// Outline work per facade call (default 2²⁹), see [`Limits::outline_work`].
    pub call_outline_work: u64,
    /// Outline work per library (default 2³²): what a TrueType glyph costs beside the number of its
    /// opcodes, in units of some nanoseconds. A point counts as 1 and as 1 more for every composite
    /// around it, a component as 16; a loop, a copy or a skip of the bytecode as its length.
    pub outline_work: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            memory: 256 << 20,
            program_bytes: 64 << 20,
            call_opcodes: 10_000_000,
            opcodes: 1_000_000_000,
            call_outline_work: 1 << 29,
            outline_work: 1 << 32,
        }
    }
}

/// The name and version of the embedded library (from `vendor/UPSTREAM`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Info {
    pub name: &'static str,
    pub version: &'static str,
}

/// The embedded FreeType: `freetype` 2.15.0.
pub fn library() -> Info {
    Info {
        name: "freetype",
        version: env!("PDFE_FREETYPE_VERSION"),
    }
}

/// The kind of a facade error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    /// FreeType did not open the font program.
    Malformed,
    /// An error of size, loading, outline or glyph bitmap; the code is `FT_Error`.
    Load,
    /// A memory, program, opcode or outline work limit.
    Limit,
    /// A call out of order or with an invalid argument.
    Usage,
}

/// A facade error. `code` is `FT_Error` (0 if FreeType was not called).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub kind: ErrorKind,
    pub code: i32,
    pub message: String,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

impl Error {
    fn usage(message: &str) -> Error {
        Error {
            kind: ErrorKind::Usage,
            code: 0,
            message: format!("font rasteriser: {message}"),
        }
    }

    fn from_raw(status: std::ffi::c_int, err: &ffi::RawError) -> Error {
        let kind = match status {
            ffi::STATUS_MALFORMED => ErrorKind::Malformed,
            ffi::STATUS_LOAD => ErrorKind::Load,
            ffi::STATUS_LIMIT => ErrorKind::Limit,
            ffi::STATUS_USAGE => ErrorKind::Usage,
            _ => ErrorKind::Usage,
        };
        let text = err.text();
        let message = match kind {
            ErrorKind::Limit => format!(
                "font rasteriser: memory, bytecode opcode or outline work limit (font program error 0x{:02X})",
                err.code
            ),
            ErrorKind::Malformed => format!(
                "the font rasteriser could not open the font program: {text} (font program error 0x{:02X})",
                err.code
            ),
            ErrorKind::Load => format!(
                "font rasteriser: {text} (font program error 0x{:02X})",
                err.code
            ),
            ErrorKind::Usage => format!(
                "font rasteriser: misplaced call (font program error 0x{:02X})",
                err.code
            ),
        };
        Error {
            kind,
            code: err.code,
            message,
        }
    }
}

fn raw_error((status, err): ffi::Fail) -> Error {
    Error::from_raw(status, &err)
}

/// The library usage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Spent {
    /// Live FreeType bytes.
    pub memory: usize,
    /// The peak of live bytes.
    pub peak: usize,
    /// Bytecode opcodes over the life of the library.
    pub opcodes: u64,
    /// Bytecode runs (`fpgm`, `prep`, glyph programs) over the life of the library.
    pub runs: u64,
    /// Opcodes of the last call.
    pub call_opcodes: u64,
    /// Runs of the last call.
    pub call_runs: u64,
    /// Outline work over the life of the library ([`Limits::outline_work`]).
    pub outline_work: u64,
    /// Outline work of the last call.
    pub call_outline_work: u64,
}

/// A FreeType library with its own allocator, modules R2, the bytecode hook and interpreter version
/// 35. `Send`, not `Sync`.
pub struct Library {
    handle: ffi::LibraryHandle,
    limits: Limits,
    _not_sync: PhantomData<Cell<()>>,
}

impl fmt::Debug for Library {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Library")
            .field("limits", &self.limits)
            .field("spent", &self.spent())
            .finish()
    }
}

impl Library {
    /// `FT_New_Library` with its own `FT_Memory`, the modules, the debug hook,
    /// `interpreter-version` 35.
    pub fn new(limits: &Limits) -> Result<Library, Error> {
        Library::with_stepping(limits, true)
    }

    /// The bytecode hook: `true` — one instruction at a time with an opcode count (how
    /// [`Library::new`] works); `false` — `TT_RunIns` as a whole, only runs are counted. The second
    /// is for measuring the share of the hook.
    #[doc(hidden)]
    pub fn with_stepping(limits: &Limits, stepping: bool) -> Result<Library, Error> {
        let handle = ffi::library_new(limits, stepping).map_err(raw_error)?;
        Ok(Library {
            handle,
            limits: *limits,
            _not_sync: PhantomData,
        })
    }

    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    /// Usage: memory, peak, opcodes, runs and outline work.
    pub fn spent(&self) -> Spent {
        let raw = self.handle.stats();
        Spent {
            memory: raw.live,
            peak: raw.peak,
            opcodes: raw.opcodes,
            runs: raw.runs,
            call_opcodes: raw.call_opcodes,
            call_runs: raw.call_runs,
            outline_work: raw.outline_work,
            call_outline_work: raw.call_outline_work,
        }
    }

    /// Live FreeType bytes.
    pub fn memory(&self) -> usize {
        self.handle.stats().live
    }

    /// The peak of live FreeType bytes.
    pub fn peak(&self) -> usize {
        self.handle.stats().peak
    }

    /// Programs, over the life of the library, after which a later load may answer otherwise than
    /// it would without them. Bytecode: a glyph program that changed the twilight zone (one over
    /// more than 256 points counts unread) or left another scan mode; a CVT program that defined
    /// functions or has its graphics state set back; a font program that ran more than
    /// definitions. Loads of charstrings: one that used the CFF operator `random` (counted still,
    /// though [`Face::load`] sets its numbers back); one after which a Multiple Master Type 1
    /// font's `BuildCharArray` is not zero (over 256 elements: every one). Never set back, so it
    /// covers every size of every face of the library.
    pub fn remembered(&self) -> u64 {
        self.handle.stats().remembered
    }

    /// `FT_Library_Version`.
    pub fn version(&self) -> [i32; 3] {
        self.handle.version()
    }
}

/// The face format (`FT_Get_Font_Format`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    TrueType,
    Type1,
    Cff,
    CidType1,
    Other,
}

/// A cmap table of a face.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CharMap {
    pub platform_id: u16,
    pub encoding_id: u16,
    /// `FT_Encoding` (four letters, as in `freetype.h`).
    pub encoding: u32,
}

/// `FT_Load_Glyph` flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LoadFlags(u32);

impl LoadFlags {
    pub const DEFAULT: LoadFlags = LoadFlags(0);
    /// `FT_LOAD_NO_SCALE` (`freetype.h`: `1L << 0`): the outline and metrics in font program units;
    /// FreeType adds `NO_HINTING` and `NO_BITMAP` (`FT_Load_Glyph`).
    pub const NO_SCALE: LoadFlags = LoadFlags(0x1);
    /// `FT_LOAD_NO_HINTING`.
    pub const NO_HINTING: LoadFlags = LoadFlags(0x2);
    /// `FT_LOAD_NO_BITMAP`.
    pub const NO_BITMAP: LoadFlags = LoadFlags(0x8);
    /// `FT_LOAD_FORCE_AUTOHINT`.
    pub const FORCE_AUTOHINT: LoadFlags = LoadFlags(0x20);
    /// `FT_LOAD_PEDANTIC`.
    pub const PEDANTIC: LoadFlags = LoadFlags(0x80);
    /// `FT_LOAD_IGNORE_TRANSFORM` (`freetype.h`: `1L << 11`): without the `FT_Set_Transform`
    /// matrix.
    pub const IGNORE_TRANSFORM: LoadFlags = LoadFlags(0x800);
    /// `FT_LOAD_MONOCHROME`.
    pub const MONOCHROME: LoadFlags = LoadFlags(0x1000);
    /// `FT_LOAD_LINEAR_DESIGN`.
    pub const LINEAR_DESIGN: LoadFlags = LoadFlags(0x2000);
    /// `FT_LOAD_NO_AUTOHINT`.
    pub const NO_AUTOHINT: LoadFlags = LoadFlags(0x8000);

    pub const fn bits(self) -> u32 {
        self.0
    }

    pub const fn union(self, other: LoadFlags) -> LoadFlags {
        LoadFlags(self.0 | other.0)
    }

    pub const fn contains(self, other: LoadFlags) -> bool {
        self.0 & other.0 == other.0
    }
}

impl std::ops::BitOr for LoadFlags {
    type Output = LoadFlags;
    fn bitor(self, rhs: LoadFlags) -> LoadFlags {
        self.union(rhs)
    }
}

/// Slot metrics (`FT_Glyph_Metrics`, 26.6).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Metrics {
    pub width: i64,
    pub height: i64,
    pub hori_bearing_x: i64,
    pub hori_bearing_y: i64,
    pub hori_advance: i64,
    pub vert_bearing_x: i64,
    pub vert_bearing_y: i64,
    pub vert_advance: i64,
}

/// The result of `FT_Load_Glyph`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Loaded {
    /// `FT_Outline_Get_CBox`: xMin, yMin, xMax, yMax in 26.6 (zeros if the slot is not an outline).
    pub cbox: [i64; 4],
    /// `linearHoriAdvance` (16.16).
    pub linear_advance: i64,
    /// `linearVertAdvance` (16.16).
    pub linear_vert_advance: i64,
    /// The `advance` of the slot (26.6).
    pub advance: [i64; 2],
    pub metrics: Metrics,
    /// The slot is an outline.
    pub outline: bool,
    pub points: usize,
    pub contours: usize,
}

/// An outline point in 26.6.
pub type V = [i64; 2];

/// A segment of `FT_Outline_Decompose` (26.6, no shift).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Segment {
    Move(V),
    Line(V),
    Conic(V, V),
    Cubic(V, V, V),
}

/// The monochrome bitmap of a slot: rows from top to bottom, `pitch` bytes per row, the most
/// significant bit on the left.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Bitmap {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub rows: u32,
    pub pitch: u32,
    pub bits: Vec<u8>,
}

/// What lies in the face's slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    Empty,
    Outline,
    Bitmap,
    Other,
}

/// A FreeType face from memory (`FT_New_Memory_Face`). Holds the program bytes and a reference to
/// the library.
pub struct Face<'l> {
    handle: ffi::FaceHandle,
    _bytes: Arc<[u8]>,
    library: &'l Library,
    slot: Slot,
    points: usize,
    contours: usize,
}

impl fmt::Debug for Face<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Face")
            .field("format", &self.format())
            .field("num_glyphs", &self.num_glyphs())
            .finish()
    }
}

impl<'l> Face<'l> {
    /// Face 0 of the program `bytes`. A program longer than `Limits::program_bytes` gives
    /// [`ErrorKind::Limit`] before FreeType.
    pub fn new(library: &'l Library, bytes: Arc<[u8]>) -> Result<Face<'l>, Error> {
        if bytes.len() > library.limits.program_bytes {
            return Err(Error {
                kind: ErrorKind::Limit,
                code: 0,
                message: format!(
                    "font rasteriser: font program of {} bytes exceeds the limit of {}",
                    bytes.len(),
                    library.limits.program_bytes
                ),
            });
        }
        let handle = library.handle.face_new(&bytes).map_err(raw_error)?;
        Ok(Face {
            handle,
            _bytes: bytes,
            library,
            slot: Slot::Empty,
            points: 0,
            contours: 0,
        })
    }

    pub fn library(&self) -> &'l Library {
        self.library
    }

    pub fn format(&self) -> Format {
        match self.handle.info().format().as_str() {
            "TrueType" => Format::TrueType,
            "Type 1" => Format::Type1,
            "CFF" => Format::Cff,
            "CID Type 1" => Format::CidType1,
            _ => Format::Other,
        }
    }

    pub fn units_per_em(&self) -> u16 {
        u16::try_from(self.handle.info().units_per_em).unwrap_or(0)
    }

    pub fn num_glyphs(&self) -> u32 {
        u32::try_from(self.handle.info().num_glyphs).unwrap_or(0)
    }

    /// `face->bbox` in font units: xMin, yMin, xMax, yMax.
    pub fn bbox(&self) -> [i64; 4] {
        self.handle.info().bbox
    }

    /// `FT_FACE_FLAG_SCALABLE`: the face has outlines. A TrueType with `EBLC` and `EBDT` and without
    /// `glyf` opens without it.
    pub fn is_scalable(&self) -> bool {
        self.handle.info().face_flags & 1 != 0
    }

    /// The `FT_FACE_FLAG_TRICKY` flag.
    pub fn is_tricky(&self) -> bool {
        self.handle.info().face_flags & (1 << 13) != 0
    }

    /// Clears `FT_FACE_FLAG_TRICKY`.
    pub fn untrick(&mut self) {
        self.handle.untrick();
    }

    /// `FT_FACE_FLAG_GLYPH_NAMES`.
    pub fn has_glyph_names(&self) -> bool {
        self.handle.info().face_flags & (1 << 9) != 0
    }

    /// The cmap tables in the order of the face.
    pub fn charmaps(&self) -> Vec<CharMap> {
        let count = self.handle.info().num_charmaps;
        (0..count)
            .filter_map(|i| self.handle.charmap(i))
            .map(|[platform, encoding_id, encoding]| CharMap {
                platform_id: u16::try_from(platform).unwrap_or(u16::MAX),
                encoding_id: u16::try_from(encoding_id).unwrap_or(u16::MAX),
                encoding: encoding.cast_unsigned(),
            })
            .collect()
    }

    /// The index of the selected cmap table.
    pub fn selected_charmap(&self) -> Option<usize> {
        usize::try_from(self.handle.charmap_selected()).ok()
    }

    /// `FT_Set_Charmap` by the index in [`Face::charmaps`].
    pub fn select_charmap(&mut self, index: usize) -> Result<(), Error> {
        let index = i32::try_from(index).map_err(|_| Error::usage("cmap index"))?;
        self.handle.select_charmap(index).map_err(raw_error)
    }

    /// `FT_Get_Char_Index` in the selected cmap table. A memory budget refusal is
    /// [`ErrorKind::Limit`] (FreeType loads tables lazily).
    pub fn char_index(&mut self, code: u32) -> Result<u32, Error> {
        self.handle.char_index(code).map_err(raw_error)
    }

    /// `FT_Get_Name_Index`; 0 — no glyph with this name. A memory budget refusal (the `post` names
    /// are loaded at the first lookup) is [`ErrorKind::Limit`].
    pub fn name_index(&mut self, name: &str) -> Result<u32, Error> {
        self.handle.name_index(name).map_err(raw_error)
    }

    /// `FT_Get_Glyph_Name`; `None` — no name. A memory budget refusal is [`ErrorKind::Limit`].
    pub fn glyph_name(&mut self, gid: u32) -> Result<Option<String>, Error> {
        self.handle.glyph_name(gid).map_err(raw_error)
    }

    /// The length of an sfnt table (`FT_Load_Sfnt_Table`); `None` — no such table.
    pub fn sfnt_table(&mut self, tag: [u8; 4]) -> Result<Option<u64>, Error> {
        self.handle
            .sfnt_table(u32::from_be_bytes(tag))
            .map_err(raw_error)
    }

    /// `FT_Set_Char_Size(width, height, xres, yres)`, sizes in 26.6. On LLP64 (`FT_Long` of 32
    /// bits) a request for which [`request_overflows_long`] holds does not reach FreeType: the
    /// answer is `Invalid_Pixel_Size` (0x17), as in FreeType with a 64-bit `FT_Long`.
    ///
    pub fn set_size(&mut self, width: i64, height: i64, xres: u32, yres: u32) -> Result<(), Error> {
        self.slot = Slot::Empty;
        if long_bits() == 32 && request_overflows_long(width, height, xres, yres) {
            return Err(Error {
                kind: ErrorKind::Load,
                code: INVALID_PIXEL_SIZE,
                message: format!(
                    "font rasteriser: invalid pixel size (font program error 0x{INVALID_PIXEL_SIZE:02X}; size request beyond 2³¹)"
                ),
            });
        }
        self.handle
            .set_size(width, height, xres, yres)
            .map_err(raw_error)
    }

    /// `FT_Set_Transform(matrix, NULL)`: xx, xy, yx, yy in 16.16, no shift.
    pub fn set_transform(&mut self, matrix: [i64; 4]) {
        self.slot = Slot::Empty;
        self.handle.set_transform(matrix);
    }

    /// `FT_Load_Glyph(gid, flags)`. The charstring operator `random` starts each load anew: from the
    /// `initialRandomSeed` of a CFF font, in Type 1 from a fixed number.
    pub fn load(&mut self, gid: u32, flags: LoadFlags) -> Result<Loaded, Error> {
        self.slot = Slot::Empty;
        let flags = i32::try_from(flags.bits()).map_err(|_| Error::usage("load flags"))?;
        let raw = self.handle.load(gid, flags).map_err(raw_error)?;
        let outline = raw.format == ffi::GLYPH_FORMAT_OUTLINE;
        self.slot = if outline { Slot::Outline } else { Slot::Other };
        self.points = usize::try_from(raw.n_points).unwrap_or(0);
        self.contours = usize::try_from(raw.n_contours).unwrap_or(0);
        let [width, height, hbx, hby, hadv, vbx, vby, vadv] = raw.metrics;
        Ok(Loaded {
            cbox: raw.cbox,
            linear_advance: raw.linear_hori_advance,
            linear_vert_advance: raw.linear_vert_advance,
            advance: raw.advance,
            metrics: Metrics {
                width,
                height,
                hori_bearing_x: hbx,
                hori_bearing_y: hby,
                hori_advance: hadv,
                vert_bearing_x: vbx,
                vert_bearing_y: vby,
                vert_advance: vadv,
            },
            outline,
            points: self.points,
            contours: self.contours,
        })
    }

    /// The outline segments of the loaded glyph (`FT_Outline_Decompose`).
    pub fn outline(&mut self) -> Result<Vec<Segment>, Error> {
        if self.slot != Slot::Outline {
            return Err(Error::usage("outline without a loaded outline glyph"));
        }
        // No more segments than points and contours together (a segment per point and a closing per
        // contour), with a margin.
        let cap = self
            .points
            .saturating_add(self.contours.saturating_mul(2))
            .saturating_add(4);
        let raw = self.handle.outline(cap).map_err(raw_error)?;
        Ok(raw
            .into_iter()
            .map(|s| {
                let [ax, ay, bx, by, cx, cy] = s.points;
                match s.kind {
                    ffi::SEGMENT_MOVE => Segment::Move([ax, ay]),
                    ffi::SEGMENT_LINE => Segment::Line([ax, ay]),
                    ffi::SEGMENT_CONIC => Segment::Conic([ax, ay], [bx, by]),
                    ffi::SEGMENT_CUBIC => Segment::Cubic([ax, ay], [bx, by], [cx, cy]),
                    _ => Segment::Cubic([ax, ay], [bx, by], [cx, cy]),
                }
            })
            .collect())
    }

    /// `FT_Render_Glyph(MONO)` with `x_ppem = y_ppem = ppem` for the duration of the
    /// call. After the bitmap the slot has no outline.
    pub fn render_mono(&mut self, ppem: u16) -> Result<Bitmap, Error> {
        if self.slot != Slot::Outline {
            return Err(Error::usage("bitmap without a loaded outline glyph"));
        }
        let (raw, bits) = self.handle.render_mono(ppem).map_err(raw_error)?;
        self.slot = Slot::Bitmap;
        Ok(Bitmap {
            left: raw.left,
            top: raw.top,
            width: raw.width,
            rows: raw.rows,
            pitch: raw.pitch.unsigned_abs(),
            bits,
        })
    }

    /// The slot after rendering is a monochrome bitmap.
    pub fn has_bitmap(&self) -> bool {
        self.slot == Slot::Bitmap
    }
}

/// `FT_Matrix_Multiply(a, b)`: a × b (xx, xy, yx, yy in 16.16, `FT_MulFix`). `FT_Fixed` is C
/// `long`: 32 bits on Windows (LLP64).
pub fn matrix_multiply(a: [i64; 4], b: [i64; 4]) -> [i64; 4] {
    ffi::matrix_multiply(a, b)
}

/// `FT_MulFix(a, b)`: (a·b + 0x8000) >> 16 with rounding away from zero. `FT_Long` is C `long`: 32
/// bits on Windows (LLP64).
pub fn mul_fix(a: i64, b: i64) -> i64 {
    ffi::mul_fix(a, b)
}

/// The width of `FT_Long` in bits on this platform (64, or 32 on Windows).
pub fn long_bits() -> u32 {
    ffi::long_bits()
}

/// `FT_Err_Invalid_Pixel_Size` (`include/freetype/fterrdef.h`).
pub const INVALID_PIXEL_SIZE: i32 = 0x17;

/// Whether an `FT_Set_Char_Size` size request does not fit into a 32-bit `FT_Long`: FreeType
/// computes `size·resolution + 36` (`FT_REQUEST_WIDTH`, `src/base/ftobjs.c`) after its own
/// corrections (a zero size or resolution — from the other axis, a size of at least 64, no
/// resolution — 72). With 64 bits such a request is always rejected with `Invalid_Pixel_Size`: ppem
/// = (size·resolution + 36)/72/64 > 65 535.
pub fn request_overflows_long(width: i64, height: i64, xres: u32, yres: u32) -> bool {
    let (mut w, mut h) = (width, height);
    if w == 0 {
        w = h;
    } else if h == 0 {
        h = w;
    }
    let (mut xr, mut yr) = (xres, yres);
    if xr == 0 {
        xr = yr;
    } else if yr == 0 {
        yr = xr;
    }
    if xr == 0 {
        (xr, yr) = (72, 72);
    }
    let over = |size: i64, res: u32| {
        i128::from(size.max(64)) * i128::from(res) + 36 > i128::from(i32::MAX)
    };
    over(w, xr) || over(h, yr)
}
