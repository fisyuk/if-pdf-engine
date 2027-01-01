//! The Unicode of a glyph for text extraction (ISO 32000-2 §9.10.2, in this priority): U1 the
//! font's `/ToUnicode`; U2 the glyph name of a simple font by the Adobe Glyph List, or U3 the text
//! of the CID in a known collection for Type0; U4 the character code, truncated to 16 bits. A lone
//! surrogate (U1) or a surrogate code (U4) gives U+FFFD with a `pdf.content` warning once per font
//! and page (D3); the warnings of a `/ToUnicode` and of its bases come once per stream and page,
//! with the stream as their object (decision 14).
//!
use std::sync::Arc;

use ifpdf_content::{Font, FontKind, Glyph, agl, cmap::ToUnicode};
use ifpdf_model::{Object, Value, Warning};

use crate::encodings::{MAC_EXPERT, MAC_ROMAN, STANDARD, SYMBOL, WIN_ANSI};
use crate::info::{self, EncodingSpec};
use crate::select::{self, Selector, Slot};
use crate::{Fonts, Refusal, cidtable, key_of};

/// Which step of the chain gave the Unicode of a glyph.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Source {
    /// U1: `/ToUnicode`.
    ToUnicode,
    /// U2: the glyph name.
    Name,
    /// U3: the text of the CID in its collection.
    Collection,
    /// U4: the character code.
    Code,
}

/// The FontBBox of the program a font is drawn with: the box in program units and the
/// matrix to text space (the FontMatrix; TrueType 1/upem).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FontBox {
    pub bbox: [f64; 4],
    pub matrix: [f64; 6],
}

/// The text state of a font on the page.
pub(crate) struct TextFont {
    /// Holds the `Arc` so that the address key does not go to another font.
    _font: Arc<Font>,
    tounicode: Option<Arc<ToUnicode>>,
    /// The D3 warning was given.
    replaced: bool,
    /// [`Fonts::embeds_program`], once asked.
    embeds: Option<bool>,
    /// The `/Encoding` of a Type 3 font, once asked, a refusal too.
    encoding: Option<Result<EncodingSpec, Refusal>>,
}

const D3: &str = "Unicode of a glyph: a lone surrogate (a ToUnicode destination or a character \
    code without another source) is written as U+FFFD; a surrogate is not a Unicode scalar value \
    and no encoding form allows it alone (Unicode §3.9, RFC 3629 §3)";

impl Fonts<'_, '_> {
    /// The Unicode scalars of `glyph` of `font`, appended to `out`, and the step that gave them.
    pub fn unicode(
        &mut self,
        font: &Arc<Font>,
        glyph: &Glyph,
        out: &mut Vec<char>,
    ) -> Result<Source, Refusal> {
        let at = (glyph.code, glyph.raw, glyph.len);
        if let Some(source) = self.chain(font, at, false, out)? {
            return Ok(source);
        }
        match char::from_u32((glyph.raw & 0xFFFF) as u32) {
            Some(c) => out.push(c),
            None => {
                out.push(char::REPLACEMENT_CHARACTER);
                self.replaced(font);
            }
        }
        Ok(Source::Code)
    }

    /// The Unicode the file states for a code of `font`, appended to `out`, and the step that gave
    /// it; `None`: the file states none (ISO 32000-2 §9.10.2). `code` is the byte of a simple font
    /// or the CID, `raw` and `len` the code as the string holds it. The steps are those of
    /// [`Fonts::unicode`] without the last one, and the name of a simple font's code is the file's
    /// word about the character, not the name a glyph is picked by: `/Differences`, the encoding
    /// the file names, the built-in encoding of a program that was read, StandardEncoding where
    /// the standard prescribes it.
    pub fn unicode_stated(
        &mut self,
        font: &Arc<Font>,
        code: u32,
        (raw, len): (u64, u8),
        out: &mut Vec<char>,
    ) -> Result<Option<Source>, Refusal> {
        self.chain(font, (code, raw, len), true, out)
    }

    /// The first code of `font` that `/ToUnicode` maps to the one scalar `c`, as its value and
    /// length.
    pub fn code_of(&mut self, font: &Arc<Font>, c: char) -> Result<Option<(u64, usize)>, Refusal> {
        Ok(self.text_font(font)?.and_then(|map| map.find(c)))
    }

    /// The file embeds a program for `font`: its descriptor (Type 0: the descendant's) holds a
    /// stream under `/FontFile`, `/FontFile2` or `/FontFile3`, whether it can be read or not.
    /// Always for Type 3, whose program is the font itself.
    pub fn embeds_program(&mut self, font: &Arc<Font>) -> bool {
        if font.kind == FontKind::Type3 {
            return true;
        }
        let key = key_of(font);
        if let Some(known) = self.text.get(&key).and_then(|t| t.embeds) {
            return known;
        }
        let found = self.descriptor_program(font);
        if let Some(t) = self.text.get_mut(&key) {
            t.embeds = Some(found);
        }
        found
    }

    fn descriptor_program(&self, font: &Font) -> bool {
        let get = |value: &Value, key: &[u8]| info::get(self.doc, value, key).ok().flatten();
        let holder = if font.kind == FontKind::Type0 {
            get(&font.value, b"DescendantFonts")
                .and_then(|array| array.item(0))
                .and_then(|item| info::resolve(self.doc, item).ok().flatten())
        } else {
            Some(font.value.clone())
        };
        let Some(descriptor) = holder.and_then(|h| get(&h, b"FontDescriptor")) else {
            return false;
        };
        let keys: [&[u8]; 3] = [b"FontFile", b"FontFile2", b"FontFile3"];
        // An object that cannot be read is there all the same.
        keys.iter()
            .any(|key| match info::get(self.doc, &descriptor, key) {
                Ok(found) => found.is_some_and(|value| value.stream().is_some()),
                Err(_) => true,
            })
    }

    /// The `/ToUnicode` of `font` for text, read once per font and page.
    fn text_font(&mut self, font: &Arc<Font>) -> Result<Option<Arc<ToUnicode>>, Refusal> {
        let key = key_of(font);
        if !self.text.contains_key(&key) {
            let tounicode = self.text_tounicode(font)?;
            self.text.insert(
                key,
                TextFont {
                    _font: font.clone(),
                    tounicode,
                    replaced: false,
                    embeds: None,
                    encoding: None,
                },
            );
        }
        Ok(self.text.get(&key).and_then(|t| t.tounicode.clone()))
    }

    /// The steps U1 to U3 for the code `(code, raw, len)`; `stated` chooses the names of a simple
    /// font: the file's word ([`Fonts::stated_name`]) or the one glyph selection uses.
    fn chain(
        &mut self,
        font: &Arc<Font>,
        (code, raw, len): (u32, u64, u8),
        stated: bool,
        out: &mut Vec<char>,
    ) -> Result<Option<Source>, Refusal> {
        if let Some(map) = self.text_font(font)?
            && let Some(replaced) = map.text(usize::from(len), raw, out)
        {
            if replaced {
                self.replaced(font);
            }
            return Ok(Some(Source::ToUnicode));
        }
        if font.kind == FontKind::Type0 {
            if let Some(text) = self.collection(font, code) {
                out.extend(text.chars());
                return Ok(Some(Source::Collection));
            }
            return Ok(None);
        }
        let name = if stated {
            self.stated_name(font, code)?
        } else {
            self.text_name(font, code)?
        };
        if let Some(values) = name.and_then(|name| agl::text(&name)) {
            out.extend(values);
            return Ok(Some(Source::Name));
        }
        Ok(None)
    }

    /// The warnings of the Unicode chain since the last call: those of each `/ToUnicode` and of its
    /// bases once per page, the D3 warning once per font and page.
    pub fn text_warnings(&mut self) -> Vec<Warning> {
        std::mem::take(&mut self.text_notes)
    }

    /// The FontBBox of the program the font is drawn with: the substitute's for a non-embedded
    /// font, `/FontBBox` with `/FontMatrix` for Type 3; `None` if there is none.
    pub fn font_box(&mut self, font: &Arc<Font>) -> Option<FontBox> {
        if let Some(t3) = &font.type3 {
            let bbox = info::get(self.doc, &font.value, b"FontBBox").ok()??;
            let nums: Vec<f64> = (0..4)
                .filter_map(|i| {
                    let item = info::resolve(self.doc, bbox.item(i)?).ok()??;
                    match item.object()? {
                        Object::Int(n) => Some(*n as f64),
                        Object::Real(r) => Some(r.value()),
                        _ => None,
                    }
                })
                .collect();
            let [a, b, c, d] = nums.as_slice() else {
                return None;
            };
            return Some(FontBox {
                bbox: [*a, *b, *c, *d],
                matrix: t3.matrix,
            });
        }
        let program = self.program(font).ok()?;
        let key = key_of(font);
        self.face(key).ok()?;
        let face = &self.faces.get(&key)?.face;
        let [x0, y0, x1, y1] = face.bbox();
        let matrix = match program.format {
            crate::Format::TrueType => {
                let s = 1.0 / f64::from(face.units_per_em().max(1));
                [s, 0.0, 0.0, s, 0.0, 0.0]
            }
            _ => program.matrix,
        };
        Some(FontBox {
            bbox: [x0 as f64, y0 as f64, x1 as f64, y1 as f64],
            matrix,
        })
    }

    /// The name of the embedded program a simple font is drawn with: a Type 1 by its `/FontName`
    /// literal, a bare or OpenType-wrapped CFF by its Name INDEX entry 0, as bytes; empty for such a
    /// program without a readable name. `None` for Type 0 and Type 3, for TrueType outlines and for
    /// a program with [`Program::substitute`](crate::Program::substitute) set. Read once per font
    /// with the program.
    pub fn program_name(&mut self, font: &Arc<Font>) -> Option<Vec<u8>> {
        if font.kind == FontKind::Type0 {
            return None;
        }
        self.state(font);
        let state = self.states.get(&key_of(font))?;
        let program = state.outcome.as_ref().ok()?;
        if program.substitute.is_some() || program.format == crate::Format::TrueType {
            return None;
        }
        Some(state.name.clone().unwrap_or_default())
    }

    /// The `/ToUnicode` of any font kind for the text path: the memo and the meter of the render
    /// path; its warnings, those of its bases included, once per stream and page.
    fn text_tounicode(&mut self, font: &Arc<Font>) -> Result<Option<Arc<ToUnicode>>, Refusal> {
        let budget = self.limits.freetype.program_bytes;
        let map = info::tounicode(
            self.doc,
            &font.value,
            budget,
            &mut self.memo,
            &mut self.meter,
        )?;
        for w in map.iter().flat_map(|map| map.warnings()) {
            // Two maps over one base report its faults once.
            if self.text_told.insert((w.object, w.text.clone())) {
                self.text_notes.push(w.clone());
            }
        }
        Ok(map)
    }

    /// The D3 warning, once per font and page; its object is the font dictionary.
    fn replaced(&mut self, font: &Arc<Font>) {
        if let Some(t) = self.text.get_mut(&key_of(font))
            && !t.replaced
        {
            t.replaced = true;
            self.text_notes.push(Warning {
                code: "pdf.content",
                text: D3.to_string(),
                object: font.object(),
                offset: None,
            });
        }
    }

    /// U3: the text of the CID in the descendant's collection.
    fn collection(&mut self, font: &Arc<Font>, cid: u32) -> Option<&'static str> {
        self.state(font);
        let state = self.states.get(&key_of(font))?;
        let ordering = state.info.as_ref()?.cid.as_ref()?.ordering.as_deref()?;
        cidtable::text(ordering, cid)
    }

    /// The `/Encoding` of a Type 3 font, read once per font and page.
    fn type3_encoding(&mut self, font: &Arc<Font>) -> Result<&EncodingSpec, Refusal> {
        self.text_font(font)?;
        let Some(text) = self.text.get_mut(&key_of(font)) else {
            return Ok(&EncodingSpec::None);
        };
        text.encoding
            .get_or_insert_with(|| {
                info::encoding(self.doc, &font.value, &mut self.memo, &mut self.meter)
            })
            .as_ref()
            .map_err(Clone::clone)
    }

    /// U2: the glyph name of a code of a simple font, the one glyph selection uses (Type 3: its
    /// `/Encoding`).
    fn text_name(&mut self, font: &Arc<Font>, code: u32) -> Result<Option<Vec<u8>>, Refusal> {
        let at = usize::try_from(code).unwrap_or(usize::MAX);
        if font.type3.is_some() {
            return Ok(spec_name(self.type3_encoding(font)?, at));
        }
        self.state(font);
        let Some(state) = self.states.get(&key_of(font)) else {
            return Ok(None);
        };
        Ok(match &state.selector {
            Some(Selector::Simple { slots, .. }) => match slots.get(at) {
                Some(Slot::Name(n)) => Some(n.clone()),
                _ => {
                    let gid = self.pick_glyph(font, code).ok().map(|p| p.gid);
                    gid.and_then(|g| self.glyph_name(font, g))
                        .map(String::into_bytes)
                }
            },
            Some(Selector::TrueType { names, .. }) => names.get(at).cloned().flatten(),
            _ => None,
        })
    }

    /// The name the file gives a code of a simple font (ISO 32000-2 §9.6.5), never
    /// `Selector::TrueType.names`: those pick a glyph, so they drop `/Differences` of a symbolic
    /// font and start from WinAnsi where the file names no encoding.
    fn stated_name(&mut self, font: &Arc<Font>, code: u32) -> Result<Option<Vec<u8>>, Refusal> {
        let at = usize::try_from(code).unwrap_or(usize::MAX);
        if font.type3.is_some() {
            return Ok(match file_name(self.type3_encoding(font)?, at) {
                Stated::Name(name) => Some(name),
                Stated::Nothing | Stated::Missing => None,
            });
        }
        self.state(font);
        let embedded = self.embeds_program(font);
        let Some(state) = self.states.get(&key_of(font)) else {
            return Ok(None);
        };
        // The built-in encoding counts where the program was read, or where the font is Symbol or
        // ZapfDingbats and the file has no program: the slots hold it.
        let replaced = state.outcome.as_ref().is_ok_and(|p| p.substitute.is_some());
        if matches!(state.selector, Some(Selector::Simple { .. })) && !(replaced && embedded) {
            return self.text_name(font, code);
        }
        let Some(info) = &state.info else {
            return Ok(None);
        };
        let symbolic = info.flags & (4 | 32) == 4 || select::symbolic_name(info);
        // Table 112 for a font that is not embedded; §9.6.5.4 for the dictionary of a TrueType
        // font, whose undefined entries are filled over a known `/BaseEncoding` too.
        let filled =
            font.kind == FontKind::TrueType && matches!(info.encoding, EncodingSpec::Dict { .. });
        let standard = !symbolic && (filled || info.type1 && !embedded);
        Ok(match file_name(&info.encoding, at) {
            Stated::Name(name) => Some(name),
            Stated::Missing if standard => encoding_name(&STANDARD, at),
            Stated::Nothing if standard && filled => encoding_name(&STANDARD, at),
            Stated::Missing | Stated::Nothing => None,
        })
    }
}

/// What an `/Encoding` says about a code.
enum Stated {
    Name(Vec<u8>),
    /// The known table the file names has no such code: the default base does not count, it is for
    /// a dictionary without `/BaseEncoding` (Table 112).
    Nothing,
    /// No name, and no table that would exclude one.
    Missing,
}

/// The name of a code by what the file writes: `/Differences` (a broken one is empty), then the
/// predefined table that `/Encoding` or `/BaseEncoding` names (an unknown name is absent).
fn file_name(spec: &EncodingSpec, at: usize) -> Stated {
    let (table, differences) = match spec {
        EncodingSpec::None => return Stated::Missing,
        EncodingSpec::Name(name) => (Some(name.as_slice()), None),
        EncodingSpec::Dict { base, differences } => (base.as_deref(), differences.as_ref()),
    };
    let listed = differences
        .into_iter()
        .flat_map(|d| d.iter())
        .find(|(code, _)| usize::from(*code) == at);
    if let Some((_, name)) = listed {
        return Stated::Name(name.clone());
    }
    match table.and_then(predefined) {
        Some(table) => encoding_name(table, at).map_or(Stated::Nothing, Stated::Name),
        None => Stated::Missing,
    }
}

/// The name of a code in a predefined encoding.
fn encoding_name(table: &[&str; 256], at: usize) -> Option<Vec<u8>> {
    let name = table.get(at).filter(|name| !name.is_empty())?;
    Some(name.as_bytes().to_vec())
}

/// The predefined encoding `name` (Annex D); an unknown one is absent.
fn predefined(name: &[u8]) -> Option<&'static [&'static str; 256]> {
    match name {
        b"WinAnsiEncoding" => Some(&WIN_ANSI),
        b"MacRomanEncoding" => Some(&MAC_ROMAN),
        b"MacExpertEncoding" => Some(&MAC_EXPERT),
        b"StandardEncoding" => Some(&STANDARD),
        _ => None,
    }
}

/// The name of a code by an `/Encoding` (§9.6.5): `/Differences` over the base encoding, without
/// a base StandardEncoding. SymbolEncoding is known here only: gs reads the name, the standard has
/// none such, so [`predefined`] and the stated name do not know it.
fn spec_name(spec: &EncodingSpec, at: usize) -> Option<Vec<u8>> {
    let base = |name: &[u8]| {
        let table = match name {
            b"SymbolEncoding" => &SYMBOL,
            _ => predefined(name)?,
        };
        encoding_name(table, at)
    };
    match spec {
        EncodingSpec::None => base(b"StandardEncoding"),
        EncodingSpec::Name(n) => base(n),
        EncodingSpec::Dict {
            base: b,
            differences,
        } => differences
            .as_ref()
            .and_then(|d| d.iter().rev().find(|(c, _)| usize::from(*c) == at))
            .map(|(_, n)| n.clone())
            .or_else(|| base(b.as_deref().unwrap_or(b"StandardEncoding"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Limits;
    use crate::steps::{self, Step};
    use crate::tests::{book, library, shown_fonts, stream};

    const GLYPHS: u32 = 1_000;

    /// `ask` with the fonts of a page whose Type 3 font has 256 names in its own `/Encoding`, code `n`
    /// that of U+4E00 + `n`, under `held` bytes: the items it walked.
    fn walked(held: usize, ask: impl Fn(&mut Fonts<'_, '_>, &Arc<Font>)) -> usize {
        let names: String = (0..256)
            .map(|code| format!("/uni{:04X} ", 0x4E00 + code))
            .collect();
        let font = format!(
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 9 9] /FontMatrix [1 0 0 1 0 0] \
             /CharProcs << /uni4E41 4 0 R >> /Encoding << /Differences [0 {names}] >> \
             /FirstChar 65 /LastChar 65 /Widths [9] >>"
        );
        let page = ("/Font << /F 3 0 R >>".into(), "BT /F 9 Tf (A) Tj ET".into());
        let doc = book("", &[page], &[font, stream("", "9 0 d0")]);
        let font = shown_fonts(&doc).pop().unwrap();
        let limits = Limits {
            held,
            ..Limits::default()
        };
        let library = library();
        steps::take(Step::Walked);
        ask(&mut Fonts::new(&doc, &library, &limits).unwrap(), &font);
        steps::take(Step::Walked)
    }

    fn glyph(code: u32) -> Glyph {
        Glyph {
            code,
            raw: u64::from(code),
            len: 1,
            width: None,
            matrix: None,
            gs: None,
        }
    }

    /// A Type 3 font with its `/Encoding` in its own dictionary reads the array once, both ways to a
    /// name together.
    #[test]
    fn a_type3_font_reads_its_encoding_once() {
        let count = walked(64 << 10, |fonts, font| {
            for code in (0..GLYPHS).map(|n| n % 256) {
                let expected = vec![char::from_u32(0x4E00 + code).unwrap()];
                let mut out = Vec::new();
                let source = fonts.unicode(font, &glyph(code), &mut out).unwrap();
                assert_eq!((source, &out), (Source::Name, &expected));
                out.clear();
                let source = fonts.unicode_stated(font, code, (u64::from(code), 1), &mut out);
                assert_eq!((source.unwrap(), out), (Some(Source::Name), expected));
            }
        });
        assert_eq!(count, 257);
    }

    /// A refusal is kept too: the next glyph does not read the array anew.
    #[test]
    fn a_type3_font_keeps_the_refusal_of_its_encoding() {
        let count = walked(4 << 10, |fonts, font| {
            for code in (0..GLYPHS).map(|n| n % 256) {
                let refused = fonts.unicode(font, &glyph(code), &mut Vec::new());
                assert!(matches!(refused, Err(Refusal::Limit { .. })), "{code}");
            }
        });
        assert!(count <= 257, "{count}");
    }
}
