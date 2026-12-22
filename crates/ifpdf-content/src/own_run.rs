//! The run of own appearances whose pieces are grouped or text (S1-171 P2, E1, E2, E7, E10;
//! `docs/tasks/S1-171/design.md` "P2"): the font of a text piece, its layout by the sink's marked
//! box and the interpreter's advance, and the pieces run one after the other.
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use ifpdf_model::{
    Annotation, BorderNote, Bytes, Category, Document, Error, Limits, Name, ObjId, Object,
    OwnDrawing, OwnField, OwnKind, OwnText, OwnTextFont, Rect, Value,
};

use crate::census::Feature;
use crate::cmap::CMapFaultKind;
use crate::content::Content;
use crate::events::{Caller, StreamRef};
use crate::font::{Font, Unloaded, Width};
use crate::matrix::Matrix;
use crate::memo::{ENTRY, Place};
use crate::read::resolve;
use crate::run::{Cont, Level, NewFrame, Run, ScopeData};
use crate::state::{GState, Group};

/// The font of a text piece once looked up (`design.md`, "Text piece: model → run", step 1).
pub(crate) enum Source {
    /// A font dictionary of the document at its memory place; `cached`: the place is the one a
    /// resource lookup of the same dictionary gives, so the run's font memory is shared.
    Found {
        value: Value,
        place: Place,
        cached: bool,
    },
    /// The non-embedded simple font of the name (`Helvetica`, `Times-Bold`).
    Named(&'static str),
}

/// An own appearance as the run draws it: the builder's drawing, a `Field` piece already made a
/// text piece, and the font of each text piece in order.
pub(crate) struct OwnRun {
    pub(crate) drawing: OwnDrawing,
    pub(crate) fonts: Vec<Source>,
    /// A second note at the annotation, `pdf.gs_repair`, drawn and never stopping, beside the
    /// drawing's own (brief S1-179 P2, D8, coordinator decision 2: the circular `/Parent` of a
    /// widget kid).
    pub(crate) repair: Option<&'static str>,
}

impl OwnRun {
    /// A drawing of plain pieces only.
    pub(crate) fn plain(drawing: OwnDrawing) -> Box<OwnRun> {
        Box::new(OwnRun {
            drawing,
            fonts: Vec::new(),
            repair: None,
        })
    }
}

/// The decisions of the run on a drawing with grouped or text pieces (brief S1-171 P2, E2, E7,
/// E10): `None` is *not drawn here*. A grouped piece under `Force::opaque` (`-dNOTRANSPARENCY`,
/// `docs/research/29` §5 item 10); a text piece where the content left a hidden marked-content
/// sequence open (§5 item 8); a widget field whose `/AcroForm` `/DA`, `/Q` or `/Ff` does not
/// complete it; a `/DA` font not found whose name the engine map gives a font other than
/// Helvetica; bytes a font of a name may not show.
pub(crate) fn prepare(
    run: &mut Run<'_, '_>,
    annotation: &Annotation,
    mut drawing: OwnDrawing,
) -> Result<Option<Box<OwnRun>>, Error> {
    let grouped = drawing
        .pieces
        .iter()
        .any(|piece| matches!(piece.kind, OwnKind::Group { .. }));
    let text = drawing
        .pieces
        .iter()
        .any(|piece| matches!(piece.kind, OwnKind::Text(_) | OwnKind::Field(_)));
    if (grouped && run.force.opaque) || (text && !run.visible()) {
        return Ok(None);
    }
    let missing = drawing.font.take().map(|font| font.missing);
    let mut fonts = Vec::new();
    for piece in &mut drawing.pieces {
        if let OwnKind::Field(field) = &piece.kind {
            let Some(text) = field_text(run, field)? else {
                return Ok(None);
            };
            piece.kind = OwnKind::Text(Box::new(text));
        }
        let OwnKind::Text(text) = &piece.kind else {
            continue;
        };
        let source = match &text.font {
            OwnTextFont::Named(name) => Source::Named(name),
            OwnTextFont::Da { name, widget } => {
                // The font found, or the note of the font drawn in its place.
                let found = match da_font(run, &annotation.value, name, *widget)? {
                    Lookup::Found(source) => match unknown_cmap(run, &source)? {
                        Some(note) => Err(note),
                        None => Ok(source),
                    },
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
                        // P1 D2 (d), (e): the font note and Helvetica whatever the name (`t_nf_nope`,
                        // `t_nf_tiro`, `t_nf_helv`); another font of the engine map is not measured.
                        if crate::substitute::mapped(name).is_some() && name != b"Helvetica" {
                            return Ok(None);
                        }
                        drawing.note = Some(BorderNote {
                            code: "pdf.gs_repair",
                            text: note,
                        });
                        Source::Named("Helvetica")
                    }
                }
            }
        };
        if matches!(source, Source::Named(_)) && !text.plain_bytes() {
            return Ok(None);
        }
        if text.size > ifpdf_model::OWN_TEXT_MAX_SIZE && !map_font(run, &source)? {
            return Ok(None);
        }
        fonts.push(source);
    }
    Ok(Some(Box::new(OwnRun {
        drawing,
        fonts,
        repair: None,
    })))
}

/// The note of a found `/DA` font that is a Type 0 one of an unknown CMap, which gs draws as a
/// name found nowhere (S1-296 measure `s296c`, `oa_*_unk_*`, `oa_*_none_*`, `oa_*_body_*`); `None`
/// for any other font, and for a sink that does not take the stand-in
/// ([`crate::text::unknown_cmap`]).
fn unknown_cmap(run: &mut Run<'_, '_>, source: &Source) -> Result<Option<&'static str>, Error> {
    let Source::Found { value, .. } = source else {
        return Ok(None);
    };
    let subtype = match value.key(b"Subtype") {
        Some(child) => resolve(&mut run.memo, child)?.and_then(|found| found.object().cloned()),
        None => None,
    };
    if !matches!(subtype, Some(Object::Name(name)) if name.as_bytes() == b"Type0") {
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

/// The notes of [`unknown_cmap`], one per clause.
const DA_UNKNOWN_CMAP: &str = "annotation without /AP: /Encoding of the Type0 font of /DA names no \
                               CMap (ISO 32000-2 9.7.5.2), drawn with Helvetica";
const DA_UNKNOWN_BASE: &str = "annotation without /AP: the CMap stream of the font of /DA is based \
                               on an unknown CMap (ISO 32000-2 9.7.5.3), drawn with Helvetica";

/// Whether `source` is a non-embedded font of a name the engine's font map holds (S1-179 P1, D3):
/// a font of a name, or a found font dictionary whose `/BaseFont` [`crate::substitute::mapped`]
/// resolves and whose `/FontDescriptor` has no `/FontFile`, `/FontFile2` or `/FontFile3`. Only
/// such a font is drawn above [`ifpdf_model::OWN_TEXT_MAX_SIZE`]: the outline gauges are measured
/// on faces of the map only (measures `s1179_p1`, `s1179_p1c`).
fn map_font(run: &mut Run<'_, '_>, source: &Source) -> Result<bool, Error> {
    let Source::Found { value, .. } = source else {
        return Ok(true);
    };
    let base = match value.key(b"BaseFont") {
        Some(child) => resolve(&mut run.memo, child)?.and_then(|found| found.object().cloned()),
        None => None,
    };
    let Some(Object::Name(name)) = base else {
        return Ok(false);
    };
    if crate::substitute::mapped(name.as_bytes()).is_none() {
        return Ok(false);
    }
    let embedded = entry(run, value, b"FontDescriptor")?.is_some_and(|descriptor| {
        [b"FontFile".as_slice(), b"FontFile2", b"FontFile3"]
            .iter()
            .any(|key| descriptor.key(key).is_some())
    });
    Ok(!embedded)
}

/// The text piece of a widget field (P2 E7): `/DA`, `/Q`, `/Ff` its own, else `/AcroForm`'s
/// (`/Q` and `/Ff` absent: 0); a `/DA` found nowhere or a `/Q` or `/Ff` that is not an integer:
/// `None`.
fn field_text(run: &mut Run<'_, '_>, field: &OwnField) -> Result<Option<OwnText>, Error> {
    let da = match &field.da {
        Some(da) => da.clone(),
        None => match form_entry(run, b"DA")? {
            Some(Object::Str(da)) => da,
            // Brief S1-179 P2, D8 (`wd_noda_t`): no `/DA` at all, Helvetica 12 in black.
            None => Vec::new(),
            Some(_) => return Ok(None),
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
            None => match form_entry(run, key)? {
                None => 0,
                // A `/Q 2` of the form has no note at the widget (brief S1-179 P2, D8): not
                // drawn here.
                Some(Object::Int(2)) if key == b"Q" => return Ok(None),
                Some(Object::Int(value)) => value,
                Some(_) => return Ok(None),
            },
        };
    }
    let [q, ff] = numbers;
    Ok(field.text(&da, q, ff))
}

/// The entry `key` of the interactive form dictionary, a reference resolved; `None`: absent or
/// null.
fn form_entry(run: &mut Run<'_, '_>, key: &[u8]) -> Result<Option<Object>, Error> {
    let Some(Some(form)) = form_at(run, &[])? else {
        return Ok(None);
    };
    let entry = match form.key(key) {
        Some(child) => resolve(&mut run.memo, child)?.and_then(|found| found.object().cloned()),
        None => None,
    };
    Ok(entry.filter(|entry| !matches!(entry, Object::Null)))
}

/// The outcome of a `/DA` font lookup.
enum Lookup {
    Found(Source),
    /// The font is named nowhere.
    Missing,
    /// A dictionary on the way lies directly in the catalog, with no value of its own to load
    /// the font from: *not drawn here*.
    Unreachable,
}

/// The font `name` of a `/DA` `Tf` (`design.md` run step 1): first `/AcroForm /DR /Font` (ISO
/// 32000-2 12.7.4.3, which Table 177 `DA` names); a name not there, the order of `docs/research/29`
/// §1.6.17: the start dictionary D (a `FreeText`: the annotation; a widget: the widget, or
/// `/AcroForm` when the widget has neither `/DR` nor `/Parent`), the `/Parent` chain of D, the
/// page `/Resources` (`/P` of a `FreeText`; a widget: the widget again), the current page's
/// `/Resources`; in each dictionary `/Resources /Font`, or `/DR /Font` when it has no `/Resources`.
fn da_font(
    run: &mut Run<'_, '_>,
    value: &Value,
    name: &[u8],
    widget: bool,
) -> Result<Lookup, Error> {
    match form_at(run, &[b"DR", b"Font"])? {
        Some(Some(fonts)) => {
            if let Some(found) = font_in(run, &fonts, name)? {
                return Ok(Lookup::Found(found));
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
        if let Some(Some(fonts)) = form_at(run, &[b"Resources", b"Font"])?
            && let Some(found) = font_in(run, &fonts, name)?
        {
            return Ok(Lookup::Found(found));
        }
        nodes.push(value.clone());
    } else {
        nodes.push(value.clone());
        nodes.extend(parents(run, value)?);
    }
    for node in &nodes {
        let key: &[u8] = if node.key(b"Resources").is_some() {
            b"Resources"
        } else {
            b"DR"
        };
        if let Some(resources) = entry(run, node, key)?
            && let Some(fonts) = entry(run, &resources, b"Font")?
            && let Some(found) = font_in(run, &fonts, name)?
        {
            return Ok(Lookup::Found(found));
        }
    }
    if !widget
        && let Some(page) = entry(run, value, b"P")?
        && let Some(resources) = entry(run, &page, b"Resources")?
        && let Some(fonts) = entry(run, &resources, b"Font")?
        && let Some(found) = font_in(run, &fonts, name)?
    {
        return Ok(Lookup::Found(found));
    }
    let context = run.page_context;
    Ok(match run.resolve_in(context, 0, Category::Font, name)? {
        Some((value, place)) => Lookup::Found(Source::Found {
            value,
            place,
            cached: true,
        }),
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

/// The font `name` of the font dictionary `fonts` with its memory place: an indirect font by its
/// number; a direct one in an indirect `/Font` by that dictionary's entry, as a resource lookup
/// keys it; else a place of its own, loaded each time.
fn font_in(run: &mut Run<'_, '_>, fonts: &Value, name: &[u8]) -> Result<Option<Source>, Error> {
    let Some(value) = entry(run, fonts, name)? else {
        return Ok(None);
    };
    let name = Name::new(name);
    Ok(Some(match (value.id(), fonts.id()) {
        (Some(id), _) => Source::Found {
            value,
            place: Place::Object(id),
            cached: true,
        },
        (None, Some(holder)) => Source::Found {
            value,
            place: Place::Entry(holder, name),
            cached: true,
        },
        (None, None) => Source::Found {
            place: Place::Entry(value.holder(), name),
            value,
            cached: false,
        },
    }))
}

/// The `/Parent` chain of `value`: dictionaries, no repeat, at most the region depth limit.
fn parents(run: &mut Run<'_, '_>, value: &Value) -> Result<Vec<Value>, Error> {
    let mut out = Vec::new();
    let mut seen: BTreeSet<ObjId> = value.id().into_iter().collect();
    let depth = run.it.options.limits.depth;
    let mut node = value.clone();
    while out.len() < depth {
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
    /// The opacity of fill and stroke; a grouped piece has none of its own.
    pub(crate) opacity: Option<f64>,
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
    /// width of each byte the layout used, in thousandths of the text unit.
    Text {
        font: Arc<Font>,
        size: f64,
        widths: BTreeMap<u8, f64>,
    },
}

/// The font of a kept text piece as a resource dictionary holds it (brief S1-179 P2, D10).
#[derive(Clone, Debug)]
pub(crate) enum KeptFont {
    /// A font dictionary of the document: a reference to it if indirect, else the dictionary.
    Found(Object),
    /// The non-embedded simple font of the name ([`Source::Named`]).
    Named(&'static str),
}

impl Source {
    /// The font as the writer of a kept drawing holds it.
    pub(crate) fn kept(&self) -> KeptFont {
        match self {
            Source::Found { value, .. } => KeptFont::Found(match value.id() {
                Some(id) => Object::Ref(id),
                None => value.object().cloned().unwrap_or(Object::Null),
            }),
            Source::Named(name) => KeptFont::Named(name),
        }
    }
}

/// The answer to an own appearance that the flattening census keeps per annotation (brief S1-179
/// P2, D10): what the run drew, so that the writer writes the same.
#[derive(Clone)]
pub(crate) enum Kept {
    /// Drawn: the pieces as the run drew them (a copy before [`start`]) and the font of each text
    /// piece in order. The stop after them ([`ifpdf_model::OwnAppearance::Halted`]) is the run's
    /// note at the annotation.
    Drawing {
        pieces: Vec<Ready>,
        fonts: Vec<KeptFont>,
    },
    /// *Not drawn here* (`annotation_synth`).
    Synth,
    /// Nothing drawn: empty, a note alone, a stop.
    Nothing,
}

/// The pieces of `own` with their content: each text piece's font loaded and laid out (`design.md`
/// run steps 2–5); adjacent plain pieces of one opacity share a frame. `None`: a font that cannot
/// be loaded, or is not a simple font of one-byte codes (Type 0, Type 3), or a text the sink
/// cannot measure ([`text_content`]): *not drawn here*.
pub(crate) fn ready(run: &mut Run<'_, '_>, own: &OwnRun) -> Result<Option<Vec<Ready>>, Error> {
    let mut loaded = Vec::with_capacity(own.fonts.len());
    for source in &own.fonts {
        let found = load(run, source)?;
        match found {
            Ok(font) if font.type3.is_none() && font.single_byte() => loaded.push(font),
            _ => return Ok(None),
        }
    }
    let mut fonts = loaded.into_iter();
    let mut out: Vec<Ready> = Vec::new();
    for piece in &own.drawing.pieces {
        let opacity = piece.opacity;
        match &piece.kind {
            OwnKind::Plain => match out.last_mut() {
                Some(last) if matches!(last.kind, ReadyKind::Plain) && last.opacity == opacity => {
                    last.text.push(' ');
                    last.text.push_str(&piece.text);
                }
                _ => out.push(Ready {
                    text: piece.text.clone(),
                    opacity,
                    kind: ReadyKind::Plain,
                }),
            },
            OwnKind::Group { bbox, multiply } => out.push(Ready {
                text: piece.text.clone(),
                opacity,
                kind: ReadyKind::Group {
                    bbox: *bbox,
                    multiply: *multiply,
                },
            }),
            OwnKind::Text(text) => {
                let Some(font) = fonts.next() else {
                    return Ok(None);
                };
                let at = run.frame().map_or(0, |frame| frame.current);
                crate::text::font_set(run, &font, at);
                let size = printed(text.size);
                let Some((content, widths)) = text_content(run, text, &font, size) else {
                    return Ok(None);
                };
                out.push(Ready {
                    text: content,
                    opacity,
                    kind: ReadyKind::Text { font, size, widths },
                });
            }
            // Made a text piece by [`prepare`].
            OwnKind::Field(_) => return Ok(None),
        }
    }
    Ok(Some(out))
}

/// A number as the content gives it to the interpreter: its 6-digit form.
fn printed(value: f64) -> f64 {
    crate::own_number(value).parse().unwrap_or(0.0)
}

/// The font of `source`: one of the document through the run's font memory, or the synthetic
/// simple font of a name (`/Type /Font /Subtype /Type1 /BaseFont /<name>`, no `/Encoding`,
/// `/Widths`, `/FontDescriptor`), one per name per run.
fn load(run: &mut Run<'_, '_>, source: &Source) -> Result<Result<Arc<Font>, Unloaded>, Error> {
    match source {
        Source::Found {
            value,
            place,
            cached: true,
        } => crate::text::font_of(run, value.clone(), place.clone()),
        Source::Found {
            value,
            place,
            cached: false,
        } => fresh(run, value.clone(), place.clone(), false),
        Source::Named(name) => {
            // No resource dictionary has this context number: the place is the name's own.
            let place = Place::Local(usize::MAX, Category::Font, Name::new(name.as_bytes()));
            if let Some(found) = run.cache.fonts.get(&place) {
                return Ok(found.clone());
            }
            match synthetic(name)? {
                Some(value) => fresh(run, value, place, true),
                None => Ok(Err("the synthetic font dictionary is missing".into())),
            }
        }
    }
}

/// A font loaded at `place`, its bytes held by the run; kept in the run's font memory where
/// `cache`.
fn fresh(
    run: &mut Run<'_, '_>,
    value: Value,
    place: Place,
    cache: bool,
) -> Result<Result<Arc<Font>, Unloaded>, Error> {
    let unmapped = run.draws_broken_cmaps();
    let found = crate::font::load(&mut run.memo, value, place.clone(), unmapped)?.map(Arc::new);
    let weight = match &found {
        Ok(font) => font.weight(),
        Err(refusal) => refusal.text().len(),
    };
    run.memo.retain(ENTRY + weight, None)?;
    if cache {
        run.cache.fonts.insert(place, found.clone());
    }
    Ok(found)
}

/// The synthetic font dictionary of `name`, a direct value of an in-memory PDF as the substitute
/// of a `Tf` name not found is (D1 of S1-118): its values are direct, so nothing in it resolves
/// against the document of the page. For own appearance text only.
fn synthetic(name: &str) -> Result<Option<Value>, Error> {
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1 1] /Resources << /Font << /F << /Type \
             /Font /Subtype /Type1 /BaseFont /{name} >> >> >> >>"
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

/// The content of a text piece (`design.md` run steps 2–5) and the width of each byte it used: h of
/// "Hy" and W of a caption from [`crate::Sink::marked`] (none: 0), the advance of each byte by the
/// font's widths, else the program's through [`crate::Sink::width`], with `Tc`, `Tw` and `Tz` of the
/// kept state. `None`:
/// the sink answers an unbounded box, a glyph too large to measure (S1-179 P1, coordinator
/// decision P1 (2)): *not drawn here*.
fn text_content(
    run: &mut Run<'_, '_>,
    text: &OwnText,
    font: &Arc<Font>,
    size: f64,
) -> Option<(String, BTreeMap<u8, f64>)> {
    let (mut tz, mut tc, mut tw) = (100.0, 0.0, 0.0);
    for (value, op) in &text.state {
        match *op {
            "Tz" => tz = printed(*value),
            "Tc" => tc = printed(*value),
            "Tw" => tw = printed(*value),
            _ => {}
        }
    }
    let mut widths: BTreeMap<u8, f64> = BTreeMap::new();
    for &byte in text.bytes.iter().chain(b"Hy") {
        if let std::collections::btree_map::Entry::Vacant(slot) = widths.entry(byte) {
            let code = u32::from(byte);
            let width = match font.raw_width(code) {
                Width::Widths(width) | Width::Cid(width) => width.exact,
                Width::Program => run.sink.width(font, code, false).unwrap_or(0.0),
                Width::Unknown => 0.0,
            };
            slot.insert(width);
        }
    }
    let width = |byte: u8| widths.get(&byte).copied().unwrap_or(0.0);
    let scale = crate::MARK_PPI / 72.0;
    let mut mark = |codes: &[u8]| {
        let shown: Vec<f64> = codes.iter().map(|code| width(*code)).collect();
        let glyphs = crate::marking_glyphs(codes, &shown, size, tz);
        run.sink.marked(font, &glyphs)
    };
    let h = if size > 0.0 {
        mark(b"Hy").map_or(0.0, |[_, y0, _, y1]| (y1 - y0) / scale)
    } else {
        0.0
    };
    let caption = if matches!(text.layout, ifpdf_model::OwnLayout::Caption { .. }) {
        mark(&text.bytes).map_or(0.0, |[x0, _, x1, _]| (x1 - x0) / scale)
    } else {
        0.0
    };
    if !h.is_finite() || !caption.is_finite() {
        return None;
    }
    let advance = |byte: u8| {
        (width(byte) / 1000.0 * size + tc + if byte == b' ' { tw } else { 0.0 }) * tz / 100.0
    };
    let content = crate::own_text_content(text, h, caption, &advance);
    Some((content, widths))
}

/// The pieces of one own appearance left to run, and the continuation of the frame after them.
pub(crate) struct OwnPieces<'d> {
    annotation: Annotation,
    place: ObjId,
    pieces: VecDeque<Ready>,
    look: Look,
    then: Option<Cont<'d>>,
}

/// How the pieces are painted onto the page (brief S1-280 P3, M5): `turn`, the inverse of the page
/// rotation about the upper-left corner of `/Rect` (`NoRotate`, ISO 32000-2 §12.5.3) before the
/// device matrix; `blend`, the annotation's `/BM` of a PDF 2.0 file (Table 166).
#[derive(Clone, Default)]
pub(crate) struct Look {
    pub(crate) turn: Option<Matrix>,
    pub(crate) blend: Option<Arc<Object>>,
}

/// Run `pieces` one after the other (brief S1-171 P2, E10): the next piece enters after the
/// previous one leaves, so a grouped piece is composited onto what the earlier ones left (gs
/// composites the first `Highlight` group, then the second onto the result, `docs/research/29`
/// A52); each in the initial graphics state with the page resources, its opacity set on that
/// state for fill and stroke (not under `Force::opaque`), turned and blended by `look`.
pub(crate) fn start<'d>(
    run: &mut Run<'_, 'd>,
    annotation: Annotation,
    pieces: Vec<Ready>,
    place: ObjId,
    look: Look,
) -> Result<(), Error> {
    if run.visible() {
        run.memo.feature(Feature::Annotation);
    }
    let then = run.frame_mut().and_then(|frame| frame.cont.take());
    resume(
        run,
        OwnPieces {
            annotation,
            place,
            pieces: pieces.into(),
            look,
            then,
        },
    )
}

/// The next piece of `own` ([`Cont::Pieces`]).
pub(crate) fn resume<'d>(run: &mut Run<'_, 'd>, mut own: OwnPieces<'d>) -> Result<(), Error> {
    let Some(piece) = own.pieces.pop_front() else {
        if let Some(frame) = run.frame_mut() {
            frame.cont = own.then;
        }
        return Ok(());
    };
    let annotation = own.annotation.clone();
    let place = own.place;
    let look = own.look.clone();
    let cont = if own.pieces.is_empty() {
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
/// non-knockout, of opacity 1, clipped to its `bbox`, its initial blend mode Multiply, composited
/// with Normal or Multiply (`design.md`, "New answers of the builder"), or with the `look`'s blend
/// mode where it has one; a plain or text piece is painted in that mode.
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
    let content = |text: &str| {
        Arc::new(Content::single(
            Arc::from(text.as_bytes()),
            StreamRef::Object(place),
        ))
    };
    let mut state = GState::new(start);
    if let Some(blend) = &look.blend {
        state.blend = Arc::clone(blend);
    }
    if let Some(alpha) = piece.opacity.filter(|_| !run.force.opaque) {
        state.alpha.fill = alpha;
        state.alpha.stroke = alpha;
        if alpha < 1.0 {
            run.memo.feature(Feature::ConstantAlpha);
        }
    }
    let value = annotation.value.clone();
    let scope = ScopeData::Annotation {
        annotation: Box::new(annotation),
        matrix: start,
        _page: std::marker::PhantomData,
    };
    let context = run.page_context;
    let (bbox, multiply) = match piece.kind {
        ReadyKind::Group { bbox, multiply } => (bbox, multiply),
        kind => {
            if let ReadyKind::Text { font, size, .. } = kind {
                state.text.font = Some(font);
                state.text.size = size;
                state.text.gs.size = size as f32;
            }
            run.enter(NewFrame {
                scope,
                level: Level::Annotation,
                content: content(&piece.text),
                context,
                inherited: None,
                void: false,
                state,
                mode,
                object: Some(place),
                key: None,
            })?;
            return run.segments();
        }
    };
    let entered = run.enter(NewFrame {
        scope,
        level: Level::Annotation,
        content: content(""),
        context,
        inherited: None,
        void: false,
        state: GState::new(start),
        mode,
        object: Some(place),
        key: None,
    })?;
    if !entered {
        return Ok(());
    }
    if run.visible() {
        run.memo.feature(Feature::FormGroup);
        run.memo.feature(Feature::BlendMode);
    }
    let blend = |name: &[u8]| Arc::new(Object::Name(Name::new(name)));
    let rect = Rect {
        left: bbox[0],
        bottom: bbox[1],
        right: bbox[2],
        top: bbox[3],
    };
    let mut inner = GState::new(start);
    inner.blend = blend(b"Multiply");
    run.bbox_clip(&mut inner, &rect, start);
    let caller = Box::new(Caller {
        alpha: inner.alpha,
        blend: look
            .blend
            .unwrap_or_else(|| blend(if multiply { b"Multiply" } else { b"Normal" })),
        soft_mask: None,
        overprint: inner.overprint,
    });
    let group = Group {
        value: value.clone(),
        transparency: true,
        isolated: false,
        knockout: false,
        space: None,
        color_space: None,
    };
    run.enter(NewFrame {
        scope: ScopeData::Form {
            form: value,
            matrix: start,
            bbox: rect,
            group: Some(group),
            caller,
        },
        level: Level::Annotation,
        content: content(&piece.text),
        context,
        inherited: None,
        void: false,
        state: inner,
        mode,
        object: Some(place),
        key: None,
    })?;
    run.segments()
}
