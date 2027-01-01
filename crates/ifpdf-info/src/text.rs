//! PDF names as strings; text strings are [`ifpdf_model::text`].
#[cfg(not(test))]
pub use ifpdf_model::text;

/// [`ifpdf_model::text`], counted.
#[cfg(test)]
pub fn text(bytes: &[u8]) -> String {
    crate::texts::count::add(crate::texts::count::Kind::Spelled, bytes.len());
    ifpdf_model::text(bytes)
}

/// A name: UTF-8 if the bytes are valid UTF-8; otherwise every byte ≥ 0x80 is lower-case `#xx`. `#`
/// itself is always `#23`: the spelling is reversible, `/A#23C4` (bytes `A#C4`) and `/A#C4` (bytes
/// `A`, `0xC4`) differ.
pub fn name(bytes: &[u8]) -> String {
    #[cfg(test)]
    crate::texts::count::add(crate::texts::count::Kind::Spelled, bytes.len());
    match std::str::from_utf8(bytes) {
        Ok(text) => text.replace('#', "#23"),
        Err(_) => {
            let mut out = String::with_capacity(bytes.len());
            for &byte in bytes {
                match byte {
                    b'#' => out.push_str("#23"),
                    0x80.. => out.push_str(&format!("#{byte:02x}")),
                    _ => out.push(char::from(byte)),
                }
            }
            out
        }
    }
}

/// The inverse of [`name`]: `#xx` (two hexadecimal digits, any case) is a byte, including `#23`
/// as `#`; other characters are their UTF-8 bytes. A `#` without two digits is an error with a
/// place.
pub fn name_bytes(text: &str) -> Result<Vec<u8>, String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        if byte != b'#' {
            out.push(byte);
            at += 1;
            continue;
        }
        let digit = |offset: usize| {
            bytes
                .get(at + offset)
                .and_then(|&b| char::from(b).to_digit(16))
        };
        match (digit(1), digit(2)) {
            (Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                at += 3;
            }
            _ => {
                return Err(format!(
                    "in the name '{text}' there are no two hexadecimal digits after # at {at}"
                ));
            }
        }
    }
    Ok(out)
}

/// Bytes as a lower-case hex string.
pub fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(2 * bytes.len());
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Subset tag (§9.6.4): six upper-case Latin letters and `+` at the start of the name.
pub fn subset(bytes: &[u8]) -> bool {
    bytes.len() > 7
        && bytes.get(6) == Some(&b'+')
        && bytes.iter().take(6).all(u8::is_ascii_uppercase)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_reversible() {
        assert_eq!(name(b"A#C4"), "A#23C4");
        assert_eq!(name(b"A\xC4"), "A#c4");
        assert_eq!(name(b"\xFF"), "#ff");
        assert_eq!(name("Ä".as_bytes()), "Ä");
    }

    #[test]
    fn subset_tag() {
        assert!(subset(b"ABCDEF+Name"));
        assert!(!subset(b"ABCDE+Name"));
        assert!(!subset(b"ABCDEf+Name"));
        assert!(!subset(b"ABCDEF+"));
    }
}
