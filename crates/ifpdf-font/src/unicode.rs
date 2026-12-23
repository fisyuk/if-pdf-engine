//! The Unicode of a glyph for text extraction (ISO 32000-2 §9.10.2, in this priority): U1 the
//! font's `/ToUnicode`; U2 the glyph name of a simple font by the Adobe Glyph List, or U3 the
//! CID's value in a known collection for Type0; U4 the character code, truncated to 16 bits. A
//! lone surrogate (U1) or a surrogate code (U4) gives U+FFFD with a `pdf.content` warning once
//! per font and page (D3); the `pdf.gs_reading` warnings of a `/ToUnicode` come once per stream
//! and page, with the stream as their object (decision 14).
use std::sync::Arc;

use ifpdf_content::{Font, FontKind, Glyph, agl, cmap::ToUnicode};
use ifpdf_model::{ObjId, Object, Value, Warning};

use crate::encodings::{MAC_EXPERT, MAC_ROMAN, STANDARD, WIN_ANSI};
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
    /// U3: the CID's value in its collection.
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
            if let Some(c) = self.collection(font, code) {
                out.push(c);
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

    /// The warnings of the Unicode chain since the last call: the `pdf.gs_reading` warnings of
    /// each `/ToUnicode` once per page, the D3 warning once per font and page.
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
    /// literal, a bare or OpenType-wrapped CFF by its Name INDEX entry 0, as bytes. `None` for
    /// Type 0 and Type 3, for TrueType outlines, for a program with
    /// [`Program::substitute`](crate::Program::substitute) set and for a program without a
    /// readable name. Read once per font with the program.
    pub fn program_name(&mut self, font: &Arc<Font>) -> Option<Vec<u8>> {
        if font.kind == FontKind::Type0 {
            return None;
        }
        self.state(font);
        let state = self.states.get(&key_of(font))?;
        if state.outcome.as_ref().ok()?.substitute.is_some() {
            return None;
        }
        state.name.clone()
    }

    /// The `/ToUnicode` of any font kind for the text path: the memo and the meter of the render
    /// path; its warnings once per stream and page.
    fn text_tounicode(&mut self, font: &Arc<Font>) -> Result<Option<Arc<ToUnicode>>, Refusal> {
        let budget = self.limits.freetype.program_bytes;
        let map = info::tounicode(
            self.doc,
            &font.value,
            budget,
            &mut self.memo,
            &mut self.meter,
        )?;
        if let Some(map) = &map
            && let Some(id) = ref_id(font.value.key(b"ToUnicode"))
            && self.text_streams.insert(id)
        {
            for w in map.warnings() {
                let mut w = w.clone();
                w.object = Some(id);
                self.text_notes.push(w);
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

    /// U3: the first value of the CID's Unicode list in the descendant's collection.
    fn collection(&mut self, font: &Arc<Font>, cid: u32) -> Option<char> {
        self.state(font);
        let state = self.states.get(&key_of(font))?;
        let ordering = state.info.as_ref()?.cid.as_ref()?.ordering.as_deref()?;
        let lists = cidtable::lists(ordering)?;
        char::from_u32(*lists.get(cid)?.first()?)
    }

    /// U2: the glyph name of a code of a simple font, the one glyph selection uses (Type 3: its
    /// `/Encoding`).
    fn text_name(&mut self, font: &Arc<Font>, code: u32) -> Result<Option<Vec<u8>>, Refusal> {
        let at = usize::try_from(code).unwrap_or(usize::MAX);
        if font.type3.is_some() {
            let spec = info::encoding(self.doc, &font.value, &mut self.memo, &mut self.meter)?;
            return Ok(spec_name(&spec, at));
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
            let spec = info::encoding(self.doc, &font.value, &mut self.memo, &mut self.meter)?;
            return Ok(match file_name(&spec, at) {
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
/// a base StandardEncoding.
fn spec_name(spec: &EncodingSpec, at: usize) -> Option<Vec<u8>> {
    let base = |name: &[u8]| {
        ifpdf_content::encoding_names(name)
            .and_then(|names| names.get(at).copied().flatten())
            .map(|n| n.as_bytes().to_vec())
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

fn ref_id(value: Option<Value>) -> Option<ObjId> {
    match value.as_ref().and_then(Value::object) {
        Some(Object::Ref(id)) => Some(*id),
        _ => None,
    }
}
