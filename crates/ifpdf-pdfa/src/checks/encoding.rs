//! The encoding of an XMP packet by the decompressed bytes, without parsing (T38): the recognition
//! and the rule 6.6.2.1-5 'packet in UTF-8' (P2b-2; called from `xmp::read`).
//!
//! The XMP serialization is Unicode, the reader takes the U+FEFF mark into account (ISO 16684-1,
//! 7.1). The mark `EF BB BF` — UTF-8; `00 00 FE FF`, `FF FE 00 00` — UTF-32; `FE FF`, `FF FE` —
//! UTF-16. Without a mark — by the first four bytes (XML 1.0 Third Edition, Annex F.1,
//! non-normative): `00 00 00 3C`, `3C 00 00 00` — UTF-32; `00 3C 00 3F`, `3C 00 3F 00` — UTF-16;
//! otherwise UTF-8, unless the XML declaration names another (XML 1.0, 4.3.3). The declaration
//! counts only from the start of the entity (byte 0 or right after the mark): a `<?xml` after
//! `<?xpacket` is not taken for one.

/// A Unicode encoding form.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Form {
    Utf8,
    Utf16Be,
    Utf16Le,
    Utf32Be,
    Utf32Le,
}

/// The recognition result: the form, whether there is a byte order mark, the encoding name from the
/// declaration.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Detected {
    pub form: Form,
    pub mark: bool,
    pub declared: Option<String>,
}

impl Detected {
    /// UTF-16 or UTF-32 without a byte order mark (by Annex F.1); for the invariant test with
    /// `ifpdf_xmp::shape`.
    #[cfg(test)]
    pub fn unmarked_wide(&self) -> bool {
        !self.mark && self.form != Form::Utf8
    }
}

/// Why the packet is not in UTF-8 (6.6.2.1-5, T38: XMP 2005, chapter 5, 'PDF'); `None` — it is
/// UTF-8. A violation: UTF-16, UTF-32, a 32-bit unit of orders 2143 and 3412 (`00 00 3C 00`, `00 3C
/// 00 00`; XML 1.0, Annex F.1 — `shape` reads them as UTF-8 and rejects them as `Malformed`) or a
/// declared encoding other than UTF-8 (the name is case-insensitive, XML 1.0, 4.3.3).
pub(crate) fn not_utf8(bytes: &[u8]) -> Option<String> {
    if bytes.starts_with(&[0x00, 0x00, 0x3C, 0x00]) || bytes.starts_with(&[0x00, 0x3C, 0x00, 0x00])
    {
        return Some("32-bit unit of order 2143 or 3412".to_owned());
    }
    let detected = detect(bytes);
    let mark = if detected.mark {
        "with a mark"
    } else {
        "without a mark"
    };
    match detected.form {
        Form::Utf8 => match detected.declared {
            Some(name) if !name.eq_ignore_ascii_case("UTF-8") => {
                Some(format!("declared encoding {name}"))
            }
            _ => None,
        },
        Form::Utf16Be | Form::Utf16Le => Some(format!("UTF-16 {mark}")),
        Form::Utf32Be | Form::Utf32Le => Some(format!("UTF-32 {mark}")),
    }
}

/// At most this many characters of the XML declaration (the declaration is shorter; nothing further
/// is read).
const DECLARATION: usize = 512;

/// The encoding of a packet by bytes `bytes` (the whole stream decompressed).
pub(crate) fn detect(bytes: &[u8]) -> Detected {
    const TABLE: [(&[u8], Form, bool); 9] = [
        (&[0xEF, 0xBB, 0xBF], Form::Utf8, true),
        (&[0x00, 0x00, 0xFE, 0xFF], Form::Utf32Be, true),
        (&[0xFF, 0xFE, 0x00, 0x00], Form::Utf32Le, true),
        (&[0xFE, 0xFF], Form::Utf16Be, true),
        (&[0xFF, 0xFE], Form::Utf16Le, true),
        (&[0x00, 0x00, 0x00, 0x3C], Form::Utf32Be, false),
        (&[0x3C, 0x00, 0x00, 0x00], Form::Utf32Le, false),
        (&[0x00, 0x3C, 0x00, 0x3F], Form::Utf16Be, false),
        (&[0x3C, 0x00, 0x3F, 0x00], Form::Utf16Le, false),
    ];
    let (form, mark, skip) = TABLE
        .iter()
        .find(|(start, ..)| bytes.starts_with(start))
        .map_or((Form::Utf8, false, 0), |(start, form, mark)| {
            (*form, *mark, if *mark { start.len() } else { 0 })
        });
    let declared = declaration(bytes.get(skip..).unwrap_or_default(), form);
    Detected {
        form,
        mark,
        declared,
    }
}

/// The ASCII start of an entity in form `form`: the characters up to the first non-ASCII one.
fn ascii_start(bytes: &[u8], form: Form) -> String {
    let width = match form {
        Form::Utf8 => 1,
        Form::Utf16Be | Form::Utf16Le => 2,
        Form::Utf32Be | Form::Utf32Le => 4,
    };
    let mut out = String::new();
    for unit in bytes.chunks_exact(width).take(DECLARATION) {
        let code = match form {
            Form::Utf8 | Form::Utf16Be | Form::Utf32Be => unit
                .iter()
                .fold(0u32, |code, byte| (code << 8) | u32::from(*byte)),
            Form::Utf16Le | Form::Utf32Le => unit
                .iter()
                .rev()
                .fold(0u32, |code, byte| (code << 8) | u32::from(*byte)),
        };
        match char::from_u32(code) {
            Some(symbol) if symbol.is_ascii() => out.push(symbol),
            _ => break,
        }
    }
    out
}

/// The encoding name from the declaration `<?xml … encoding="…"?>` at the start of an entity.
fn declaration(bytes: &[u8], form: Form) -> Option<String> {
    let text = ascii_start(bytes, form);
    let body = text.strip_prefix("<?xml")?;
    if !body.starts_with(|symbol: char| symbol.is_ascii_whitespace()) {
        return None;
    }
    let body = body.get(..body.find("?>")?)?;
    let mut from = 0;
    while let Some(at) = body.get(from..)?.find("encoding") {
        let start = from + at;
        from = start + "encoding".len();
        let before = body.get(..start)?.chars().next_back();
        if !before.is_some_and(|symbol| symbol.is_ascii_whitespace()) {
            continue;
        }
        let rest = body.get(from..)?.trim_start();
        let Some(rest) = rest.strip_prefix('=') else {
            continue;
        };
        let rest = rest.trim_start();
        let quote = rest.chars().next().filter(|q| *q == '"' || *q == '\'')?;
        let value = rest.get(1..)?;
        return Some(value.get(..value.find(quote)?)?.to_owned());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const PACKET: &str = "<?xpacket begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\
        <x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF \
        xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
        <rdf:Description rdf:about=\"\"/></rdf:RDF></x:xmpmeta><?xpacket end=\"w\"?>";

    fn wide(text: &str, form: Form, mark: bool) -> Vec<u8> {
        let mut out = Vec::new();
        let text = if mark {
            format!("\u{FEFF}{text}")
        } else {
            text.to_owned()
        };
        for symbol in text.chars() {
            match form {
                Form::Utf8 => out.extend_from_slice(symbol.to_string().as_bytes()),
                Form::Utf16Be | Form::Utf16Le => {
                    let mut units = [0u16; 2];
                    for unit in symbol.encode_utf16(&mut units) {
                        if form == Form::Utf16Be {
                            out.extend_from_slice(&unit.to_be_bytes());
                        } else {
                            out.extend_from_slice(&unit.to_le_bytes());
                        }
                    }
                }
                Form::Utf32Be => out.extend_from_slice(&u32::from(symbol).to_be_bytes()),
                Form::Utf32Le => out.extend_from_slice(&u32::from(symbol).to_le_bytes()),
            }
        }
        out
    }

    /// The marks and the four prefixes of Annex F.1: the form and the mark — as in the T38 table.
    #[test]
    fn marks_and_prefixes() {
        for form in [
            Form::Utf8,
            Form::Utf16Be,
            Form::Utf16Le,
            Form::Utf32Be,
            Form::Utf32Le,
        ] {
            for mark in [true, false] {
                let found = detect(&wide(PACKET, form, mark));
                assert_eq!((found.form, found.mark), (form, mark), "{form:?} {mark}");
                assert_eq!(found.declared, None);
            }
        }
    }

    /// A declaration — from the start of an entity (byte 0 or after the mark), in any form; after
    /// `<?xpacket` — not a declaration.
    #[test]
    fn declaration_only_at_start() {
        let declared =
            |text: &str, form: Form, mark: bool| detect(&wide(text, form, mark)).declared;
        let latin = format!("<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?>{PACKET}");
        assert_eq!(
            declared(&latin, Form::Utf8, false).as_deref(),
            Some("ISO-8859-1")
        );
        let single = format!("<?xml version='1.0' encoding='utf-8'?>{PACKET}");
        assert_eq!(
            declared(&single, Form::Utf8, true).as_deref(),
            Some("utf-8")
        );
        let utf16 = format!("<?xml version=\"1.0\" encoding=\"UTF-16\"?>{PACKET}");
        assert_eq!(
            declared(&utf16, Form::Utf16Le, true).as_deref(),
            Some("UTF-16")
        );
        let after = format!("{PACKET}<?xml version=\"1.0\" encoding=\"UTF-16\"?>");
        assert_eq!(declared(&after, Form::Utf8, false), None);
        let inner = PACKET.replacen("?>", "?><?xml version=\"1.0\" encoding=\"UTF-16\"?>", 1);
        assert_eq!(declared(&inner, Form::Utf8, false), None);
        assert_eq!(declared("<?xmlx encoding=\"a\"?>", Form::Utf8, false), None);
    }

    /// The invariant with `ifpdf_xmp::shape`: `Unsupported` by Annex F.1 ⇔ T38 sees UTF-16 or
    /// UTF-32 without a mark. The inputs — the four F.1 prefixes, `3C 3F 78 6D` and the byte order
    /// marks, without UTF-32 with a mark and a DTD (`shape` rejects them for another reason).
    ///
    #[test]
    fn agrees_with_shape_on_unmarked_wide() {
        let declared = format!("<?xml version=\"1.0\"?>{PACKET}");
        let inputs = [
            wide(PACKET, Form::Utf32Be, false),
            wide(PACKET, Form::Utf32Le, false),
            wide(PACKET, Form::Utf16Be, false),
            wide(PACKET, Form::Utf16Le, false),
            wide(&declared, Form::Utf8, false),
            wide(PACKET, Form::Utf8, true),
            wide(PACKET, Form::Utf16Be, true),
            wide(PACKET, Form::Utf16Le, true),
        ];
        assert!(inputs[4].starts_with(&[0x3C, 0x3F, 0x78, 0x6D]));
        let mut unsupported = 0;
        for bytes in &inputs {
            let refused = matches!(
                ifpdf_xmp::shape(bytes),
                Err(error) if error.kind == ifpdf_xmp::ErrorKind::Unsupported
            );
            assert_eq!(
                refused,
                detect(bytes).unmarked_wide(),
                "{:02X?}",
                bytes.get(..4)
            );
            unsupported += usize::from(refused);
        }
        assert_eq!(unsupported, 4);
    }
}
