//! The codes of a font for the characters of an own appearance text: a text string with a byte
//! order mark, and any text in the stand-in font, is characters; the font gives the code of each. A
//! string without a mark is characters of PDFDocEncoding (ISO 32000-2 7.9.2.2), but a byte stays a
//! code where the font says that it is that very character, or says nothing of it.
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

/// The `pdf.by_standard` note of a text without a mark in a font of the file, a byte of which is not
/// the code of its character there: gs shows the byte (measure `s460`, `um_*`).
pub const OWN_UNMARKED: &str = "annotation without /AP: text without a byte order mark is read in \
     PDFDocEncoding (ISO 32000-2 7.9.2.2), not as codes of the font";

/// The `pdf.content` note of a byte of such a text that is no character.
pub(crate) const OWN_UNDEFINED: &str = "annotation without /AP: a byte of the text that \
     PDFDocEncoding does not define (ISO 32000-2 Annex D, D.3) is read as a code of the font";

/// Whether PDFDocEncoding and WinAnsiEncoding differ at `byte` (ISO 32000-2 Annex D, D.3).
pub(crate) fn encodings_differ(byte: u8) -> bool {
    matches!(byte, 0x18..=0x1F | 0x7F..=0xA0 | 0xAD)
}

/// What the run keeps for the codes of its fonts: each map is made once.
#[derive(Default)]
pub(crate) struct Kept {
    /// By the `/ToUnicode` stream; `None`: it does not read.
    unicode: BTreeMap<ObjId, Option<Arc<Unicode>>>,
    /// By the font's place.
    simple: BTreeMap<Place, Arc<Simple>>,
    /// The height of "Hy" at size 1 of a Type 3 font by its place.
    pub(crate) heights: BTreeMap<Place, f64>,
}

/// What a font says of a one-byte code.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Told {
    #[default]
    Nothing,
    Char(char),
    /// Several characters.
    Text,
}

/// A `/ToUnicode` both ways.
struct Unicode {
    codes: Inverse,
    /// What it says of each one-byte code.
    told: Vec<Told>,
}

/// The encoding of a simple font both ways.
struct Simple {
    /// The lowest code of each character.
    codes: BTreeMap<u32, u8>,
    /// What the glyph name of each code says.
    told: Vec<Told>,
}

/// The characters a font has codes for.
pub(crate) struct Codes<'f> {
    font: &'f Font,
    unicode: Option<Arc<Unicode>>,
    by: By,
}

/// The codes beside those of `/ToUnicode`.
enum By {
    /// A simple font.
    Name(Arc<Simple>),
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
    /// Of a string of bytes: whether one of them is not shown as its own code.
    pub(crate) changed: bool,
    /// Of a string of bytes: whether one that is no character is read as a code ([`OWN_UNDEFINED`]).
    pub(crate) undefined: bool,
}

impl Encoded {
    /// A character that no font has: in a `comb` its cell is kept, empty.
    fn lack(&mut self, comb: bool) {
        self.missing = true;
        if comb {
            self.push(&[], None);
        }
    }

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
                    memo.retain(ENTRY * (1 + made.codes.len()), None)?;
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

    /// Whether the font reads `bytes` as one code.
    fn whole(&self, bytes: &[u8]) -> bool {
        let read = self.font.next_code(bytes);
        !bytes.is_empty() && !read.partial && read.len == bytes.len()
    }

    /// Whether the byte `byte` of a string without a mark, the character `c`, stays a code: the font
    /// maps it to that very character or to one of the same picture ([`alike`]), says nothing of it, or
    /// `c` is none (`Some(true)`). `None`: it goes by its character, as TAB, CR and LF do.
    fn stays(&self, byte: u8, c: char) -> Option<bool> {
        if matches!(c, '\t' | '\r' | '\n') || !self.whole(&[byte]) {
            return None;
        }
        let at = usize::from(byte);
        let listed = (self.unicode.as_ref()).and_then(|map| map.told.get(at).copied());
        let told = match (listed.unwrap_or_default(), &self.by) {
            (Told::Nothing, By::Name(simple)) => simple.told.get(at).copied().unwrap_or_default(),
            (told, _) => told,
        };
        match told {
            Told::Nothing => Some(false),
            Told::Char(known) if alike(known, c) => Some(false),
            _ => (c == char::REPLACEMENT_CHARACTER).then_some(true),
        }
    }

    /// Whether each byte of the unmarked string `bytes` stays a code ([`Codes::stays`]), so that the
    /// text is as the file has it. CR and LF break the line where the text has `lines`.
    pub(crate) fn unchanged(&self, bytes: &[u8], lines: bool) -> bool {
        (ifpdf_model::text(bytes).chars().zip(bytes)).all(|(c, byte)| {
            (lines && matches!(c, '\r' | '\n')) || self.stays(*byte, c) == Some(false)
        })
    }

    /// The code of `c` (D8): the first of `/ToUnicode`, else that of the encoding or the CMap; a
    /// string the font does not read as one code is none.
    fn code(&self, c: char) -> Option<Vec<u8>> {
        // U+FFFD stands for what the string does not say.
        if c == char::REPLACEMENT_CHARACTER {
            return None;
        }
        let listed = self.unicode.as_ref().and_then(|map| {
            let (code, len) = map.codes.find(c)?;
            let bytes = code.to_be_bytes();
            Some(bytes.get(bytes.len().checked_sub(len)?..)?.to_vec())
        });
        let listed = listed.filter(|bytes| self.whole(bytes));
        listed.or_else(|| match &self.by {
            By::Name(simple) => (simple.codes.get(&u32::from(c))).map(|code| vec![*code]),
            By::Unit { wide } => {
                let mut pair = [0; 2];
                let units = c.encode_utf16(&mut pair);
                let bytes: Vec<u8> = units.iter().flat_map(|unit| unit.to_be_bytes()).collect();
                // CID 0 is `.notdef`: the CMap has no such code.
                ((*wide || bytes.len() == 2)
                    && self.whole(&bytes)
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
    pub(crate) fn encode(
        &self,
        text: &str,
        layout: (bool, bool),
        stand: Option<&'static str>,
    ) -> Encoded {
        self.encode_chars(text.chars().map(|c| (c, None)), layout, stand)
    }

    /// The unmarked string `bytes` in the codes of the font: a byte that [`Codes::stays`] is its own
    /// code, any other goes by its character, as in [`Codes::encode`]. A byte that is neither a
    /// character nor a whole code is left out with a record.
    pub(crate) fn encode_bytes(
        &self,
        bytes: &[u8],
        layout: (bool, bool),
        stand: Option<&'static str>,
    ) -> Encoded {
        let text = ifpdf_model::text(bytes);
        let chars = text.chars().zip(bytes.iter().copied().map(Some));
        self.encode_chars(chars, layout, stand)
    }

    /// The characters `text`, each with its byte in a string without a mark.
    fn encode_chars(
        &self,
        text: impl Iterator<Item = (char, Option<u8>)>,
        (lines, comb): (bool, bool),
        stand: Option<&'static str>,
    ) -> Encoded {
        let mut out = Encoded::default();
        let mut chars = text.peekable();
        while let Some((c, byte)) = chars.next() {
            let line_end = matches!(c, '\r' | '\n');
            if line_end && lines {
                out.push(&[], None);
                continue;
            }
            if c == '\r' && chars.next_if(|(next, _)| *next == '\n').is_some() {
                out.changed |= byte.is_some();
            }
            if let Some(byte) = byte {
                let stays = self.stays(byte, c);
                out.undefined |= stays == Some(true);
                if stays.is_some() {
                    out.push(&[byte], None);
                    continue;
                }
                if c == char::REPLACEMENT_CHARACTER {
                    out.changed = true;
                    out.lack(comb);
                    continue;
                }
            }
            let own = if line_end { None } else { self.code(c) };
            let code = own.or_else(|| white(c).then(|| self.code(' ')).flatten());
            out.changed |= byte.is_some_and(|byte| code.as_deref() != Some(&[byte]));
            match code {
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
                        None => out.lack(comb),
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

/// Whether `a` and `b` have one picture, so that a code of the one shows the other: the same
/// character, two white spaces or two hyphens. WinAnsiEncoding has the space at 20 and A0 and the
/// hyphen at 2D and AD (ISO 32000-2 Annex D, D.2), and a `/ToUnicode` may give either character.
fn alike(a: char, b: char) -> bool {
    let hyphen = |c| matches!(c, '-' | '\u{AD}' | '\u{2010}' | '\u{2011}');
    a == b || (white(a) && white(b)) || (hyphen(a) && hyphen(b))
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

/// The `/ToUnicode` of `font` both ways, once per stream and run (D13): the work and the memory are
/// spent while the map grows. The bases of its `/UseCMap` count, their warnings are the text
/// path's; a base that many maps share is parsed for each, which is work too, and one that does not
/// decode is decoded once ([`Memo::decode`] keeps the failure).
fn inverse(
    memo: &mut Memo<'_>,
    kept: &mut Kept,
    font: &Font,
) -> Result<Option<Arc<Unicode>>, Error> {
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
        Some(map) => {
            let codes = map.inverted(&mut |items, bytes| {
                memo.charge(items, Some(id))?;
                memo.retain(bytes, Some(id))
            })?;
            memo.retain(256 * size_of::<Told>(), Some(id))?;
            let mut text = Vec::new();
            let told = (0..=u8::MAX).map(|code| {
                text.clear();
                // A destination that is no character says nothing.
                match (map.text(1, u64::from(code), &mut text), text.as_slice()) {
                    (None | Some(true), _) | (_, []) => Told::Nothing,
                    (_, [c]) => Told::Char(*c),
                    _ => Told::Text,
                }
            });
            let told = told.collect();
            Some(Arc::new(Unicode { codes, told }))
        }
        None => None,
    };
    memo.retain(ENTRY, Some(id))?;
    kept.unicode.insert(id, made.clone());
    Ok(made)
}

/// The encoding of a simple font: the lowest code of each character (D8.2) and the character of each
/// code, by the glyph names of `/Differences` and of the base encoding. That is the one the file
/// names; for a font neither embedded nor symbolic without a known one it is that the page shows the
/// font by: WinAnsiEncoding of a `/TrueType` font without `/Encoding` and of any whose `/Encoding`
/// is a name the standard does not have, else StandardEncoding (ISO 32000-2 Table 112); for any
/// other font the program's own, which is not read here. The glyph names of a Type 3 font are keys
/// of its `/CharProcs` and say no character of a code.
fn simple(memo: &mut Memo<'_>, font: &Font) -> Result<Simple, Error> {
    memo.charge(256, None)?;
    let stand_in = !font.embedded && font.kind != FontKind::Type3 && !symbolic(memo, &font.value)?;
    let encoding = get(memo, &font.value, b"Encoding")?;
    let mut named = encoding.clone();
    let mut differences = Arc::default();
    let dict = encoding.filter(|found| found.dict().is_some());
    if let Some(dict) = &dict {
        named = get(memo, dict, b"BaseEncoding")?;
        if let Ok(found) = crate::font::differences(memo, dict)? {
            differences = found;
        }
    }
    let named = match named.as_ref().and_then(Value::object) {
        Some(Object::Name(name)) => Some(name.as_bytes()),
        _ => None,
    };
    // The name is of no encoding of the standard; the page shows a font by its program there.
    let unknown = named == Some(b"SymbolEncoding");
    let mut names = named
        .filter(|_| !(stand_in && unknown))
        .and_then(crate::font::encoding_names);
    if names.is_none() && stand_in {
        let windows = dict.is_none() && (named.is_some() || font.kind == FontKind::TrueType);
        names = crate::font::encoding_names(match windows {
            true => b"WinAnsiEncoding",
            false => b"StandardEncoding",
        });
    }
    let mut codes = BTreeMap::new();
    let mut told = vec![Told::Nothing; 256];
    for code in 0..=u8::MAX {
        let listed = differences.get(&u32::from(code));
        let base = names
            .as_ref()
            .and_then(|names| names.get(usize::from(code)).copied().flatten());
        let Some(value) = (match listed {
            Some(name) => agl::unicode(name.as_bytes()),
            None => base.and_then(|name| agl::unicode(name.as_bytes())),
        }) else {
            continue;
        };
        if font.kind != FontKind::Type3
            && (listed.is_some() || stand_in || !unknown)
            && let Some(slot) = told.get_mut(usize::from(code))
        {
            *slot = char::from_u32(value).map_or(Told::Nothing, Told::Char);
        }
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
    Ok(Simple { codes, told })
}

/// Whether a simple font is symbolic: one of the two symbolic fonts of ISO 32000-2 9.6.2.2, which the
/// page shows by the encoding of its program whatever its descriptor says, or bit 3 of `/Flags`
/// (Table 121).
fn symbolic(memo: &mut Memo<'_>, font: &Value) -> Result<bool, Error> {
    let base = get(memo, font, b"BaseFont")?;
    let base = (base.as_ref().and_then(Value::object)).and_then(Object::as_name);
    if matches!(base, Some(b"Symbol" | b"ZapfDingbats")) {
        return Ok(true);
    }
    let Some(descriptor) = get(memo, font, b"FontDescriptor")?.filter(|v| v.dict().is_some())
    else {
        return Ok(false);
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
        with_codes(font, |codes| codes.encode(text, (lines, false), None))
    }

    /// The answer of `ask` to the codes of the font of the dictionary `font`; object 8 is a
    /// `/ToUnicode` that gives the codes 01 and 41 to A, object 9 one that gives 20 to U+00A0 and 2D
    /// to U+00AD.
    fn with_codes<T>(font: &str, ask: impl FnOnce(&Codes<'_>) -> T) -> T {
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
            stream("", "2 beginbfchar <01> <0041> <41> <0041> endbfchar"),
            stream("", "2 beginbfchar <20> <00A0> <2D> <00AD> endbfchar"),
        ];
        let mut pdf = "%PDF-1.7\n".to_string();
        let mut xref = String::new();
        for (index, object) in objects.iter().enumerate() {
            xref.push_str(&format!("{:010} 00000 n \n", pdf.len()));
            pdf.push_str(&format!("{} 0 obj\n{object}\nendobj\n", index + 1));
        }
        let start = pdf.len();
        pdf.push_str(&format!(
            "xref\n0 10\n0000000000 65535 f \n{xref}trailer\n<< /Size 10 /Root 1 0 R >>\n\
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
        ask(&codes)
    }

    const HELV: &str = "/Subtype /Type1 /BaseFont /Helvetica";
    const WIN: &str = "/Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding";
    const EMBEDDED: &str = "/Subtype /Type1 /BaseFont /F /FontDescriptor \
                            << /Type /FontDescriptor /Flags 32 /FontFile 5 0 R >>";

    /// A Type 0 font without `/ToUnicode` of the CMap `cmap`.
    fn cid(cmap: &str) -> String {
        format!(
            "/Subtype /Type0 /BaseFont /F /Encoding /{cmap} /DescendantFonts [ << /Type /Font \
             /Subtype /CIDFontType0 /BaseFont /F /CIDSystemInfo << /Registry (Adobe) \
             /Ordering (Japan1) /Supplement 4 >> >> ]"
        )
    }

    /// The code of a character by `/ToUnicode` first, then by the glyph names of a simple font or
    /// the UTF-16 codes of a predefined CMap; white space as the space, no picture as nothing, any
    /// other character without a code missing. Catches the order of D8, a wrong letter in silence,
    /// a record for a space, a code 0 for a missing character.
    #[test]
    fn a_character_is_the_first_code_of_the_font() {
        let differences =
            |names: &str| format!("{HELV} /Encoding << /Differences [ 1 {names} ] >>");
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

    /// The codes that show a string without a byte order mark. A byte stays where the font maps it to
    /// the character PDFDocEncoding gives or to one of its picture, another code of the same
    /// character or not, and where the font says nothing of it; else the code of the character, which
    /// may be that byte, or a stand-in face (the codes C1, C3 and A0 of A, C and the dagger there).
    /// Catches the fallback too wide (nothing changes) or too narrow (an embedded subset loses its
    /// face), known codes that are not those the page shows the font by, and a note on a byte that
    /// does not change or is not shown.
    #[test]
    fn an_unmarked_byte_is_a_character_unless_the_font_says_nothing() {
        #[derive(Clone, Copy, Debug, PartialEq)]
        enum Is {
            Same,
            Moved,
            Faced,
            Undefined,
            /// The byte goes by its character, whose code it is.
            Found,
            Left,
        }
        use Is::{Faced, Found, Left, Moved, Same, Undefined};
        let differences = |names: &str| format!("{HELV} /Encoding << /Differences [{names}] >>");
        let arial = "/Subtype /TrueType /BaseFont /Arial";
        let rows: &[(String, &[u8], &[u8], Is)] = &[
            (WIN.into(), b"\x92\x81", b"\x99\x86", Moved),
            (WIN.into(), b"Plain Latin", b"Plain Latin", Same),
            (WIN.into(), b"\xAD", b"\xAD", Undefined),
            (format!("{HELV} /ToUnicode 8 0 R"), b"A", b"A", Same),
            (EMBEDDED.into(), b"A\xE9", b"A\xE9", Same),
            (
                format!("{EMBEDDED} /ToUnicode 4 0 R"),
                b"AC",
                b"A\xC3",
                Faced,
            ),
            (
                format!("{EMBEDDED} /ToUnicode 9 0 R"),
                b"a-b c",
                b"a-b c",
                Same,
            ),
            (format!("{WIN} /ToUnicode 4 0 R"), b"D", b"D", Found),
            (differences("65 /g1"), b"A", b"A", Same),
            (differences("65 /B 1 /A"), b"A", b"\x01", Moved),
            (HELV.replace("Helvetica", "Symbol"), b"a", b"a", Same),
            (arial.into(), b"'`", b"'`", Same),
            (format!("{HELV} /Encoding /Nobody"), b"'`", b"'`", Same),
            (HELV.into(), b"'`", b"\xA9\xC1", Moved),
            (cid("Identity-H"), b"A", b"\xC1", Faced),
            (cid("Identity-H"), b"\x7F", b"", Left),
            (cid("90ms-RKSJ-H"), b"A", b"A", Same),
            (cid("90ms-RKSJ-H"), b"\x81", b"\xA0", Faced),
        ];
        for (font, text, bytes, is) in rows {
            let (made, unchanged) = with_codes(font, |codes| {
                let made = codes.encode_bytes(text, (false, false), Some("Helvetica"));
                (made, codes.unchanged(text, false))
            });
            let found = match (made.changed, made.undefined) {
                (false, false) if unchanged => Same,
                (false, false) => Found,
                (_, true) => Undefined,
                _ if made.missing => Left,
                _ if made.faces.is_empty() => Moved,
                _ => Faced,
            };
            assert_eq!(
                (made.bytes.as_slice(), found, unchanged, made.missing),
                (*bytes, *is, *is == Same, *is == Left),
                "{font}: {text:02X?}"
            );
        }
    }
}
