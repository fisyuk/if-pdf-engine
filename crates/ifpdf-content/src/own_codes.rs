//! The codes of a font for the characters of an own appearance text: a text string with a byte
//! order mark, and any text in the stand-in font, is characters; the font gives the code of each.
//!
use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_model::{Error, ErrorKind, ObjId, Object, Value};

use crate::agl;
use crate::cmap::{Inverse, Link, tounicode_chain};
use crate::font::{CMapKind, Font, FontKind};
use crate::memo::{ENTRY, Memo, Place};
use crate::ops::unless_broken;
use crate::own_faces::{self, Face};
use crate::read::resolve;

/// The `pdf.by_standard` note of a text shown by its characters where gs 10.08 shows the bytes or
/// pairs of the string (measure `s316_shapes`, `tx_*`).
pub(crate) const OWN_MARKED: &str = "annotation without /AP: the text begins with a byte order mark \
     (ISO 32000-2 7.9.2.2.1), shown as its characters, not as its bytes";

/// The `pdf.by_standard` note of a text without a mark in the stand-in font, a byte of which is
/// another character in PDFDocEncoding than in WinAnsiEncoding, which gs shows (measure
/// `s316_shapes`, `by_*`).
pub(crate) const OWN_PDFDOC: &str = "annotation without /AP: the text in a font of the engine is \
     read in PDFDocEncoding (ISO 32000-2 7.9.2.2), not in WinAnsiEncoding";

/// Whether PDFDocEncoding and WinAnsiEncoding differ at `byte` (ISO 32000-2 Annex D, D.3).
pub(crate) fn encodings_differ(byte: u8) -> bool {
    matches!(byte, 0x18..=0x1F | 0x7F..=0xA0 | 0xAD)
}

/// What the run keeps for the codes of its fonts: each map is made once.
#[derive(Default)]
pub(crate) struct Kept {
    /// By the `/ToUnicode` stream; `None`: it does not read.
    unicode: BTreeMap<ObjId, Option<Arc<Inverse>>>,
    /// By the font's place.
    simple: BTreeMap<Place, Arc<BTreeMap<u32, u8>>>,
    /// The height of "Hy" at size 1 of a Type 3 font by its place.
    pub(crate) heights: BTreeMap<Place, f64>,
}

/// The characters a font has codes for.
pub(crate) struct Codes<'f> {
    font: &'f Font,
    unicode: Option<Arc<Inverse>>,
    by: By,
}

/// The codes beside those of `/ToUnicode`.
enum By {
    /// A simple font: the lowest code of each character.
    Name(Arc<BTreeMap<u32, u8>>),
    /// A predefined CMap of UTF-16BE codes; `wide`: surrogate pairs too.
    Unit {
        wide: bool,
    },
    Nothing,
}

/// A text as the codes of a font.
#[derive(Debug, Default, Eq, PartialEq)]
pub(crate) struct Encoded {
    pub(crate) bytes: Vec<u8>,
    /// The length of each code in `bytes`; 0 is a line break.
    pub(crate) lengths: Vec<u8>,
    /// The font of each code: 0, or one more than the place in `faces`; empty where all are of the
    /// font of the text.
    pub(crate) by: Vec<u8>,
    /// The stand-in fonts of the text.
    pub(crate) faces: Vec<Face>,
    /// Whether a character, not a space alone, is of a stand-in font.
    pub(crate) other: bool,
    /// Whether a character of the text has no code and is left out with a record (D9).
    pub(crate) missing: bool,
}

impl Encoded {
    /// Add `code` of the stand-in font `face`, or of the font of the text.
    fn push(&mut self, code: &[u8], face: Option<Face>) {
        let by = face.map_or(0, |face| {
            let known = self.faces.iter().position(|other| *other == face);
            let at = known.unwrap_or_else(|| {
                self.faces.push(face);
                self.faces.len() - 1
            });
            // A text has at most the 33 blocks of one Liberation face and 8 other fonts.
            u8::try_from(at + 1).unwrap_or(u8::MAX)
        });
        self.by.push(by);
        self.lengths
            .push(u8::try_from(code.len()).unwrap_or(u8::MAX));
        self.bytes.extend(code);
    }
}

impl<'f> Codes<'f> {
    /// The codes of `font`, kept for the run by its place.
    pub(crate) fn of(
        memo: &mut Memo<'_>,
        kept: &mut Kept,
        font: &'f Font,
    ) -> Result<Codes<'f>, Error> {
        let unicode = inverse(memo, kept, font)?;
        let by = match &font.cmap {
            _ if font.single_byte() => By::Name(match kept.simple.get(&font.place) {
                Some(found) => Arc::clone(found),
                None => {
                    let made = Arc::new(simple(memo, font)?);
                    memo.retain(ENTRY * (1 + made.len()), None)?;
                    kept.simple.insert(font.place.clone(), Arc::clone(&made));
                    made
                }
            }),
            Some(CMapKind::Predefined(name)) => {
                let holds = |part: &[u8]| {
                    (name.as_bytes().windows(part.len())).any(|window| window == part)
                };
                match (holds(b"UTF16"), holds(b"UCS2")) {
                    (true, _) => By::Unit { wide: true },
                    (_, true) => By::Unit { wide: false },
                    _ => By::Nothing,
                }
            }
            _ => By::Nothing,
        };
        Ok(Codes { font, unicode, by })
    }

    /// The code of `c` (D8): the first of `/ToUnicode`, else that of the encoding or the CMap; a
    /// string the font does not read as one code is none.
    fn code(&self, c: char) -> Option<Vec<u8>> {
        // U+FFFD stands for what the string does not say.
        if c == char::REPLACEMENT_CHARACTER {
            return None;
        }
        let whole = |bytes: &Vec<u8>| {
            let read = self.font.next_code(bytes);
            !bytes.is_empty() && !read.partial && read.len == bytes.len()
        };
        let listed = self.unicode.as_ref().and_then(|map| {
            let (code, len) = map.find(c)?;
            let bytes = code.to_be_bytes();
            Some(bytes.get(bytes.len().checked_sub(len)?..)?.to_vec())
        });
        listed.filter(whole).or_else(|| match &self.by {
            By::Name(codes) => codes.get(&u32::from(c)).map(|code| vec![*code]),
            By::Unit { wide } => {
                let mut pair = [0; 2];
                let units = c.encode_utf16(&mut pair);
                let bytes: Vec<u8> = units.iter().flat_map(|unit| unit.to_be_bytes()).collect();
                // CID 0 is `.notdef`: the CMap has no such code.
                ((*wide || bytes.len() == 2)
                    && whole(&bytes)
                    && self.font.next_code(&bytes).code != 0)
                    .then_some(bytes)
            }
            By::Nothing => None,
        })
    }

    /// `text` in the codes of the font (D9): white space without a code is the space, a control or
    /// default-ignorable character without one is left out. Any other, and white space in a font
    /// without a space, is of a stand-in font, the Liberation face `stand` first; missing where no
    /// face has it, and without `stand`. CR and LF break the line each where the text has `lines`, as
    /// in a string of bytes; else they are one space.
    pub(crate) fn encode(&self, text: &str, lines: bool, stand: Option<&'static str>) -> Encoded {
        let mut out = Encoded::default();
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            let line_end = matches!(c, '\r' | '\n');
            if line_end && lines {
                out.push(&[], None);
                continue;
            }
            if c == '\r' {
                chars.next_if_eq(&'\n');
            }
            let own = if line_end { None } else { self.code(c) };
            match own.or_else(|| white(c).then(|| self.code(' ')).flatten()) {
                Some(code) => out.push(&code, None),
                None if !white(c) && pictureless(c) => {}
                None => {
                    let found = stand.and_then(|name| match white(c) {
                        true => Some(own_faces::space(name)),
                        false => own_faces::face(c, name),
                    });
                    match found {
                        Some((face, code)) => {
                            out.other |= !white(c);
                            out.push(&code, Some(face));
                        }
                        None => out.missing = true,
                    }
                }
            }
        }
        if out.faces.is_empty() {
            out.by = Vec::new();
        }
        out
    }
}

/// White space (D9): TAB, CR, LF and the Unicode category Zs.
fn white(c: char) -> bool {
    matches!(
        c,
        '\t' | '\r' | '\n' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}'
    )
}

/// A control character, or one of Unicode's default-ignorable ones (D9): no picture of its own.
fn pictureless(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{AD}' | '\u{34F}' | '\u{61C}' | '\u{180B}'..='\u{180F}' | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FE00}'..='\u{FE0F}'
            | '\u{FEFF}' | '\u{E0000}'..='\u{E0FFF}')
}

/// The value of `key` in `value`, a reference resolved; a broken one is absent.
pub(crate) fn get(memo: &mut Memo<'_>, value: &Value, key: &[u8]) -> Result<Option<Value>, Error> {
    match value.key(key) {
        Some(child) => unless_broken(resolve(memo, child)),
        None => Ok(None),
    }
}

/// Bytes of a base CMap per element of work: about those of one `bfchar` line.
const BASE_LINE: usize = 16;

/// The `/ToUnicode` of `font` inverted, once per stream and run (D13): the work and the memory are
/// spent while the map grows. The bases of its `/UseCMap` count, their warnings are the text
/// path's; a base that many maps share is parsed for each, which is work too, and one that does
/// not decode is decoded once ([`Memo::decode`] keeps the failure).
fn inverse(
    memo: &mut Memo<'_>,
    kept: &mut Kept,
    font: &Font,
) -> Result<Option<Arc<Inverse>>, Error> {
    let Some(stream) = get(memo, &font.value, b"ToUnicode")?.filter(|v| v.stream().is_some())
    else {
        return Ok(None);
    };
    let id = stream.id().unwrap_or_else(|| stream.holder());
    if let Some(found) = kept.unicode.get(&id) {
        return Ok(found.clone());
    }
    let mut own = true;
    let map = tounicode_chain(&stream, |link| -> Result<Link<Arc<[u8]>>, Error> {
        let first = std::mem::replace(&mut own, false);
        let body = match memo.decode(link) {
            Ok(data) if first => Ok(data),
            Ok(data) => {
                memo.charge(1 + data.len() / BASE_LINE, Some(id))?;
                Ok(data)
            }
            Err(e) if e.kind == ErrorKind::Limit => return Err(e),
            Err(e) if first && e.kind != ErrorKind::Malformed => return Err(e),
            Err(e) => Err(e),
        };
        let base = match get(memo, link, b"UseCMap") {
            Err(e) if e.kind == ErrorKind::Limit => return Err(e),
            base => base,
        };
        Ok(Link { body, base })
    })?;
    let made = match map {
        Some(map) => Some(Arc::new(map.inverted(&mut |items, bytes| {
            memo.charge(items, Some(id))?;
            memo.retain(bytes, Some(id))
        })?)),
        None => None,
    };
    memo.retain(ENTRY, Some(id))?;
    kept.unicode.insert(id, made.clone());
    Ok(made)
}

/// The lowest code of each character of a simple font (D8.2), by the glyph names of `/Differences`
/// and of the base encoding the file names; without one that is StandardEncoding for a font neither
/// embedded nor symbolic (ISO 32000-2 Table 112), else the program's own, which is not read here.
fn simple(memo: &mut Memo<'_>, font: &Font) -> Result<BTreeMap<u32, u8>, Error> {
    memo.charge(256, None)?;
    let name = |value: Option<Value>| match value.as_ref().and_then(Value::object) {
        Some(Object::Name(name)) => crate::font::encoding_names(name.as_bytes()),
        _ => None,
    };
    let encoding = get(memo, &font.value, b"Encoding")?;
    let mut names = name(encoding.clone());
    let mut differences = Arc::default();
    if let Some(dict) = encoding.filter(|found| found.dict().is_some()) {
        names = name(get(memo, &dict, b"BaseEncoding")?);
        if let Ok(found) = crate::font::differences(memo, &dict)? {
            differences = found;
        }
    }
    if names.is_none()
        && !font.embedded
        && font.kind != FontKind::Type3
        && !symbolic(memo, &font.value)?
    {
        names = crate::font::encoding_names(b"StandardEncoding");
    }
    let mut codes = BTreeMap::new();
    for code in 0..=u8::MAX {
        let base = names
            .as_ref()
            .and_then(|names| names.get(usize::from(code)).copied().flatten());
        let Some(value) = (match differences.get(&u32::from(code)) {
            Some(name) => agl::unicode(name.as_bytes()),
            None => base.and_then(|name| agl::unicode(name.as_bytes())),
        }) else {
            continue;
        };
        codes.entry(value).or_insert(code);
        // The list has the letters by the values of the signs of the same picture.
        let letter = match value {
            0x2126 => 0x03A9,
            0x2206 => 0x0394,
            0x00B5 => 0x03BC,
            _ => continue,
        };
        codes.entry(letter).or_insert(code);
    }
    Ok(codes)
}

/// Whether a simple font is symbolic (ISO 32000-2 Table 121, bit 3 of `/Flags`; without a
/// descriptor, the two symbolic fonts of 9.6.2.2).
fn symbolic(memo: &mut Memo<'_>, font: &Value) -> Result<bool, Error> {
    let Some(descriptor) = get(memo, font, b"FontDescriptor")?.filter(|v| v.dict().is_some())
    else {
        let base = get(memo, font, b"BaseFont")?;
        return Ok(matches!(
            base.as_ref()
                .and_then(Value::object)
                .and_then(Object::as_name),
            Some(b"Symbol" | b"ZapfDingbats")
        ));
    };
    let flags = get(memo, &descriptor, b"Flags")?;
    Ok(matches!(flags.as_ref().and_then(Value::object), Some(Object::Int(flags)) if flags & 4 != 0))
}

#[cfg(test)]
mod tests {
    use ifpdf_model::{Bytes, Document, Name};

    use super::*;
    use crate::memo::IccRead;

    /// The text `text` in the codes of the font of the dictionary `font`; objects 4, 5 are a
    /// `/ToUnicode` that gives code 43 to A and code 44 to U+0416, over the base 7, which gives
    /// code 45 to U+0417, and a stream.
    fn encoded(font: &str, text: &str, lines: bool) -> Encoded {
        let map = "1 beginbfrange <43> <43> <0041> endbfrange 1 beginbfchar <44> <0416> endbfchar";
        let stream = |dict: &str, data: &str| {
            let len = data.len();
            format!("<< /Length {len} {dict} >> stream\n{data}\nendstream")
        };
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".into(),
            "<< /Type /Pages /Kids [6 0 R] /Count 1 >>".into(),
            format!("<< /Type /Font {font} >>"),
            stream("/UseCMap 7 0 R", map),
            stream("", "%!"),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>".into(),
            stream("", "1 beginbfchar <45> <0417> endbfchar"),
        ];
        let mut pdf = "%PDF-1.7\n".to_string();
        let mut xref = String::new();
        for (index, object) in objects.iter().enumerate() {
            xref.push_str(&format!("{:010} 00000 n \n", pdf.len()));
            pdf.push_str(&format!("{} 0 obj\n{object}\nendobj\n", index + 1));
        }
        let start = pdf.len();
        pdf.push_str(&format!(
            "xref\n0 8\n0000000000 65535 f \n{xref}trailer\n<< /Size 8 /Root 1 0 R >>\n\
             startxref\n{start}\n%%EOF\n"
        ));
        let limits = ifpdf_model::Limits::default();
        let doc = Document::open(Bytes::from(pdf.into_bytes()), &limits).unwrap();
        let mut memo = Memo::new(&doc, crate::Limits::default(), IccRead::Off, Arc::default());
        let value = doc.value(ObjId::new(3, 0)).unwrap().unwrap();
        let place = Place::Entry(ObjId::new(3, 0), Name::new("F"));
        let font = crate::font::load(&mut memo, value, place, false).unwrap();
        let font = font.unwrap_or_else(|refusal| panic!("{refusal}"));
        let codes = Codes::of(&mut memo, &mut Kept::default(), &font).unwrap();
        codes.encode(text, lines, None)
    }

    /// The code of a character by `/ToUnicode` first, then by the glyph names of a simple font or
    /// the UTF-16 codes of a predefined CMap; white space as the space, no picture as nothing, any
    /// other character without a code missing. Catches the order of D8, a wrong letter in silence,
    /// a record for a space, a code 0 for a missing character.
    #[test]
    fn a_character_is_the_first_code_of_the_font() {
        const HELV: &str = "/Subtype /Type1 /BaseFont /Helvetica";
        const WIN: &str = "/Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding";
        const EMBEDDED: &str = "/Subtype /Type1 /BaseFont /F /FontDescriptor \
                                << /Type /FontDescriptor /Flags 32 /FontFile 5 0 R >>";
        let differences =
            |names: &str| format!("{HELV} /Encoding << /Differences [ 1 {names} ] >>");
        let cid = |cmap: &str| {
            format!(
                "/Subtype /Type0 /BaseFont /F /Encoding /{cmap} /DescendantFonts [ << /Type /Font \
                 /Subtype /CIDFontType0 /BaseFont /F /CIDSystemInfo << /Registry (Adobe) \
                 /Ordering (Japan1) /Supplement 4 >> >> ]"
            )
        };
        let rows: &[(String, &str, &[u8], bool)] = &[
            (
                format!("{WIN} /ToUnicode 4 0 R"),
                "AB\u{416}\u{417}",
                b"\x43B\x44\x45",
                false,
            ),
            (
                differences("/uni0416 /afii10017"),
                "\u{416}\u{410}A",
                b"\x01\x02A",
                false,
            ),
            (
                differences("/Omega /mu /Delta"),
                "\u{3A9}\u{2126}\u{3BC}\u{394}",
                b"\x01\x01\x02\x03",
                false,
            ),
            (WIN.into(), "\u{E9}\u{20AC}'", b"\xE9\x80'", false),
            (HELV.into(), "\u{2019}`\u{2018}", b"'\xC1`", false),
            (WIN.into(), "a\u{A0}b\tc\u{3000}d", b"a b c d", false),
            (WIN.into(), "a\u{200B}b\u{AD}c\u{1}\u{FEFF}", b"abc", false),
            (WIN.into(), "a\r\nb\rc\nd", b"a b c d", false),
            (WIN.into(), "a\u{416}b", b"ab", true),
            (WIN.into(), "a\u{FFFD}", b"a", true),
            (EMBEDDED.into(), "A ", b"", true),
            (format!("{EMBEDDED} /ToUnicode 4 0 R"), "A", b"\x43", false),
            (HELV.replace("Helvetica", "Symbol"), "A", b"", true),
            (cid("UniJIS-UTF16-H"), "A\u{3042}", b"\x00A\x30\x42", false),
            (cid("UniJIS-UCS2-H"), "A\u{1F600}", b"\x00A", true),
            (cid("Identity-H"), "A", b"", true),
        ];
        for (font, text, bytes, missing) in rows {
            let made = encoded(font, text, false);
            assert_eq!(
                (made.bytes.as_slice(), made.missing),
                (*bytes, *missing),
                "{font}: {text:?}"
            );
        }
        let made = encoded(WIN, "a\r\nb\u{AD}", true);
        assert_eq!(
            (made.bytes.as_slice(), made.lengths),
            (b"ab".as_slice(), vec![1, 0, 0, 1])
        );
    }
}
