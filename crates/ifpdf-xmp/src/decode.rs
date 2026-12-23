//! Packet encoding (ISO 16684-1:2012 §7.1) and a linear pre-check of the bytes before
//! `roxmltree`.
//!
//!
//! Pre-check: in `roxmltree` 0.21.2 the check for repeated attributes of an element and the
//! inheritance of namespaces are quadratic (issue #153, CVE-2026-92987), the reservation of vectors
//! is by the number of `<` and `=` in the input; the limits keep their work and memory bounded.
use std::borrow::Cow;

use ifpdf_cos::{Error, ErrorKind};

use crate::{Encoding, XMP_ATTRS, XMP_EQ, XMP_NODES, XMP_NS_LEN, XMP_XMLNS};

/// Packet text: encoding, the length of the byte order mark and text without a mark.
pub(crate) struct Decoded<'a> {
    pub(crate) encoding: Encoding,
    pub(crate) bom: usize,
    pub(crate) text: Cow<'a, str>,
}

fn malformed(text: &str) -> Error {
    Error::new(ErrorKind::Malformed, text)
}

/// Text by the byte order mark (§7.1): UTF-32 is not read; UTF-8 with a mark and without; UTF-16
/// BE/LE with a mark.
pub(crate) fn decode(bytes: &[u8]) -> Result<Decoded<'_>, Error> {
    if bytes.starts_with(&[0, 0, 0xFE, 0xFF]) || bytes.starts_with(&[0xFF, 0xFE, 0, 0]) {
        return Err(malformed("UTF-32 is unreadable"));
    }
    let utf16 = |rest: &[u8], big: bool| -> Result<Cow<'_, str>, Error> {
        if !bytes.len().is_multiple_of(2) {
            return Err(malformed("UTF-16 of odd length"));
        }
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| {
                if big {
                    u16::from_be_bytes(pair)
                } else {
                    u16::from_le_bytes(pair)
                }
            })
            .collect();
        String::from_utf16(&units)
            .map(Cow::Owned)
            .map_err(|_| malformed("UTF-16 with an unpaired surrogate"))
    };
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        let text = std::str::from_utf8(rest).map_err(|_| malformed("not UTF-8"))?;
        return Ok(Decoded {
            encoding: Encoding::Utf8,
            bom: 3,
            text: Cow::Borrowed(text),
        });
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return Ok(Decoded {
            encoding: Encoding::Utf16Be,
            bom: 2,
            text: utf16(rest, true)?,
        });
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return Ok(Decoded {
            encoding: Encoding::Utf16Le,
            bom: 2,
            text: utf16(rest, false)?,
        });
    }
    let text = std::str::from_utf8(bytes).map_err(|_| malformed("not UTF-8"))?;
    Ok(Decoded {
        encoding: Encoding::Utf8,
        bom: 0,
        text: Cow::Borrowed(text),
    })
}

/// The first occurrence of `needle` in `text` from `from`.
fn find(text: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    text.get(from..)?
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|at| at + from)
}

/// Maxima over the packet: `=` outside quotes in one start tag; the length of an `xmlns…="…"`
/// declaration from the first byte of the name to the closing quote; and whether there is an
/// attribute named `…:xmlns`. `<!--` skips to `-->`, `<![CDATA[` to `]]>`, `<?` to `?>`, other `<!`
/// to `>`, `</` is an end tag; quotes only inside a start tag. Linear.
fn scan(text: &[u8]) -> (usize, usize, bool) {
    const SKIPS: [(&[u8], &[u8]); 4] = [
        (b"<!--", b"-->"),
        (b"<![CDATA[", b"]]>"),
        (b"<?", b"?>"),
        (b"<!", b">"),
    ];
    let (mut most_eq, mut most_ns, mut prefixed) = (0, 0, false);
    let mut at = 0;
    while let Some(open) = find(text, at, b"<") {
        let rest = text.get(open..).unwrap_or_default();
        if let Some((opener, closer)) = SKIPS.iter().find(|(opener, _)| rest.starts_with(opener)) {
            at = find(text, open + opener.len(), closer)
                .map_or(text.len(), |end| end + closer.len());
            continue;
        }
        if rest.starts_with(b"</") {
            at = open + 2;
            continue;
        }
        let (mut quote, mut eq, mut word, mut decl, mut boundary) = (None, 0, None, None, false);
        let mut end = text.len();
        for (index, &byte) in rest.iter().enumerate().skip(1) {
            if let Some(q) = quote {
                if byte == q {
                    quote = None;
                    boundary = true;
                    if let Some(start) = decl.take() {
                        most_ns = most_ns.max(index + 1 - start);
                    }
                }
            } else if byte == b'"' || byte == b'\'' {
                quote = Some(byte);
            } else if byte == b'=' {
                eq += 1;
                if let Some(start) = word
                    && rest
                        .get(start..)
                        .is_some_and(|name| name.starts_with(b"xmlns"))
                {
                    decl = Some(start);
                }
                if let Some(start) = word
                    && rest
                        .get(start..index)
                        .is_some_and(|name| name.trim_ascii_end().ends_with(b":xmlns"))
                {
                    prefixed = true;
                }
            } else if byte == b'>' {
                end = open + index;
                break;
            } else if matches!(byte, b' ' | b'\t' | b'\r' | b'\n') {
                boundary = true;
            } else if boundary {
                word = Some(index);
                boundary = false;
            }
        }
        most_eq = most_eq.max(eq);
        at = end + 1;
    }
    (most_eq, most_ns, prefixed)
}

//
pub(crate) fn precheck(text: &[u8]) -> Result<(), Error> {
    let limit = |message: String| Err(Error::new(ErrorKind::Limit, message));
    let count = |byte: u8| text.iter().filter(|&&b| b == byte).count();
    if count(b'<') > XMP_NODES as usize {
        return limit(format!("more than {XMP_NODES} '<' characters"));
    }
    if count(b'=') > XMP_EQ {
        return limit(format!("more than {XMP_EQ} '=' characters"));
    }
    if text.windows(5).filter(|window| window == b"xmlns").count() > XMP_XMLNS {
        return limit(format!("more than {XMP_XMLNS} xmlns substrings"));
    }
    let (eq, ns, prefixed) = scan(text);
    if eq > XMP_ATTRS {
        return limit(format!(
            "more than {XMP_ATTRS} '=' characters in a start tag"
        ));
    }
    if ns > XMP_NS_LEN {
        return limit(format!(
            "namespace declaration is longer than {XMP_NS_LEN} bytes"
        ));
    }
    // `p:xmlns` is not a declaration (Namespaces in XML 1.0 §3 [2]–[3]: only `xmlns` and
    // `xmlns:NCName`), but `roxmltree` 0.21.2 takes it for the default namespace and bypasses
    // `XMP_NS_LEN`.
    if prefixed {
        return limit("xmlns with a prefix".into());
    }
    Ok(())
}
