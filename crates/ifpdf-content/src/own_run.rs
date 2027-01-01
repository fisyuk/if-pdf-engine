//! The run of own appearances whose pieces are grouped or text: the font of a text piece, its
//! layout by the sink's marked box and the interpreter's advance, and the pieces run one after
//! the other.
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use ifpdf_model::{
    Annotation, BorderNote, Bytes, Category, Document, Error, Limits, Name, ObjId, Object,
    OwnDrawing, OwnField, OwnKind, OwnLayout, OwnSpace, OwnText, OwnTextFont, Rect, Value, Warning,
};

use crate::census::Feature;
use crate::cmap::CMapFaultKind;
use crate::color::{Color, ColorSpace};
use crate::content::Content;
use crate::events::{Caller, StreamRef};
use crate::font::{Code, Font, Unloaded, Width};
use crate::matrix::Matrix;
use crate::memo::{ENTRY, Memo, Place};
use crate::ops::{PatternInfo, unless_broken};
use crate::own_codes::{
    Codes, OWN_MARKED, OWN_PDFDOC, OWN_UNDEFINED, OWN_UNMARKED, encodings_differ,
};
use crate::own_faces::{self, Face};
use crate::own_text::{Faced, MarkCode, OwnShow, OwnUnit, Segment, coded, mark_codes};
use crate::read::{Bridge, resolve};
use crate::run::{Cont, Level, NewFrame, Run, ScopeData};
use crate::state::{Alpha, GState, Group};

/// The font of a text piece once looked up.
pub(crate) enum Source {
    /// A font dictionary of the document at its memory place: the one a resource lookup of the same
    /// dictionary gives, where one can, so the run's font memory is shared.
    Found { value: Value, place: Place },
    /// The non-embedded simple font of the name (`Helvetica`, `Times-Bold`).
    Named(&'static str),
}

/// An own appearance as the run draws it: the builder's drawing, a `Field` piece already made a
/// text piece, and the font of each text piece in order.
pub(crate) struct OwnRun {
    pub(crate) drawing: OwnDrawing,
    pub(crate) fonts: Vec<Source>,
    /// The bytes of one show of each text piece in order.
    pub(crate) units: Vec<OwnUnit>,
    /// The colour of a named space of each piece in order; none for a drawing of plain pieces.
    pub(crate) colors: Vec<Option<OwnColor>>,
    /// The notes at the annotation beside the drawing's own, drawn and never stopping (the
    /// circular `/Parent` of a widget kid; a null `/CA` or `/ca`; a text shown by its characters).
    ///
    pub(crate) notes: Vec<BorderNote>,
    /// A `Widget` whose field value is not in the drawing, or a text with a character the font has
    /// no code for: the record `annotation_synth` beside it, and no flattening.
    ///
    pub(crate) lost: bool,
    /// The stop after the drawing that the `/DA` of a field gives, as that of
    /// [`ifpdf_model::OwnAppearance::Halted`].
    pub(crate) stop: Option<&'static str>,
}

impl OwnRun {
    /// Whether the page alone draws it, no flattening: a text takes a character or a space of a
    /// stand-in font, which a form would have to embed, or a pattern colours it (D8).
    ///
    pub(crate) fn of_the_page(&self) -> bool {
        (self.units.iter()).any(|unit| matches!(unit, OwnUnit::Faced(_)))
            || (self.colors.iter().flatten()).any(|color| color.pattern.is_some())
    }

    /// A drawing of plain pieces only.
    pub(crate) fn plain(drawing: OwnDrawing) -> Box<OwnRun> {
        Box::new(OwnRun {
            drawing,
            fonts: Vec::new(),
            units: Vec::new(),
            colors: Vec::new(),
            notes: Vec::new(),
            lost: false,
            stop: None,
        })
    }
}

/// The objects of a run for the builder of the own appearances, whose points and teeth are spent
/// from the limits of the run.
pub(crate) struct Charged<'m, 'd>(pub(crate) &'m mut Memo<'d>);

impl ifpdf_model::Resolve for Charged<'_, '_> {
    fn resolve(&mut self, value: Value) -> Result<Option<Value>, Error> {
        Bridge(self.0).resolve(value)
    }

    fn loops(&mut self, value: &Value) -> Result<bool, Error> {
        Bridge(self.0).loops(value)
    }

    fn charge(&mut self, items: usize) -> Result<(), Error> {
        self.0.charge(items, None)
    }

    fn hold(&mut self, bytes: usize) -> Result<(), Error> {
        self.0.retain(bytes, None)
    }
}

/// The decisions of the run on a drawing with grouped or text pieces: `None` is *not drawn here*. A
/// grouped piece under `Force::opaque` (`-dNOTRANSPARENCY`) is its contour stroked; where the
/// content left a hidden marked-content sequence open, the text pieces are dropped, as gs shows
/// none, and the graphics stay (measures `sh_hls_*`, `sh_oc_*`, `ocb_*`). `None`: a widget field
/// whose inherited `/DA`, `/Q` or `/Ff` does not complete it; a `/DA` font not found whose name the
/// engine map gives a font other than Helvetica. The bytes of a text that is characters become the
/// codes of its font ([`encoded`]).
pub(crate) fn prepare(
    run: &mut Run<'_, '_>,
    annotation: &Annotation,
    mut drawing: OwnDrawing,
) -> Result<Option<Box<OwnRun>>, Error> {
    if run.force.opaque {
        for piece in &mut drawing.pieces {
            if let Some(opaque) = piece.opaque() {
                *piece = opaque;
            }
        }
    }
    if !run.visible() {
        drawing
            .pieces
            .retain(|piece| !matches!(piece.kind, OwnKind::Text(_) | OwnKind::Field(_)));
    }
    let missing = drawing.font.take().map(|font| font.missing);
    let mut fonts = Vec::new();
    let mut units = Vec::new();
    let mut colors = Vec::new();
    let mut notes = Vec::new();
    let mut lost = false;
    let mut stop = None;
    for piece in &mut drawing.pieces {
        let mut uncombed = None;
        let mut turn = None;
        let field = matches!(piece.kind, OwnKind::Field(_));
        if let OwnKind::Field(field) = &mut piece.kind {
            turn = match field.turn {
                _ if run.it.gs_mode => None,
                Some(0) => None,
                Some(_) => Some(("pdf.by_standard", OWN_MK_R)),
                None => Some(("pdf.content", MK_R_WRONG)),
            };
            if run.it.gs_mode {
                field.turn = Some(0);
            }
            let Some((text, right, broken)) = field_text(run, &annotation.value, field)? else {
                return Ok(None);
            };
            uncombed = broken;
            if right {
                notes.push(BorderNote {
                    code: "pdf.by_standard",
                    text: ifpdf_model::ANNOT_OWN_WIDGET_Q2,
                });
            }
            piece.kind = OwnKind::Text(Box::new(text));
        }
        let space = match &piece.kind {
            OwnKind::Text(text) => text.space.as_ref(),
            OwnKind::Stroked(space) => Some(space),
            _ => None,
        };
        let widget = annotation.subtype.as_bytes() == b"Widget";
        colors.push(match space {
            Some(space) => match da_color(run, &annotation.value, space, widget)? {
                Some(color) => Some(color),
                None => return Ok(None),
            },
            None => None,
        });
        let OwnKind::Text(text) = &mut piece.kind else {
            continue;
        };
        let source = match &text.font {
            OwnTextFont::Named(name) => Source::Named(name),
            OwnTextFont::Da { name, widget } => {
                // The font found, or the note of the font drawn in its place.
                let looked = da_resource(run, &annotation.value, Category::Font, name, *widget)?;
                let found = match looked {
                    Lookup::Found(value, place) => {
                        let source = Source::Found { value, place };
                        match unknown_cmap(run, &source)? {
                            Some(note) => Err(note),
                            None => Ok(source),
                        }
                    }
                    Lookup::Unreachable => return Ok(None),
                    Lookup::Missing => Err(missing.unwrap_or(if *widget {
                        ifpdf_model::ANNOT_OWN_WIDGET_FONT
                    } else {
                        ifpdf_model::ANNOT_OWN_FREETEXT_FONT
                    })),
                };
                match found {
                    Ok(source) => source,
                    Err(note) => {
                        // P1 D2 (d), (e): the font note and Helvetica (`t_nf_nope`, `t_nf_tiro`,
                        // `t_nf_helv`), or the font of the engine map of that name (measure
                        // `s316_shapes`, `sh_nm_*`), a Type 0 font of an unknown CMap too (measure
                        // `s381_shapes`, `t0_*`).
                        let face = crate::substitute::map_entries()
                            .map(|(face, _)| face)
                            .find(|face| face.as_bytes() == name);
                        drawing.note = Some(BorderNote {
                            code: "pdf.gs_repair",
                            text: note,
                        });
                        Source::Named(face.unwrap_or("Helvetica"))
                    }
                }
            }
        };
        if text.last_gray {
            notes.push(BorderNote {
                code: "pdf.gs_repair",
                text: ifpdf_model::ANNOT_OWN_DA_LAST_GRAY,
            });
        }
        if text.short_color {
            stop = Some(ifpdf_model::ANNOT_OWN_DA_SHORT);
        }
        if text.auto_size && !text.bytes.is_empty() {
            by_standard(&mut notes, OWN_AUTO_SIZE);
        }
        if text.size.abs() > crate::MARK_SIZE && !text.bytes.is_empty() {
            by_standard(&mut notes, OWN_LARGE);
        }
        let (mut unit, missing) = encoded(run, text, &source, field, &mut notes)?;
        lost |= missing;
        if let OwnLayout::Comb { field, cells, q } = text.layout {
            let n = unit.characters(&text.bytes);
            if n > 0 && i64::try_from(n).is_ok_and(|n| n <= cells) {
                if unit == OwnUnit::Whole {
                    unit = OwnUnit::Codes(vec![1; n]);
                }
                by_standard(&mut notes, OWN_COMB);
                // That note tells the place of a line.
                let line = |note: &BorderNote| note.text == ifpdf_model::ANNOT_OWN_WIDGET_Q2;
                notes.retain(|note| !line(note));
                drawing.note = drawing.note.take().filter(|note| !line(note));
            } else {
                text.layout = OwnLayout::line(field, q);
                unit = unit.on_a_line();
                uncombed = Some(COMB_LONG);
            }
        }
        if text.bytes.is_empty() {
            (uncombed, turn) = (None, None);
        }
        if let Some(why) = uncombed {
            noted(&mut notes, "pdf.content", why);
        }
        if let Some((code, why)) = turn {
            noted(&mut notes, code, why);
        }
        units.push(unit);
        fonts.push(source);
    }
    Ok(Some(Box::new(OwnRun {
        drawing,
        fonts,
        units,
        colors,
        notes,
        lost,
        stop,
    })))
}

/// A colour of a named space of a `/DA`.
#[derive(Clone)]
pub(crate) struct OwnColor {
    space: Arc<ColorSpace>,
    /// `None`: the initial colour of the space.
    pub(crate) components: Option<Arc<[f64]>>,
    /// The pattern of a space of the family `/Pattern`.
    pattern: Option<Arc<PatternInfo>>,
    /// The space where it lies, no copy: only the form of a flattening holds one
    /// ([`by_reference`]).
    pub(crate) kept: Value,
}

/// The colour of `space`, looked up where the font of the `/DA` is. `None`, *not drawn here*: a name
/// not found, a space that does not parse or reads with a repair, and another number of components
/// than the space has (ISO 32000-2 Table 73). A space of the family `/Pattern` has the components of
/// its underlying space and a pattern the `scn` of a page sets (8.7; measure `s381_shapes`,
/// `pat_*`), looked up in the same places; without one it is not drawn.
fn da_color(
    run: &mut Run<'_, '_>,
    annotation: &Value,
    space: &OwnSpace,
    widget: bool,
) -> Result<Option<OwnColor>, Error> {
    let mut pattern = None;
    if let Some(name) = &space.pattern {
        let found = da_resource(run, annotation, Category::Pattern, name, widget)?;
        let Lookup::Found(value, place) = found else {
            return Ok(None);
        };
        let Ok(info) = run.pattern_at(value, place)? else {
            return Ok(None);
        };
        pattern = Some(info);
    }
    let (parsed, kept) = if space.name == b"Pattern" {
        // The family by its name, no resource (ISO 32000-2 8.6.3): no underlying space.
        let Some(info) = &pattern else {
            return Ok(None);
        };
        let parsed = Arc::new(ColorSpace::Pattern { base: None });
        (parsed, info.value.clone())
    } else {
        let found = da_resource(run, annotation, Category::ColorSpace, &space.name, widget)?;
        let Lookup::Found(value, place) = found else {
            return Ok(None);
        };
        let Ok(parsed) = crate::space::strict(run.space_at(place, value.clone(), false)?.0) else {
            return Ok(None);
        };
        (parsed, value)
    };
    let (family, count) = match &*parsed {
        ColorSpace::Pattern { base } => (true, base.as_ref().map_or(0, |base| base.components())),
        other => (false, other.components()),
    };
    let wrong = (space.components.as_ref()).is_some_and(|components| components.len() != count);
    // An uncoloured pattern is painted in a colour of the underlying space (ISO 32000-2 8.7.3.3).
    let colorless = count == 0 && pattern.as_ref().is_some_and(|info| info.uncolored);
    let fault = match &run.it.tint_check {
        Some(check) => check.fault(run.it.doc, &parsed).is_some(),
        None => false,
    };
    if wrong
        || colorless
        || fault
        || family != pattern.is_some()
        || crate::space::short_table(&mut run.memo, &parsed)
    {
        return Ok(None);
    }
    Ok(Some(OwnColor {
        space: parsed,
        components: space.components.as_deref().map(Arc::from),
        pattern,
        kept,
    }))
}

/// Set `color` in the frame just entered, for fills or for strokes, as `cs` and `scn` or `CS` and
/// `SCN` do: its inks are registered, and a device space takes the `/Default*` of the page.
fn set_color(run: &mut Run<'_, '_>, color: OwnColor, fill: bool) -> Result<(), Error> {
    let selected = run.select(&color.space, true, 0)?;
    run.register_as(&selected.space, 0, true, true)?;
    let mut set = Color::initial(selected.space);
    if let Some(components) = color.components {
        set.components = components;
    }
    set.gs_differs = selected.differs;
    set.default_in_mask = selected.default_in_mask;
    set.default_outside = selected.default_outside;
    if let Some(info) = &color.pattern
        && let Some((pattern, differs)) = run.pattern_ref(info, b"scn", 0)?
    {
        set.pattern = Some(pattern);
        set.gs_differs = differs;
    }
    if let Some(frame) = run.frame_mut() {
        if fill {
            frame.state.fill = set;
        } else {
            frame.state.stroke = set;
        }
    }
    Ok(())
}

/// The unit of the shows of `text` in the font of `source`, and whether a character of it is left
/// out with a record: the bytes become the codes of the characters of the string, which without a
/// byte order mark are those of PDFDocEncoding (ISO 32000-2 7.9.2.2). In a font of the file such a
/// byte stays a code where the font does not tell it from its character, and a text of such bytes
/// alone stays as it is; in the gs mode each byte does. A departure from gs is noted: gs shows the
/// bytes, of a `field` with a mark the ones after FE FF where the string ends there or 00 follows.
///
fn encoded(
    run: &mut Run<'_, '_>,
    text: &mut OwnText,
    source: &Source,
    field: bool,
    notes: &mut Vec<BorderNote>,
) -> Result<(OwnUnit, bool), Error> {
    run.memo.charge(text.bytes.len(), None)?;
    let lines = matches!(text.layout, OwnLayout::Formatted { .. });
    let comb = matches!(text.layout, OwnLayout::Comb { .. });
    let unit = if lines { OwnUnit::Byte } else { OwnUnit::Whole };
    let named = matches!(source, Source::Named(_));
    let marked = ifpdf_model::marked_text(&text.bytes);
    let unmarked = marked.is_none() && !named;
    if unmarked && run.it.gs_mode {
        return Ok((unit, false));
    }
    // A font that does not load is *not drawn here* by [`ready`].
    let font = match load(run, source)? {
        Ok(font) if laid_out(&font) => font,
        _ => return Ok((unit, false)),
    };
    let codes = Codes::of(&mut run.memo, &mut run.cache.codes, &font)?;
    if unmarked && codes.unchanged(&text.bytes, lines) {
        return Ok((unit, false));
    }
    // The faces beside the font of the text; a `Stamp` caption is in one font, and under vertical
    // writing a horizontal glyph would push the text along x.
    let stand = match source {
        _ if font.vertical() || matches!(text.layout, OwnLayout::Caption { .. }) => None,
        Source::Named(name) => Some(*name),
        Source::Found { .. } => Some(own_faces::text_face(&mut run.memo, &font)?),
    };
    let encoded = match &marked {
        Some(shown) => codes.encode(shown, (lines, comb), stand),
        None if unmarked => codes.encode_bytes(&text.bytes, (lines, comb), stand),
        None => codes.encode(&ifpdf_model::text(&text.bytes), (lines, comb), stand),
    };
    run.memo.retain(
        encoded.bytes.len() + encoded.lengths.len() + encoded.by.len(),
        None,
    )?;
    if encoded.undefined {
        noted(notes, "pdf.content", OWN_UNDEFINED);
    }
    if unmarked && !encoded.changed {
        return Ok((unit, false));
    }
    if encoded.other {
        by_standard(notes, own_faces::OWN_FACE);
    }
    let same = field
        && encoded.faces.is_empty()
        && (text.bytes.strip_prefix(&[0xFE, 0xFF]))
            .is_some_and(|rest| *rest == encoded.bytes && rest.first().is_none_or(|b| *b == 0));
    let note = if marked.is_some() {
        (!same).then_some(OWN_MARKED)
    } else if unmarked {
        Some(OWN_UNMARKED)
    } else {
        (text.bytes.iter().any(|byte| encodings_differ(*byte))).then_some(OWN_PDFDOC)
    };
    if let Some(note) = note {
        by_standard(notes, note);
    }
    text.bytes = encoded.bytes;
    let unit = match stand {
        Some(name) if !encoded.faces.is_empty() => OwnUnit::Faced(Faced {
            lengths: encoded.lengths,
            by: encoded.by,
            faces: encoded.faces,
            name,
        }),
        _ if lines || comb => OwnUnit::Codes(encoded.lengths),
        _ => unit,
    };
    Ok((unit, encoded.missing))
}

/// The note of a found `/DA` font that is a Type 0 one of an unknown CMap, which gs draws as a
/// name found nowhere; `None` for any other font, and for a sink that does not take the stand-in
/// ([`crate::text::unknown_cmap`]).
///
fn unknown_cmap(run: &mut Run<'_, '_>, source: &Source) -> Result<Option<&'static str>, Error> {
    let Source::Found { value, .. } = source else {
        return Ok(None);
    };
    if !type0(run, value)? {
        return Ok(None);
    }
    let found = load(run, source)?;
    Ok(crate::text::unknown_cmap(run, &found).map(|(fault, _)| {
        if fault.kind == CMapFaultKind::UnknownName {
            DA_UNKNOWN_CMAP
        } else {
            DA_UNKNOWN_BASE
        }
    }))
}

/// Whether the font dictionary `value` is a Type 0 one.
fn type0(run: &mut Run<'_, '_>, value: &Value) -> Result<bool, Error> {
    let subtype = match value.key(b"Subtype") {
        Some(child) => resolve(&mut run.memo, child)?.and_then(|found| found.object().cloned()),
        None => None,
    };
    Ok(matches!(subtype, Some(Object::Name(name)) if name.as_bytes() == b"Type0"))
}

/// The notes of [`unknown_cmap`], one per clause.
const DA_UNKNOWN_CMAP: &str = "annotation without /AP: /Encoding of the Type0 font of /DA names no \
                               CMap (ISO 32000-2 9.7.5.2), drawn with the standard font of its \
                               name, or Helvetica";
const DA_UNKNOWN_BASE: &str = "annotation without /AP: the CMap stream of the font of /DA is based \
                               on an unknown CMap (ISO 32000-2 9.7.5.3), drawn with the \
                               standard font of its name, or Helvetica";

/// The `pdf.by_standard` note of a text gs places by a line height of 0: above [`crate::MARK_SIZE`] in
/// every font, a Type 3 one too (measures `s381_sizes`, `s381_review`).
const OWN_LARGE: &str = "annotation without /AP: text above 97 points is placed by its height inside \
                         /Rect (ISO 32000-2 §12.5.5)";

/// The `pdf.by_standard` note of a size the engine gives for a zero in `/DA` (measure
/// `s381_shapes`, `tf_*`): gs shows no text.
const OWN_AUTO_SIZE: &str = "annotation without /AP: a font size of zero in /DA is auto-size (ISO \
                             32000-2 §12.7.4.3)";

/// Add a `pdf.by_standard` note to `notes`, one of each text.
fn by_standard(notes: &mut Vec<BorderNote>, text: &'static str) {
    noted(notes, "pdf.by_standard", text);
}

/// Add a note of `code` to `notes`, one of each text.
fn noted(notes: &mut Vec<BorderNote>, code: &'static str, text: &'static str) {
    if !notes.iter().any(|known| known.text == text) {
        notes.push(BorderNote { code, text });
    }
}

/// The `pdf.by_standard` note of a comb field (measure `s460`, `cb_*`): gs draws it as one line.
///
pub const OWN_COMB: &str = "annotation without /AP: a comb field has one character in each of its \
     /MaxLen cells (ISO 32000-2 Table 231)";

/// The `pdf.by_standard` note of a text turned by `/MK /R` (measure `s460`, `r_*`): gs draws it
/// upright.
pub const OWN_MK_R: &str = "annotation without /AP: the text of a widget is turned by /MK /R (ISO \
     32000-2 Table 192)";

/// The `pdf.content` note of an `/MK /R` that Table 192 does not allow: gs says nothing.
const MK_R_WRONG: &str = "annotation without /AP: /MK /R of a widget is not an integer multiple of 90 \
     (ISO 32000-2 Table 192): the text is drawn upright";

/// The `pdf.content` notes of a Comb flag that Table 231 does not allow: the text is drawn as
/// without the flag, as gs draws it.
const COMB_MULTILINE: &str = "annotation without /AP: the Comb flag of a field with the Multiline \
     flag (ISO 32000-2 Table 231) is read as absent";
const COMB_FILE: &str = "annotation without /AP: the Comb flag of a field with the FileSelect flag \
     (ISO 32000-2 Table 231) is read as absent";
const COMB_NO_CELLS: &str = "annotation without /AP: the Comb flag of a field without a /MaxLen above \
     zero (ISO 32000-2 Table 231) is read as absent";
const COMB_LONG: &str = "annotation without /AP: the Comb flag of a field whose value has more \
     characters than its /MaxLen (ISO 32000-2 Table 232) is read as absent";

/// The cells of a comb field (ISO 32000-2 Table 231, bit 25 of `/Ff`), or why it is none, with its
/// note; both `None` for a field that is no text field or has not the flag. `/MaxLen` is its own or
/// inherited from a parent; `/AcroForm` has none (Table 224).
fn comb(
    run: &mut Run<'_, '_>,
    widget: &Value,
    ff: i64,
) -> Result<(Option<i64>, Option<&'static str>), Error> {
    if ff & (1 << 24) == 0 || run.it.gs_mode {
        return Ok((None, None));
    }
    let kind = inherited(run, widget, b"FT", false, name)?;
    if !matches!(kind, Inherited::Found(kind) if kind == b"Tx") {
        return Ok((None, None));
    }
    // The value of a field with the Password flag is not drawn at all.
    for (bit, why) in [(12, COMB_MULTILINE), (20, COMB_FILE)] {
        if ff & (1 << bit) != 0 {
            return Ok((None, Some(why)));
        }
    }
    Ok(match inherited(run, widget, b"MaxLen", false, integer)? {
        Inherited::Found(cells) if cells > 0 => (Some(cells), None),
        _ => (None, Some(COMB_NO_CELLS)),
    })
}

/// The answer of [`field_text`].
type FieldText = (OwnText, bool, Option<&'static str>);

/// The text piece of a widget field (P2 E7): `/DA`, `/Q`, `/Ff` its own, else inherited
/// ([`inherited`]; `/Q` and `/Ff` absent: 0), whether an inherited `/Q` is 2, whose note
/// ([`ifpdf_model::ANNOT_OWN_WIDGET_Q2`]) the builder sets for an own one alone, and the note of a
/// Comb flag read as absent ([`comb`]). `None`: *not drawn here*, an inherited value that cannot be
/// read included.
fn field_text(
    run: &mut Run<'_, '_>,
    widget: &Value,
    field: &OwnField,
) -> Result<Option<FieldText>, Error> {
    let da = match &field.da {
        Some(da) => da.clone(),
        None => match inherited(run, widget, b"DA", true, string)? {
            Inherited::Found(da) => da,
            // No `/DA` at all, Helvetica 12 in black.
            Inherited::Absent => Vec::new(),
            Inherited::Unreadable => return Ok(None),
        },
    };
    let mut numbers = [0i64; 2];
    for ((slot, own), key) in numbers
        .iter_mut()
        .zip([field.q, field.ff])
        .zip([b"Q".as_slice(), b"Ff"])
    {
        *slot = match own {
            Some(own) => own,
            None => match inherited(run, widget, key, true, integer)? {
                Inherited::Found(value) => value,
                Inherited::Absent => 0,
                Inherited::Unreadable => return Ok(None),
            },
        };
    }
    let [q, ff] = numbers;
    run.memo.charge(da.len(), None)?;
    let right = field.q.is_none() && q == 2;
    let (cells, broken) = comb(run, widget, ff)?;
    let text = field.text(&da, q, ff, cells);
    Ok(text.map(|text| (text, right, broken)))
}

/// A key of a field looked up by [`inherited`].
pub(crate) enum Inherited<T> {
    Absent,
    Found(T),
    /// Of a wrong type above the widget, or in an object that is broken or whose reference chain
    /// loops: *not drawn here*, never absent.
    Unreadable,
}

/// The value of `key` for a widget (ISO 32000-2 Tables 226 and 228: a field inherits it): its own,
/// else the first on the `/Parent` chain, else, with `form`, that of `/AcroForm`.
///
///
pub(crate) fn inherited<T>(
    run: &mut Run<'_, '_>,
    widget: &Value,
    key: &[u8],
    form: bool,
    typed: impl Fn(&Value) -> Option<T>,
) -> Result<Inherited<T>, Error> {
    let read = walk(run, widget, key, form, typed);
    Ok(unless_broken(read.map(Some))?.unwrap_or(Inherited::Unreadable))
}

/// The walk of [`inherited`]: a parent met twice and the nesting limit end the `/Parent` chain.
fn walk<T>(
    run: &mut Run<'_, '_>,
    widget: &Value,
    key: &[u8],
    form: bool,
    typed: impl Fn(&Value) -> Option<T>,
) -> Result<Inherited<T>, Error> {
    let mut seen: BTreeSet<ObjId> = widget.id().into_iter().collect();
    let depth = run.it.options.limits.depth;
    let mut node = widget.clone();
    let mut wrong = false;
    for level in 0..=depth {
        run.memo.charge(1, node.id())?;
        if let Some(found) = found(run, &node, key)? {
            match typed(&found) {
                Some(value) => return Ok(Inherited::Found(value)),
                None if level == 0 => wrong = true,
                None => return Ok(Inherited::Unreadable),
            }
        }
        let Some(parent) = entry(run, &node, b"Parent")? else {
            break;
        };
        if parent.id().is_some_and(|id| !seen.insert(id)) {
            break;
        }
        node = parent;
    }
    if form
        && let Some(Some(form)) = form_at(run, &[])?
        && let Some(found) = found(run, &form, key)?
    {
        return Ok(typed(&found).map_or(Inherited::Unreadable, Inherited::Found));
    }
    Ok(if wrong {
        Inherited::Unreadable
    } else {
        Inherited::Absent
    })
}

/// The value of `key` in `node`, a reference resolved; `None`: absent, null or a missing object
/// (ISO 32000-2 7.3.7, 7.3.10).
fn found(run: &mut Run<'_, '_>, node: &Value, key: &[u8]) -> Result<Option<Value>, Error> {
    let Some(child) = node.key(key) else {
        return Ok(None);
    };
    Ok(
        resolve(&mut run.memo, child)?
            .filter(|found| !matches!(found.object(), Some(Object::Null))),
    )
}

/// A string, for [`inherited`].
pub(crate) fn string(value: &Value) -> Option<Vec<u8>> {
    match value.object() {
        Some(Object::Str(bytes)) => Some(bytes.clone()),
        _ => None,
    }
}

/// A name, for [`inherited`].
pub(crate) fn name(value: &Value) -> Option<Vec<u8>> {
    match value.object() {
        Some(Object::Name(name)) => Some(name.as_bytes().to_vec()),
        _ => None,
    }
}

/// An integer, for [`inherited`].
pub(crate) fn integer(value: &Value) -> Option<i64> {
    match value.object() {
        Some(Object::Int(value)) => Some(*value),
        _ => None,
    }
}

/// The outcome of the lookup of a resource a `/DA` names.
enum Lookup {
    Found(Value, Place),
    /// The resource is named nowhere.
    Missing,
    /// A dictionary on the way lies directly in the catalog, with no value of its own to load
    /// the resource from: *not drawn here*.
    Unreachable,
}

//
//
//
//
//
//
//
fn da_resource(
    run: &mut Run<'_, '_>,
    value: &Value,
    category: Category,
    name: &[u8],
    widget: bool,
) -> Result<Lookup, Error> {
    let key = crate::memo::category_key(category);
    match form_at(run, &[b"DR", key])? {
        Some(Some(fonts)) => {
            if let Some((value, place)) = named_in(run, &fonts, category, name)? {
                return Ok(Lookup::Found(value, place));
            }
        }
        Some(None) => return Ok(Lookup::Unreachable),
        None => {}
    }
    let own = value
        .dict()
        .is_some_and(|dict| dict.get(b"DR").is_some() || dict.get(b"Parent").is_some());
    let mut nodes = Vec::new();
    if widget && !own {
        // D is `/AcroForm`: its `/DR` was read above; gs reads its `/Resources` first when it has
        // one.
        if let Some(Some(fonts)) = form_at(run, &[b"Resources", key])?
            && let Some((value, place)) = named_in(run, &fonts, category, name)?
        {
            return Ok(Lookup::Found(value, place));
        }
        nodes.push(value.clone());
    } else {
        nodes.push(value.clone());
        nodes.extend(parents(run, value)?);
    }
    for node in &nodes {
        let holder: &[u8] = if node.key(b"Resources").is_some() {
            b"Resources"
        } else {
            b"DR"
        };
        if let Some(resources) = entry(run, node, holder)?
            && let Some(fonts) = entry(run, &resources, key)?
            && let Some((value, place)) = named_in(run, &fonts, category, name)?
        {
            return Ok(Lookup::Found(value, place));
        }
    }
    if !widget
        && let Some(page) = entry(run, value, b"P")?
        && let Some(resources) = entry(run, &page, b"Resources")?
        && let Some(fonts) = entry(run, &resources, key)?
        && let Some((value, place)) = named_in(run, &fonts, category, name)?
    {
        return Ok(Lookup::Found(value, place));
    }
    let context = run.page_context;
    Ok(match run.resolve_in(context, 0, category, name)? {
        Some((value, place)) => Lookup::Found(value, place),
        None => Lookup::Missing,
    })
}

/// The dictionary at `path` under `/AcroForm` of the catalog ([`ifpdf_model::own_form`]):
/// `Some(None)` where the catalog has `/AcroForm` but no value of its own to read it from.
fn form_at(run: &mut Run<'_, '_>, path: &[&[u8]]) -> Result<Option<Option<Value>>, Error> {
    let Some(form) = ifpdf_model::own_form(run.it.doc)? else {
        let present = run.it.doc.catalog().get(b"AcroForm").is_some();
        return Ok(present.then_some(None));
    };
    let Some(mut value) = resolve(&mut run.memo, form)?
        .filter(|found| found.stream().is_none() && found.dict().is_some())
    else {
        return Ok(None);
    };
    for key in path {
        match entry(run, &value, key)? {
            Some(next) => value = next,
            None => return Ok(None),
        }
    }
    Ok(Some(Some(value)))
}

/// The dictionary of `key` in `value`, a reference resolved; a stream, null or another type:
/// `None`.
fn entry(run: &mut Run<'_, '_>, value: &Value, key: &[u8]) -> Result<Option<Value>, Error> {
    let Some(child) = value.key(key) else {
        return Ok(None);
    };
    Ok(resolve(&mut run.memo, child)?
        .filter(|found| found.stream().is_none() && found.dict().is_some()))
}

/// The resource `name` of the subdictionary `fonts` with its memory place: an indirect one by its
/// number; a direct one in an indirect `/Font` by that dictionary's entry, as a resource lookup
/// keys it; else by its path in the object that holds it, so that a font of a direct `/DR` too is
/// loaded once per run.
fn named_in(
    run: &mut Run<'_, '_>,
    fonts: &Value,
    category: Category,
    name: &[u8],
) -> Result<Option<(Value, Place)>, Error> {
    // A colour space is an array or a name (ISO 32000-2 8.6.3), a font a dictionary, a tiling pattern
    // a stream (8.7.3.1).
    let value = match (category, fonts.key(name)) {
        (_, None) => None,
        (Category::ColorSpace, Some(child)) => resolve(&mut run.memo, child)?
            .filter(|found| !matches!(found.object(), None | Some(Object::Null))),
        (Category::Pattern, Some(child)) => {
            resolve(&mut run.memo, child)?.filter(|found| found.dict().is_some())
        }
        _ => entry(run, fonts, name)?,
    };
    let Some(value) = value else {
        return Ok(None);
    };
    let place = match (value.id(), fonts.id()) {
        (Some(id), _) => Place::Object(id),
        (None, Some(holder)) => Place::Entry(holder, Name::new(name)),
        (None, None) => Place::Direct(value.holder(), value.path().into()),
    };
    Ok(Some((value, place)))
}

/// The `/Parent` chain of `value`: dictionaries, no repeat, at most the region depth limit.
pub(crate) fn parents(run: &mut Run<'_, '_>, value: &Value) -> Result<Vec<Value>, Error> {
    let mut out = Vec::new();
    let mut seen: BTreeSet<ObjId> = value.id().into_iter().collect();
    let depth = run.it.options.limits.depth;
    let mut node = value.clone();
    while out.len() < depth {
        run.memo.charge(1, node.id())?;
        let Some(next) = entry(run, &node, b"Parent")? else {
            break;
        };
        if let Some(id) = next.id()
            && !seen.insert(id)
        {
            break;
        }
        out.push(next.clone());
        node = next;
    }
    Ok(out)
}

/// A piece ready to enter.
#[derive(Clone)]
pub(crate) struct Ready {
    /// The content, without resource names.
    pub(crate) text: String,
    /// The opacity of fill and stroke, of a grouped piece that of its group.
    pub(crate) opacity: Option<f64>,
    /// The initial colour in a named space of `/DA`: of the fills of a text piece, of the strokes of
    /// another.
    pub(crate) color: Option<OwnColor>,
    pub(crate) kind: ReadyKind,
}

impl Ready {
    /// A text piece ([`ReadyKind::Text`]).
    pub(crate) fn is_text(&self) -> bool {
        matches!(self.kind, ReadyKind::Text { .. })
    }
}

#[derive(Clone)]
pub(crate) enum ReadyKind {
    Plain,
    /// [`OwnKind::Group`].
    Group {
        bbox: [f64; 4],
        multiply: bool,
    },
    /// A text piece: its font and size set in the initial state (the content has no `Tf`), and the
    /// width of each byte of a simple font the layout used, in thousandths of the text unit (empty
    /// for a Type 0 font).
    Text {
        font: Arc<Font>,
        size: f64,
        widths: BTreeMap<u8, f64>,
    },
}

/// The font of a kept text piece.
#[derive(Clone, Debug)]
pub(crate) enum KeptFont {
    /// A font dictionary of the document where it lies, no copy ([`by_reference`]).
    Found(Value),
    /// The non-embedded simple font of the name ([`Source::Named`]).
    Named(&'static str),
}

impl Source {
    /// The font as the writer of a kept drawing holds it.
    pub(crate) fn kept(&self) -> KeptFont {
        match self {
            Source::Found { value, .. } => KeptFont::Found(value.clone()),
            Source::Named(name) => KeptFont::Named(name),
        }
    }
}

/// `value` as a resource dictionary holds it: a reference to it if indirect, else a copy of the
/// object, whose bytes [`kept_weight`] counts and the caller has charged.
pub(crate) fn by_reference(value: &Value) -> Object {
    match value.id() {
        Some(id) => Object::Ref(id),
        None => value.object().cloned().unwrap_or(Object::Null),
    }
}

/// The bytes the direct objects of the resources of a kept drawing will take, one copy for each: a
/// font or a colour space of a direct `/DR`. An indirect one is a reference. Each object walked is
/// charged to the work of the run.
pub(crate) fn kept_weight(
    memo: &mut Memo<'_>,
    pieces: &[Ready],
    fonts: &[KeptFont],
) -> Result<usize, Error> {
    let mut stack: Vec<&Object> = (fonts.iter())
        .filter_map(|font| match font {
            KeptFont::Found(font) => Some(font),
            KeptFont::Named(_) => None,
        })
        .chain(
            pieces
                .iter()
                .filter_map(|piece| Some(&piece.color.as_ref()?.kept)),
        )
        .filter(|value| value.id().is_none())
        .filter_map(Value::object)
        .collect();
    let mut weight = 0usize;
    while let Some(object) = stack.pop() {
        memo.charge(1, None)?;
        let own = match object {
            Object::Str(bytes) => bytes.len(),
            Object::Name(name) => name.as_bytes().len(),
            Object::Array(items) => {
                stack.extend(items.iter());
                0
            }
            Object::Dict(dict) => {
                stack.extend(dict.iter().map(|(_, value)| value));
                dict.iter().map(|(key, _)| key.as_bytes().len()).sum()
            }
            _ => 0,
        };
        weight = weight
            .saturating_add(own)
            .saturating_add(size_of::<Object>());
    }
    Ok(weight)
}

/// The answer of the flattening census to one annotation of the page.
pub(crate) struct Answer {
    /// [`Annotation::index`]: two direct annotations share an object.
    pub(crate) index: usize,
    /// `None`: the run left the annotation without an answer.
    pub(crate) kept: Option<Kept>,
    /// The run's notes at the annotation's object while it ran the annotation.
    pub(crate) notes: Vec<Warning>,
    /// A valid `/FixedPrint`: the placement is that of the run's media (§12.5.6.22).
    pub(crate) media: bool,
    /// The run left something of the annotation itself out, with a record: the page content that
    /// replaces it would not give the record.
    pub(crate) omits: bool,
}

/// What the run drew of an annotation, so that the writer writes the same.
pub(crate) enum Kept {
    /// Drawn: the pieces as the run drew them (a copy before [`start`]) and the font of each text
    /// piece in order. The stop after them ([`ifpdf_model::OwnAppearance::Halted`]) is the run's
    /// note at the annotation.
    Drawing {
        pieces: Vec<Ready>,
        fonts: Vec<KeptFont>,
        /// The bytes of the direct fonts and spaces the form will copy ([`kept_weight`]).
        direct: usize,
        look: Look,
    },
    /// An appearance stream executed with `matrix` before its own `/Matrix`, in user space
    /// (§12.5.5; the turn of `NoRotate` and the place on the media of `/FixedPrint` are in it),
    /// and painted in `blend`, the annotation's `/BM` where it is a mode other than Normal;
    /// `grouped`: as the group the stream itself does not have.
    Placed {
        matrix: [f64; 6],
        blend: Option<Arc<Object>>,
        grouped: bool,
    },
    /// *Not drawn here* (`annotation_synth`).
    Synth,
    /// Nothing drawn: empty, a note alone, a stop.
    Nothing,
}

/// The pieces of `own` with their content: each text piece's font loaded and laid out; adjacent
/// plain pieces of one opacity share a frame. `None`: a font that cannot be loaded, one whose
/// codes or vertical metrics are unknown ([`laid_out`]), or a text the sink cannot measure
/// ([`text_content`]): *not drawn here*.
pub(crate) fn ready(run: &mut Run<'_, '_>, own: &OwnRun) -> Result<Option<Vec<Ready>>, Error> {
    let mut loaded = Vec::with_capacity(own.fonts.len());
    for source in &own.fonts {
        let found = load(run, source)?;
        match found {
            Ok(font) if laid_out(&font) => loaded.push(font),
            _ => return Ok(None),
        }
    }
    let mut fonts = loaded.into_iter().zip(&own.units);
    let mut colors = own.colors.iter().cloned();
    let mut out: Vec<Ready> = Vec::new();
    for piece in &own.drawing.pieces {
        run.memo.retain(piece.text.len(), None)?;
        let opacity = piece.opacity;
        let color = colors.next().flatten();
        match &piece.kind {
            // One drawing has one named space, on all its plain pieces.
            OwnKind::Plain | OwnKind::Stroked(_) => match out.last_mut() {
                Some(last) if matches!(last.kind, ReadyKind::Plain) && last.opacity == opacity => {
                    last.text.push(' ');
                    last.text.push_str(&piece.text);
                }
                _ => out.push(Ready {
                    text: piece.text.clone(),
                    opacity,
                    color,
                    kind: ReadyKind::Plain,
                }),
            },
            OwnKind::Group { bbox, multiply } => out.push(Ready {
                text: piece.text.clone(),
                opacity,
                color,
                kind: ReadyKind::Group {
                    bbox: *bbox,
                    multiply: *multiply,
                },
            }),
            OwnKind::Text(text) => {
                let Some((font, unit)) = fonts.next() else {
                    return Ok(None);
                };
                let at = run.frame().map_or(0, |frame| frame.current);
                crate::text::font_set(run, &font, at);
                let size = printed(text.size);
                if let OwnUnit::Faced(faced) = unit {
                    let like = (opacity, color);
                    if !faced_content(run, text, faced, &font, size, like, &mut out)? {
                        return Ok(None);
                    }
                    continue;
                }
                let laid = text_content(run, text, unit, &font, size)?;
                let Some((content, widths)) = laid else {
                    return Ok(None);
                };
                out.push(Ready {
                    text: content,
                    opacity,
                    color,
                    kind: ReadyKind::Text { font, size, widths },
                });
            }
            // Made a text piece by [`prepare`].
            OwnKind::Field(_) => return Ok(None),
        }
    }
    Ok(Some(out))
}

/// Whether a text can be laid out in `font`: a Type 0 one with a CMap that reads and, if vertical, a
/// `/W2` that parses; a Type 3 one that the render draws, with a `/FontMatrix` that is not
/// degenerate.
fn laid_out(font: &Font) -> bool {
    !(font.type3.as_ref()).is_some_and(|type3| type3.substituted || type3.degenerate)
        && font.cmap_fault().is_none()
        && !font.vertical_widths_unparsed()
}

/// A number as the content gives it to the interpreter: its 6-digit form.
fn printed(value: f64) -> f64 {
    crate::own_number(value).parse().unwrap_or(0.0)
}

/// The font of `source`: one of the document through the run's font memory, or the synthetic
/// simple font of a name (`/Type /Font /Subtype /Type1 /BaseFont /<name> /Encoding
/// /WinAnsiEncoding`, no `/Widths`, `/FontDescriptor`), one per name per run.
fn load(run: &mut Run<'_, '_>, source: &Source) -> Result<Result<Arc<Font>, Unloaded>, Error> {
    match source {
        Source::Found { value, place } => crate::text::font_of(run, value.clone(), place.clone()),
        Source::Named(name) => made(run, name, || {
            format!(
                "<< /Type /Font /Subtype /Type1 /BaseFont /{name} /Encoding /WinAnsiEncoding >>"
            )
        }),
    }
}

/// The synthetic font `key` of the dictionary `text`, made once per run.
fn made(
    run: &mut Run<'_, '_>,
    key: &str,
    text: impl FnOnce() -> String,
) -> Result<Result<Arc<Font>, Unloaded>, Error> {
    // No resource dictionary has this context number: the place is the name's own.
    let place = Place::Local(usize::MAX, Category::Font, Name::new(key.as_bytes()));
    if let Some(found) = run.cache.fonts.get(&place) {
        return Ok(found.clone());
    }
    let text = text();
    run.memo.retain(text.len(), None)?;
    match synthetic(&text)? {
        Some(value) => fresh(run, value, place),
        None => Ok(Err("the synthetic font dictionary is missing".into())),
    }
}

/// A font loaded at `place`, its bytes held by the run, kept in the run's font memory.
fn fresh(
    run: &mut Run<'_, '_>,
    value: Value,
    place: Place,
) -> Result<Result<Arc<Font>, Unloaded>, Error> {
    let unmapped = run.draws_broken_cmaps();
    let found = crate::font::load(&mut run.memo, value, place.clone(), unmapped)?.map(Arc::new);
    let weight = match &found {
        Ok(font) => font.weight(),
        Err(refusal) => refusal.text().len(),
    };
    run.memo.retain(ENTRY + weight, None)?;
    run.cache.fonts.insert(place, found.clone());
    Ok(found)
}

/// The synthetic font dictionary `font`, a direct value of an in-memory PDF as the substitute
/// of a `Tf` name not found is: its values are direct, so nothing in it resolves against the
/// document of the page. For own appearance text only.
fn synthetic(font: &str) -> Result<Option<Value>, Error> {
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1 1] /Resources << /Font << /F \
             {font} >> >> >>"
        ),
    ];
    let mut pdf = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::with_capacity(objects.len());
    for (index, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n{object}\nendobj\n", index + 1).as_bytes());
    }
    let xref = pdf.len();
    pdf.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for offset in offsets {
        pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    let doc = Document::open(Bytes::from(pdf), &Limits::default())?;
    Ok(doc.value(ObjId::new(3, 0))?.and_then(|page| {
        page.key(b"Resources")
            .and_then(|resources| resources.key(b"Font"))
            .and_then(|fonts| fonts.key(b"F"))
    }))
}

/// The codes `font` makes of the string `bytes`, with their widths: by the font, else by its
/// program through [`crate::Sink::width`].
fn codes_of(run: &mut Run<'_, '_>, font: &Arc<Font>, bytes: &[u8]) -> Vec<(Code, MarkCode)> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(rest) = bytes.get(at..).filter(|rest| !rest.is_empty()) {
        let next = font.next_code(rest);
        at += next.len.max(1);
        let found = font.raw_width(next.code);
        let width = match found {
            Width::Widths(width) | Width::Cid(width) => width.exact,
            Width::Program => run.sink.width(font, next.code, false).unwrap_or(0.0),
            Width::Unknown => 0.0,
        };
        // A Type 3 width is in glyph space (ISO 32000-2 Table 110).
        let width = match &font.type3 {
            Some(type3) => width * type3.matrix[0] * 1000.0,
            None => width,
        };
        let down = match found {
            Width::Cid(w0) => font.vmetrics(next.code, w0).map(|v| f64::from(v.w1y.gs)),
            _ => None,
        };
        let code = MarkCode {
            code: next.code,
            raw: next.raw,
            len: next.len,
            width,
            down,
        };
        out.push((next, code));
    }
    out
}

/// The height of "Hy" in the Type 3 `font` at size 1 (measure `s316_shapes`, `sh_t3_*`): of the
/// union of the `d1` boxes of the two glyphs through `/FontMatrix`; where one is absent or opens
/// otherwise, of `/FontBBox`; where that is 0, the size. Found once per font and run.
///
fn type3_height(
    run: &mut Run<'_, '_>,
    font: &Font,
    type3: &crate::font::Type3,
) -> Result<f64, Error> {
    if let Some(height) = run.cache.codes.heights.get(&font.place) {
        return Ok(*height);
    }
    let height = type3_read(run, font, type3)?;
    run.memo.retain(ENTRY, None)?;
    run.cache.codes.heights.insert(font.place.clone(), height);
    Ok(height)
}

/// The height of [`type3_height`] read from the font; the bytes of the glyph descriptions read for
/// it are lexed ones.
fn type3_read(
    run: &mut Run<'_, '_>,
    font: &Font,
    type3: &crate::font::Type3,
) -> Result<f64, Error> {
    let [_, b, _, d, _, _] = type3.matrix;
    // The lowest and highest y of the corners of a box.
    let span = |[x0, y0, x1, y1]: [f64; 4]| {
        let corners = [(x0, y0), (x0, y1), (x1, y0), (x1, y1)].map(|(x, y)| x * b + y * d);
        corners
            .into_iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), y| {
                (low.min(y), high.max(y))
            })
    };
    let mut glyphs = Some((f64::INFINITY, f64::NEG_INFINITY));
    for code in *b"Hy" {
        let marked = match type3.procs.get(&u32::from(code)) {
            Some(proc) => match unless_broken(run.memo.decode(proc).map(Some))? {
                Some(data) => {
                    let (read, marked) = marked_box(&data);
                    run.lexed(read)?;
                    marked
                }
                None => None,
            },
            None => None,
        };
        glyphs = glyphs.zip(marked).map(|((low, high), marked)| {
            let (bottom, top) = span(marked);
            (low.min(bottom), high.max(top))
        });
    }
    if let Some((low, high)) = glyphs {
        return Ok(high - low);
    }
    let bbox = match run.key(&font.value, b"FontBBox")? {
        Some(found) => numbers(run, &found)?,
        None => None,
    };
    let height = bbox.map_or(0.0, |bbox| {
        let (low, high) = span(bbox);
        high - low
    });
    Ok(if height > 0.0 { height } else { 1.0 })
}

/// The box of the `d1` that opens a glyph description (ISO 32000-2 Table 111), and the bytes read
/// for it, blanks and comments too: all of them where a string or the data ends the search.
fn marked_box(data: &[u8]) -> (usize, Option<[f64; 4]>) {
    let mut lexer = ifpdf_cos::lexer::Lexer::new(data, 0);
    let mut values = Vec::new();
    while values.len() <= 6 {
        let Ok(Some(token)) = lexer.next() else {
            return (data.len(), None);
        };
        let bytes = token.bytes(data);
        let number = std::str::from_utf8(bytes).map(str::parse::<f64>);
        match number {
            Ok(Ok(value)) if value.is_finite() => values.push(value),
            _ => {
                let marked = match values.as_slice() {
                    &[_, _, x0, y0, x1, y1] if bytes == b"d1" => Some([x0, y0, x1, y1]),
                    _ => None,
                };
                return (lexer.position(), marked);
            }
        }
    }
    (lexer.position(), None)
}

/// The four finite numbers of the array `value`.
fn numbers(run: &mut Run<'_, '_>, value: &Value) -> Result<Option<[f64; 4]>, Error> {
    let mut out = [0.0; 4];
    for (index, slot) in out.iter_mut().enumerate() {
        let item = match value.item(index) {
            Some(item) => resolve(&mut run.memo, item)?,
            None => None,
        };
        let Some(number) = (item.as_ref().and_then(Value::object))
            .and_then(crate::read::number)
            .filter(|number| number.is_finite())
        else {
            return Ok(None);
        };
        *slot = number;
    }
    Ok(Some(out))
}

/// The answer of [`text_content`].
type Laid = (String, BTreeMap<u8, f64>);

/// The content of a text piece and the width of each byte of a simple font it used: h of "Hy" at
/// the absolute size (measure `s316_neg`) and W of a caption from [`crate::Sink::marked`] (none:
/// 0), what the show of a string does by the codes the font makes of it ([`codes_of`]), with `Tc`,
/// `Tw` and `Tz` of the kept state. gs adds `Tw` at every byte 20 it shows alone, a whole code or
/// not, in a longer string at a one-byte code 32 (ISO 32000-2 9.3.3), and nothing along x under a
/// vertical font. Above [`crate::MARK_SIZE`] the boxes are those of that size, scaled. `None`: the
/// sink answers an unbounded box, a gauge that failed: *not drawn here*. The content counts in the
/// memory of the run before it is written.
fn text_content(
    run: &mut Run<'_, '_>,
    text: &OwnText,
    unit: &OwnUnit,
    font: &Arc<Font>,
    size: f64,
) -> Result<Option<Laid>, Error> {
    let [tz, tc, tw] = spacing(text);
    let simple = font.single_byte();
    // What a show of each unit does to the position, and the widths of its codes: the units of the
    // text, or the whole of it.
    let mut shows: BTreeMap<&[u8], OwnShow> = BTreeMap::new();
    let mut widths: BTreeMap<u8, f64> = BTreeMap::new();
    for part in unit.parts(&text.bytes) {
        if shows.contains_key(part) {
            continue;
        }
        let mut advance = 0.0;
        let mut word = 0.0;
        for (next, code) in codes_of(run, font, part) {
            let whole = !next.partial && next.len == 1 && next.raw == 32;
            if *unit == OwnUnit::Byte && part == b" " && !whole {
                word = tw;
            }
            if !font.vertical() {
                let space = if whole { tw } else { word };
                advance += (code.width / 1000.0 * size + tc + space) * tz / 100.0;
            }
            if simple && let Ok(byte) = u8::try_from(code.code) {
                widths.insert(byte, code.width);
            }
        }
        shows.insert(part, OwnShow { advance, word });
    }
    let h = line_height(run, font, b"Hy", size, tz, &mut widths)?;
    let caption = if matches!(text.layout, OwnLayout::Caption { .. }) {
        marked(run, font, &text.bytes, size, tz, &mut widths)[0]
    } else {
        0.0
    };
    if !h.is_finite() || !caption.is_finite() {
        return Ok(None);
    }
    let show = |bytes: &[u8]| {
        shows.get(bytes).copied().unwrap_or(OwnShow {
            advance: 0.0,
            word: 0.0,
        })
    };
    let bound = crate::own_text::own_text_bound(text, unit, h, &show);
    run.memo.retain(bound, None)?;
    let content = crate::own_text::own_text_content(text, unit, simple, h, caption, &show);
    Ok(Some((content, widths)))
}

/// `Tz`, `Tc` and `Tw` of the state of `text`; in a comb the last two do not act.
fn spacing(text: &OwnText) -> [f64; 3] {
    let mut out = [100.0, 0.0, 0.0];
    let [tz, tc, tw] = &mut out;
    for (value, op) in &text.state {
        match *op {
            "Tz" => *tz = printed(*value),
            "Tc" => *tc = printed(*value),
            "Tw" => *tw = printed(*value),
            _ => {}
        }
    }
    if matches!(text.layout, OwnLayout::Comb { .. }) {
        [*tc, *tw] = [0.0; 2];
    }
    out
}

/// The width and the height in points of the box [`crate::Sink::marked`] answers for `bytes` in
/// `font`, 0 for none, at `size`; above [`crate::MARK_SIZE`] at that size, scaled. The widths of
/// the codes of a simple font go to `widths`.
fn marked(
    run: &mut Run<'_, '_>,
    font: &Arc<Font>,
    bytes: &[u8],
    size: f64,
    tz: f64,
    widths: &mut BTreeMap<u8, f64>,
) -> [f64; 2] {
    let measured = size.abs().min(crate::MARK_SIZE);
    // Pixels of the gauge for a point of the text.
    let scale = crate::MARK_PPI / 72.0
        * if size == 0.0 {
            1.0
        } else {
            measured / size.abs()
        };
    let codes: Vec<MarkCode> = codes_of(run, font, bytes)
        .into_iter()
        .map(|(_, code)| code)
        .collect();
    if font.single_byte() {
        widths.extend(codes.iter().filter_map(|code| {
            let byte = u8::try_from(code.code).ok()?;
            Some((byte, code.width))
        }));
    }
    let shift = |code: u32, matrix: [f32; 6]| font.vertical_shift(code, matrix);
    let glyphs = mark_codes(&codes, measured, tz, &shift);
    run.sink
        .marked(font, &glyphs)
        .map_or([0.0; 2], |[x0, y0, x1, y1]| {
            [(x1 - x0) / scale, (y1 - y0) / scale]
        })
}

/// The height h of a line of text at `size`: of `hy`, the codes of "Hy" in `font`.
fn line_height(
    run: &mut Run<'_, '_>,
    font: &Arc<Font>,
    hy: &[u8],
    size: f64,
    tz: f64,
    widths: &mut BTreeMap<u8, f64>,
) -> Result<f64, Error> {
    let height = match &font.type3 {
        Some(type3) => Some(type3_height(run, font, type3)?),
        None => None,
    };
    Ok(if size == 0.0 {
        0.0
    } else if let Some(height) = height {
        height * size.abs()
    } else {
        marked(run, font, hy, size, tz, widths)[1]
    })
}

/// The stand-in font `face`, made once per run.
fn stand_in(run: &mut Run<'_, '_>, face: Face) -> Result<Option<Arc<Font>>, Error> {
    let found = made(run, &face.key(), || face.dictionary())?;
    let Some(font) = found.ok().filter(|font| laid_out(font)) else {
        return Ok(None);
    };
    let at = run.frame().map_or(0, |frame| frame.current);
    crate::text::font_set(run, &font, at);
    Ok(Some(font))
}

/// The pieces of a text in several fonts added to `out`: one for each run of one font on a line, in
/// reading order, each at its own place, with the opacity and the colour of `like`. The memory of
/// each counts before it is made (D12). A stand-in font has no `/Widths` for the writer of a
/// flattening: such a drawing is not kept ([`OwnRun::of_the_page`]). `false`: *not drawn here*, as
/// in [`text_content`].
fn faced_content(
    run: &mut Run<'_, '_>,
    text: &OwnText,
    faced: &Faced,
    font: &Arc<Font>,
    size: f64,
    like: (Option<f64>, Option<OwnColor>),
    out: &mut Vec<Ready>,
) -> Result<bool, Error> {
    let mut fonts = vec![Arc::clone(font)];
    for face in &faced.faces {
        let Some(font) = stand_in(run, *face)? else {
            return Ok(false);
        };
        fonts.push(font);
    }
    let [tz, tc, tw] = spacing(text);
    let mut advances: BTreeMap<(u8, &[u8]), f64> = BTreeMap::new();
    for (by, part) in (faced.by.iter().copied()).zip(coded(&text.bytes, &faced.lengths)) {
        if advances.contains_key(&(by, part)) {
            continue;
        }
        let Some(font) = fonts.get(usize::from(by)) else {
            return Ok(false);
        };
        let advance = (codes_of(run, font, part).iter())
            .map(|(next, code)| {
                let word = !next.partial && next.len == 1 && next.raw == 32;
                (code.width / 1000.0 * size + tc + if word { tw } else { 0.0 }) * tz / 100.0
            })
            .sum();
        run.memo.retain(ENTRY, None)?;
        advances.insert((by, part), advance);
    }
    let mut widths = BTreeMap::new();
    let mut h = line_height(run, font, b"Hy", size, tz, &mut widths)?;
    if h == 0.0
        && let Some(stand) = stand_in(run, Face::Text(faced.name, 0))?
    {
        h = line_height(run, &stand, &own_faces::HY, size, tz, &mut widths)?;
    }
    if !h.is_finite() {
        return Ok(false);
    }
    let (opacity, color) = like;
    let advance = |by: u8, part: &[u8]| advances.get(&(by, part)).copied().unwrap_or(0.0);
    let mut take = |segment: Segment| {
        let weight = segment.bound(text) + size_of::<Ready>() + ENTRY;
        run.memo.retain(weight, None)?;
        if let Some(font) = fonts.get(usize::from(segment.by)) {
            out.push(Ready {
                text: segment.content(text),
                opacity,
                color: color.clone(),
                kind: ReadyKind::Text {
                    font: Arc::clone(font),
                    size,
                    widths: BTreeMap::new(),
                },
            });
        }
        Ok(())
    };
    crate::own_text::segments(text, faced, h, &advance, &mut take)?;
    Ok(true)
}

/// The pieces of one own appearance left to run, and the continuation of the frame after them.
pub(crate) struct OwnPieces<'d> {
    annotation: Annotation,
    place: ObjId,
    pieces: VecDeque<Ready>,
    look: Look,
    /// The hidden sequences the page content left open (`Run::hidden`), put back after the last
    /// piece: gs draws the graphics of an own appearance there.
    hidden: usize,
    then: Option<Cont<'d>>,
}

/// How the pieces are painted onto the page: `turn`, the inverse of the page rotation about the
/// upper-left corner of `/Rect` (`NoRotate`, ISO 32000-2 §12.5.3) before the device matrix;
/// `blend`, the annotation's `/BM` where it is a mode other than Normal (Table 166).
#[derive(Clone, Default)]
pub(crate) struct Look {
    pub(crate) turn: Option<Matrix>,
    pub(crate) blend: Option<Arc<Object>>,
}

/// Run `pieces` one after the other: the next piece enters after the previous one leaves, so a
/// grouped piece is composited onto what the earlier ones left (gs composites the first `Highlight`
/// group, then the second onto the result); each in the initial graphics state with the page
/// resources, its opacity set on that state for fill and stroke (not under `Force::opaque`), turned
/// by `look`. With its blend mode all of them are inside one non-isolated, non-knockout group of
/// the page's media box, and the group is composited in the mode (ISO 32000-2 12.5.5).
///
pub(crate) fn start<'d>(
    run: &mut Run<'_, 'd>,
    annotation: Annotation,
    pieces: Vec<Ready>,
    place: ObjId,
    look: Look,
) -> Result<(), Error> {
    let hidden = std::mem::take(&mut run.hidden);
    if hidden == 0 || !pieces.is_empty() {
        run.memo.feature(Feature::Annotation);
    }
    let mut then = run.frame_mut().and_then(|frame| frame.cont.take());
    let mut hidden = hidden;
    if let Some(blend) = look.blend.clone().filter(|_| !pieces.is_empty()) {
        if hidden > 0 {
            // After the group: the sequences put back.
            then = Some(Cont::Pieces(Box::new(OwnPieces {
                annotation: annotation.clone(),
                place,
                pieces: VecDeque::new(),
                look: Look::default(),
                hidden,
                then,
            })));
            hidden = 0;
        }
        if let Some(frame) = run.frame_mut() {
            frame.cont = then.take();
        }
        let matrix = Matrix::start(run.it.options.device);
        let grouped = Grouped {
            matrix,
            bbox: run.page.media_box(),
            inner: GState::new(matrix),
            alpha: GState::new(matrix).alpha,
            blend,
        };
        if !group(run, annotation.clone(), "", place, grouped)? {
            return Ok(());
        }
    }
    resume(
        run,
        OwnPieces {
            annotation,
            place,
            pieces: pieces.into(),
            look,
            hidden,
            then,
        },
    )
}

/// The next piece of `own` ([`Cont::Pieces`]).
pub(crate) fn resume<'d>(run: &mut Run<'_, 'd>, mut own: OwnPieces<'d>) -> Result<(), Error> {
    let Some(piece) = own.pieces.pop_front() else {
        run.hidden += own.hidden;
        if let Some(frame) = run.frame_mut() {
            frame.cont = own.then;
        }
        return Ok(());
    };
    let annotation = own.annotation.clone();
    let place = own.place;
    let look = own.look.clone();
    let cont = if own.pieces.is_empty() && own.hidden == 0 {
        own.then.take()
    } else {
        Some(Cont::Pieces(Box::new(own)))
    };
    if let Some(frame) = run.frame_mut() {
        frame.cont = cont;
    }
    enter(run, annotation, piece, place, look)
}

/// The frames of one piece: an annotation frame with the content; a grouped piece, an empty
/// annotation frame and in it the content as a form whose transparency group is non-isolated,
/// non-knockout, of the piece's opacity, clipped to its `bbox`, its initial blend mode Multiply,
/// composited with Normal or Multiply; inside the group of the `look`'s blend mode always with
/// Normal ([`start`]).
fn enter<'d>(
    run: &mut Run<'_, 'd>,
    annotation: Annotation,
    piece: Ready,
    place: ObjId,
    look: Look,
) -> Result<(), Error> {
    let device = Matrix::start(run.it.options.device);
    let start = look.turn.map_or(device, |turn| turn.then(&device));
    let mode = run.frame().map(|frame| frame.mode).unwrap_or_default();
    let mut state = GState::new(start);
    if let Some(alpha) = piece.opacity.filter(|_| !run.force.opaque) {
        state.alpha.fill = alpha;
        state.alpha.stroke = alpha;
        if alpha < 1.0 {
            run.memo.feature(Feature::ConstantAlpha);
        }
    }
    let context = run.page_context;
    let (bbox, multiply) = match piece.kind {
        ReadyKind::Group { bbox, multiply } => (bbox, multiply),
        kind => {
            let fill = matches!(kind, ReadyKind::Text { .. });
            if let ReadyKind::Text { font, size, .. } = kind {
                state.text.font = Some(font);
                state.text.size = size;
                state.text.gs.size = size as f32;
            }
            let entered = run.enter(NewFrame {
                scope: ScopeData::Annotation {
                    annotation: Box::new(annotation),
                    matrix: start,
                    _page: std::marker::PhantomData,
                },
                level: Level::Annotation,
                content: content(&piece.text, place),
                context,
                inherited: None,
                void: false,
                state,
                mode,
                object: Some(place),
                key: None,
            })?;
            if entered && let Some(color) = piece.color {
                set_color(run, color, fill)?;
            }
            return run.segments();
        }
    };
    let blend = |name: &[u8]| Arc::new(Object::Name(Name::new(name)));
    let mut inner = GState::new(start);
    inner.blend = blend(b"Multiply");
    let multiply = multiply && look.blend.is_none();
    let grouped = Grouped {
        matrix: start,
        bbox: Rect {
            left: bbox[0],
            bottom: bbox[1],
            right: bbox[2],
            top: bbox[3],
        },
        inner,
        alpha: state.alpha,
        blend: blend(if multiply { b"Multiply" } else { b"Normal" }),
    };
    if group(run, annotation, &piece.text, place, grouped)? && run.visible() {
        run.memo.feature(Feature::FormGroup);
        run.memo.feature(Feature::BlendMode);
    }
    run.segments()
}

/// The content `text` of an own appearance at `place`.
fn content(text: &str, place: ObjId) -> Arc<Content> {
    Arc::new(Content::single(
        Arc::from(text.as_bytes()),
        StreamRef::Object(place),
    ))
}

/// The group §12.5.5 gives an appearance without one: non-isolated, non-knockout, without a colour
/// space (ISO 32000-2 Table 145: only an isolated one has it).
pub(crate) fn plain_group(value: &Value) -> Group {
    Group {
        value: value.clone(),
        transparency: true,
        isolated: false,
        knockout: false,
        space: None,
        color_space: None,
    }
}

/// How [`group`] is placed and composited: its state inside is `inner`, clipped to `bbox`.
struct Grouped<'d> {
    matrix: Matrix,
    bbox: Rect,
    inner: GState<'d>,
    alpha: Alpha,
    blend: Arc<Object>,
}

/// The frames of a group of an own appearance: an annotation frame without content, and in it
/// `text` as a form with a [`plain_group`]. Whether both were entered.
fn group<'d>(
    run: &mut Run<'_, 'd>,
    annotation: Annotation,
    text: &str,
    place: ObjId,
    grouped: Grouped<'d>,
) -> Result<bool, Error> {
    let Grouped {
        matrix,
        bbox,
        mut inner,
        alpha,
        blend,
    } = grouped;
    let context = run.page_context;
    let mode = run.frame().map(|frame| frame.mode).unwrap_or_default();
    let value = annotation.value.clone();
    let entered = run.enter(NewFrame {
        scope: ScopeData::Annotation {
            annotation: Box::new(annotation),
            matrix,
            _page: std::marker::PhantomData,
        },
        level: Level::Annotation,
        content: content("", place),
        context,
        inherited: None,
        void: false,
        state: GState::new(matrix),
        mode,
        object: Some(place),
        key: None,
    })?;
    if !entered {
        return Ok(false);
    }
    run.bbox_clip(&mut inner, &bbox, matrix);
    let caller = Box::new(Caller {
        alpha,
        blend,
        soft_mask: None,
        overprint: inner.overprint,
    });
    run.enter(NewFrame {
        scope: ScopeData::Form {
            form: value.clone(),
            matrix,
            bbox,
            group: Some(plain_group(&value)),
            caller,
        },
        level: Level::Annotation,
        content: content(text, place),
        context,
        inherited: None,
        void: false,
        state: inner,
        mode,
        object: Some(place),
        key: None,
    })
}
