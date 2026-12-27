//! Calls of the `csrc/shim.c` shim. The only place of the crate with `unsafe`; the outside gets
//! safe wrappers.

use std::ffi::{c_char, c_long, c_uint, c_ulong};
use std::ptr::NonNull;

pub(crate) const KIND_OK: i32 = 0;
pub(crate) const KIND_MALFORMED: i32 = 1;
pub(crate) const KIND_UNSUPPORTED: i32 = 2;
pub(crate) const KIND_LIMIT: i32 = 3;
pub(crate) const KIND_USAGE: i32 = 4;

pub(crate) const COLOR_UNKNOWN: i32 = 0;
pub(crate) const COLOR_GRAY: i32 = 1;
pub(crate) const COLOR_YCBCR: i32 = 2;
pub(crate) const COLOR_RGB: i32 = 3;
pub(crate) const COLOR_CMYK: i32 = 4;
pub(crate) const COLOR_YCCK: i32 = 5;

/// `JMSG_LENGTH_MAX` in `jpeglib.h` 3.2.1.
const MSG: usize = 200;
const WARNINGS: usize = 16;

#[repr(C)]
pub(crate) struct Report {
    kind: i32,
    msg_code: i32,
    message: [c_char; MSG],
    warning_count: u64,
    warnings_stored: i32,
    warnings: [[c_char; MSG]; WARNINGS],
    warning_codes: [u64; 4],
    finish_fault: i32,
}

fn c_text(chars: &[c_char]) -> String {
    let bytes: Vec<u8> = chars
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c.to_ne_bytes()[0])
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

impl Report {
    fn new() -> Box<Report> {
        Box::new(Report {
            kind: KIND_OK,
            msg_code: 0,
            message: [0; MSG],
            warning_count: 0,
            warnings_stored: 0,
            warnings: [[0; MSG]; WARNINGS],
            warning_codes: [0; 4],
            finish_fault: 0,
        })
    }

    pub(crate) fn kind(&self) -> i32 {
        self.kind
    }

    pub(crate) fn message(&self) -> String {
        c_text(&self.message)
    }

    /// The text of a fault after the last row, met by `jpeg_finish_decompress`.
    pub(crate) fn finish_fault(&self) -> Option<String> {
        (self.finish_fault != 0).then(|| self.message())
    }

    pub(crate) fn warning_count(&self) -> u64 {
        self.warning_count
    }

    /// The codes of all warnings (`msg_code` of libjpeg) without repeats, ascending.
    pub(crate) fn warning_codes(&self) -> Vec<i32> {
        (0..256)
            .filter(|code| {
                self.warning_codes
                    .get(code / 64)
                    .is_some_and(|word| word >> (code % 64) & 1 == 1)
            })
            .map(|code| code as i32)
            .collect()
    }

    pub(crate) fn warnings(&self) -> Vec<String> {
        let n = usize::try_from(self.warnings_stored)
            .unwrap_or(0)
            .min(WARNINGS);
        self.warnings.iter().take(n).map(|w| c_text(w)).collect()
    }
}

/// The header and the output sizes, as libjpeg sees them.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct RawHeader {
    pub width: u32,
    pub height: u32,
    pub components: i32,
    pub precision: i32,
    pub color: i32,
    pub jfif: i32,
    pub adobe: i32,
    pub adobe_transform: i32,
    pub progressive: i32,
    pub arithmetic: i32,
    pub lossless: i32,
    pub out_width: u32,
    pub out_height: u32,
    pub out_components: i32,
    pub out_color: i32,
}

#[repr(C)]
struct RawDecoder {
    _private: [u8; 0],
}

unsafe extern "C" {
    fn pdfe_jpeg_decoder_new() -> *mut RawDecoder;
    fn pdfe_jpeg_decoder_free(d: *mut RawDecoder);
    fn pdfe_jpeg_decoder_header(
        d: *mut RawDecoder,
        data: *const u8,
        len: c_ulong,
        max_memory: c_long,
        max_scans: c_uint,
        color: i32,
        header: *mut RawHeader,
        report: *mut Report,
    ) -> i32;
    fn pdfe_jpeg_decoder_start(d: *mut RawDecoder, report: *mut Report) -> i32;
    fn pdfe_jpeg_decoder_budget(d: *mut RawDecoder, budget: u64, bound: i32);
    fn pdfe_jpeg_decoder_count(
        d: *const RawDecoder,
        peak: *mut u64,
        stop: *mut i32,
        refused: *mut u64,
    );
    fn pdfe_jpeg_decoder_read(
        d: *mut RawDecoder,
        out: *mut u8,
        len: usize,
        report: *mut Report,
    ) -> i32;
    fn pdfe_jpeg_decoder_read_after(
        d: *mut RawDecoder,
        skip: u32,
        out: *mut u8,
        len: usize,
        report: *mut Report,
    ) -> i32;
    fn pdfe_jpeg_encode(
        data: *const u8,
        width: u32,
        height: u32,
        pixels: i32,
        quality: i32,
        subsampling: i32,
        ycc: i32,
        ppi: u32,
        progressive: i32,
        lossless: i32,
        out_cap: usize,
        restart_interval: u32,
        icc: *const u8,
        icc_len: usize,
        out: *mut *mut u8,
        out_len: *mut usize,
        report: *mut Report,
    ) -> i32;
    fn pdfe_jpeg_buffer_free(buffer: *mut u8);
    fn pdfe_jpeg_warning_eof() -> i32;
    fn pdfe_jpeg_stream_new() -> *mut RawStream;
    fn pdfe_jpeg_stream_free(s: *mut RawStream);
    fn pdfe_jpeg_stream_start(
        s: *mut RawStream,
        width: u32,
        height: u32,
        pixels: i32,
        quality: i32,
        subsampling: i32,
        ycc: i32,
        ppi: u32,
        icc: *const u8,
        icc_len: usize,
        report: *mut Report,
    ) -> i32;
    fn pdfe_jpeg_stream_start_scaled(
        s: *mut RawStream,
        width: u32,
        height: u32,
        pixels: i32,
        scale: i32,
        subsampling: i32,
        ycc: i32,
        report: *mut Report,
    ) -> i32;
    fn pdfe_jpeg_stream_write(
        s: *mut RawStream,
        data: *const u8,
        rows: u32,
        report: *mut Report,
    ) -> i32;
    fn pdfe_jpeg_stream_finish(s: *mut RawStream, report: *mut Report) -> i32;
    fn pdfe_jpeg_stream_take(s: *const RawStream, out: *mut *const u8, len: *mut usize);
    fn pdfe_jpeg_stream_clear(s: *mut RawStream);
}

#[repr(C)]
struct RawStream {
    _private: [u8; 0],
}

/// Row-by-row compression: the shim object, the output is in its accumulator until
/// [`Stream::clear`].
pub(crate) struct Stream {
    raw: NonNull<RawStream>,
    report: Box<Report>,
    /// The row byte count: width × components.
    stride: usize,
}

// SAFETY: the shim object belongs only to this wrapper and holds no references to the caller's data
// between calls; libjpeg has no binding of an object to a thread.
unsafe impl Send for Stream {}

impl Stream {
    /// Start compression with an ICC profile in APP2 (empty: no markers); the arguments are
    /// checked in Rust as in [`encode`].
    pub(crate) fn start_icc(args: &EncodeArgs, icc: &[u8]) -> Result<Stream, Box<Report>> {
        let mut report = Report::new();
        let components: usize = match args.pixels {
            0 => 1,
            1 => 3,
            2 => 4,
            _ => 0,
        };
        // SAFETY: a function without arguments; the result is checked for NULL.
        let Some(raw) = NonNull::new(unsafe { pdfe_jpeg_stream_new() }) else {
            report.kind = KIND_LIMIT;
            return Err(report);
        };
        let mut stream = Stream {
            raw,
            report,
            stride: (args.width as usize).saturating_mul(components),
        };
        // SAFETY: `raw` is a live shim object; `icc` is a live slice that the shim only reads until
        // it returns; `report` is its own buffer.
        let kind = unsafe {
            pdfe_jpeg_stream_start(
                stream.raw.as_ptr(),
                args.width,
                args.height,
                args.pixels,
                args.quality,
                args.subsampling,
                args.ycc,
                args.ppi,
                icc.as_ptr(),
                icc.len(),
                &mut *stream.report,
            )
        };
        if kind != KIND_OK {
            let mut report = Report::new();
            std::mem::swap(&mut report, &mut stream.report);
            return Err(report);
        }
        Ok(stream)
    }

    /// Consecutive rows: the length of `data` is a whole number of rows (checked in Rust).
    pub(crate) fn write(&mut self, data: &[u8]) -> Result<(), &Report> {
        let rows = data.len().checked_div(self.stride).unwrap_or(0);
        let rows = u32::try_from(rows).unwrap_or(u32::MAX);
        // SAFETY: `data` lives for the whole call and holds `rows × stride` bytes; the shim reads
        // no more rows than the encoder has left.
        let kind = unsafe {
            pdfe_jpeg_stream_write(self.raw.as_ptr(), data.as_ptr(), rows, &mut *self.report)
        };
        if kind == KIND_OK {
            Ok(())
        } else {
            Err(&self.report)
        }
    }

    pub(crate) fn finish(&mut self) -> Result<(), &Report> {
        // SAFETY: `raw` is a live shim object.
        let kind = unsafe { pdfe_jpeg_stream_finish(self.raw.as_ptr(), &mut *self.report) };
        if kind == KIND_OK {
            Ok(())
        } else {
            Err(&self.report)
        }
    }

    /// The accumulated bytes; they live until the next call that changes the encoder.
    pub(crate) fn output(&self) -> &[u8] {
        let mut out: *const u8 = std::ptr::null();
        let mut len = 0usize;
        // SAFETY: the shim returns a pointer to its accumulator and its length.
        unsafe { pdfe_jpeg_stream_take(self.raw.as_ptr(), &mut out, &mut len) };
        if out.is_null() || len == 0 {
            return &[];
        }
        // SAFETY: `out` points to `len` bytes of the accumulator, which does not change while the
        // `&self` borrow lives (only methods with `&mut self` can change it).
        unsafe { std::slice::from_raw_parts(out, len) }
    }

    /// Forget the accumulated bytes (the accumulator memory stays).
    pub(crate) fn clear(&mut self) {
        // SAFETY: `raw` is a live shim object.
        unsafe { pdfe_jpeg_stream_clear(self.raw.as_ptr()) }
    }
}

/// Compression arguments with table scaling; checked in Rust.
pub(crate) struct ScaledArgs {
    pub width: u32,
    pub height: u32,
    pub pixels: i32,
    pub scale: i32,
    pub subsampling: i32,
    pub ycc: i32,
}

impl Stream {
    /// Start compression with table scaling (`pdfe_jpeg_stream_start_scaled`).
    pub(crate) fn start_scaled(args: &ScaledArgs) -> Result<Stream, Box<Report>> {
        let mut report = Report::new();
        let components: usize = match args.pixels {
            0 => 1,
            1 => 3,
            2 => 4,
            _ => 0,
        };
        // SAFETY: a function without arguments; the result is checked for NULL.
        let Some(raw) = NonNull::new(unsafe { pdfe_jpeg_stream_new() }) else {
            report.kind = KIND_LIMIT;
            return Err(report);
        };
        let mut stream = Stream {
            raw,
            report,
            stride: (args.width as usize).saturating_mul(components),
        };
        // SAFETY: `raw` is a live shim object; `report` is its own buffer.
        let kind = unsafe {
            pdfe_jpeg_stream_start_scaled(
                stream.raw.as_ptr(),
                args.width,
                args.height,
                args.pixels,
                args.scale,
                args.subsampling,
                args.ycc,
                &mut *stream.report,
            )
        };
        if kind != KIND_OK {
            let mut report = Report::new();
            std::mem::swap(&mut report, &mut stream.report);
            return Err(report);
        }
        Ok(stream)
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: the object was created by `pdfe_jpeg_stream_new` and is freed once.
        unsafe { pdfe_jpeg_stream_free(self.raw.as_ptr()) }
    }
}

/// The `JWRN_JPEG_EOF` code of the build.
pub(crate) fn warning_eof() -> i32 {
    // SAFETY: a function without arguments returns an enumeration constant.
    unsafe { pdfe_jpeg_warning_eof() }
}

/// No limit stopped the session (`csrc/count.h`).
pub(crate) const STOP_NONE: i32 = 0;
/// The room the caller handed over stopped the session.
pub(crate) const STOP_ROOM: i32 = 1;
/// The `codec_memory` part of the budget, or `max_memory_to_use`, stopped the session.
pub(crate) const STOP_CODEC: i32 = 2;

/// The alignment of a libjpeg block: that of `malloc` on 64-bit targets; libjpeg aligns inside its
/// pools itself (`jmemmgr.c`).
const BLOCK_ALIGN: usize = 16;

fn block_layout(size: usize) -> Option<std::alloc::Layout> {
    std::alloc::Layout::from_size_align(size.max(1), BLOCK_ALIGN).ok()
}

/// A libjpeg block from the Rust global allocator (`csrc/jmemcount.c`): so a counting global
/// allocator sees libjpeg's memory. NULL — no memory.
#[unsafe(no_mangle)]
pub extern "C" fn ifpdf_jpeg_alloc(size: usize) -> *mut std::ffi::c_void {
    match block_layout(size) {
        // SAFETY: the layout's size is at least 1.
        Some(layout) => unsafe { std::alloc::alloc(layout) }.cast(),
        None => std::ptr::null_mut(),
    }
}

/// Gives back a block of [`ifpdf_jpeg_alloc`]: libjpeg passes the size it asked for.
///
/// # Safety
///
/// `object` comes from [`ifpdf_jpeg_alloc`] with the same `size`, and is given back once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ifpdf_jpeg_free(object: *mut std::ffi::c_void, size: usize) {
    if let (false, Some(layout)) = (object.is_null(), block_layout(size)) {
        // SAFETY: the caller's contract: the block and its layout are those of the allocation.
        unsafe { std::alloc::dealloc(object.cast(), layout) }
    }
}

/// Step-by-step decompression. Holds the `data` borrow: libjpeg reads it until the end of
/// decompression.
pub(crate) struct Decoder<'a> {
    raw: NonNull<RawDecoder>,
    data: &'a [u8],
    report: Box<Report>,
}

impl<'a> Decoder<'a> {
    /// `None` means there was not enough memory for the shim structure.
    pub(crate) fn new(data: &'a [u8]) -> Option<Decoder<'a>> {
        // SAFETY: a shim function without arguments; NULL is a calloc refusal.
        let raw = NonNull::new(unsafe { pdfe_jpeg_decoder_new() })?;
        Some(Decoder {
            raw,
            data,
            report: Report::new(),
        })
    }

    pub(crate) fn report(&self) -> &Report {
        &self.report
    }

    /// The budget of libjpeg's memory in this session, before [`Decoder::header`]: every block
    /// checked against it; `bound` — [`STOP_ROOM`] or [`STOP_CODEC`], the limit it is.
    pub(crate) fn budget(&mut self, budget: u64, bound: i32) {
        // SAFETY: `raw` is live; the shim only stores the two numbers.
        unsafe { pdfe_jpeg_decoder_budget(self.raw.as_ptr(), budget, bound) }
    }

    /// The session's libjpeg memory: its peak, the limit that stopped it ([`STOP_NONE`] when none)
    /// and the bytes refused.
    pub(crate) fn count(&self) -> (u64, i32, u64) {
        let (mut peak, mut stop, mut refused) = (0u64, STOP_NONE, 0u64);
        // SAFETY: `raw` is live; the shim writes the three numbers.
        unsafe { pdfe_jpeg_decoder_count(self.raw.as_ptr(), &mut peak, &mut stop, &mut refused) };
        (peak, stop, refused)
    }

    /// The header and the output sizes; `color` is the `COLOR_*` number or −1.
    pub(crate) fn header(
        &mut self,
        max_memory: c_long,
        max_scans: c_uint,
        color: i32,
    ) -> Result<RawHeader, ()> {
        let len = c_ulong::try_from(self.data.len()).map_err(|_| ())?;
        let mut header = RawHeader::default();
        // SAFETY: `raw` is live; `data` is borrowed for the whole lifetime of the decoder, libjpeg
        // reads `len` bytes from it and does not write to it; `header` and `report` are its own
        // structures of the C layout.
        let kind = unsafe {
            pdfe_jpeg_decoder_header(
                self.raw.as_ptr(),
                self.data.as_ptr(),
                len,
                max_memory,
                max_scans,
                color,
                &mut header,
                &mut *self.report,
            )
        };
        if kind == KIND_OK { Ok(header) } else { Err(()) }
    }

    pub(crate) fn start(&mut self) -> Result<(), ()> {
        // SAFETY: `raw` is live, `data` is still borrowed; the shim itself refuses if the header
        // has not been read.
        let kind = unsafe { pdfe_jpeg_decoder_start(self.raw.as_ptr(), &mut *self.report) };
        if kind == KIND_OK { Ok(()) } else { Err(()) }
    }

    /// Rows into `out`; the shim checks that the length is exactly the output size.
    pub(crate) fn read(&mut self, out: &mut [u8]) -> Result<(), ()> {
        // SAFETY: `out` is a live buffer of length `out.len()`; the shim writes no more than that
        // into it, having checked the length against the output size.
        let kind = unsafe {
            pdfe_jpeg_decoder_read(
                self.raw.as_ptr(),
                out.as_mut_ptr(),
                out.len(),
                &mut *self.report,
            )
        };
        if kind == KIND_OK { Ok(()) } else { Err(()) }
    }
}

impl Decoder<'_> {
    /// As [`Decoder::read`], but the first `skip` rows are decoded and dropped; `out` takes the
    /// rest (a band's lead-in step).
    pub(crate) fn read_after(&mut self, skip: u32, out: &mut [u8]) -> Result<(), ()> {
        // SAFETY: `out` is a live buffer of length `out.len()`; the shim writes no more than that
        // into it, having checked the length against the rows after `skip`.
        let kind = unsafe {
            pdfe_jpeg_decoder_read_after(
                self.raw.as_ptr(),
                skip,
                out.as_mut_ptr(),
                out.len(),
                &mut *self.report,
            )
        };
        if kind == KIND_OK { Ok(()) } else { Err(()) }
    }
}

impl Drop for Decoder<'_> {
    fn drop(&mut self) {
        // SAFETY: the pointer was obtained from `pdfe_jpeg_decoder_new` and is freed once.
        unsafe { pdfe_jpeg_decoder_free(self.raw.as_ptr()) }
    }
}

/// The compression parameters as the shim's numbers.
pub(crate) struct EncodeArgs {
    pub width: u32,
    pub height: u32,
    pub pixels: i32,
    pub quality: i32,
    pub subsampling: i32,
    pub ycc: i32,
    pub ppi: u32,
    /// Tests only: `jpeg_simple_progression`, as `cjpeg -progressive`.
    pub progressive: bool,
    /// Tests only: `jpeg_enable_lossless(1, 0)`, as `cjpeg -lossless 1`.
    pub lossless: bool,
    /// Tests only: an output size limit below the shim limit (`ULONG_MAX`); 0 is the shim limit.
    pub out_cap: usize,
}

/// Compression; `data` is exactly `width × height × components` bytes (checked in Rust).
pub(crate) fn encode(data: &[u8], args: &EncodeArgs) -> Result<Vec<u8>, Box<Report>> {
    encode_icc(data, args, &[])
}

/// Compression with an ICC profile in APP2 (empty: no markers).
pub(crate) fn encode_icc(
    data: &[u8],
    args: &EncodeArgs,
    icc: &[u8],
) -> Result<Vec<u8>, Box<Report>> {
    encode_full(data, args, 0, icc)
}

/// Tests only: [`encode`] with a restart interval of `restart_interval` MCUs.
#[cfg(test)]
pub(crate) fn encode_restart(
    data: &[u8],
    args: &EncodeArgs,
    restart_interval: u32,
) -> Result<Vec<u8>, Box<Report>> {
    encode_full(data, args, restart_interval, &[])
}

/// Compression with a restart interval in MCUs (0: none) and an ICC profile (empty: none).
fn encode_full(
    data: &[u8],
    args: &EncodeArgs,
    restart_interval: u32,
    icc: &[u8],
) -> Result<Vec<u8>, Box<Report>> {
    let components: usize = match args.pixels {
        0 => 1,
        1 => 3,
        2 => 4,
        _ => 0,
    };
    let expected = (args.width as usize)
        .checked_mul(args.height as usize)
        .and_then(|n| n.checked_mul(components));
    let mut report = Report::new();
    if components == 0 || expected != Some(data.len()) {
        report.kind = KIND_USAGE;
        return Err(report);
    }
    let mut out: *mut u8 = std::ptr::null_mut();
    let mut out_len = 0usize;
    // SAFETY: `data` is a live buffer of exactly `width × height × components` bytes (checked
    // above), `icc` is a live slice; the shim only reads them; `out`, `out_len`, `report` are its
    // own variables.
    let kind = unsafe {
        pdfe_jpeg_encode(
            data.as_ptr(),
            args.width,
            args.height,
            args.pixels,
            args.quality,
            args.subsampling,
            args.ycc,
            args.ppi,
            i32::from(args.progressive),
            i32::from(args.lossless),
            args.out_cap,
            restart_interval,
            icc.as_ptr(),
            icc.len(),
            &mut out,
            &mut out_len,
            &mut *report,
        )
    };
    if kind != KIND_OK || out.is_null() {
        return Err(report);
    }
    // SAFETY: on success `out` points to `out_len` bytes allocated by libjpeg (`jpeg_mem_dest`); we
    // copy and free once.
    let bytes = unsafe { std::slice::from_raw_parts(out, out_len) }.to_vec();
    // SAFETY: see above.
    unsafe { pdfe_jpeg_buffer_free(out) };
    Ok(bytes)
}
