//! The file names of plates.
//!
//! - A process plate is `<P><N>(Cyan).<ext>`, `(Magenta)`, `(Yellow)`, `(Black)`; a spot ink is
//!   `<P><N>s<k>(<ink>).<ext>`; the composite is `<P><N>.tif`. P is the `prefix` of the ticket, N
//!   is the page number in the document from 1, k is the spot ink number from 1 in the order of the
//!   render planes.
//! - The ink spelling: valid UTF-8 stays as characters, except `%`, `~`, `/ \ : * ? " < > |` and
//!   U+0000–U+001F, U+007F–U+009F, which are written as `%XX` of their bytes, the digits in
//!   capitals; for non-UTF-8 also every byte ≥ 0x80 is written as `%XX`. The spelling is reversible
//!   ([`decode_ink`]); `~` in the spelling is only the truncation mark.
//! - A name longer than 255 bytes: the ink spelling is cut at a character boundary or at `%XX`, and
//!   `~` is put before `)`.
//! - Uniqueness is by construction on any volume: P is constant in a run, the process names are
//!   constant, spot inks are told apart by `s<k>`, pages by the number before `(`, `s` or `.`. The
//!   gs numeric suffix is not repeated.

use ifpdf_host::NAME_MAX_BYTES;

/// A character is written as `%XX` of its bytes: `%`, `~`, the characters forbidden in a file name
/// and control ones.
fn escaped(ch: char) -> bool {
    matches!(
        ch,
        '%' | '~' | '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'
    ) || ('\u{0}'..='\u{1f}').contains(&ch)
        || ('\u{7f}'..='\u{9f}').contains(&ch)
}

fn push_byte(out: &mut String, byte: u8) {
    out.push_str(&format!("%{byte:02X}"));
}

/// The spelling of the ink name by R5: full, without truncation (so it goes into the report, R15).
pub fn ink(name: &[u8]) -> String {
    let mut out = String::with_capacity(name.len());
    match std::str::from_utf8(name) {
        Ok(text) => {
            for ch in text.chars() {
                if escaped(ch) {
                    let mut buf = [0u8; 4];
                    for &byte in ch.encode_utf8(&mut buf).as_bytes() {
                        push_byte(&mut out, byte);
                    }
                } else {
                    out.push(ch);
                }
            }
        }
        Err(_) => {
            for &byte in name {
                let ch = char::from(byte);
                if byte >= 0x80 || escaped(ch) {
                    push_byte(&mut out, byte);
                } else {
                    out.push(ch);
                }
            }
        }
    }
    out
}

/// The ink bytes from the spelling [`ink`]. `None` means the spelling is truncated (`~`) or
/// invalid.
pub fn decode_ink(record: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(record.len());
    let mut chars = record.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '~' => return None,
            '%' => {
                let hi = chars.next()?.to_digit(16)?;
                let lo = chars.next()?.to_digit(16)?;
                out.push(u8::try_from(hi * 16 + lo).ok()?);
            }
            _ => {
                let mut buf = [0u8; 4];
                out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
            }
        }
    }
    Some(out)
}

/// A process plate: `<P><N>(<ink>).<ext>`.
pub fn process(prefix: &str, page: u32, ink: &str, ext: &str) -> String {
    format!("{prefix}{page}({ink}).{ext}")
}

/// A spot ink: `<P><N>s<k>(<spelling>).<ext>`; over 255 bytes the spelling is cut at a character
/// boundary or at `%XX`, and `~` is put before `)`.
pub fn spot(prefix: &str, page: u32, k: usize, record: &str, ext: &str) -> String {
    let whole = format!("{prefix}{page}s{k}({record}).{ext}");
    if whole.len() <= NAME_MAX_BYTES {
        return whole;
    }
    let head = format!("{prefix}{page}s{k}(");
    let tail = format!("~).{ext}");
    let room = NAME_MAX_BYTES.saturating_sub(head.len() + tail.len());
    let mut cut = 0;
    let mut rest = record;
    while let Some(ch) = rest.chars().next() {
        let token = if ch == '%' { 3 } else { ch.len_utf8() };
        let token = token.min(rest.len());
        if cut + token > room {
            break;
        }
        cut += token;
        rest = rest.get(token..).unwrap_or_default();
    }
    format!("{head}{}{tail}", record.get(..cut).unwrap_or_default())
}

/// The composite: `<P><N>.tif`.
pub fn composite(prefix: &str, page: u32) -> String {
    format!("{prefix}{page}.tif")
}
