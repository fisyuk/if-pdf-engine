//! A raw deflate inflater over the zlib C API of `libz-rs-sys`: the inflater of `flate2` with
//! `zlib-rs`, which `flate::inflate_with` runs, with the calls that a restart index needs and
//! `flate2` does not expose: a stop at a deflate block end (`Z_BLOCK`), the bits of the last
//! input byte still unread, the 32 KiB window at a stop (`inflateGetDictionary`), and a fresh
//! stream primed with them (`inflatePrime`, `inflateSetDictionary`). zlib's manual:
//! <https://zlib.net/manual.html>; the technique is that of zlib's `examples/zran.c`.
//!
//!
//! The only `unsafe` code of the crate's filters. The `z_stream` is boxed and never moves after
//! its initialisation (zlib checks the state's pointer back to it); its input and output pointers
//! are set from live slices before each call and cleared after it; every return code is checked;
//! `inflateEnd` runs in `Drop`. Input and output are counted from what each call consumed and
//! filled, never from `total_in` and `total_out` (32 bits on Windows).
use libz_rs_sys as z;

/// The largest back-reference distance of deflate (RFC 1951 §3.2.5).
pub(super) const WINDOW: usize = 32 * 1024;

/// What one call did.
#[derive(Clone, Copy, Debug)]
pub(super) struct Step {
    /// Input bytes consumed.
    pub(super) used: usize,
    /// Output bytes written (before the error, for a failed call).
    pub(super) wrote: usize,
    /// The end of the deflate data (`Z_STREAM_END`).
    pub(super) end: bool,
    /// A data error or another failed call.
    pub(super) failed: bool,
    /// The call stopped right after the end of a block that is not the last (`data_type` 128
    /// without 64).
    pub(super) block_end: bool,
    /// The bits of the last consumed byte not yet read (`data_type & 7`).
    pub(super) bits: u8,
}

/// One raw deflate stream (window bits −15).
pub(super) struct Inflater(Box<z::z_stream>);

impl Inflater {
    /// `None`: zlib refused to initialise.
    pub(super) fn new() -> Option<Self> {
        let mut stream = Box::new(z::z_stream::default());
        let size = i32::try_from(size_of::<z::z_stream>()).ok()?;
        // SAFETY: `stream` is a valid, boxed `z_stream` that does not move afterwards;
        // `zlibVersion` returns a static NUL-terminated string.
        let code = unsafe { z::inflateInit2_(&mut *stream, -15, z::zlibVersion(), size) };
        (code == z::Z_OK).then_some(Self(stream))
    }

    /// One `inflate` call over `input` into `output`, with `Z_BLOCK` when `block` is set, else
    /// `Z_NO_FLUSH`. `Z_BUF_ERROR` (no progress possible) is a step with nothing used or written.
    pub(super) fn run(&mut self, input: &[u8], output: &mut [u8], block: bool) -> Step {
        let avail_in = u32::try_from(input.len()).unwrap_or(u32::MAX);
        let avail_out = u32::try_from(output.len()).unwrap_or(u32::MAX);
        let stream = &mut *self.0;
        stream.next_in = input.as_ptr();
        stream.avail_in = avail_in;
        stream.next_out = output.as_mut_ptr();
        stream.avail_out = avail_out;
        let flush = if block { z::Z_BLOCK } else { z::Z_NO_FLUSH };
        // SAFETY: the stream was initialised by `inflateInit2_` and has not moved; `next_in` and
        // `next_out` point into live slices of at least `avail_in` and `avail_out` bytes.
        let code = unsafe { z::inflate(stream, flush) };
        let used = avail_in.saturating_sub(stream.avail_in) as usize;
        let wrote = avail_out.saturating_sub(stream.avail_out) as usize;
        let data_type = stream.data_type;
        stream.next_in = std::ptr::null();
        stream.avail_in = 0;
        stream.next_out = std::ptr::null_mut();
        stream.avail_out = 0;
        Step {
            used,
            wrote,
            end: code == z::Z_STREAM_END,
            failed: !matches!(code, z::Z_OK | z::Z_BUF_ERROR | z::Z_STREAM_END),
            block_end: data_type & 0xc0 == 0x80,
            bits: (data_type & 7) as u8,
        }
    }

    /// The last ≤ 32 KiB of output, the window a restart needs (RFC 1951 §3.2.5).
    pub(super) fn window(&self) -> Option<Vec<u8>> {
        let mut window = vec![0; WINDOW];
        let mut len: u32 = 0;
        // SAFETY: the stream is initialised; `window` holds 32 KiB, the most zlib writes for a
        // stream of window bits 15, and `len` is a valid pointer.
        let code = unsafe { z::inflateGetDictionary(&*self.0, window.as_mut_ptr(), &mut len) };
        if code != z::Z_OK {
            return None;
        }
        window.truncate(len as usize);
        Some(window)
    }

    /// Prime the input with the `bits` (1 to 7) low bits of `value`, then set the window: the
    /// state at a block boundary taken by [`Inflater::run`] and [`Inflater::window`].
    pub(super) fn restart(&mut self, bits: u8, value: u8, window: &[u8]) -> Option<()> {
        if bits > 0 {
            // SAFETY: the stream is initialised; `inflatePrime` reads only its arguments.
            let code = unsafe { z::inflatePrime(&mut *self.0, i32::from(bits), i32::from(value)) };
            if code != z::Z_OK {
                return None;
            }
        }
        if !window.is_empty() {
            let len = u32::try_from(window.len()).ok()?;
            // SAFETY: the stream is initialised; `window` is a live slice of `len` bytes.
            let code = unsafe { z::inflateSetDictionary(&mut *self.0, window.as_ptr(), len) };
            if code != z::Z_OK {
                return None;
            }
        }
        Some(())
    }
}

impl Drop for Inflater {
    fn drop(&mut self) {
        // SAFETY: the stream was initialised by `inflateInit2_`; it is ended once, here.
        unsafe {
            z::inflateEnd(&mut *self.0);
        }
    }
}
