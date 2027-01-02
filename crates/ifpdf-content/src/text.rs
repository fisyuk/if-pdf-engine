//! Text (§9.4): the text object, the state, the showing of glyphs in batches, Type 3 glyphs, the
//! text clip.
//!
//! The position goes in two chains with shared reading decisions: the exact one is `f64` by the
//! standard (§9.4.4), the gs one holds the numbers of the text state in `f32`, the current device
//! point in `f64`, the glyph origin in 24.8, the shift in 24.8 with truncation by terms, the `TJ`
//! numbers in `f64`, the return to Tm through `f32` after the string.
//!
use std::sync::Arc;

use ifpdf_model::{Bytes, Category, Document, Error, Limits, Name, ObjId, Object, Painted, Value};

use crate::census::Feature;
use crate::cmap::{CMapFault, CMapFaultKind};
use crate::content::Content;
use crate::events::{Outer, PaintKind, StreamRef};
use crate::font::{CMapKind, Font, FontKind, Glyph, GlyphGs, Num, Unloaded, Width};
use crate::force::Dropped;
use crate::matrix::Matrix;
use crate::memo::{ENTRY, Owner, Place};
use crate::ops::{Arg, Cell, name_of, num};
use crate::read::{gs_number, number};
use crate::repairs::{Param, Use};
use crate::run::{At, Bounds, Cont, Level, NewFrame, Omit, Run, ScopeData, TextObject, quoted};
use crate::state::{Clip, GState};

/// The largest batch of glyphs of one event.
pub(crate) const BATCH: usize = 65_536;

/// The `pdf.by_standard` texts of text reading: once per page each, a record without a
/// place.
const TR3_ADVANCE: Clause = Clause {
    bit: 1,
    text: "showing in mode 3 moves the position (ISO 32000-1 §9.4.4)",
};
const HIDDEN_ADVANCE: Clause = Clause {
    bit: 1 << 1,
    text: "hidden showing moves the position (ISO 32000-1 §8.11.3.1)",
};
const HIDDEN_CLIP: Clause = Clause {
    bit: 1 << 2,
    text: "hidden glyphs enter the text clipping (ISO 32000-1 §8.11.3.1)",
};
const T3_WIDTH: Clause = Clause {
    bit: 1 << 3,
    text: "width of a Type 3 code outside FirstChar…LastChar is 0 (ISO 32000-1 Table 112)",
};
const T3_NO_PROC: Clause = Clause {
    bit: 1 << 4,
    text: "name of a Type 3 code is not in /CharProcs: there is no glyph (ISO 32000-1 §9.6.5)",
};
/// The text of `pdf.by_standard` for clipping without glyphs, shared with the renderer (clipping
/// from glyphs without an outline): repeats on a page merge into one entry.
pub const CLIP_NO_GLYPHS: &str = "text clipping without glyphs does not clip (ISO 32000-1 §9.3.6)";
const CLIP_EMPTY: Clause = Clause {
    bit: 1 << 5,
    text: CLIP_NO_GLYPHS,
};
/// The text of `pdf.by_standard` for an invalid or unmapped CMap code.
///
pub const CMAP_CODE_TEXT: &str = "invalid or unmapped code of a Type0 string: the CID by ISO 32000-1 §9.7.6.2–9.7.6.3 (notdef entry, else 0)";
const CMAP_CODE: Clause = Clause {
    bit: 1 << 6,
    text: CMAP_CODE_TEXT,
};
/// A show at font size 0 or `Tz 0` moves the position by §9.4.4; gs skips it.
const ZERO_ADVANCE: Clause = Clause {
    bit: 1 << 7,
    text: "showing at font size 0 or Tz 0 moves the position by Tc and Tw (ISO 32000-2 Table 103, 9.4.4)",
};
/// Type 3 text in mode 7 is hidden as in mode 3; gs draws it (measure `rare`, `t_*_7`).
const TR7_TYPE3: Clause = Clause {
    bit: 1 << 8,
    text: "Type 3 text in mode 7 is not drawn (ISO 32000-2 9.3.6)",
};
/// gs moves the glyph by the length of the transformed width.
const T3_HORIZONTAL: Clause = Clause {
    bit: 1 << 9,
    text: "a Type 3 glyph moves by the horizontal component of its width through /FontMatrix (ISO 32000-2 Table 110, Widths)",
};
const CLAUSES: [Clause; 10] = [
    TR3_ADVANCE,
    HIDDEN_ADVANCE,
    HIDDEN_CLIP,
    T3_WIDTH,
    T3_NO_PROC,
    CLIP_EMPTY,
    CMAP_CODE,
    ZERO_ADVANCE,
    TR7_TYPE3,
    T3_HORIZONTAL,
];

/// A `pdf.by_standard` item of text reading: a bit in the set [`Clauses`] and the record text.
#[derive(Clone, Copy, Debug)]
struct Clause {
    bit: u16,
    text: &'static str,
}

/// A set of text reading items without memory allocation: the ones said on the page (`Run::said`)
/// and the position shifts that gs does not have (`TextObject::moved`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Clauses(u16);

impl Clauses {
    /// Add an item; `true`: it was not there.
    fn insert(&mut self, clause: Clause) -> bool {
        let new = self.0 & clause.bit == 0;
        self.0 |= clause.bit;
        new
    }

    fn iter(self) -> impl Iterator<Item = Clause> {
        CLAUSES.into_iter().filter(move |c| self.0 & c.bit != 0)
    }
}

/// The `pdf.by_standard` of a page: without a place, once per page by a flag, with no record and no
/// memory allocation on a repeat.
fn by_standard(run: &mut Run<'_, '_>, clause: Clause) {
    if !run.said.insert(clause) {
        return;
    }
    let object = run.page.id();
    run.memo.notes.push(ifpdf_model::Warning {
        code: crate::BY_STANDARD,
        text: clause.text.into(),
        object,
        offset: None,
    });
}

/// Showing text that a Type 3 glyph may interrupt.
pub(crate) struct Show {
    font: Arc<Font>,
    item: usize,
    byte: usize,
    name: Vec<u8>,
    operands: Vec<Object>,
    at: At,
    batch: Vec<Glyph>,
    /// The weight and the byte estimate of the operands: counted at the first deferral.
    weight: Option<(usize, usize)>,
    /// The gs chain of the string; `None`: the positions are unknown.
    chain: Option<Chain>,
    /// Tm and whether the position was known before the operator: the gs show error returns to them
    /// (N11).
    before: (Matrix, bool),
    /// `Tr` 2, 6 with a tiling pattern fill: a batch whose stroke is drawn after the fill
    /// tiles. A batch is one glyph (§9.3.6), in gs mode a string.
    stroke_late: Option<Vec<Glyph>>,
    /// A show outside a text object: the index of the last element shown, the first string
    /// ([`first_string`]); `None` inside one.
    outside: Option<usize>,
    /// The show as the outer paint of its tiling cells and Type 3 glyphs, made at the first.
    outer: Option<Outer>,
    /// The records of the show's own are born ([`tell`]), of a Type 3 font at its first glyph.
    told: bool,
}

/// The gs position chain for the time of a string: the show matrix M = [fs·Th 0 0 fs 0 Ts] × Tm ×
/// CTM in `f32` and the current device point in `f64`.
#[derive(Clone, Copy, Debug)]
struct Chain {
    matrix: [f32; 6],
    point: [f64; 2],
    /// FontMatrix·(1, 0) of a Type 1 or CFF program ([`crate::events::Sink::font_matrix`]).
    program: Option<[f32; 2]>,
    /// FontMatrix·(1, 0) of a Type 1 substitute program whose widths come from the program
    /// ([`crate::events::Sink::substitute_type1`]).
    substitute: Option<[f32; 2]>,
}

impl Chain {
    /// The linear part of M in `f64`.
    fn linear(&self) -> [f64; 4] {
        let [a, b, c, d, ..] = self.matrix.map(f64::from);
        [a, b, c, d]
    }

    /// The vector (u, v) of the Trm space in device 24.8 by terms, each truncated toward zero
    /// (§10.2 item 3, §10.4).
    fn fixed(&self, u: f64, v: f64) -> [i64; 2] {
        let [xx, xy, yx, yy] = self.linear();
        let t = |p: f64| (p * 256.0).trunc() as i64;
        [
            t(u * xx).saturating_add(t(v * yx)),
            t(u * xy).saturating_add(t(v * yy)),
        ]
    }

    /// The shift of the current point in 24.8.
    fn advance(&mut self, by: [i64; 2]) {
        self.point[0] += by[0] as f64 / 256.0;
        self.point[1] += by[1] as f64 / 256.0;
    }

    /// The glyph origin: `round½↑(v·256)` of the current point (§3).
    fn origin(&self) -> [i64; 2] {
        self.point.map(|v| (v * 256.0 + 0.5).floor() as i64)
    }
}

/// The shift −v of a WMode 1 glyph origin in the gs chain: v through the linear part of the show
/// matrix `matrix`, each term truncated to 24.8. The one computation of the shift: the chain and
/// [`crate::Font::vertical_shift`] both call it.
pub(crate) fn vertical_shift(matrix: [f32; 6], v: &crate::font::VMetrics) -> [i64; 2] {
    let chain = Chain {
        matrix,
        point: [0.0; 2],
        program: None,
        substitute: None,
    };
    chain.fixed(-f64::from(v.vx.gs) / 1000.0, -f64::from(v.vy.gs) / 1000.0)
}

impl Show {
    /// The show as an outer paint ([`Run::outer`]), the same for all its cells and glyphs, with
    /// the box of the batch in hand.
    fn outer(&mut self, run: &mut Run<'_, '_>) -> Outer {
        if let Some(outer) = &self.outer {
            return outer.clone();
        }
        let outer = run.outer(Painted::Text, self.bounds(), self.at.from);
        self.outer = Some(outer.clone());
        outer
    }

    /// The box of the glyphs in the batch.
    fn bounds(&self) -> Option<ifpdf_model::Rect> {
        crate::events::text_bounds(&self.font, &self.batch)
    }

    /// The weight and the byte estimate of the operands of a deferred show.
    pub(crate) fn weight(&self) -> (usize, usize) {
        self.weight.unwrap_or((0, 0))
    }

    /// The show elements come from the last operand, without a copy: the string of `Tj`, `'`, `"`
    /// or the elements of the `TJ` array (a 100 MB string is not doubled, bombs A6).
    fn items(&self) -> &[Object] {
        match self.operands.last() {
            Some(Object::Array(items)) => items,
            Some(last) => std::slice::from_ref(last),
            None => &[],
        }
    }
}

/// The text operators.
pub(crate) fn operator(
    run: &mut Run<'_, '_>,
    name: &[u8],
    ops: Vec<Object>,
    at: At,
) -> Result<(), Error> {
    match name {
        b"BT" => {
            run.args(name, &ops, &[], at);
            // A `BT` inside a text object keeps it open with its pending clip glyphs and marks
            // it; its note is the operator's (`crate::ops`).
            //
            let open = run.frame().is_some_and(|frame| frame.text.is_some());
            begin_text(run);
            if open && let Some(text) = run.frame_mut().and_then(|frame| frame.text.as_mut()) {
                text.nested = true;
            }
            run.emit(name, &ops, at);
            Ok(())
        }
        b"ET" => {
            run.args(name, &ops, &[], at);
            // The `ET` of a nested `BT` ends nothing, with no clip and no note.
            let nested = run
                .frame_mut()
                .and_then(|frame| frame.text.as_mut())
                .is_some_and(|text| std::mem::take(&mut text.nested));
            if !nested {
                close_text(run, at.from)?;
            }
            run.emit(name, &ops, at);
            Ok(())
        }
        b"Tc" | b"Tw" | b"Tz" | b"TL" | b"Ts" => {
            let Some(args) = run.args(name, &ops, &[Arg::Num], at) else {
                return Ok(());
            };
            let value = args.first().map_or(0.0, num);
            let gs = run
                .gs_values(name, args, at)
                .first()
                .map_or(0.0, |v| *v as f32);
            if let Some(frame) = run.frame_mut() {
                let text = &mut frame.state.text;
                match name {
                    b"Tc" => (text.char_spacing, text.gs.char_spacing) = (value, gs),
                    b"Tw" => (text.word_spacing, text.gs.word_spacing) = (value, gs),
                    b"Tz" => (text.scale, text.gs.scale) = (value, gs),
                    b"TL" => (text.leading, text.gs.leading) = (value, gs),
                    _ => (text.rise, text.gs.rise) = (value, gs),
                }
            }
            run.emit(name, &ops, at);
            Ok(())
        }
        b"Tr" => {
            let Some(args) = run.args(name, &ops, &[Arg::Num], at) else {
                return Ok(());
            };
            let value = args.first().map_or(0.0, num);
            if !(0.0..=7.0).contains(&value) || value.fract() != 0.0 {
                // gs skips `Tr`; under `-dPDFSTOPONERROR` it ends the page content there (the
                // cut of `stop_repair`).
                run.skip(name, "value", |run| {
                    run.stop_repair("Tr outside 0…7: skipped (ISO 32000-2 9.3.6)", at.from);
                });
                return Ok(());
            }
            let mode = value as u8;
            let Some(frame) = run.frame() else {
                return Ok(());
            };
            let shown = frame.text.as_ref().map(|text| text.shown);
            let current = frame.state.text.render;
            if let Some(shown) = shown
                && current >= 4
                && mode < 4
            {
                // gs: an implicit `ET` (the clip takes effect) and `BT` with a reset of Tm and
                // Tlm. The gs complaint comes only after a shown glyph of a non-Type 3 font: G; in
                // events, as gs does.
                if shown {
                    run.marking(&[Param::TextMatrix], Param::TextMatrix.reason(), |run| {
                        run.repair(
                            "Tr from a clipping mode to a non-clipping one inside BT after a glyph: implicit ET and BT, Tm and Tlm reset",
                            at.from,
                        );
                    });
                } else {
                    run.content(
                        "Tr from a clipping mode to a non-clipping one inside BT: an implicit ET and BT, Tm and Tlm reset",
                        at.from,
                    );
                }
                end_text(run, at.from, true)?;
                begin_text(run);
            }
            if let Some(frame) = run.frame_mut() {
                frame.state.text.render = mode;
                if mode >= 4
                    && let Some(text) = &mut frame.text
                {
                    text.clipping = true;
                }
            }
            run.emit(name, &ops, at);
            Ok(())
        }
        b"Tf" => {
            let Some(args) = run.args(name, &ops, &[Arg::Name, Arg::Num], at) else {
                return Ok(());
            };
            let resource = args
                .first()
                .map(name_of)
                .unwrap_or_else(|| Name::new(Vec::new()));
            let size = args.get(1).map_or(0.0, num);
            let size_gs = run
                .gs_values(name, args.get(1..).unwrap_or_default(), at)
                .first()
                .map_or(0.0, |v| *v as f32);
            let key = run.operand_name(&resource);
            // An entry that is not a dictionary is read as a missing one.
            //
            let found =
                match run.resolve(Category::Font, &key, crate::ops::search::Dangling::Passes)? {
                    Some((value, place, _)) if value.dict().is_some() => {
                        match set_of(run, value, place)? {
                            Setting::Font(font) => Ok(font),
                            Setting::Refused(refusal) => Err(refusal),
                            // The same bytes as after a name the resources do not hold.
                            //
                            Setting::UnknownCMap(fault) => {
                                run.marking(&[Param::Font], "font", |run| {
                                    run.drawn_repair(
                                        format!("Tf: {fault}: Helvetica with WinAnsiEncoding"),
                                        at.from,
                                    );
                                });
                                substitute(run)?
                            }
                        }
                    }
                    _ => {
                        // ISO 32000-2 Table 103 gives no reading of a name the resources do not
                        // hold; gs paints with Helvetica at the operand's size.
                        run.marking(&[Param::Font], "font", |run| {
                            run.drawn_repair(
                                format!("{NO_FONT}{}{NO_FONT_END}", quoted(resource.as_bytes())),
                                at.from,
                            );
                        });
                        substitute(run)?
                    }
                };
            let font = match found {
                Ok(font) => font,
                Err(refusal) => {
                    run.marking(&[Param::Font], "font", |run| {
                        run.repair(format!("Tf: {refusal}"), at.from);
                    });
                    return Ok(());
                }
            };
            font_set(run, &font, at.from);
            if let Some(frame) = run.frame_mut() {
                frame.state.text.font = Some(font);
                frame.state.text.size = size;
                frame.state.text.gs.size = size_gs;
            }
            run.emit(name, &ops, at);
            Ok(())
        }
        b"Td" | b"TD" => {
            let Some(args) = run.args(name, &ops, &[Arg::Num; 2], at) else {
                return Ok(());
            };
            let (tx, ty) = (args.first().map_or(0.0, num), args.get(1).map_or(0.0, num));
            let gs = run.gs_values(name, args, at);
            let (gx, gy) = (
                gs.first().copied().unwrap_or(0.0),
                gs.get(1).copied().unwrap_or(0.0),
            );
            move_line(run, [tx, ty], [gx, gy], name == b"TD");
            run.emit(name, &ops, at);
            Ok(())
        }
        b"Tm" => {
            let Some(args) = run.args(name, &ops, &[Arg::Num; 6], at) else {
                return Ok(());
            };
            let mut m = [0.0; 6];
            for (slot, value) in m.iter_mut().zip(args) {
                *slot = num(value);
            }
            let mut gs = [0.0; 6];
            for (slot, value) in gs.iter_mut().zip(run.gs_values(name, args, at)) {
                *slot = value;
            }
            if let Some(frame) = run.frame_mut() {
                if let Some(object) = &mut frame.text {
                    object.moved = Clauses::default();
                }
                let text = &mut frame.state.text;
                text.matrix = Matrix::read(m, gs);
                text.line = text.matrix;
                text.known = true;
            }
            run.emit(name, &ops, at);
            Ok(())
        }
        b"T*" => {
            run.args(name, &ops, &[], at);
            next_line(run);
            run.emit(name, &ops, at);
            Ok(())
        }
        b"Tj" => {
            if run.args(name, &ops, show_kinds(name), at).is_none() {
                return Ok(());
            }
            show(run, name, ops, at)
        }
        b"'" => {
            if run.args(name, &ops, show_kinds(name), at).is_none() {
                return Ok(());
            }
            next_line(run);
            show(run, name, ops, at)
        }
        b"\"" => {
            let Some(args) = run.args(name, &ops, show_kinds(name), at) else {
                return Ok(());
            };
            let (aw, ac) = (args.first().map_or(0.0, num), args.get(1).map_or(0.0, num));
            let gs = run.gs_values(name, args.get(..2).unwrap_or_default(), at);
            if let Some(frame) = run.frame_mut() {
                let text = &mut frame.state.text;
                text.word_spacing = aw;
                text.char_spacing = ac;
                text.gs.word_spacing = gs.first().map_or(0.0, |v| *v as f32);
                text.gs.char_spacing = gs.get(1).map_or(0.0, |v| *v as f32);
            }
            // Its two values are set as written: their marks end before its own show.
            for param in [Param::WordSpace, Param::CharSpace] {
                if !run.raised.contains(&param) {
                    run.unraise(param);
                }
            }
            next_line(run);
            show(run, name, ops, at)
        }
        b"TJ" => {
            let Some(args) = run.args(name, &ops, show_kinds(name), at) else {
                return Ok(());
            };
            let Some(Object::Array(items)) = args.first() else {
                return Ok(());
            };
            if bad_item(items) {
                // Where that stop ends the page content, gs first shows the items before the bad
                // one.
                //
                //
                //
                let first = items
                    .iter()
                    .position(|item| bad_item(std::slice::from_ref(item)));
                let head = first.filter(|first| *first > 0 && shows_before_bad(run));
                if let Some(first) = head {
                    let before = items.get(..first).unwrap_or_default().to_vec();
                    show(run, name, vec![Object::Array(before)], at)?;
                }
                // Left out in part only where the items before the bad one are shown.
                let omit = match head {
                    Some(_) => Omit::part(Painted::Text, "operands"),
                    None => Omit::whole(Painted::Text, "operands"),
                };
                run.omitting(Some(omit.bounds(Bounds::None)), |run| {
                    run.stop_repair(TJ_ITEM, at.from);
                });
                return Ok(());
            }
            show(run, name, ops, at)
        }
        _ => Ok(()),
    }
}

/// The operand kinds of a text-showing operator (`Tj`, `'`, `TJ`, `"`), empty for any other name:
/// one list for the check inside a text object and the one outside it (`ops::show_fault`).
pub(crate) fn show_kinds(name: &[u8]) -> &'static [Arg] {
    match name {
        b"Tj" | b"'" => &[Arg::Str],
        b"TJ" => &[Arg::Array],
        b"\"" => &[Arg::Num, Arg::Num, Arg::Str],
        _ => &[],
    }
}

/// The note of a `TJ` array with an item that is neither a string nor a number.
pub(crate) const TJ_ITEM: &str =
    "TJ with an element that is neither a string nor a number: skipped";

/// Whether a `TJ` with an item that is neither a string nor a number shows the items before it,
/// then ends the page content: only where that is measured — [`Run::stop_repair`] ends the page
/// content here ([`Run::cuts_here`]), no Type 3 glyph procedure and no annotation appearance in
/// the frame stack, and the show is drawn at once (a current font that is not a Type 3 one, no
/// pattern colour, whose cells would run first). Elsewhere nothing of the array is shown, as
/// before.
fn shows_before_bad(run: &Run<'_, '_>) -> bool {
    if !run.cuts_here()
        || run
            .frames
            .iter()
            .any(|frame| matches!(frame.level, Level::Glyph | Level::Annotation))
    {
        return false;
    }
    let Some(frame) = run.frame() else {
        return false;
    };
    let state = &frame.state;
    state
        .text
        .font
        .as_ref()
        .is_some_and(|font| font.type3.is_none())
        && state.fill.pattern.is_none()
        && state.stroke.pattern.is_none()
}

/// Whether a `TJ` array has an item that is neither a string nor a number.
pub(crate) fn bad_item(items: &[Object]) -> bool {
    items
        .iter()
        .any(|item| !matches!(item, Object::Str(_)) && number(item).is_none())
}

/// The font features at `Tf` (R1, 'Fonts at Tf').
/// The census features and the font note at setting: `Tf` and the `/Font` of ExtGState (one
/// mechanism for both).
pub(crate) fn font_set(run: &mut Run<'_, '_>, font: &Font, at: usize) {
    font_features(run, font);
    for (code, text) in &font.notes {
        // gs does not stop on the CMap repairs of a Type0 font; the Type 3 `/BaseEncoding` one
        // refuses under the stop variant.
        if *code == "pdf.gs_repair" && font.kind == FontKind::Type0 {
            run.drawn_repair(text.clone(), at);
        } else {
            run.note(code, text.clone(), at);
        }
    }
}

fn font_features(run: &mut Run<'_, '_>, font: &Font) {
    let mut add = |feature| run.memo.feature(feature);
    match font.kind {
        FontKind::Type1 => add(Feature::TextType1),
        // An embedded MMType1 is drawn as Type 1 (with masters too), a non-embedded one is
        // substituted as Type 1; no reading produces `Feature::TextMMType1` any more.
        //
        FontKind::MMType1 => add(Feature::TextType1),
        FontKind::TrueType => add(Feature::TextTrueType),
        FontKind::Type3 => add(Feature::TextType3),
        FontKind::Type0 => add(match &font.cmap {
            Some(CMapKind::IdentityH) => Feature::TextType0Identity,
            Some(CMapKind::IdentityV) => Feature::TextType0Vertical,
            Some(CMapKind::Predefined(_)) => Feature::TextType0Predefined,
            _ => Feature::TextType0Stream,
        }),
    }
    // The render refuses a font with an unknown or broken CMap (R5): so does the census.
    if font.cmap_refusal().is_some() {
        add(Feature::TextType0CMapRefused);
    }
    if font.program_widths() {
        add(Feature::FontProgramMetrics);
    }
    if !font.embedded {
        add(Feature::TextUnembedded);
    }
}

/// The font of the dictionary `value` with the run memory by the place of the dictionary: an
/// indirect one by number, under however many names it stands; a direct one by the place of the
/// entry. The index of `/W` and `/Widths` is built once per font.
pub(crate) fn font_of(
    run: &mut Run<'_, '_>,
    value: Value,
    place: Place,
) -> Result<Result<Arc<Font>, Unloaded>, Error> {
    if let Some(found) = run.cache.fonts.get(&place) {
        return Ok(found.clone());
    }
    let holder = Some(value.holder());
    loaded(run, value, place, holder)
}

/// What an operator that sets a font gets ([`set_of`]).
pub(crate) enum Setting {
    Font(Arc<Font>),
    /// A Type 0 font of an unknown CMap, for a sink of [`crate::Sink::draws_broken_cmaps`]: the
    /// fault with its clause. What is drawn is the operator's.
    UnknownCMap(String),
    Refused(Unloaded),
}

/// The font of the dictionary `value` ([`font_of`]) for `Tf` and the `/Font` of ExtGState.
pub(crate) fn set_of(run: &mut Run<'_, '_>, value: Value, place: Place) -> Result<Setting, Error> {
    let found = font_of(run, value, place)?;
    if let Some((fault, clause)) = unknown_cmap(run, &found) {
        return Ok(Setting::UnknownCMap(format!(
            "{fault} (ISO 32000-2 {clause})"
        )));
    }
    Ok(match found {
        Ok(font) => Setting::Font(font),
        Err(refusal) => Setting::Refused(refusal),
    })
}

/// The unknown CMap of a font loaded for a sink of [`crate::Sink::draws_broken_cmaps`], with the
/// clause of ISO 32000-2 it breaks: the name of `/Encoding`, or the one the body of its stream bases
/// itself on. `None` for every other font, refusal and sink.
pub(crate) fn unknown_cmap<'f>(
    run: &Run<'_, '_>,
    found: &'f Result<Arc<Font>, Unloaded>,
) -> Option<(&'f CMapFault, &'static str)> {
    let fault = match found {
        Ok(font) => font.cmap_fault()?,
        Err(Unloaded::CMap(fault)) => fault,
        Err(Unloaded::Other(_)) => return None,
    };
    let clause = match fault.kind {
        CMapFaultKind::UnknownName => "9.7.5.2",
        CMapFaultKind::UnknownBase => "9.7.5.3",
        _ => return None,
    };
    run.draws_broken_cmaps().then_some((fault, clause))
}

/// The font of a `Tf` whose name is not found, a non-embedded Type 1 `/Helvetica` with
/// `/WinAnsiEncoding` and no `/Widths`, as gs paints it. Its dictionary is the direct `/F` of the
/// page `/Resources /Font` of [`substitute_pdf`], opened only when the run has not loaded it yet
/// ([`Place::Substitute`], one entry per run) and dropped after: the [`Value`] holds its object.
/// The dictionary has direct values only, so nothing in it resolves against the document of the
/// page; being direct, it has no object number (`value.id()` is `None`) a consumer could take for
/// one of the document.
///
fn substitute(run: &mut Run<'_, '_>) -> Result<Result<Arc<Font>, Unloaded>, Error> {
    if let Some(found) = run.cache.fonts.get(&Place::Substitute) {
        return Ok(found.clone());
    }
    let doc = Document::open(Bytes::from(substitute_pdf()), &Limits::default())?;
    let found = doc.value(ObjId::new(3, 0))?.and_then(|page| {
        page.key(b"Resources")
            .and_then(|resources| resources.key(b"Font"))
            .and_then(|fonts| fonts.key(b"F"))
    });
    let Some(value) = found else {
        return Ok(Err("the substitute font dictionary is missing".into()));
    };
    // The holder belongs to the in-memory PDF, not to the document of the page.
    loaded(run, value, Place::Substitute, None)
}

impl Font {
    /// Whether the font stands in for a `Tf` whose name is not found: a repair of the rendering,
    /// no font of the document. Consumers outside rendering skip it (`ifpdf info`, the PDF/A font
    /// check, the font scan of embedding).
    pub fn stands_in(&self) -> bool {
        self.place == Place::Substitute
    }
}

//
//
fn substitute_pdf() -> Vec<u8> {
    const OBJECTS: [&str; 3] = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1 1] /Resources << /Font << /F << /Type \
         /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >> >> >> >>",
    ];
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::with_capacity(OBJECTS.len());
    for (index, object) in OBJECTS.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{object}\nendobj\n", index + 1).as_bytes());
    }
    let xref = out.len();
    let size = OBJECTS.len() + 1;
    out.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f\r\n").as_bytes());
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n\r\n").as_bytes());
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    out
}

/// The note of a `Tf` whose name the resources do not hold, before and after the name.
const NO_FONT: &str = "Tf: resource /Font /";
const NO_FONT_END: &str = " not found: Helvetica with WinAnsiEncoding";

/// The note of a font whose program has a filter that is not read, before and after the name.
const UNREAD: &str = "font program with filter /";
const UNREAD_END: &str = ": read as not embedded";

/// Whether `warning` is a drawn `pdf.gs_repair` note that changes no text operator: a `Tf` whose
/// name the resources do not hold, its shows drawn in Helvetica; a font whose program has a filter
/// that is not read; an annotation `/Rect` of zero width or height, beside the text of its
/// appearance. A converter that refuses a repair inside a text object may let these pass.
pub fn keeps_text(warning: &ifpdf_model::Warning) -> bool {
    let text = warning.text.as_str();
    warning.code == "pdf.gs_repair"
        && (text == crate::ops::ZERO_RECT
            || text.starts_with(NO_FONT) && text.ends_with(NO_FONT_END)
            || text.starts_with(UNREAD) && text.ends_with(UNREAD_END))
}

/// The note of a font whose program has a filter that is not read.
fn unread(font: &Font) -> Option<String> {
    font.unread
        .as_ref()
        .map(|filter| format!("{UNREAD}{}{UNREAD_END}", quoted(filter)))
}

/// A show is drawn in `font`: the repairs of the font itself wait for it. The font's notes are given
/// where it is loaded or set, once for all its shows: its program was not read ([`unread`]), an
/// entry of its CMap or of its `/Encoding` was dropped or replaced.
fn mend_font(run: &mut Run<'_, '_>, font: &Font) {
    if !run.takes_repairs || font.unread.is_none() && font.notes.is_empty() {
        return;
    }
    const FAMILY: &str = "ISO 32000-2 9.4.3";
    if let Some(text) = unread(font) {
        run.mend_own("font", FAMILY, "pdf.gs_repair", &text);
    }
    for (code, text) in &font.notes {
        // The other notes tell how a value is read, or are of a font that is not drawn.
        if *code == "pdf.gs_repair" || text.starts_with("CMap entries dropped (") {
            run.mend_own("font", FAMILY, code, text);
        }
    }
}

//
//
fn loaded(
    run: &mut Run<'_, '_>,
    value: Value,
    place: Place,
    holder: Option<ObjId>,
) -> Result<Result<Arc<Font>, Unloaded>, Error> {
    let unmapped = run.draws_broken_cmaps();
    let found = crate::font::load(&mut run.memo, value, place.clone(), unmapped)?.map(Arc::new);
    // Once for the font in the run, at the operator that loads it.
    if let Some(text) = found.as_ref().ok().and_then(|font| unread(font)) {
        let at = run.frame().map_or(0, |frame| frame.current);
        run.drawn_repair(text, at);
    }
    let weight = match &found {
        Ok(font) => font.weight(),
        Err(refusal) => refusal.text().len(),
    };
    run.memo.retain(ENTRY + weight, holder)?;
    run.cache.fonts.insert(place, found.clone());
    Ok(found)
}

/// `BT` and an implicit `BT` (§11.2): the text object, Tm and Tlm are identity.
fn begin_text(run: &mut Run<'_, '_>) {
    if let Some(frame) = run.frame_mut() {
        if frame.text.is_none() {
            frame.text = Some(TextObject::default());
        }
        if let Some(object) = &mut frame.text {
            object.moved = Clauses::default();
        }
        let text = &mut frame.state.text;
        text.matrix = Matrix::IDENTITY;
        text.line = Matrix::IDENTITY;
        text.known = true;
    }
}

/// `Td`/`TD`: a new line; the shift is exact and by the gs reading.
fn move_line(run: &mut Run<'_, '_>, [tx, ty]: [f64; 2], [gx, gy]: [f64; 2], leading: bool) {
    if let Some(frame) = run.frame_mut() {
        // Tm from Tlm: the position is the same as gs's again.
        if let Some(object) = &mut frame.text {
            object.moved = Clauses::default();
        }
        let text = &mut frame.state.text;
        if leading {
            text.leading = -ty;
            text.gs.leading = -(gy as f32);
        }
        text.line = Matrix::read([1.0, 0.0, 0.0, 1.0, tx, ty], [1.0, 0.0, 0.0, 1.0, gx, gy])
            .then(&text.line);
        text.matrix = text.line;
        text.known = true;
    }
}

/// `T*`.
pub(crate) fn next_line(run: &mut Run<'_, '_>) {
    let (leading, gs) = run.frame().map_or((0.0, 0.0), |frame| {
        (frame.state.text.leading, frame.state.text.gs.leading)
    });
    move_line(run, [0.0, -leading], [0.0, -f64::from(gs)], false);
    // Table 103: the leading is used here only, so a wrong one leaves a wrong position.
    if let Some(mark) = run.held_mark(Param::Leading) {
        run.raise(Param::TextMatrix, &mark);
    }
}

/// The end of a text object (`ET`): the text clip, if mode 4–7 was set.
pub(crate) fn close_text(run: &mut Run<'_, '_>, at: usize) -> Result<(), Error> {
    end_text(run, at, false)
}

/// The end of a text object; `implicit`: an implicit `ET` at a change of `Tr` 4–7 → 0–3 inside `BT`
/// (the input violates ISO 32000-1 §9.3.6; we read as gs does).
fn end_text(run: &mut Run<'_, '_>, at: usize, implicit: bool) -> Result<(), Error> {
    let Some(frame) = run.frame_mut() else {
        return Ok(());
    };
    let Some(text) = frame.text.take() else {
        return Ok(());
    };
    let clipping = text.clipping || frame.state.text.render >= 4;
    if !clipping {
        return Ok(());
    }
    let parent = frame.state.clip.clone();
    let flatness = frame.state.flatness;
    let count = text.clip.len();
    if count > 0 && run.drops(Dropped::TextClip) {
        // `Force::drop_text`: the glyphs shown in a clipping mode are not there, and
        // the clip they leave is empty (a text clip without glyphs clips everything).
        run.memo.feature(Feature::TextClip);
        return run.push_clip(
            Clip::Text {
                parent,
                glyphs: Arc::from(Vec::new()),
                flatness,
                implicit,
            },
            0,
        );
    }
    if count == 0 {
        run.memo.feature(Feature::TextClipEmpty);
        if !implicit {
            // ISO 32000-1 §9.3.6: 'If no glyphs are shown … no clipping shall occur'; gs clips
            // everything: the standard is stronger than gs. Type 3 glyphs do not go into the clip
            // (§9.3.6: for Type 3 only mode 3 acts).
            //
            by_standard(run, CLIP_EMPTY);
            return Ok(());
        }
        run.reading(
            "implicit ET on a Tr change: text clipping without glyphs clips everything",
            at,
        );
    }
    run.memo.feature(Feature::TextClip);
    let glyphs: Arc<[(Arc<Font>, Glyph)]> = text.clip.into_arc();
    run.push_clip(
        Clip::Text {
            parent,
            glyphs,
            flatness,
            implicit,
        },
        count,
    )
}

/// The matrix of the string parameters [fs·Th 0 0 fs 0 Ts]: exact and by the gs reading
/// (§9.4.4).
fn params(text: &crate::state::TextState) -> Matrix {
    let th = text.gs.scale / 100.0;
    Matrix {
        exact: [
            text.size * text.scale / 100.0,
            0.0,
            0.0,
            text.size,
            0.0,
            text.rise,
        ],
        gs: [text.gs.size * th, 0.0, 0.0, text.gs.size, 0.0, text.gs.rise],
    }
}

/// Start showing text.
fn show(run: &mut Run<'_, '_>, name: &[u8], operands: Vec<Object>, at: At) -> Result<(), Error> {
    let Some(frame) = run.frame() else {
        return Ok(());
    };
    let Some(font) = frame.state.text.font.clone() else {
        // Table 103 gives the font no initial value; gs draws the page without the show and does
        // not move.
        run.omitting(
            Some(Omit::whole(Painted::Text, "font").bounds(Bounds::None)),
            |run| {
                run.drawn_repair(format!("{} without a font: skipped", quoted(name)), at.from);
            },
        );
        return Ok(());
    };
    let outside = frame.text.is_none().then(|| first_string(&operands));
    if frame.state.text.size == 0.0 || frame.state.text.scale == 0.0 {
        let Some(last) = outside else {
            return show_zero(run, &font, name, &operands, usize::MAX, at);
        };
        // The show outside does not move.
        let before = (frame.state.text.matrix, frame.state.text.known);
        open_outside(run);
        show_zero(run, &font, name, &operands, last, at)?;
        return close_outside(run, before, at.from);
    }
    if outside.is_some() {
        open_outside(run);
    }
    // The `/Widths` width of a Type 1 and CFF program goes through FontMatrix (§13).
    let program = if font.type3.is_none() && font.single_byte() && !font.program_widths() {
        run.sink.font_matrix(&font)
    } else {
        None
    };
    // The program width of a Type 1 substitute goes by gs's own arithmetic.
    let substitute = if font.type3.is_none() && font.single_byte() && font.program_widths() {
        run.sink.substitute_type1(&font)
    } else {
        None
    };
    let Some(frame) = run.frame() else {
        return Ok(());
    };
    let text = &frame.state.text;
    let before = (text.matrix, text.known);
    let chain = text.known.then(|| {
        let matrix = params(text).then(&text.matrix).then(&frame.state.ctm).gs;
        Chain {
            matrix,
            point: [f64::from(matrix[4]), f64::from(matrix[5])],
            program,
            substitute,
        }
    });
    resume(
        run,
        Show {
            font,
            item: 0,
            byte: 0,
            name: name.to_vec(),
            operands,
            at,
            batch: Vec::new(),
            weight: None,
            chain,
            before,
            stroke_late: None,
            outside,
            outer: None,
            told: false,
        },
    )
}

/// The records of the show's own before its first batch is painted, once per show: a colour the
/// converter refuses (a Cal fault, Table 63), or a pattern a skipped `scn` left out. What the show
/// uses of the state, for the records after the paint; None: it told already, paints nothing or is
/// left out whole. A Type 3 glyph's own paints birth theirs.
fn tell(run: &mut Run<'_, '_>, show: &mut Show) -> Result<Option<Use>, Error> {
    if show.font.type3.is_some() || std::mem::replace(&mut show.told, true) {
        return Ok(None);
    }
    let render = run.frame().map_or(3, |frame| frame.state.text.render);
    let (fill, stroke) = (
        matches!(render, 0 | 2 | 4 | 6),
        matches!(render, 1 | 2 | 5 | 6),
    );
    if !fill && !stroke {
        return Ok(None);
    }
    let bounds = || show.bounds();
    let whole = run.cal_record(Painted::Text, fill, stroke, (bounds, None), show.at.from)?;
    Ok((!whole).then_some(Use::Show { fill, stroke }))
}

/// The index of the first string among the elements of a show: a `TJ` outside a text object shows
/// the numbers before it and that string, nothing after it (`s1118_last`, `n_t3`, `n_cid`). No
/// string: every element.
fn first_string(operands: &[Object]) -> usize {
    let items = match operands.last() {
        Some(Object::Array(items)) => items.as_slice(),
        Some(last) => std::slice::from_ref(last),
        None => &[],
    };
    items
        .iter()
        .position(|item| matches!(item, Object::Str(_)))
        .unwrap_or(usize::MAX)
}

/// A show outside a text object runs in a text object of its own, so that its glyphs in a
/// clipping mode clip what follows as a text object holding only that show would at its `ET`.
///
fn open_outside(run: &mut Run<'_, '_>) {
    if let Some(frame) = run.frame_mut() {
        frame.text = Some(TextObject::default());
    }
}

/// The end of a show outside a text object: the text matrix and whether the position is known are
/// as before the show, gs does not move them (`s1118_last`, `t_lead_after_start`); the text object
/// of [`open_outside`] ends as at `ET`.
///
fn close_outside(run: &mut Run<'_, '_>, before: (Matrix, bool), at: usize) -> Result<(), Error> {
    if let Some(frame) = run.frame_mut() {
        (frame.state.text.matrix, frame.state.text.known) = before;
    }
    end_text(run, at, false)
}

/// A show at font size 0 or `Tz 0`, every font kind: ISO 32000-2 Table 103, 'Zero sized text shall
/// not mark or clip any pixels'. No glyph is painted, enters the text clip or goes to the sink, and
/// no Type 3 glyph procedure runs; the position moves by §9.4.4 per code: horizontally ((w0 −
/// Tj/1000)·Tfs + Tc + Tw)·Th, vertically (w1 − Tj/1000)·Tfs + Tc + Tw, `Tw` only for a one-byte
/// code 32 (§9.3.3). With Tfs = 0 or Th = 0 the horizontal width term is 0, so only the vertical
/// move at `Tz 0` reads a width. gs shows nothing and does not move: a later glyph of the text
/// object after a non-zero move gets [`ZERO_ADVANCE`]. `last`: the index of the last element read
/// ([`first_string`] outside a text object).
fn show_zero(
    run: &mut Run<'_, '_>,
    font: &Arc<Font>,
    name: &[u8],
    operands: &[Object],
    last: usize,
    at: At,
) -> Result<(), Error> {
    let visible = run.visible();
    let vertical = font.vertical();
    let items = match operands.last() {
        Some(Object::Array(items)) => items.as_slice(),
        Some(last) => std::slice::from_ref(last),
        None => &[],
    };
    let items = items.get(..=last).unwrap_or(items);
    let Some(frame) = run.frame() else {
        return Ok(());
    };
    let text = &frame.state.text;
    let (size, th, tc, tw) = (
        text.size,
        text.scale / 100.0,
        text.char_spacing,
        text.word_spacing,
    );
    let g = &text.gs;
    let (size_gs, th_gs, tc_gs, tw_gs) = (
        f64::from(g.size),
        f64::from(g.scale) / 100.0,
        f64::from(g.char_spacing),
        f64::from(g.word_spacing),
    );
    // The move along the writing direction: exact and by the gs reading of the numbers.
    let (mut exact, mut gs) = (0.0_f64, 0.0_f64);
    let mut known = true;
    for item in items {
        let Object::Str(bytes) = item else {
            // A `TJ` number: −Tj/1000·Tfs·Th horizontally (0 here), −Tj/1000·Tfs vertically.
            if vertical && let Some(adjust) = number(item) {
                let gs_adjust = gs_number(item).map_or(adjust, |(v, _)| v);
                exact -= adjust / 1000.0 * size;
                gs -= gs_adjust / 1000.0 * size_gs;
            }
            continue;
        };
        let mut rest: &[u8] = bytes;
        while !rest.is_empty() {
            let next = font.next_code(rest);
            rest = rest.get(next.len.max(1)..).unwrap_or_default();
            if next.partial {
                run.content("incomplete code of a Type0 string: CID 0", at.from);
            }
            if next.by_standard {
                by_standard(run, CMAP_CODE);
            }
            let space = !next.partial && next.len == 1 && next.raw == 32;
            let (spacing, spacing_gs) = if space {
                (tc + tw, tc_gs + tw_gs)
            } else {
                (tc, tc_gs)
            };
            if !vertical {
                exact += spacing * th;
                gs += spacing_gs * th_gs;
                continue;
            }
            // Vertically w1·Tfs, which only `Tz 0` at a non-zero size reads.
            let w1 = if size == 0.0 {
                Some((0.0, 0.0))
            } else {
                width_of(run, font, next.code, !visible)
                    .and_then(|(w0, _)| font.vmetrics(next.code, w0))
                    .map(|v| {
                        (
                            v.w1y.exact / 1000.0 * size,
                            f64::from(v.w1y.gs) / 1000.0 * size_gs,
                        )
                    })
            };
            match w1 {
                Some((w, w_gs)) => {
                    exact += w + spacing;
                    gs += w_gs + spacing_gs;
                }
                None => known = false,
            }
        }
    }
    if let Some(frame) = run.frame_mut() {
        let text = &mut frame.state.text;
        if exact != 0.0 || gs != 0.0 {
            let (by, by_gs) = if vertical {
                (
                    [1.0, 0.0, 0.0, 1.0, 0.0, exact],
                    [1.0, 0.0, 0.0, 1.0, 0.0, gs],
                )
            } else {
                (
                    [1.0, 0.0, 0.0, 1.0, exact, 0.0],
                    [1.0, 0.0, 0.0, 1.0, gs, 0.0],
                )
            };
            text.matrix = Matrix::read(by, by_gs).then(&text.matrix);
            if let Some(object) = &mut frame.text
                && exact != 0.0
            {
                object.moved.insert(if visible {
                    ZERO_ADVANCE
                } else {
                    HIDDEN_ADVANCE
                });
            }
        }
        if !known {
            text.known = false;
        }
    }
    run.emit(name, operands, at);
    Ok(())
}

/// Hand a batch of glyphs to the sink. A tiling pattern fill (not Type 3, visible text, `Tr` 0, 2,
/// 4, 6): the cell comes after the batch: the reply hands it over, the show continues after the
/// tiles ([`defer`]). For `Tr` 2, 6 the batch is first drawn by the fill (`Tr` 0), the stroke after
/// the tiles (`Show::stroke_late`). A tiling pattern stroke (`Tr` 1, 2, 5, 6): the stroke cell
/// after the drawing of the batch stroke: here, if the batch fill is not a tile, otherwise after
/// `stroke_late` ([`resume`]).
fn flush<'d>(run: &mut Run<'_, 'd>, show: &mut Show) -> Result<Option<Cell<'d>>, Error> {
    if show.batch.is_empty() {
        return Ok(None);
    }
    let visible = run.visible();
    let mut render = None;
    if visible && let Some(frame) = run.frame() {
        let r = frame.state.text.render;
        render = Some(r);
        let fill = matches!(r, 0 | 2 | 4 | 6).then(|| frame.state.fill.clone());
        let stroke = matches!(r, 1 | 2 | 5 | 6).then(|| frame.state.stroke.clone());
        for color in fill.into_iter().chain(stroke) {
            run.color_features(&color)?;
        }
    }
    // `Force`: dropped text paints nothing and runs no tiling cell.
    if run.drops(Dropped::Text {
        type3: show.font.type3.is_some(),
    }) {
        show.batch.clear();
        return Ok(None);
    }
    let own = show.font.type3.is_none();
    let outer = (own && (crate::ops::has_tiling(run, false) || crate::ops::has_tiling(run, true)))
        .then(|| show.outer(run));
    let cell = match (render, &outer) {
        (Some(0 | 2 | 4 | 6), Some(outer)) => crate::ops::fill_cell(run, outer),
        _ => None,
    };
    let split = cell.is_some() && matches!(render, Some(2 | 6));
    let stroke = match (render, &outer) {
        (Some(1 | 2 | 5 | 6), Some(outer)) if !split => crate::ops::stroke_cell(run, outer),
        _ => None,
    };
    let spans: Vec<_> = run.span(show.at).into_iter().collect();
    let font = show.font.clone();
    let uses = tell(run, show)?;
    let batch = PaintKind::Text {
        font: &font,
        glyphs: &show.batch,
    };
    let painted = if split {
        with_render(run, 0, |run| run.paint(batch, &spans))
    } else {
        run.paint(batch, &spans)
    };
    if painted && let Some(uses) = uses {
        run.mend_colours(uses);
        mend_font(run, &font);
    }
    if painted
        && let Some(uses) = uses
        && run.under_mark()
    {
        let omit = Omit::part(Painted::Text, "").bounds(Bounds::Page(show.bounds()));
        let seen = outer.as_ref().map(|outer| outer.occurrence);
        run.state_repairs(&omit, uses, seen, show.at.from);
    }
    if split {
        show.stroke_late = Some(std::mem::take(&mut show.batch));
    } else {
        show.batch.clear();
    }
    Ok(cell.or(stroke))
}

/// Drawing with the mode `Tr` `render` for the time `f` (the fill and the stroke of `Tr` 2, 6 with
/// a tiling pattern separately).
fn with_render<'d, T>(
    run: &mut Run<'_, 'd>,
    render: u8,
    f: impl FnOnce(&mut Run<'_, 'd>) -> T,
) -> T {
    let saved = run.frame_mut().map(|frame| {
        let was = frame.state.text.render;
        frame.state.text.render = render;
        was
    });
    let done = f(run);
    if let Some(was) = saved
        && let Some(frame) = run.frame_mut()
    {
        frame.state.text.render = was;
    }
    done
}

/// The tiles of the cell `cell` after the batch, then the rest of the show `show`.
fn defer<'d>(run: &mut Run<'_, 'd>, mut cell: Cell<'d>, mut show: Show) -> Result<(), Error> {
    let (items, weight) = *show.weight.get_or_insert_with(|| {
        show.operands
            .iter()
            .map(crate::read::measure)
            .fold((0, 0), |sum, one| (sum.0 + one.0, sum.1 + one.1))
    });
    run.deferred.0 += items;
    run.deferred.1 += weight;
    cell.then = Some(crate::ops::Then::Show(Box::new(show)));
    if let Some(frame) = run.frame_mut() {
        frame.cont = Some(Cont::Cells(vec![cell]));
    }
    Ok(())
}

/// The stroke of a `Tr` 2, 6 batch after the tiles of its fill (`Tr` 1). `true`: there was a batch.
fn stroke_late(run: &mut Run<'_, '_>, show: &mut Show) -> bool {
    let Some(batch) = show.stroke_late.take() else {
        return false;
    };
    let spans: Vec<_> = run.span(show.at).into_iter().collect();
    let font = show.font.clone();
    with_render(run, 1, |run| {
        run.paint(
            PaintKind::Text {
                font: &font,
                glyphs: &batch,
            },
            &spans,
        );
    });
    true
}

/// Where the code width comes from (§10.2 item 1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    /// The `/Widths` of a simple font.
    Widths,
    /// `/W`, `/DW` CIDFont.
    Cid,
    /// The font program (sink).
    Program,
}

/// The code width and its path (§10.2 item 1). `None`: unknown. The program (sink) is asked for
/// also by a hidden show: it shifts the position too (ISO 32000-1 §8.11.3.1).
///
fn width_of(
    run: &mut Run<'_, '_>,
    font: &Arc<Font>,
    code: u32,
    hidden: bool,
) -> Option<(Num, Source)> {
    match font.raw_width(code) {
        Width::Widths(w) => Some((w, Source::Widths)),
        Width::Cid(w) => Some((w, Source::Cid)),
        Width::Program if font.type3.is_none() => run.sink.width(font, code, hidden).map(|w| {
            (
                Num {
                    exact: w,
                    gs: w as f32,
                },
                Source::Program,
            )
        }),
        Width::Program | Width::Unknown => None,
    }
}

/// The shift of the gs chain after a glyph in 24.8. A Type 3 width goes by the standard
/// ([`Font::width`]), by the length of its vector in gs mode alone.
#[allow(clippy::too_many_arguments)]
fn gs_advance(
    chain: &Chain,
    font: &Font,
    text: &crate::state::TextState,
    raw: Num,
    widths: bool,
    vertical: Option<Num>,
    space: bool,
    gs_mode: bool,
) -> [i64; 2] {
    let g = &text.gs;
    let size = f64::from(g.size);
    if let Some(w1y) = vertical {
        let w = (f64::from(w1y.gs) / 1000.0) as f32;
        let a = chain.fixed(0.0, f64::from(w));
        let b = chain.fixed(0.0, extra(text, space));
        return [a[0].saturating_add(b[0]), a[1].saturating_add(b[1])];
    }
    if widths {
        // The `/Widths` width (§26.1): w₀ = f32(W·k), k by type: 1 for Type 3, 0.001 for TrueType,
        // 0.001/|FontMatrix·(1, 0)| (`f64` of `f32`) for Type 1 and CFF; then f32(sign
        // w₀·|w₀·FontMatrix·(1, 0)|): the vector length, both components, the shift in x (for
        // TrueType the FontMatrix is identity). The accuracy: the measurement of step 6 and §26.1
        // by the code.
        let wx = match &font.type3 {
            Some(type3) if !gs_mode => {
                crate::font::horizontal(f64::from(raw.gs), f64::from(type3.matrix_gs[0])) as f32
            }
            Some(type3) => crate::font::type3_width(
                f64::from(raw.gs),
                f64::from(type3.matrix_gs[0]),
                f64::from(type3.matrix_gs[1]),
            ) as f32,
            None => match chain.program {
                Some([a, b]) => {
                    let (a, b) = (f64::from(a), f64::from(b));
                    let k = 0.001 / a.hypot(b);
                    let wk = (f64::from(raw.gs) * k) as f32;
                    crate::font::type3_width(f64::from(wk), a, b) as f32
                }
                None => (f64::from(raw.gs) * 0.001) as f32,
            },
        };
        // `Tc`/fs is a division in `f64` of `f32` values, the sum with the width goes to `f32`
        // (§26.1 item 4); `Tw`/fs at a space is also in `f64` and added without rounding, one
        // conversion (§26.2; the measurement of step 6).
        //
        let w = (f64::from(wx) + f64::from(g.char_spacing) / size) as f32;
        let w = if space {
            f64::from(w) + f64::from(g.word_spacing) / size
        } else {
            f64::from(w)
        };
        chain.fixed(w, 0.0)
    } else {
        let a = match chain.substitute {
            // A Type 1 substitute with FontMatrix·(1, 0) = (0.001, 0) and the width from its
            // program: trunc(256·W·C), C = f32(FontMatrix × M) by the row, W the program
            // width in font units.
            Some([fa, fb]) if fa == 0.001 && fb == 0.0 => {
                let (fa, fb) = (f64::from(fa), f64::from(fb));
                let [xx, xy, yx, yy] = chain.linear();
                let c = [
                    f64::from((fa * xx + fb * yx) as f32),
                    f64::from((fa * xy + fb * yy) as f32),
                ];
                let w = f64::from(raw.gs);
                c.map(|c| (256.0 * w * c).trunc() as i64)
            }
            _ => {
                let w = (f64::from(raw.gs) / 1000.0) as f32;
                chain.fixed(f64::from(w), 0.0)
            }
        };
        let b = chain.fixed(extra(text, space), 0.0);
        [a[0].saturating_add(b[0]), a[1].saturating_add(b[1])]
    }
}

/// The shift of the gs chain after a CIDFontType0 glyph with a `/W` width, in 24.8: the width W as
/// gs read it (a real number in `f32`; §25.1 item 1: the value is stored in `double`), back through
/// N = M⁻¹ (`f32`): gx = f32(W·N.xx/1000), gy = f32(W·N.xy/1000); forward by the symbol matrix C =
/// f32(M × S) with truncation by terms; `Tc` and `Tw` as a separate vector (d, 0) through S, d =
/// Tc/fs + Tw/fs in `f64` (§25.1 item 7).
fn cid_advance(
    chain: &Chain,
    text: &crate::state::TextState,
    raw: Num,
    m: [f32; 4],
    space: bool,
) -> [i64; 2] {
    let [gx, gy] = cid_back(raw.gs, m);
    let [s0, s1, s2, s3] = chain.linear();
    let [m0, m1, m2, m3] = m.map(f64::from);
    let c = [
        f64::from((m0 * s0 + m1 * s2) as f32),
        f64::from((m0 * s1 + m1 * s3) as f32),
        f64::from((m2 * s0 + m3 * s2) as f32),
        f64::from((m2 * s1 + m3 * s3) as f32),
    ];
    let t = |p: f64| (p * 256.0).trunc() as i64;
    let (gx, gy) = (f64::from(gx), f64::from(gy));
    let a = [
        t(gx * c[0]).saturating_add(if c[2] != 0.0 { t(gy * c[2]) } else { 0 }),
        t(gy * c[3]).saturating_add(if c[1] != 0.0 { t(gx * c[1]) } else { 0 }),
    ];
    let b = chain.fixed(extra(text, space), 0.0);
    [a[0].saturating_add(b[0]), a[1].saturating_add(b[1])]
}

/// The width W of a CIDFontType0 glyph as gs read it, back through N = M⁻¹: gx =
/// f32(W·N.xx/1000), gy = f32(W·N.xy/1000).
fn cid_back(w: f32, m: [f32; 4]) -> [f32; 2] {
    let n = inverse(m);
    let w = f64::from(w);
    [
        (w * f64::from(n[0]) / 1000.0) as f32,
        (w * f64::from(n[1]) / 1000.0) as f32,
    ]
}

/// The gx of a glyph of a CIDFontType0 drawn with a CFF program whose matrix M = FD × CIDFont
/// (xx, xy, yx, yy) is `m`, the value the gs chain advances the glyph by: the `/W` or `/DW`
/// width of `code` back through M⁻¹ in `f32`. `None` unless the font has CID widths. Read-only:
/// the interpreter's own advance takes the same function.
pub fn cid_gx(font: &Font, code: u32, m: [f32; 4]) -> Option<f32> {
    match font.raw_width(code) {
        Width::Cid(w) => Some(cid_back(w.gs, m)[0]),
        _ => None,
    }
}

/// The inverse of the linear part of M in `f32`: for a diagonal one f32(1/xx), f32(1/yy);
/// otherwise det = f32(xx·yy) − f32(xy·yx) in `f64`, the elements f32(yy/det), f32(−xy/det),
/// f32(−yx/det), f32(xx/det). A degenerate one gives zeros (width 0).
fn inverse(m: [f32; 4]) -> [f32; 4] {
    let [a, b, c, d] = m;
    if b == 0.0 && c == 0.0 {
        let r = |v: f32| {
            if v == 0.0 {
                0.0
            } else {
                (1.0 / f64::from(v)) as f32
            }
        };
        return [r(a), 0.0, 0.0, r(d)];
    }
    let det = f64::from(a * d) - f64::from(b * c);
    if det == 0.0 || !det.is_finite() {
        return [0.0; 4];
    }
    let e = |v: f64| (v / det) as f32;
    [
        e(f64::from(d)),
        e(-f64::from(b)),
        e(-f64::from(c)),
        e(f64::from(a)),
    ]
}

/// The addition of `Tc` and `Tw` without `/Widths`: Tc/fs + Tw/fs (for a one-byte code 32), each
/// division and the sum in `f64` of the `f32` values of the state.
///
fn extra(text: &crate::state::TextState, space: bool) -> f64 {
    let g = &text.gs;
    let size = f64::from(g.size);
    let tc = f64::from(g.char_spacing) / size;
    if space {
        tc + f64::from(g.word_spacing) / size
    } else {
        tc
    }
}

/// The return of the gs chain to Tm after a string (§10.2 item 6): the current point → the Trm
/// space (`f64`) → a vector through [fs·Th 0 0 fs] × Tm → the addition to Tm.tx, Tm.ty in `f32`.
fn gs_return(text: &mut crate::state::TextState, chain: &Chain) {
    let m = chain.matrix.map(f64::from);
    let det = m[0] * m[3] - m[1] * m[2];
    if det == 0.0 || !det.is_finite() {
        return;
    }
    let (dx, dy) = (chain.point[0] - m[4], chain.point[1] - m[5]);
    let u = (dx * m[3] - dy * m[2]) / det;
    let v = (dy * m[0] - dx * m[1]) / det;
    let line = params(text).then(&Matrix {
        exact: text.matrix.exact,
        gs: text.matrix.gs,
    });
    let [a, b, c, d, ..] = line.gs.map(f64::from);
    let tm = &mut text.matrix.gs;
    tm[4] = (f64::from(tm[4]) + u * a + v * c) as f32;
    tm[5] = (f64::from(tm[5]) + u * b + v * d) as f32;
}

/// Continue the show: glyph after glyph; for a visible Type 3 the glyph region.
pub(crate) fn resume(run: &mut Run<'_, '_>, mut show: Show) -> Result<(), Error> {
    // The stroke of the batch after the fill tiles, then the stroke cell of a tiling pattern (T3).
    if stroke_late(run, &mut show) && crate::ops::has_tiling(run, true) {
        let outer = show.outer(run);
        if let Some(cell) = crate::ops::stroke_cell(run, &outer) {
            return defer(run, cell, show);
        }
    }
    let visible = run.visible();
    let font = show.font.clone();
    let vertical = font.vertical();
    let type3 = font.type3.is_some();
    // `Force::drop_text`: no Type 3 glyph procedure runs.
    let procedure_off = type3 && run.drops(Dropped::Text { type3: true });
    // `Tr` 2, 6 with a tiling pattern fill or stroke goes by glyph: a glyph is filled (tiles) and
    // stroked (tiles) separately, overlaps are as with glyphs one by one (ISO 32000-2 §9.3.6). gs
    // fills the whole batch, then strokes it (the class 'gs against the standard'): so does gs
    // mode.
    let batch_cap = if visible
        && !type3
        && !run.it.gs_mode
        && run
            .frame()
            .is_some_and(|frame| matches!(frame.state.text.render, 2 | 6))
        && (crate::ops::has_tiling(run, false) || crate::ops::has_tiling(run, true))
    {
        1
    } else {
        BATCH
    };
    loop {
        // From an element only the code and the length or the number: the operand borrow is not
        // held longer.
        let next = match show.items().get(show.item) {
            None => break,
            // Outside a text object nothing after the first string.
            Some(_) if show.outside.is_some_and(|last| show.item > last) => break,
            Some(Object::Str(bytes)) => {
                let rest = bytes.get(show.byte..).unwrap_or_default();
                Ok((!rest.is_empty()).then(|| font.next_code(rest)))
            }
            Some(other) => Err((number(other), gs_number(other).map(|(v, _)| v))),
        };
        let next = match next {
            Ok(next) => next,
            Err((adjust, n)) => {
                // A TJ number: the shift in thousandths, for hidden text too (ISO 32000-1
                // §8.11.3.1; gs does not shift for hidden: the standard is stronger than gs, N2).
                // The gs chain is in `f64` without truncation (§10.2 item 5).
                if let Some(adjust) = adjust
                    && let Some(frame) = run.frame_mut()
                {
                    if !visible
                        && adjust != 0.0
                        && let Some(object) = &mut frame.text
                    {
                        object.moved.insert(HIDDEN_ADVANCE);
                    }
                    let text = &mut frame.state.text;
                    let shift = -adjust / 1000.0;
                    let translate = if vertical {
                        [1.0, 0.0, 0.0, 1.0, 0.0, shift * text.size]
                    } else {
                        [
                            1.0,
                            0.0,
                            0.0,
                            1.0,
                            shift * text.size * text.scale / 100.0,
                            0.0,
                        ]
                    };
                    text.matrix.exact = Matrix::new(translate).then(&text.matrix).exact;
                    if let Some(chain) = &mut show.chain {
                        let shift = -n.unwrap_or(adjust) / 1000.0;
                        let [xx, xy, yx, yy] = chain.linear();
                        let (dx, dy) = if vertical {
                            (shift * yx, shift * yy)
                        } else {
                            (shift * xx, shift * xy)
                        };
                        chain.point[0] += dx;
                        chain.point[1] += dy;
                    }
                }
                None
            }
        };
        let Some(next) = next else {
            show.item += 1;
            show.byte = 0;
            continue;
        };
        show.byte += next.len.max(1);
        let code = next.code;
        if visible
            && let Some(type3) = &font.type3
            && type3.broken.contains(&code)
        {
            // The `/CharProcs` value is not a stream (broken input, ISO 32000-1 Table 112): gs
            // gives an operator error ('error executing PDF token'): what was drawn stays, the rest
            // of the string does not, Tm is as before the operator (measurement `T-proc-*`, N11).
            flush(run, &mut show)?;
            if let Some(frame) = run.frame_mut() {
                (frame.state.text.matrix, frame.state.text.known) = show.before;
            }
            run.omitting(Some(Omit::part(Painted::Text, "resource_kind").bounds(Bounds::None)), |run| {
                run.repair(
                    "/CharProcs value of a Type 3 font is not a stream: the rest of the string is not drawn, the position is as before the operator",
                    show.at.from,
                );
            });
            if show.outside.is_some() {
                close_outside(run, show.before, show.at.from)?;
            }
            run.emit(&show.name, &show.operands, show.at);
            return Ok(());
        }
        if next.partial {
            // The notes are one a code, the record one a show: equal repairs that wait are one
            // (`Run::wait`), and a show tells its records with its first batch.
            run.mending(&show.name, "operands", |run| {
                run.content("incomplete code of a Type0 string: CID 0", show.at.from);
            });
        }
        if next.by_standard {
            by_standard(run, CMAP_CODE);
        }
        run.glyph()?;
        // A clip glyph is a segment: the limit is checked before the list grows. A Type 3 glyph
        // does not go into the clip; a hidden one does (ISO 32000-1 §8.11.3.1: the clip acts
        // for hidden content too; gs does not, N2).
        let render = run.frame().map_or(0, |frame| frame.state.text.render);
        if render >= 4 && !type3 {
            run.segments_with(1)?;
        }
        let gs_mode = run.it.gs_mode;
        // The standard's rules where gs differs: a visible glyph after a shift not by gs, a
        // hidden clip glyph, a Type 3 code without a procedure.
        let moved = run
            .frame()
            .and_then(|frame| frame.text.as_ref())
            .map(|object| object.moved)
            .unwrap_or_default();
        // Hidden by the mode: 3, and 7 for a Type 3 font (ISO 32000-2 9.3.6).
        let unseen = render == 3 || (type3 && render == 7);
        if visible && type3 && render == 7 {
            by_standard(run, TR7_TYPE3);
        }
        if visible && !unseen {
            for clause in moved.iter() {
                by_standard(run, clause);
            }
        }
        if !visible && render >= 4 && !type3 {
            by_standard(run, HIDDEN_CLIP);
        }
        if visible
            && !unseen
            && font
                .type3
                .as_ref()
                .is_some_and(|t| t.gs_notdef.contains(&code))
        {
            by_standard(run, T3_NO_PROC);
        }
        if visible && !type3 && matches!(render, 1 | 2 | 5 | 6) {
            run.memo.feature(Feature::TextStroke);
        }
        let width = width_of(run, &font, code, !visible);
        // The `/W` width of CIDFontType0 goes through the FontMatrix of the glyph.
        //
        let cid_matrix = match width {
            Some((_, Source::Cid)) if !font.single_byte() && !vertical => {
                run.sink.cid_matrix(&font, code)
            }
            _ => None,
        };
        let vmetrics = match (vertical, width) {
            (true, Some((w0, _))) => font.vmetrics(code, w0),
            _ => None,
        };
        let Some(frame) = run.frame_mut() else {
            return Ok(());
        };
        let state = &mut frame.state;
        let text = &state.text;
        // `Tw` applies to a one-byte code 32 (for a CMap).
        //
        let space = !next.partial && next.len == 1 && next.raw == 32;
        let mut trm = params(text).then(&text.matrix).then(&state.ctm);
        if let Some(v) = vmetrics {
            // The origin of a WMode 1 glyph is with the shift −v (§9.7.4.3): the exact chain.
            let shift = Matrix::new([
                1.0,
                0.0,
                0.0,
                1.0,
                -v.vx.exact / 1000.0,
                -v.vy.exact / 1000.0,
            ]);
            trm.exact = shift.then(&trm).exact;
        }
        let known = text.known && (!vertical || vmetrics.is_some());
        let chain = show.chain.filter(|_| known);
        let gs = chain.map(|chain| {
            let mut origin = chain.origin();
            if let Some(v) = vmetrics {
                // §10.4: to the point rounded to 24.8, the truncated terms −v.
                let shift = vertical_shift(chain.matrix, &v);
                origin = [
                    origin[0].saturating_add(shift[0]),
                    origin[1].saturating_add(shift[1]),
                ];
            }
            GlyphGs {
                origin,
                matrix: chain.matrix,
            }
        });
        let glyph = Glyph {
            code,
            raw: next.raw,
            len: u8::try_from(next.len).unwrap_or(u8::MAX),
            width: width.map(|(w, _)| font.text_width(w.exact, gs_mode)),
            matrix: known.then_some(trm),
            gs,
        };
        // Text under a matrix without an inverse draws nothing and clips everything (ISO 32000-2
        // 8.3.4, NOTE 3 leaves it open, gs does so). Each matrix is asked: the product alone can
        // keep a rest for one of rank 1. The product is a guard for numbers out of range: size 0 and
        // `Tz 0` never come here (`show_zero`), such text clips nothing (Table 103).
        let flat = text.matrix.singular() || state.ctm.singular() || trm.singular();
        // The position shift is also for a hidden show (ISO 32000-1 §8.11.3.1: 'the current text
        // position shall be updated even for text wrapped in optional content'; gs does not shift
        // for hidden: the standard is stronger than gs). A hidden glyph without a width does not
        // shift the position, as gs does, with a warning.
        //
        let mut unknown_hidden = false;
        let at_glyph = state.text.matrix.exact;
        {
            let text = &mut state.text;
            match (width, vertical) {
                (Some((w, source)), false) => {
                    let space_exact = if space { text.word_spacing } else { 0.0 };
                    let tx = (font.text_width(w.exact, gs_mode) * text.size
                        + text.char_spacing
                        + space_exact)
                        * text.scale
                        / 100.0;
                    text.matrix.exact = Matrix::new([1.0, 0.0, 0.0, 1.0, tx, 0.0])
                        .then(&text.matrix)
                        .exact;
                    if let Some(chain) = &mut show.chain {
                        let by = match cid_matrix {
                            Some(m) => cid_advance(chain, text, w, m, space),
                            None => gs_advance(
                                chain,
                                &font,
                                text,
                                w,
                                source == Source::Widths,
                                None,
                                space,
                                gs_mode,
                            ),
                        };
                        chain.advance(by);
                    }
                }
                (Some(_), true) if vmetrics.is_some() => {
                    let v = vmetrics.map_or(
                        Num {
                            exact: 0.0,
                            gs: 0.0,
                        },
                        |v| v.w1y,
                    );
                    let space_exact = if space { text.word_spacing } else { 0.0 };
                    let ty = v.exact / 1000.0 * text.size + text.char_spacing + space_exact;
                    text.matrix.exact = Matrix::new([1.0, 0.0, 0.0, 1.0, 0.0, ty])
                        .then(&text.matrix)
                        .exact;
                    if let Some(chain) = &mut show.chain {
                        let by = gs_advance(chain, &font, text, v, false, Some(v), space, gs_mode);
                        chain.advance(by);
                    }
                }
                _ if !visible => unknown_hidden = true,
                _ => {
                    text.known = false;
                    show.chain = None;
                }
            }
        }
        if let Some(object) = &mut frame.text {
            if render >= 4 && !type3 {
                // The matrices of the show are not known at `ET`: a flat glyph is marked here
                // ([`Clip::Text`]).
                let mut glyph = glyph;
                if flat {
                    if let Some(matrix) = &mut glyph.matrix {
                        matrix.exact[..4].fill(0.0);
                        matrix.gs[..4].fill(0.0);
                    }
                    if let Some(gs) = &mut glyph.gs {
                        gs.matrix[..4].fill(0.0);
                    }
                }
                object.clip.push((font.clone(), glyph));
            }
            // A shift that gs does not have: mode 3, a hidden show; a Type 3 width outside
            // FirstChar…LastChar, in gs `/MissingWidth`, or through a turned `/FontMatrix`.
            if state.text.matrix.exact != at_glyph {
                if !visible {
                    object.moved.insert(HIDDEN_ADVANCE);
                } else if render == 3 {
                    object.moved.insert(TR3_ADVANCE);
                }
            }
            if visible && render != 3 && font.type3_width_differs(code) {
                object.moved.insert(T3_WIDTH);
            }
            if visible
                && render != 3
                && !gs_mode
                && font.type3_turned()
                && width.is_some_and(|(w, _)| w.exact != 0.0)
            {
                object.moved.insert(T3_HORIZONTAL);
            }
            // The gs complaint at a `Tr` change comes only after a visible one: gs does not execute
            // a hidden one.
            object.shown |= visible && !type3;
        }
        if unknown_hidden {
            run.reading(
                "width of a hidden glyph is unknown: the position does not move",
                show.at.from,
            );
        }
        show.batch.push(glyph);
        if show.batch.len() >= batch_cap
            && let Some(cell) = flush(run, &mut show)?
        {
            return defer(run, cell, show);
        }
        // A Type 3 glyph: a region per show, only in a visible one; drawn in all modes except 3
        // (render), at the origin rounded to a whole pixel (§3, §14).
        if visible
            && !procedure_off
            && let Some(type3) = &font.type3
            && let Some(proc) = type3.procs.get(&code).cloned()
        {
            flush(run, &mut show)?;
            let integral = match gs {
                Some(GlyphGs { origin, matrix }) => {
                    let [a, b, c, d, ..] = matrix;
                    // The origin is saturated (`Chain::origin`): the addition is saturated too
                    // (principle 7).
                    let ox = (origin[0].saturating_add(128) >> 8) as f32;
                    let oy = (origin[1].saturating_add(128) >> 8) as f32;
                    [a, b, c, d, ox, oy]
                }
                None => trm.gs,
            };
            let show_matrix = Matrix {
                exact: trm.exact,
                gs: integral,
            };
            let ctm = Matrix::read(type3.matrix, type3.matrix_gs.map(f64::from)).then(&show_matrix);
            let degenerate = type3.degenerate;
            let at = show.at;
            let nested = run.inner().is_some();
            let outer = show.outer(run);
            let outer = Outer {
                object: outer.object.or_else(|| font.value.id()),
                bounds: if nested {
                    outer.bounds
                } else {
                    crate::events::text_bounds(&font, &[glyph])
                },
                ..outer
            };
            let Some(id) = proc.id() else {
                continue;
            };
            // One record per show and site, not one per glyph.
            if run.active(id) {
                let omit = Omit::part(Painted::Text, "form_loop").within(outer.clone());
                run.omitting(Some(omit), |run| {
                    run.repair("Type 3 glyph loop: a glyph shows itself", at.from);
                });
                continue;
            }
            if degenerate {
                let omit = Omit::whole(Painted::Text, "font").within(outer.clone());
                run.omitting(Some(omit), |run| {
                    run.repair("degenerate Type 3 /FontMatrix: nothing is drawn", at.from);
                });
            }
            // A direct Type 3 dictionary is by the place of the entry: two direct fonts of one
            // holder do not share `/Resources`.
            let owner = match font.value.id() {
                Some(id) => Owner::Object(id),
                None => Owner::Font(font.place.clone()),
            };
            let (context, inherited, void) = run.bound_resources(owner, &font.value)?;
            let bytes = run.memo.decode(&proc)?;
            if !unseen && !degenerate {
                run.ended_early(&proc, Some(&outer), at.from);
            }
            let Some(frame) = run.frame() else {
                return Ok(());
            };
            let mut state: GState<'_> = frame.state.clone();
            state.ctm = ctm;
            state.base = ctm;
            // Every glyph procedure starts with the text matrix of the show start, as gs does
            // for text outside a text object.
            //
            (state.text.matrix, state.text.known) = show.before;
            let mut mode = frame.mode;
            mode.paint_off |= degenerate || flat;
            let key = run.key_for(Level::Glyph, id, code, inherited.map(|_| context));
            let font_value = font.value.clone();
            // A deferred show carries the operands away for the time of a glyph: their weight at
            // all levels together is within the limit of one operand stack.
            //
            let (items, weight) = *show.weight.get_or_insert_with(|| {
                show.operands
                    .iter()
                    .map(crate::read::measure)
                    .fold((0, 0), |sum, one| (sum.0 + one.0, sum.1 + one.1))
            });
            run.deferred.0 += items;
            run.deferred.1 += weight;
            // The show's own repair records, before the operators of its first glyph: its causes
            // open the fold its glyphs' records go by.
            if !unseen && !degenerate && !std::mem::replace(&mut show.told, true) {
                let omit = Omit::part(Painted::Text, "").within(outer.clone());
                mend_font(run, &font);
                run.state_repairs(&omit, Use::Glyphs, None, at.from);
            }
            if let Some(frame) = run.frame_mut() {
                frame.cont = Some(Cont::Show(Box::new(show)));
            }
            let cap = run.it.options.limits.operands.value_items + crate::run::OPERANDS;
            if run.deferred.0 > cap {
                return Err(crate::memo::limit(
                    format!(
                        "limit on the operands of nested Type 3 glyph showing exceeded: more than {cap} elements"
                    ),
                    Some(id),
                ));
            }
            run.enter(NewFrame {
                scope: ScopeData::Glyph {
                    font: font_value,
                    code,
                    render,
                    outer,
                },
                level: Level::Glyph,
                content: Arc::new(Content::single(bytes, StreamRef::Object(id))),
                context,
                inherited,
                void,
                state,
                mode,
                object: Some(id),
                key,
            })?;
            return Ok(());
        }
    }
    if let Some(cell) = flush(run, &mut show)? {
        return defer(run, cell, show);
    }
    // A show that placed no glyph; a show of no bytes paints nothing.
    let bytes = |item: &Object| matches!(item, Object::Str(bytes) if !bytes.is_empty());
    if show.items().iter().any(bytes) {
        tell(run, &mut show)?;
    }
    if let Some(chain) = &show.chain
        && let Some(frame) = run.frame_mut()
        && frame.state.text.known
    {
        gs_return(&mut frame.state.text, chain);
    }
    if show.outside.is_some() {
        close_outside(run, show.before, show.at.from)?;
    }
    run.emit(&show.name, &show.operands, show.at);
    Ok(())
}
