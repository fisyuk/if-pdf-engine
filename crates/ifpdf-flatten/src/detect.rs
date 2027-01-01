//! Transparency detection per Annex Q of ISO 32000-2 (T1, T10, T15): an own event sink on top of
//! `Interpreter::census` with printed annotations.
//!
//! An element that is drawn (`visible`: the content of a hidden layer is not a flag, Q.2 'to be
//! rendered') is transparent if its state has a soft mask, `ca` < 1 or `CA` < 1 (either of the two,
//! Q.2 literally), a `/BM` mode other than Normal and Compatible (an array — the first mode the
//! renderer knows); the same — the `/ExtGState` of the shading pattern it is drawn with (Table 75,
//! §11.6.7; T1). An element is a path with fill or stroke, a text show in a drawing mode (for Type
//! 3 — in all modes except 3), an image, `sh`, a form call `Do`. A transparent state at `Do` is a
//! 'pending' reason: if the scope of the form was entered right after `Do`, the form is judged by
//! its events (an empty form is not transparent); if not entered (a repeat of a form, which the
//! census skips, a form with a zero `BBox`), the form is transparent (Q.2), so a repeat does not
//! lose the inherited transparency. A form with `/Group /S /Transparency` that is executed is
//! transparency (Q.3); an image with an `/SMask` stream or, of a JPX, a non-zero `SMaskInData` (Q.4; the
//! key has no meaning for another filter, ISO 32000-2 Table 87); a pattern cell
//! and a Type 3 glyph — like forms: their drawing is judged by their own events (Q.2, Q.5). The
//! content of a soft mask group is not a page element: it is not drawn, and drawing under a mask is
//! already transparent. The page group is not a flag (Q does not name it).
//!
//! Annotations (T10): a drawn stream — on drawing (scope `Scope::Annotation`); other `/AP` streams
//! — by the presence of the keys of ISO 15930-4 §6.16 in the resources, in depth (traversal
//! [`crate::walk`]). The keys `/CA`, `/ca`, `/BM` of the annotation dictionary are not a flag
//! (§12.5.2).
//!
//! The state of the page is that of the interpreter; what is read here from a dictionary is read at
//! the end of its references ([`crate::read`]).
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use ifpdf_blend::Mode;
use ifpdf_content::{
    Flow, GState, Interpreter, Operator, Options, Paint, PaintKind, Scope, Sink, Src, Unread,
    Visibility,
};
use ifpdf_model::{Annotation, Document, Name, ObjId, Object, Value};

use crate::error::{Error, INPUT, LIMIT};
use crate::read::{Held, held, readable};
use crate::walk::{Place, Role, Walker, appearance_streams};
use crate::{AnnotRef, Limits};

/// Why an element is transparent; `stream` is the content stream in which it is drawn.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Reason {
    /// `ca` or `CA` < 1 (Q.2).
    Alpha { stream: Option<ObjId> },
    /// `/BM` is not Normal and not Compatible (Q.2; T1).
    Blend { stream: Option<ObjId> },
    /// The soft mask is a dictionary (Q.2).
    SoftMask { stream: Option<ObjId> },
    /// An executed form with `/Group /S /Transparency` (Q.3).
    Group { form: ObjId },
    /// An image with an `/SMask` stream or, of a JPX, a non-zero `SMaskInData` (Q.4).
    ImageMask { image: ObjId },
    /// Transparency keys of the `/ExtGState` of the shading pattern with which the element is drawn
    /// (T1).
    PatternState { pattern: Option<ObjId> },
}

impl Reason {
    /// A stable name of the kind: for reports and the census.
    pub fn kind(&self) -> &'static str {
        match self {
            Reason::Alpha { .. } => "alpha",
            Reason::Blend { .. } => "blend",
            Reason::SoftMask { .. } => "soft_mask",
            Reason::Group { .. } => "group",
            Reason::ImageMask { .. } => "image_mask",
            Reason::PatternState { .. } => "pattern_state",
        }
    }
}

/// Result of detection on a page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Detection {
    /// Transparent drawn elements of the page content (without annotations).
    pub content: Vec<Reason>,
    /// Transparency only in hidden content (layers, T15): not a sign; its keys
    /// are neutralized with `flatten.layers`.
    pub hidden: Vec<Reason>,
    /// Those of `hidden` that were found in the drawn appearances of annotations: on a flattened
    /// page with `Keep` their neutralization stays.
    ///
    pub hidden_views: Vec<Reason>,
    /// A transparent state was set by `gs`, but there is no transparent drawing on the page (for
    /// the census: '`gs` without drawing').
    pub idle: bool,
    /// Annotations of `/Annots` in order.
    pub annotations: Vec<AnnotDetection>,
    /// The executed content touches optional content (T15; P2, R6): `BDC` with `/OC`,
    /// a form or image with `/OC`, a drawn annotation with `/OC`, drawing with
    /// `visible` = false.
    pub layers: Touched,
    /// The executed content carries structure keys (T15; P2, R7): `/StructParents` or
    /// `/StructParent` of a form, `/StructParent` of a drawn image.
    pub structure: Touched,
}

/// Where the sign was found: in the page content or in the drawn appearances of annotations (with
/// `Keep` annotations are not in the raster: only `content` counts).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Touched {
    pub content: bool,
    pub annotations: bool,
}

impl Touched {
    /// The sign concerns the raster: the content, and with `Render` the drawn appearances too.
    pub fn rastered(self, render: bool) -> bool {
        self.content || (render && self.annotations)
    }
}

impl Detection {
    /// The page is transparent by Annex Q: the content or a drawn annotation stream
    /// is transparent.
    pub fn transparent(&self) -> bool {
        !self.content.is_empty() || self.annotations.iter().any(|a| a.drawn_transparent)
    }
}

/// A page annotation (T10).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnnotDetection {
    pub at: AnnotRef,
    pub subtype: Name,
    /// The renderer executed it: printable, an appearance stream exists or, in the flattening with
    /// [`crate::Annotations::Render`], the engine draws the view, and the `/OC` layer is on.
    pub drawn: bool,
    /// Printable with `/OC` (on the dictionary or on the appearance stream) that the renderer did
    /// not execute: hidden
    /// by a layer (T15).
    pub layer_hidden: bool,
    /// The drawn stream is transparent when drawn.
    pub drawn_transparent: bool,
    /// Other `/AP` streams (for a drawn annotation, all but the drawn one; for an undrawn one,
    /// all), transparent by the presence of the §6.16 keys.
    pub other_transparent: Vec<ObjId>,
    /// The first reason why the drawn stream is transparent.
    pub reason: Option<Reason>,
}

/// What an element of `/Annots` takes of [`Limits::walk`]: itself and the three keys every
/// annotation is asked for (`/F`, `/AP`, `/OC`).
const ELEMENT: usize = 4;

/// Charges the elements of the `/Annots` of `pages`, null and broken ones included, to a count of
/// their own against [`Limits::walk`], from the page dictionaries alone: many pages can share one
/// array, and each keeps a record for each of its elements. A page or an array that cannot be read
/// adds nothing: the pass over the pages gives its error.
pub(crate) fn charge_annotations(
    doc: &Document,
    pages: std::ops::Range<u32>,
    limits: &Limits,
) -> Result<(), Error> {
    let mut left = limits.walk;
    for number in pages {
        let Some(Ok(page)) = doc.page_value(number as usize + 1) else {
            continue;
        };
        let annots = held(doc, page.dict().and_then(|page| page.get(b"Annots")));
        let items = match annots.as_ref().ok().and_then(Option::as_ref) {
            Some(annots) => match annots.object() {
                Some(Object::Array(items)) => items.len(),
                _ => 0,
            },
            None => 0,
        };
        let taken = items.saturating_mul(ELEMENT);
        left = left.checked_sub(taken).ok_or_else(|| {
            Error::new(
                LIMIT,
                format!(
                    "annotations: more than {} elements of /Annots, each counted as {ELEMENT}, per document (Limits::walk)",
                    limits.walk
                ),
            )
            .on_page(number)
        })?;
    }
    Ok(())
}

/// Detection on page `page` (from 0) by Annex Q.
pub fn detect(doc: &Document, page: u32, limits: &Limits) -> Result<Detection, Error> {
    charge_annotations(doc, page..page.saturating_add(1), limits)?;
    Detector::new(doc, limits, false)?.page(page)
}

/// [`detect`] of every page of the document, in order: the interpreter, the layers and what is
/// remembered of shared objects are made once. The counts against [`Limits::walk`] begin anew on
/// each page, so each detection is the one [`detect`] gives for that page; only the elements of
/// `/Annots` have one count for the document.
pub fn detect_pages(doc: &Document, limits: &Limits) -> Result<Vec<Detection>, Error> {
    let count =
        u32::try_from(doc.page_count()).map_err(|_| Error::new(INPUT, "pages exceed u32"))?;
    charge_annotations(doc, 0..count, limits)?;
    let mut detector = Detector::new(doc, limits, false)?;
    (0..count)
        .map(|page| {
            detector.renew();
            detector.page(page)
        })
        .collect()
}

/// Whether any page of the document is one [`crate::prepare`] flattens at
/// [`crate::Annotations::Render`]: its content, a printed annotation or the view the engine draws
/// for one without `/AP` is transparent.
///
/// The pages are shared out among `threads` threads, up to the first transparent one. Each page has
/// the limits of a document of its own, as in [`detect`], so the answer does not depend on
/// `threads`. A page whose content or drawn annotations cannot be judged counts as opaque: the step
/// that writes the document gives the error. The appearances that are not drawn are not judged, so
/// a transparent page where [`detect`] fails on one of them counts as transparent, and that step
/// gives the error too. The answer is also `true` where the elements of `/Annots` of all pages are
/// over their count of [`Limits::walk`]: no page is read then, and [`crate::prepare`] refuses.
pub fn transparent(doc: &Document, limits: &Limits, threads: usize) -> bool {
    let count = u32::try_from(doc.page_count()).unwrap_or(u32::MAX);
    if charge_annotations(doc, 0..count, limits).is_err() {
        return true;
    }
    let next = AtomicU32::new(0);
    let found = AtomicBool::new(false);
    let work = || {
        let Ok(mut detector) = Detector::new(doc, limits, true) else {
            return;
        };
        while !found.load(Ordering::Relaxed) {
            let page = next.fetch_add(1, Ordering::Relaxed);
            if page >= count {
                break;
            }
            detector.renew();
            if detector.census(page).is_ok_and(|seen| seen.transparent()) {
                found.store(true, Ordering::Relaxed);
            }
        }
    };
    // The calling thread works too, so threads that did not start leave no page out.
    let helpers = threads.min(count as usize).saturating_sub(1);
    std::thread::scope(|scope| {
        for _ in 0..helpers {
            if std::thread::Builder::new()
                .spawn_scoped(scope, work)
                .is_err()
            {
                break;
            }
        }
        work();
    });
    found.into_inner()
}

/// What the run of a page gives: the detection without the records of its annotations, the
/// annotations and, for those drawn, the first reason for transparency by number.
struct Census {
    detection: Detection,
    annots: Vec<Annotation>,
    drawn: BTreeMap<usize, Option<Reason>>,
}

impl Census {
    /// As [`Detection::transparent`] of the whole detection.
    fn transparent(&self) -> bool {
        !self.detection.content.is_empty() || self.drawn.values().any(Option::is_some)
    }
}

/// Detection over the pages of one document: the interpreter and the layers — once.
pub(crate) struct Detector<'d> {
    doc: &'d Document,
    interpreter: Interpreter<'d>,
    layers: Visibility<'d>,
    /// Remainder of the limit `Limits::walk` of 'by presence' judgements per document: traversals
    /// of appearance streams share one limit, and with them the items of the `/BM` arrays of shading
    /// pattern states ([`Probe::array_transparent`]).
    left: usize,
    /// `Limits::walk` — for the refusal text.
    walk: usize,
    /// The 'by presence' judgement by the number of an appearance stream.
    presence: BTreeMap<ObjId, bool>,
    /// Places passed by clean traversals: a common clean subtree of resources is traversed once.
    clean: BTreeSet<Place>,
}

impl<'d> Detector<'d> {
    /// `render`: the pages go to the raster with their annotations ([`crate::Annotations::Render`]),
    /// so what the engine draws for an annotation without `/AP` is a drawn view too.
    pub(crate) fn new(
        doc: &'d Document,
        limits: &Limits,
        render: bool,
    ) -> Result<Detector<'d>, Error> {
        let options = Options {
            limits: limits.content,
            annotations: ifpdf_model::AnnotationChoice::Print,
            ..Options::default()
        };
        let mut interpreter = Interpreter::new(doc, options)?.value;
        interpreter.set_viewer_appearances(render);
        let layers = Visibility::new(doc, doc.layers()?, limits.walk);
        Ok(Detector {
            doc,
            interpreter,
            layers,
            left: limits.walk,
            walk: limits.walk,
            presence: BTreeMap::new(),
            clean: BTreeSet::new(),
        })
    }

    /// The counts against `Limits::walk` begin anew; what is remembered stays.
    fn renew(&mut self) {
        self.left = self.walk;
        self.layers.renew();
    }

    /// The run of page `number` (from 0): its content and the annotations it draws.
    fn census(&mut self, number: u32) -> Result<Census, Error> {
        let doc = self.doc;
        let place = |error: ifpdf_model::Error| {
            let mut error = Error::from(error);
            error.pages.push((number, error.text.clone()));
            error
        };
        let page = match doc.page(number as usize + 1) {
            Some(page) => page.map_err(place)?,
            None => {
                return Err(Error::new(
                    INPUT,
                    format!(
                        "page {number} (from 0) does not exist: {} pages",
                        doc.page_count()
                    ),
                ));
            }
        };
        let annots = page.annotations().map_err(place)?.value;
        let mut probe = Probe {
            doc,
            annots: &annots,
            cursor: 0,
            current: None,
            mask: 0,
            last_do: None,
            pending: Vec::new(),
            content: BTreeSet::new(),
            hidden: BTreeSet::new(),
            hidden_views: BTreeSet::new(),
            idle: false,
            drawn: BTreeMap::new(),
            patterns: BTreeMap::new(),
            left: &mut self.left,
            walk: self.walk,
            layers: Touched::default(),
            structure: Touched::default(),
            error: None,
        };
        self.interpreter.census(&page, &mut probe).map_err(place)?;
        probe.flush();
        if let Some(error) = probe.error.take() {
            return Err(error);
        }
        let content: Vec<Reason> = probe.content.iter().cloned().collect();
        let detection = Detection {
            idle: probe.idle && content.is_empty(),
            content,
            hidden: probe.hidden.iter().cloned().collect(),
            hidden_views: probe.hidden_views.iter().cloned().collect(),
            annotations: Vec::new(),
            layers: probe.layers,
            structure: probe.structure,
        };
        let drawn = std::mem::take(&mut probe.drawn);
        Ok(Census {
            detection,
            annots,
            drawn,
        })
    }

    pub(crate) fn page(&mut self, number: u32) -> Result<Detection, Error> {
        let doc = self.doc;
        let Census {
            mut detection,
            annots,
            drawn,
        } = self.census(number)?;
        detection.annotations.reserve_exact(annots.len());
        for (index, annotation) in annots.iter().enumerate() {
            let seen = drawn.get(&index);
            let reason = seen.cloned().flatten();
            let layer_hidden = seen.is_none()
                && annotation.printed()
                && self
                    .hidden_by_layer(annotation)
                    .map_err(|error| error.on_page(number))?;
            let drawn_stream = seen.and(annotation.appearance.as_ref()).and_then(Value::id);
            let mut other = Vec::new();
            if let Some(ap) = annotation.dict().get(b"AP") {
                let (streams, viewed) =
                    appearance_streams(doc, ap).map_err(|error| error.on_page(number))?;
                self.left = self.left.checked_sub(viewed).ok_or_else(|| {
                    Error::new(
                        LIMIT,
                        format!(
                            "'by presence' judgement of appearance streams: more than {} dictionary items per document (Limits::walk)",
                            self.walk
                        ),
                    )
                    .on_page(number)
                })?;
                for stream in streams {
                    if Some(stream) != drawn_stream
                        && self
                            .present(stream)
                            .map_err(|error| error.on_page(number))?
                    {
                        other.push(stream);
                    }
                }
            }
            detection.annotations.push(AnnotDetection {
                at: AnnotRef {
                    page: number,
                    index,
                    id: annotation.id,
                },
                subtype: annotation.subtype.clone(),
                drawn: seen.is_some(),
                layer_hidden,
                drawn_transparent: reason.is_some(),
                other_transparent: other,
                reason,
            });
        }
        Ok(detection)
    }

    /// Whether a printed annotation is hidden by a layer: `/OC` of the dictionary or of the
    /// appearance stream is off (§8.11.3.3; as the interpreter). `/OC` not a dictionary — not
    /// hidden (gs repair: it draws).
    fn hidden_by_layer(&mut self, annotation: &Annotation) -> Result<bool, Error> {
        let view = annotation
            .appearance
            .as_ref()
            .and_then(Value::dict)
            .and_then(|dict| dict.get(b"OC"));
        for oc in annotation.oc().into_iter().chain(view) {
            match self.layers.visible(oc) {
                Ok(false) => return Ok(true),
                Ok(true) | Err(Unread::File(_)) => {}
                Err(Unread::Limit) => {
                    return Err(Error::new(
                        LIMIT,
                        format!(
                            "optional content of the annotations: more than {} elements of membership dictionaries (Limits::walk)",
                            self.walk
                        ),
                    ));
                }
            }
        }
        Ok(false)
    }

    /// An appearance stream is transparent by the presence of the §6.16 keys in it and in the
    /// resources, in depth (T10).
    pub(crate) fn present(&mut self, stream: ObjId) -> Result<bool, Error> {
        if let Some(&known) = self.presence.get(&stream) {
            return Ok(known);
        }
        let mut walker = Walker::new(self.doc, self.left, true);
        walker.limit = self.walk;
        walker.known = std::mem::take(&mut self.clean);
        let walked = walker
            .root(Role::Form, stream, Vec::new())
            .and_then(|()| walker.run());
        self.left = self.left.saturating_sub(walker.spent());
        self.clean = std::mem::take(&mut walker.known);
        walked?;
        let found = walker.found();
        if !found {
            // The traversal reached the end without an edit: each of its places is clean together
            // with its subtree. One at a time: `append` merges both sets whole — O(clean places)
            // per stream.
            self.clean.extend(std::mem::take(&mut walker.seen));
        }
        self.presence.insert(stream, found);
        Ok(found)
    }
}

/// The `/BM` mode of a state is transparent: a name — the mode (Compatible — Normal); an array —
/// the first name the renderer knows (except CompatibleOverprint), otherwise Normal (§11.3.5; as
/// the renderer, `ifpdf-render` `mode_of`).
pub(crate) fn blend_transparent(blend: &Object) -> bool {
    let mode = match blend {
        Object::Name(name) => Mode::from_name(name.as_bytes()),
        Object::Array(items) => items.iter().filter_map(Object::as_name).find_map(item_mode),
        _ => None,
    };
    mode.is_some_and(|mode| mode != Mode::Normal)
}

/// The mode by which the item `name` of a `/BM` array decides for the array; `None` — it does not.
fn item_mode(name: &[u8]) -> Option<Mode> {
    Mode::from_name(name).filter(|mode| *mode != Mode::CompatibleOverprint)
}

/// Reasons for the transparency of a state (Q.2).
fn state_reasons(state: &GState<'_>, stream: Option<ObjId>) -> Vec<Reason> {
    let mut out = Vec::new();
    if state.alpha.fill < 1.0 || state.alpha.stroke < 1.0 {
        out.push(Reason::Alpha { stream });
    }
    if blend_transparent(&state.blend) {
        out.push(Reason::Blend { stream });
    }
    if state.soft_mask.is_some() {
        out.push(Reason::SoftMask { stream });
    }
    out
}

/// Event sink of a page run.
struct Probe<'a, 'd> {
    doc: &'d Document,
    annots: &'a [Annotation],
    /// The next `/Annots` annotation for matching the scope (they are drawn in order).
    cursor: usize,
    /// Number of the annotation being drawn.
    current: Option<usize>,
    /// Depth of soft mask groups.
    mask: usize,
    /// Visibility of the last `Do` operator: the form's scope is entered right after it.
    last_do: Option<bool>,
    /// Reasons for a transparent state at `Do` 'pending': entered the form's scope right after `Do`
    /// — reset, the form is judged by its events; otherwise (a repeat of the scope that the census
    /// skips, a form with a zero `BBox`) — recorded by the next event.
    pending: Vec<(bool, Reason)>,
    content: BTreeSet<Reason>,
    hidden: BTreeSet<Reason>,
    hidden_views: BTreeSet<Reason>,
    idle: bool,
    /// Drawn annotations: number → the first reason for transparency.
    drawn: BTreeMap<usize, Option<Reason>>,
    /// Whether the `/ExtGState` of a shading pattern is transparent, by pattern number.
    patterns: BTreeMap<ObjId, bool>,
    /// `Detector::left`, `Detector::walk`.
    left: &'a mut usize,
    walk: usize,
    /// Layers and structure of what was executed (P2, R6, R7).
    layers: Touched,
    structure: Touched,
    error: Option<Error>,
}

impl Probe<'_, '_> {
    /// Record the flag: in the appearance of an annotation if it is drawn, otherwise in the
    /// content.
    fn touch(current: Option<usize>, touched: &mut Touched) {
        match current {
            Some(_) => touched.annotations = true,
            None => touched.content = true,
        }
    }

    /// Layer and structure of drawing (R6, R7): hidden drawing — a layer; an image with `/OC` — a
    /// layer, drawn with a `/StructParent` — structure.
    fn marks(&mut self, paint: &Paint<'_>) {
        if !paint.visible {
            Self::touch(self.current, &mut self.layers);
        }
        if let PaintKind::Image(image) = &paint.kind
            && let Src::Value(value) = &image.dict
            && let Some(dict) = value.dict()
        {
            if dict.get(b"OC").is_some() {
                Self::touch(self.current, &mut self.layers);
            }
            if paint.visible && dict.get(b"StructParent").is_some() {
                Self::touch(self.current, &mut self.structure);
            }
        }
    }

    /// Record the reasons of the 'pending' `Do`.
    fn flush(&mut self) {
        for (visible, reason) in std::mem::take(&mut self.pending) {
            self.record(visible, reason);
        }
    }

    fn record(&mut self, visible: bool, reason: Reason) {
        if !visible {
            if self.current.is_some() {
                self.hidden_views.insert(reason.clone());
            }
            self.hidden.insert(reason);
            return;
        }
        match self.current {
            Some(index) => {
                let slot = self.drawn.entry(index).or_insert(None);
                if slot.is_none() {
                    *slot = Some(reason);
                }
            }
            None => {
                self.content.insert(reason);
            }
        }
    }

    /// Number of the scope's annotation: the next in order with the same object number and
    /// dictionary.
    fn locate(&mut self, annotation: &Annotation) -> Option<usize> {
        let same =
            |other: &Annotation| other.id == annotation.id && other.dict() == annotation.dict();
        let found = self
            .annots
            .iter()
            .enumerate()
            .skip(self.cursor)
            .find(|(_, other)| same(other))
            .map(|(index, _)| index)
            .or_else(|| self.annots.iter().position(same));
        if let Some(index) = found {
            self.cursor = index + 1;
        }
        found
    }

    /// Whether the `/ExtGState` of the shading pattern of colour `color` is transparent (T1).
    fn pattern(&mut self, color: &ifpdf_content::Color<'_>) -> Result<Option<Reason>, Error> {
        let Some(pattern) = color.pattern.as_ref() else {
            return Ok(None);
        };
        if pattern.tiling {
            return Ok(None);
        }
        let id = pattern.id;
        if let Some(id) = id
            && let Some(&known) = self.patterns.get(&id)
        {
            return Ok(known.then_some(Reason::PatternState { pattern: Some(id) }));
        }
        // The state dictionary is read in place, without a copy: a direct pattern has no number,
        // and memory by number does not hold it.
        let pattern = pattern.pattern.dict();
        let state = held(self.doc, pattern.and_then(|dict| dict.get(b"ExtGState")))?;
        let transparent = match state.as_ref().and_then(Held::dict) {
            Some(dict) => self.state_transparent(dict)?,
            None => false,
        };
        if let Some(id) = id {
            self.patterns.insert(id, transparent);
        }
        Ok(transparent.then_some(Reason::PatternState { pattern: id }))
    }

    /// Transparency keys of the `/ExtGState` dictionary of a shading pattern: `ca`/`CA` < 1, a mode
    /// other than Normal, a soft mask that is a dictionary. An alpha or a mode that cannot be read
    /// is none.
    fn state_transparent(&mut self, dict: &ifpdf_model::Dict) -> Result<bool, Error> {
        let doc = self.doc;
        let mut alpha = false;
        for key in [&b"CA"[..], b"ca"] {
            let value = readable(held(doc, dict.get(key)))?;
            alpha |= value
                .as_ref()
                .and_then(Held::number)
                .is_some_and(|value| value < 1.0);
        }
        let blend = readable(held(doc, dict.get(b"BM")))?;
        let blend = match blend.as_ref().and_then(Held::object) {
            Some(Object::Array(items)) => self.array_transparent(items)?,
            blend => blend.is_some_and(blend_transparent),
        };
        let mask = held(doc, dict.get(b"SMask"))?;
        Ok(alpha || blend || mask.as_ref().and_then(Held::dict).is_some())
    }

    /// [`blend_transparent`] of an array whose items may be references. Every item is counted, a
    /// direct one too: the state of a direct pattern is read at every drawing with it, and a
    /// reference to the array makes it cheap to write. An item that cannot be read is no name, as
    /// in the interpreter.
    fn array_transparent(&mut self, items: &[Object]) -> Result<bool, Error> {
        for item in items {
            *self.left = self.left.checked_sub(1).ok_or_else(|| {
                Error::new(
                    LIMIT,
                    format!(
                        "states of shading patterns: more than {} /BM array items per document (Limits::walk)",
                        self.walk
                    ),
                )
            })?;
            let item = readable(held(self.doc, Some(item)))?;
            if let Some(mode) = item.as_ref().and_then(Held::name).and_then(item_mode) {
                return Ok(mode != Mode::Normal);
            }
        }
        Ok(false)
    }

    /// An image with an `/SMask` stream or, of a JPX, a non-zero `SMaskInData` (Q.4).
    fn image_mask(&self, image: &ifpdf_content::Image) -> Result<Option<ObjId>, Error> {
        let Src::Value(value) = &image.dict else {
            return Ok(None);
        };
        let Some(dict) = value.dict() else {
            return Ok(None);
        };
        let mask = held(self.doc, dict.get(b"SMask"))?;
        let mut masked = mask.as_ref().and_then(Held::stream).is_some();
        // As the renderer: the key has a meaning for a JPX alone (Table 87).
        let filter = image.filters.last().map(Name::as_bytes);
        if !masked && filter == Some(b"JPXDecode") {
            // The numbers the image readers take: any integer but 0.
            let flag = held(self.doc, dict.get(b"SMaskInData"))?;
            masked = flag
                .as_ref()
                .and_then(Held::number)
                .is_some_and(|flag| flag.fract() == 0.0 && flag != 0.0 && flag.abs() < 9.0e15);
        }
        Ok(masked.then(|| value.id().unwrap_or_else(|| value.holder())))
    }

    fn paint_checked(&mut self, paint: &Paint<'_>) -> Result<(), Error> {
        let render = paint.state.text.render;
        let (painting, fill, stroke) = match &paint.kind {
            PaintKind::Path { fill, stroke, .. } => {
                (fill.is_some() || *stroke, fill.is_some(), *stroke)
            }
            PaintKind::Text { font, .. } => {
                let fill = matches!(render, 0 | 2 | 4 | 6);
                let stroke = matches!(render, 1 | 2 | 5 | 6);
                let painting = if font.type3.is_some() {
                    // Hidden at 3 and 7 (ISO 32000-2 9.3.6).
                    !matches!(render, 3 | 7)
                } else {
                    fill || stroke
                };
                (painting, fill, stroke)
            }
            PaintKind::Image(image) => (true, image.masks.stencil, false),
            PaintKind::Shading { .. } => (true, false, false),
        };
        if !painting {
            return Ok(());
        }
        let stream = paint.spans.first().map(|span| span.from.stream.id());
        for reason in state_reasons(paint.state, stream) {
            self.record(paint.visible, reason);
        }
        if let PaintKind::Image(image) = &paint.kind
            && let Some(id) = self.image_mask(image)?
        {
            self.record(paint.visible, Reason::ImageMask { image: id });
        }
        for (used, color) in [(fill, &paint.state.fill), (stroke, &paint.state.stroke)] {
            if used && let Some(reason) = self.pattern(color)? {
                self.record(paint.visible, reason);
            }
        }
        Ok(())
    }
}

impl Sink for Probe<'_, '_> {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}

    /// The probe sees what the renderer draws.
    fn draws_broken_cmaps(&self) -> bool {
        true
    }

    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        // R6: layer markup and hidden execution — also in a soft mask group (it is in the raster).
        let layer_mark = op.name == b"BDC"
            && op
                .operands
                .first()
                .and_then(Object::as_name)
                .is_some_and(|tag| tag == b"OC");
        if layer_mark || !op.visible {
            Self::touch(self.current, &mut self.layers);
        }
        if self.mask > 0 {
            return Flow::Continue;
        }
        self.flush();
        let stream = Some(op.span.from.stream.id());
        if op.name == b"Do" {
            self.last_do = Some(op.visible);
            self.pending = state_reasons(op.state, stream)
                .into_iter()
                .map(|reason| (op.visible, reason))
                .collect();
        } else {
            self.last_do = None;
            if op.name == b"gs" && op.visible && !state_reasons(op.state, stream).is_empty() {
                self.idle = true;
            }
        }
        Flow::Continue
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        self.flush();
        self.marks(paint);
        if self.mask > 0 {
            return Flow::Continue;
        }
        match self.paint_checked(paint) {
            Ok(()) => Flow::Continue,
            Err(error) => {
                self.error = Some(error);
                Flow::Stop
            }
        }
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        if matches!(scope, Scope::Form { .. }) {
            // The form is executed: its drawing is judged by its own events.
            self.pending.clear();
        } else {
            self.flush();
        }
        match scope {
            Scope::SoftMask { .. } => {
                self.last_do = None;
                self.mask += 1;
            }
            Scope::Form {
                form,
                group,
                caller,
                ..
            } => {
                if let Some(dict) = form.dict() {
                    if dict.get(b"OC").is_some() {
                        Self::touch(self.current, &mut self.layers);
                    }
                    if dict.get(b"StructParents").is_some() || dict.get(b"StructParent").is_some() {
                        Self::touch(self.current, &mut self.structure);
                    }
                }
                let visible = self.last_do.take().unwrap_or(true);
                if self.mask == 0 && group.is_some_and(|group| group.transparency) {
                    let id = form.id();
                    if let Some(id) = id {
                        self.record(visible, Reason::Group { form: id });
                    }
                    // The mode of the group is of the caller alone, the paints inside do not have
                    // it; an own drawing of a direct annotation has no number.
                    if blend_transparent(&caller.blend) {
                        self.record(visible, Reason::Blend { stream: id });
                    }
                }
            }
            Scope::Annotation { annotation, .. } => {
                self.last_do = None;
                self.current = self.locate(annotation);
                if let Some(index) = self.current {
                    self.drawn.entry(index).or_insert(None);
                }
                // R6: a drawn annotation with `/OC` of the dictionary or of the appearance stream.
                let view_oc = annotation
                    .appearance
                    .as_ref()
                    .and_then(Value::dict)
                    .is_some_and(|dict| dict.get(b"OC").is_some());
                if annotation.oc().is_some() || view_oc {
                    self.layers.annotations = true;
                }
            }
            _ => self.last_do = None,
        }
        Flow::Continue
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        self.flush();
        match scope {
            Scope::SoftMask { .. } => self.mask = self.mask.saturating_sub(1),
            Scope::Annotation { .. } => self.current = None,
            _ => {}
        }
    }
}
