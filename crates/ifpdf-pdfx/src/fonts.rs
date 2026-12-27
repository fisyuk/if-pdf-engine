//! Fonts of printing text (design "P5", steps 1–3; 15930-7 §6.5): `pdfx.font.embedded`,
//! `notdef`, `widths`, `truetype_encoding`.
//!
//! The fonts come from the P4 receiver ([`Facts::content`]): every font shown in printing content,
//! under hidden optional content too (§6.24). Only the embedded program answers (`ifpdf-font`),
//! never a substitute; a font the program cannot answer for gives `unchecked` `Engine` with the
//! reason (decision C1).
use ifpdf_conform::{Cause, Collector, Level, Place};
use ifpdf_content::FontKind;
use ifpdf_font::{Fonts, Format, Library};
use ifpdf_host::Cancel;
use ifpdf_model::{Dict, Object};

use crate::color::{failed, place};
use crate::content::TextFont;
use crate::facts::{Facts, Got, got, named, polled};

const EMBEDDED: &str = "pdfx.font.embedded";
const NOTDEF: &str = "pdfx.font.notdef";
const WIDTHS: &str = "pdfx.font.widths";
const TRUETYPE_ENCODING: &str = "pdfx.font.truetype_encoding";

/// Codes listed in a finding text; the count follows.
const LISTED: usize = 8;

/// What the embedded program says about the codes of one font.
#[derive(Debug)]
pub(crate) struct Program {
    /// Codes that select `.notdef`, or why the program gives no answer.
    notdef: Result<Vec<u32>, String>,
    /// Codes whose dictionary width and program width disagree (T8): code, dictionary,
    /// program, in 1/1000 em; or why the program gives no answer.
    widths: Result<Vec<(u32, f64, f64)>, String>,
}

impl Program {
    fn refused(reason: String) -> Program {
        Program {
            notdef: Err(reason.clone()),
            widths: Err(reason),
        }
    }
}

/// Program answers for every font of the census: `None` for a font without an embedded
/// program (Type 3 included: its glyphs are procedures).
pub(crate) fn read(facts: &Facts<'_>) -> Vec<Option<Program>> {
    let content = facts.content();
    let limits = ifpdf_font::Limits::default();
    let library = Library::new(&limits.freetype).map_err(|error| error.to_string());
    let mut fonts = match &library {
        Ok(library) => Fonts::new(facts.doc, library, &limits).map_err(|r| r.to_string()),
        Err(reason) => Err(reason.clone()),
    };
    content
        .fonts
        .iter()
        .take_while(|_| !facts.cancel.is_cancelled())
        .map(|text| {
            if !text.font.embedded || text.font.kind == FontKind::Type3 {
                return None;
            }
            Some(match &mut fonts {
                Ok(fonts) => program(fonts, text, &facts.cancel),
                Err(reason) => Program::refused(format!("font engine: {reason}")),
            })
        })
        .collect()
}

/// Notdef codes and width disagreements of one embedded font (design "P5", step 2).
fn program(fonts: &mut Fonts<'_, '_>, text: &TextFont, cancel: &Cancel) -> Program {
    let font = &text.font;
    let program = match fonts.program(font) {
        Ok(program) => program,
        Err(refusal) => return Program::refused(format!("program not read: {refusal}")),
    };
    if program.substitute.is_some() {
        return Program::refused("no embedded program".to_string());
    }
    // `.notdef` is GID 0 of TrueType, CIDFontType2 and CID-keyed CFF; the glyph named `.notdef` of
    // Type 1 and name-keyed CFF (design "P5", step 2).
    let by_gid = program.format == Format::TrueType || program.cid;
    let mut notdef = Ok(Vec::new());
    let mut widths = Ok(Vec::new());
    for &code in polled(cancel, &text.codes) {
        if let Ok(list) = &mut notdef {
            match fonts.pick_glyph(font, code) {
                Ok(pick) => {
                    let is = if by_gid {
                        pick.gid == 0
                    } else {
                        match fonts.glyph_name(font, pick.gid) {
                            Some(name) => name == ".notdef",
                            None => pick.gid == 0,
                        }
                    };
                    if is {
                        list.push(code);
                    }
                }
                Err(refusal) => notdef = Err(format!("glyph of code {code}: {refusal}")),
            }
        }
        if let Ok(list) = &mut widths {
            let dict = if font.kind == FontKind::Type0 {
                font.width(code).map(|width| width * 1000.0)
            } else {
                font.listed_width(code)
            };
            let Some(dict) = dict else { continue };
            match fonts.metrics(font, code) {
                Ok(metrics) => {
                    if !agree(dict, metrics.advance) {
                        list.push((code, dict, metrics.advance));
                    }
                }
                Err(refusal) => widths = Err(format!("width of code {code}: {refusal}")),
            }
        }
    }
    // `ifpdf-font` metrics of a CID-keyed CFF whose `FontMatrix` sits only in the FDArray scale the
    // advance by 1000 (Ghent V50): a disagreement there is no answer (C1), an agreement stays
    // checked.
    let cid_cff = program.cid && program.format == Format::Cff;
    if cid_cff && widths.as_ref().is_ok_and(|list| !list.is_empty()) {
        widths = Err(
            "CID-keyed CFF widths disagree, but the font program's widths may ignore a \
                      FontMatrix of the FDArray"
                .to_string(),
        );
    }
    Program { notdef, widths }
}

/// T8: the dictionary and program widths differ by at most 1/1000 em; an integer dictionary
/// width against a fractional program width (`unitsPerEm` or `FontMatrix` other than 1000)
/// may be rounded, half a unit more.
fn agree(dict: f64, program: f64) -> bool {
    let rounded = dict.fract() == 0.0 && program.fract() != 0.0;
    (dict - program).abs() <= if rounded { 1.5 } else { 1.0 }
}

/// `/BaseFont` of a font for a finding text.
fn font_name(text: &TextFont) -> String {
    match text
        .font
        .value
        .dict()
        .and_then(|dict| dict.get(b"BaseFont"))
    {
        Some(Object::Name(name)) => format!("/{}", named(name.as_bytes())),
        _ => "without /BaseFont".to_string(),
    }
}

fn font_place(text: &TextFont) -> Place {
    Place {
        object: text.font.value.id(),
        ..place(text.page)
    }
}

/// The first [`LISTED`] items and the count.
fn listed<T>(items: &[T], show: impl Fn(&T) -> String) -> String {
    let mut list: Vec<String> = items.iter().take(LISTED).map(show).collect();
    if items.len() > LISTED {
        list.push("…".to_string());
    }
    format!("{} ({})", list.join(", "), items.len())
}

/// `pdfx.font.embedded` (6.5.1): every font of printing text is embedded; X-4 exempts a font
/// shown only in rendering mode 3 (the old parts do not, T22). Type 3 is embedded by
/// definition.
pub(crate) fn embedded(facts: &Facts<'_>, out: &mut Collector) {
    let content = facts.content();
    failed(content, EMBEDDED, out);
    crate::content::unrun(content, EMBEDDED, out);
    let exempt = !crate::old(facts.part);
    for text in &content.fonts {
        if facts.cancel.is_cancelled() {
            return;
        }
        if text.font.embedded || (exempt && !text.shown) {
            continue;
        }
        out.finding(
            EMBEDDED,
            Level::Error,
            font_place(text),
            format!("font {} is not embedded", font_name(text)),
        );
    }
}

const EMBEDDABLE: &str = "pdfx.font.embeddable";

/// `pdfx.font.embeddable` (15930-1 §6.4, 15930-3 §6.3, 15930-4 §6.3, 15930-6 §6.3; T22): a
/// `warning` (strength `Should`: the licence is a legal matter, the field only a sign) for
/// an embedded font whose `OS/2.fsType` (OpenType spec, OS/2 table, offset 8) is Restricted
/// License embedding (bit 1 without the less restrictive bits 2 and 3), or Bitmap embedding
/// only (bit 9) for an outline program. Only `FontFile2` and `FontFile3 /OpenType` carry
/// `OS/2`; Type 1 and bare CFF have none: no finding.
pub(crate) fn embeddable(facts: &Facts<'_>, out: &mut Collector) {
    let content = facts.content();
    failed(content, EMBEDDABLE, out);
    crate::content::unrun(content, EMBEDDABLE, out);
    for text in &content.fonts {
        if facts.cancel.is_cancelled() {
            return;
        }
        if !text.font.embedded || text.font.kind == FontKind::Type3 {
            continue;
        }
        let fs_type = match fs_type(facts, &text.font) {
            Ok(Some(fs_type)) => fs_type,
            Ok(None) => continue,
            Err(reason) => {
                out.unchecked(
                    EMBEDDABLE,
                    format!("font {}: {reason}", font_name(text)),
                    Cause::File,
                );
                continue;
            }
        };
        let why = if fs_type & 0x000E == 0x0002 {
            "Restricted License embedding"
        } else if fs_type & 0x0200 != 0 {
            "Bitmap embedding only"
        } else {
            continue;
        };
        out.finding(
            EMBEDDABLE,
            Level::Warning,
            font_place(text),
            format!(
                "font {}: OS/2 fsType 0x{fs_type:04X}, {why}",
                font_name(text)
            ),
        );
    }
}

/// `OS/2.fsType` of the embedded sfnt program of `font` (of the descendant of a Type0):
/// `None` without an sfnt program or without an `OS/2` table.
fn fs_type(facts: &Facts<'_>, font: &ifpdf_content::Font) -> Result<Option<u16>, String> {
    let doc = facts.doc;
    let Some(dict) = font.value.dict() else {
        return Ok(None);
    };
    let descendant;
    let dict = if font.kind == FontKind::Type0 {
        let first = match got(doc, dict.get(b"DescendantFonts")).object() {
            Some(Object::Array(items)) => items.first().cloned(),
            _ => None,
        };
        descendant = got(doc, first.as_ref());
        match descendant.dict() {
            Some(dict) => dict,
            None => return Ok(None),
        }
    } else {
        dict
    };
    let descriptor = got(doc, dict.get(b"FontDescriptor"));
    let Some(descriptor) = descriptor.dict() else {
        return Ok(None);
    };
    let file2 = got(doc, descriptor.get(b"FontFile2"));
    let file3 = got(doc, descriptor.get(b"FontFile3"));
    let stream = match (file2.stream(), file3.stream()) {
        (Some(stream), _) => stream,
        (None, Some(stream)) if matches!(stream.dict.get(b"Subtype"), Some(Object::Name(n)) if n.as_bytes() == b"OpenType") => {
            stream
        }
        _ => return Ok(None),
    };
    let bytes = facts.bytes(stream)?;
    sfnt_fs_type(&bytes)
}

fn be16(bytes: &[u8], at: usize) -> Option<u16> {
    let pair = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes(<[u8; 2]>::try_from(pair).ok()?))
}

fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    let quad = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes(<[u8; 4]>::try_from(quad).ok()?))
}

/// `fsType` from the sfnt table directory (OpenType spec, "Organization of an OpenType
/// font": `numTables` at offset 4, 16-byte table records from offset 12: tag, checksum,
/// offset, length). The OS/2 `version` is at offset 0; in a version 0 or 1 table only bits
/// 0–3 of `fsType` count (OpenType spec, OS/2 fsType: "Applications must ignore bits 4 to
/// 15 when reading a version 0 or version 1 table").
fn sfnt_fs_type(bytes: &[u8]) -> Result<Option<u16>, String> {
    if bytes.get(..4) == Some(b"ttcf".as_slice()) {
        return Err("font collection program".to_string());
    }
    let tables = be16(bytes, 4).ok_or("program shorter than its table directory")?;
    for index in 0..usize::from(tables) {
        let record = 12 + 16 * index;
        let tag = bytes
            .get(record..record + 4)
            .ok_or("table directory beyond the program")?;
        if tag == b"OS/2" {
            let offset = be32(bytes, record + 8)
                .and_then(|offset| usize::try_from(offset).ok())
                .ok_or("table directory beyond the program")?;
            let field = |at: usize| offset.checked_add(at).and_then(|at| be16(bytes, at));
            let (Some(version), Some(fs_type)) = (field(0), field(8)) else {
                return Err("OS/2 table beyond the program".to_string());
            };
            return Ok(Some(if version < 2 {
                fs_type & 0x000F
            } else {
                fs_type
            }));
        }
    }
    Ok(None)
}

/// Fonts with an embedded program and its answer.
fn answered<'f>(facts: &'f Facts<'_>) -> impl Iterator<Item = (&'f TextFont, &'f Program)> {
    facts
        .content()
        .fonts
        .iter()
        .zip(facts.programs())
        .filter_map(|(text, program)| program.as_ref().map(|program| (text, program)))
}

/// `pdfx.font.notdef` (6.5.2): no shown code selects `.notdef`.
pub(crate) fn notdef(facts: &Facts<'_>, out: &mut Collector) {
    failed(facts.content(), NOTDEF, out);
    for (text, program) in answered(facts) {
        if facts.cancel.is_cancelled() {
            return;
        }
        match &program.notdef {
            Ok(codes) if codes.is_empty() => {}
            Ok(codes) => out.finding(
                NOTDEF,
                Level::Error,
                font_place(text),
                format!(
                    "font {}: codes select .notdef: {}",
                    font_name(text),
                    listed(codes, |code| code.to_string())
                ),
            ),
            Err(reason) => out.unchecked(
                NOTDEF,
                format!("font {}: {reason}", font_name(text)),
                Cause::Engine,
            ),
        }
    }
}

/// `pdfx.font.widths` (6.5.3, T8): the widths of the font dictionary agree with the program; Type 3
/// `/Widths` with the `wx` of `d0`/`d1`. A rule of PDF/X-4 only: ISO 15930-1, -3, -4 and -6 hold no
/// clause on glyph widths. It skips a font shown only in rendering mode 3: §6.5.3 covers fonts
/// "used for rendering", and mode 3 neither fills, strokes nor clips (ISO 32000-1 §9.3.6). Every
/// other mode renders, 7 included (it clips).
///
pub(crate) fn widths(facts: &Facts<'_>, out: &mut Collector) {
    let content = facts.content();
    failed(content, WIDTHS, out);
    let show = |(code, dict, program): &(u32, f64, f64)| format!("{code}: {dict} ≠ {program}");
    let report = |out: &mut Collector, text: &TextFont, list: &[(u32, f64, f64)]| {
        if !list.is_empty() {
            out.finding(
                WIDTHS,
                Level::Error,
                font_place(text),
                format!(
                    "font {}: dictionary widths disagree with the program by more than 1/1000 em: {}",
                    font_name(text),
                    listed(list, show)
                ),
            );
        }
    };
    for (text, program) in content.fonts.iter().zip(facts.programs()) {
        if facts.cancel.is_cancelled() {
            return;
        }
        if !text.shown {
            continue;
        }
        match program {
            Some(program) => match &program.widths {
                Ok(list) => report(out, text, list),
                Err(reason) => out.unchecked(
                    WIDTHS,
                    format!("font {}: {reason}", font_name(text)),
                    Cause::Engine,
                ),
            },
            None if text.font.kind == FontKind::Type3 => {
                let Some(id) = text.font.value.id() else {
                    continue;
                };
                // `/Widths` and `wx` are in glyph space: to 1/1000 em by the `FontMatrix` (T8, the
                // same tolerance).
                let scale = type3_scale(facts, text);
                let list: Vec<(u32, f64, f64)> = text
                    .codes
                    .iter()
                    .filter_map(|&code| {
                        let dict = text.font.listed_width(code)? * scale;
                        let wx = *content.type3.get(&(id, code))? * scale;
                        ((dict - wx).abs() > 1.0).then_some((code, dict, wx))
                    })
                    .collect();
                report(out, text, &list);
            }
            None => {}
        }
    }
}

/// Glyph-space units of a Type 3 font to 1/1000 em: `|FontMatrix[0]| × 1000`; without a
/// readable `FontMatrix`, 1 (the glyph-space values as they are).
fn type3_scale(facts: &Facts<'_>, text: &TextFont) -> f64 {
    let matrix = got(
        facts.doc,
        text.font
            .value
            .dict()
            .and_then(|dict| dict.get(b"FontMatrix")),
    );
    let first = match matrix.object() {
        Some(Object::Array(items)) => match items.first() {
            Some(Object::Int(value)) => Some(*value as f64),
            Some(Object::Real(real)) => Some(real.value()),
            _ => None,
        },
        _ => None,
    };
    first
        .filter(|value| value.is_finite() && *value != 0.0)
        .map_or(1.0, |value| value.abs() * 1000.0)
}

/// `pdfx.font.truetype_encoding` (6.5.4): a nonsymbolic TrueType font has
/// `MacRomanEncoding` or `WinAnsiEncoding` (directly or as `/BaseEncoding`) without
/// `/Differences`; a symbolic one has no `/Encoding` and exactly one `cmap` subtable.
pub(crate) fn truetype_encoding(facts: &Facts<'_>, out: &mut Collector) {
    let content = facts.content();
    failed(content, TRUETYPE_ENCODING, out);
    for text in &content.fonts {
        if facts.cancel.is_cancelled() {
            return;
        }
        if text.font.kind != FontKind::TrueType {
            continue;
        }
        let Some(dict) = text.font.value.dict() else {
            continue;
        };
        let descriptor = got(facts.doc, dict.get(b"FontDescriptor"));
        let flags = match descriptor.dict().map(|d| got(facts.doc, d.get(b"Flags"))) {
            Some(found) => match found.object() {
                Some(Object::Int(flags)) => Some(*flags),
                _ => None,
            },
            None => None,
        };
        let Some(flags) = flags else {
            out.unchecked(
                TRUETYPE_ENCODING,
                format!("font {}: no /Flags in the descriptor", font_name(text)),
                Cause::File,
            );
            continue;
        };
        let encoding = got(facts.doc, dict.get(b"Encoding"));
        let problem = if flags & 4 == 0 {
            nonsymbolic(facts, &encoding)
        } else if !matches!(encoding, Got::Missing) {
            Some("a symbolic TrueType font has an /Encoding".to_string())
        } else {
            match descriptor.dict().map(|d| subtables(facts, d)) {
                Some(Ok(Some(1)) | Ok(None)) | None => None,
                Some(Ok(Some(count))) => Some(format!(
                    "a symbolic TrueType font has {count} cmap subtables, not one"
                )),
                Some(Err(reason)) => {
                    out.unchecked(
                        TRUETYPE_ENCODING,
                        format!("font {}: {reason}", font_name(text)),
                        Cause::File,
                    );
                    None
                }
            }
        };
        if let Some(problem) = problem {
            out.finding(
                TRUETYPE_ENCODING,
                Level::Error,
                font_place(text),
                format!("font {}: {problem}", font_name(text)),
            );
        }
    }
}

/// The problem of the `/Encoding` of a nonsymbolic TrueType font, if any.
fn nonsymbolic(facts: &Facts<'_>, encoding: &Got) -> Option<String> {
    let allowed = |object: Option<&Object>| {
        matches!(object, Some(Object::Name(name))
            if matches!(name.as_bytes(), b"MacRomanEncoding" | b"WinAnsiEncoding"))
    };
    match encoding.object() {
        _ if matches!(encoding, Got::Missing) => {
            Some("a nonsymbolic TrueType font has no /Encoding".to_string())
        }
        Some(object @ Object::Name(_)) if allowed(Some(object)) => None,
        Some(Object::Dict(dict)) => {
            let base = got(facts.doc, dict.get(b"BaseEncoding"));
            if dict.get(b"Differences").is_some() {
                Some("a nonsymbolic TrueType font has /Differences".to_string())
            } else if allowed(base.object()) {
                None
            } else {
                Some(
                    "a nonsymbolic TrueType font has no MacRomanEncoding or WinAnsiEncoding"
                        .to_string(),
                )
            }
        }
        _ => Some(
            "a nonsymbolic TrueType font has no MacRomanEncoding or WinAnsiEncoding".to_string(),
        ),
    }
}

/// Number of `cmap` subtables of the embedded sfnt program (`FontFile2` or `FontFile3`
/// `/OpenType`; OpenType spec, `cmap` header): `None` — no sfnt program; an sfnt without a
/// `cmap` table has 0.
fn subtables(facts: &Facts<'_>, descriptor: &Dict) -> Result<Option<usize>, String> {
    let stream = [&b"FontFile2"[..], b"FontFile3"]
        .into_iter()
        .find_map(|key| got(facts.doc, descriptor.get(key)).stream().cloned());
    let Some(stream) = stream else {
        return Ok(None);
    };
    let data = facts.bytes(&stream)?;
    if !sfnt(&data) {
        return Ok(None);
    }
    Ok(Some(sfnt_table(&data, b"cmap").map_or(0, |cmap| {
        cmap.get(2..)
            .and_then(<[u8]>::first_chunk::<2>)
            .map_or(0, |n| usize::from(u16::from_be_bytes(*n)))
    })))
}

/// `data` starts with an sfnt version tag (OpenType spec, table directory).
fn sfnt(data: &[u8]) -> bool {
    matches!(data.get(..4), Some(b"\x00\x01\x00\x00" | b"true" | b"OTTO"))
}

/// Bytes of the table `tag` of an sfnt (OpenType spec, table directory): `None` — not an
/// sfnt or no such table.
pub(crate) fn sfnt_table<'d>(data: &'d [u8], tag: &[u8; 4]) -> Option<&'d [u8]> {
    if !sfnt(data) {
        return None;
    }
    let count = usize::from(u16::from_be_bytes([*data.get(4)?, *data.get(5)?]));
    (0..count).find_map(|index| {
        let entry = data.get(12 + 16 * index..28 + 16 * index)?;
        if entry.get(..4)? != tag {
            return None;
        }
        let word = |at: usize| {
            entry
                .get(at..)
                .and_then(<[u8]>::first_chunk::<4>)
                .map(|b| u32::from_be_bytes(*b) as usize)
        };
        let (offset, length) = (word(8)?, word(12)?);
        data.get(offset..offset.checked_add(length)?)
    })
}
