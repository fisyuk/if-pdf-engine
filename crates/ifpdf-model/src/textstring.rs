//! Text strings as characters (ISO 32000-2 §7.9.2.2): one reading for the file information and for
//! the own appearances of annotations.

/// Invalid and undefined.
const REPLACEMENT: char = '\u{FFFD}';

/// A text string (ISO 32000-1 §7.9.2.2; ISO 32000-2 §7.9.2.2): `FE FF` is UTF-16BE, `EF BB BF` is
/// UTF-8, both without their language escape sequences; otherwise PDFDocEncoding (Table D.2).
/// Invalid and undefined are U+FFFD.
pub fn text(bytes: &[u8]) -> String {
    marked_text(bytes).unwrap_or_else(|| bytes.iter().map(|&byte| doc_encoding(byte)).collect())
}

/// [`text`] of a string that begins with a byte order mark, `FE FF` or `EF BB BF`; `None` for any
/// other, whose bytes are PDFDocEncoding.
pub fn marked_text(bytes: &[u8]) -> Option<String> {
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return Some(utf16(rest));
    }
    let rest = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF])?;
    let chars: Vec<char> = String::from_utf8_lossy(rest).chars().collect();
    let letters = |c: char| usize::from(c.is_ascii_alphabetic());
    Some(without_languages(&chars, '\u{1B}', letters).collect())
}

/// UTF-16BE: byte pairs, surrogates; an odd last byte — U+FFFD.
fn utf16(bytes: &[u8]) -> String {
    let (pairs, rest) = bytes.as_chunks::<2>();
    let units: Vec<u16> = pairs.iter().map(|pair| u16::from_be_bytes(*pair)).collect();
    // The codes are bytes (§7.9.2.2.2), so two letters are one unit; a letter per unit is read too.
    let letters = |unit: u16| match unit.to_be_bytes() {
        [0, low] => usize::from(low.is_ascii_alphabetic()),
        pair => 2 * usize::from(pair.iter().all(u8::is_ascii_alphabetic)),
    };
    let mut out: String = char::decode_utf16(without_languages(&units, 0x1B, letters))
        .map(|unit| unit.unwrap_or(REPLACEMENT))
        .collect();
    if !rest.is_empty() {
        out.push(REPLACEMENT);
    }
    out
}

/// `items` without the language escape sequences (ISO 32000-2 §7.9.2.2.2): `escape`, 2 or 4 ASCII
/// letters (a language and a country), `escape`. Any other `escape` is a control character and
/// stays with what follows it. `letters`: how many letters an item is, 0 for anything else.
///
fn without_languages<T: Copy + PartialEq>(
    items: &[T],
    escape: T,
    letters: impl Fn(T) -> usize,
) -> impl Iterator<Item = T> {
    // The items of the sequence at the start of `rest`, 0 without one.
    let sequence = |rest: &[T]| {
        let [first, rest @ ..] = rest else { return 0 };
        if *first != escape {
            return 0;
        }
        let mut count = 0;
        for (index, item) in rest.iter().take(5).enumerate() {
            if *item == escape {
                return if matches!(count, 2 | 4) { index + 2 } else { 0 };
            }
            match letters(*item) {
                0 => return 0,
                more => count += more,
            }
        }
        0
    };
    let mut kept = Vec::with_capacity(items.len());
    let mut at = 0;
    while let Some(rest) = items.get(at..).filter(|rest| !rest.is_empty()) {
        match sequence(rest) {
            0 => {
                kept.extend(rest.first());
                at += 1;
            }
            skipped => at += skipped,
        }
    }
    kept.into_iter()
}

/// PDFDocEncoding, ISO 32000-1 Annex D, Table D.2: 0x18–0x1F and 0x80–0xA0 — own characters,
/// 0xA1–0xFF — Latin-1; undefined are 0x00–0x08, 0x0B, 0x0C, 0x0E–0x17, 0x7F, 0x9F, 0xAD.
fn doc_encoding(byte: u8) -> char {
    match byte {
        0x09 | 0x0A | 0x0D | 0x20..=0x7E => char::from(byte),
        0x18 => '\u{02D8}',
        0x19 => '\u{02C7}',
        0x1A => '\u{02C6}',
        0x1B => '\u{02D9}',
        0x1C => '\u{02DD}',
        0x1D => '\u{02DB}',
        0x1E => '\u{02DA}',
        0x1F => '\u{02DC}',
        0x80 => '\u{2022}',
        0x81 => '\u{2020}',
        0x82 => '\u{2021}',
        0x83 => '\u{2026}',
        0x84 => '\u{2014}',
        0x85 => '\u{2013}',
        0x86 => '\u{0192}',
        0x87 => '\u{2044}',
        0x88 => '\u{2039}',
        0x89 => '\u{203A}',
        0x8A => '\u{2212}',
        0x8B => '\u{2030}',
        0x8C => '\u{201E}',
        0x8D => '\u{201C}',
        0x8E => '\u{201D}',
        0x8F => '\u{2018}',
        0x90 => '\u{2019}',
        0x91 => '\u{201A}',
        0x92 => '\u{2122}',
        0x93 => '\u{FB01}',
        0x94 => '\u{FB02}',
        0x95 => '\u{0141}',
        0x96 => '\u{0152}',
        0x97 => '\u{0160}',
        0x98 => '\u{0178}',
        0x99 => '\u{017D}',
        0x9A => '\u{0131}',
        0x9B => '\u{0142}',
        0x9C => '\u{0153}',
        0x9D => '\u{0161}',
        0x9E => '\u{017E}',
        0xA0 => '\u{20AC}',
        0xAD => REPLACEMENT,
        0xA1..=0xFF => char::from(byte),
        _ => REPLACEMENT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_strings() {
        assert_eq!(
            text(b"\xFE\xFF\x00A\x00\x1Bru\x00\x1B\x04\x10"),
            "A\u{0410}"
        );
        assert_eq!(text(b"\xEF\xBB\xBFA\xC3\x84"), "AÄ");
        assert_eq!(
            text(b"\xA0\x18\x80\x9E"),
            "\u{20AC}\u{02D8}\u{2022}\u{017E}"
        );
        for undefined in [0x01u8, 0x7F, 0x9F, 0xAD] {
            assert_eq!(text(&[undefined]), "\u{FFFD}");
        }
        assert_eq!(text(b"\xFE\xFF\x00"), "\u{FFFD}");
    }

    /// A language escape sequence is no text, in either encoding, its codes as bytes or a letter
    /// per unit; an ESC that opens none is a character and hides nothing after it.
    ///
    #[test]
    fn language_escape_sequences_are_no_text() {
        let utf16 = |text: &str| {
            let mut bytes = vec![0xFE, 0xFF];
            bytes.extend(text.encode_utf16().flat_map(u16::to_be_bytes));
            bytes
        };
        let utf8 = |text: &str| [b"\xEF\xBB\xBF", text.as_bytes()].concat();
        for (source, shown) in [
            ("A\u{1B}en\u{1B}B", "AB"),
            ("\u{1B}enUS\u{1B}Hy", "Hy"),
            ("A\u{1B}en", "A\u{1B}en"),
            ("A\u{1B}one\u{1B}B", "A\u{1B}one\u{1B}B"),
            ("\u{1B}a sentence\u{1B}B", "\u{1B}a sentence\u{1B}B"),
            ("\u{1B}\u{1B}en\u{1B}B", "\u{1B}B"),
        ] {
            assert_eq!(text(&utf16(source)), shown, "UTF-16BE {source:?}");
            assert_eq!(text(&utf8(source)), shown, "UTF-8 {source:?}");
        }
        assert_eq!(text(b"\xFE\xFF\x00\x1BenUS\x00\x1B\x00B"), "B");
        assert_eq!(
            text(b"\xFE\xFF\xD8\x3D\x00B"),
            "\u{FFFD}B",
            "a lone surrogate"
        );
        assert_eq!(marked_text(b"Hy"), None);
    }
}
