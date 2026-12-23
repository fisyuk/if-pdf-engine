//! The substitution font for non-embedded CID fonts: PDFE CJK Sans is a cut-down Noto Sans CJK JP
//! (SIL OFL 1.1, `fonts/cjk/LICENSE`), TrueType, glyphs 1…30 571 empty. It lies in the binary
//! compressed (brotli, `fonts/cjk/`) and is decompressed once per process; the bytes are a shared
//! `Arc` for all faces.

use std::io::Read;
use std::sync::{Arc, OnceLock};

/// The substitution file name (a warning, the `ifpdf-info` information).
pub const FILE: &str = ifpdf_content::substitute::CJK_FILE;

/// The empty glyphs 1…`PAD` (the largest CID of the four ROS; R9): GID = CID draws nothing.
pub const PAD: u32 = 30_571;

/// The compressed font (`fonts/cjk/make.sh`, sums — `SHA256SUMS`).
static BLOB: &[u8] = include_bytes!("../fonts/cjk/PDFECJKSans-Regular.ttf.br");

/// The length of the decompressed TTF: decompression yields exactly this (R13).
const LEN: usize = 4_162_824;

/// Decompress `compressed` into exactly `expected` bytes; otherwise — an error, not a panic.
#[doc(hidden)]
pub fn unpack(compressed: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(expected);
    brotli_decompressor::Decompressor::new(compressed, 4096)
        .take(expected as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|e| format!("CJK font did not decompress: {e}"))?;
    if out.len() != expected {
        return Err(format!(
            "CJK font: {} bytes instead of {expected}",
            out.len()
        ));
    }
    Ok(out)
}

/// The compressed font (the tests check the size threshold and corrupt a copy).
#[doc(hidden)]
pub fn compressed() -> &'static [u8] {
    BLOB
}

/// The TTF bytes: decompressed once per process, then the same `Arc`.
pub fn bytes() -> Result<Arc<[u8]>, String> {
    static UNPACKED: OnceLock<Result<Arc<[u8]>, String>> = OnceLock::new();
    UNPACKED
        .get_or_init(|| unpack(BLOB, LEN).map(Arc::from))
        .clone()
}
