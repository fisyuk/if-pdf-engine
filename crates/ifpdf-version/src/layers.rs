//! Optional content below PDF 1.5 (T306): resolved by the default configuration
//! (`ifpdf_model::Layers::visible`). Every content stream is a carrier (ISO 32000-2, 8.11.3.2):
//! page, form, tiling pattern, soft mask group, Type 3 glyph, annotation appearance. In a hidden
//! `/OC` span only the painting goes (8.11.3.1: graphics state operations still apply): path
//! painting becomes `n`, `sh`, `Do`, inline images and text showing are removed, `'` becomes `T*`,
//! `"` becomes `Tw Tc T*`. The `BDC`/`EMC` pair of every `/OC` span goes, and so does an `/OC`
//! `DP`. An XObject with hidden `/OC` is not painted (its `Do` removed); both lose `/OC`;
//! an annotation with hidden `/OC`, or whose shown appearance has hidden `/OC`, is removed (a
//! hidden `/OC` on another appearance refuses); a visible `/OC` goes; `/OCProperties` goes. The
//! walk also finds 16-bit inline images that stay (PDF 1.5).
//!
//! Refused (rollback 1): an `/OC` span that does not close in the same stream; hidden text showing
//! in a text object that continues after the span (it moves the text position); hidden text
//! showing under text rendering mode 4–7 (its glyphs join the clip at `ET`, 9.3.6). The mode is
//! the one in the stream where it is set; else the modes the interpreter met at that showing (a
//! form starts with the mode where it is invoked).
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_content::edit::{OpRecord, OpTarget, each_operator};
use ifpdf_content::{Flow, Operator, Options, Sink, Span, Unread, Visibility};
use ifpdf_model::{Category, Dict, Document, ObjId, Object, PageEdit, Put, Resources, Step, Value};

use crate::census::Place;
use crate::error::Error;
use crate::held::{end, end_id};
use crate::shared::{self, AGAIN, Again, At, Content};
use crate::{LayersReport, Limits, dict_of};

/// The kind of a carrier: where its text rendering mode starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// Page content and annotation appearances start with mode 0.
    Fresh,
    /// Forms, patterns, soft mask groups, Type 3 glyphs start with the caller's mode.
    Inherited,
}

/// A content stream to analyse.
pub(crate) struct Carrier<'d> {
    /// `None` — the page content (its `/Contents` parts joined).
    pub(crate) id: Option<ObjId>,
    pub(crate) page: usize,
    kind: Kind,
    pub(crate) resources: Option<Resources<'d>>,
}

/// The carriers of a document and the annotations of its pages, in document order.
pub(crate) struct Walk<'d> {
    pub(crate) carriers: Vec<Carrier<'d>>,
    /// Page (from 1), the page object, the annotation.
    annotations: Vec<(usize, ObjId, ObjId)>,
    /// Every appearance stream of every annotation, one entry per link.
    appearances: Vec<Appearance>,
}

/// An appearance stream and the annotation that names it.
struct Appearance {
    stream: ObjId,
    /// The appearance the annotation shows: `/N` itself, or the `/N` state `/AS` names.
    shown: bool,
    page: usize,
    /// The page object holding `/Annots`.
    holder: Option<ObjId>,
    annot: ObjId,
}

/// Why the carriers cannot be listed.
pub(crate) enum Unwalked {
    /// The annotations up to this page (from 1) are over `Limits::walk`.
    Annotations {
        page: usize,
        walk: usize,
    },
    Read(Error),
}

impl From<Error> for Unwalked {
    fn from(error: Error) -> Unwalked {
        Unwalked::Read(error)
    }
}

impl From<ifpdf_model::Error> for Unwalked {
    fn from(error: ifpdf_model::Error) -> Unwalked {
        Unwalked::Read(error.into())
    }
}

impl From<Unwalked> for Error {
    fn from(unwalked: Unwalked) -> Error {
        match unwalked {
            Unwalked::Read(error) => error,
            Unwalked::Annotations { page, walk } => {
                let why = format!(
                    "more than {walk} elements of /Annots, each counted as {ELEMENT}, and appearance states per document (Limits::walk)"
                );
                let mut error = Error::unconvertible("annotations", &why);
                error.page = Some(page);
                error
            }
        }
    }
}

/// What an element of `/Annots` takes of `Limits::walk`, as in `ifpdf-flatten`: itself and the keys
/// `/F`, `/AP`, `/OC`.
const ELEMENT: usize = 4;

/// Every resource dictionary reachable from a page, each once; `visit` returning `false` stops the
/// walk.
pub(crate) fn each_resources(
    doc: &Document,
    visit: &mut dyn FnMut(&Resources<'_>) -> Result<bool, ifpdf_model::Error>,
) -> Result<(), Error> {
    // The bound is the same at every resolution.
    let walk = walk(doc, Limits::for_ppi(72).walk)?;
    let mut seen = BTreeSet::new();
    for carrier in &walk.carriers {
        if let Some(resources) = &carrier.resources
            && seen.insert(shared::at(resources))
            && !visit(resources)?
        {
            break;
        }
    }
    Ok(())
}

/// The states of an `/AP` entry, or the entry itself.
fn views(
    doc: &Document,
    entry: &Object,
    state: Option<&[u8]>,
    take: &mut dyn FnMut(usize) -> Result<(), Unwalked>,
) -> Result<Vec<(ObjId, bool)>, Unwalked> {
    let value;
    let states = match entry {
        Object::Ref(id) => {
            value = doc.value(*id)?;
            match &value {
                Some(value) if value.stream().is_some() => {
                    take(1)?;
                    return Ok(vec![(*id, true)]);
                }
                value => value.as_ref().and_then(Value::dict),
            }
        }
        entry => entry.as_dict(),
    };
    let Some(states) = states else {
        return Ok(Vec::new());
    };
    take(states.len())?;
    let views = states.iter().filter_map(|(name, entry)| {
        let id = entry.as_ref_id()?;
        Some((id, Some(name.as_bytes()) == state))
    });
    Ok(views.collect())
}

/// The carriers and the annotations. The lists of the annotations are counted against `limit` before
/// they grow: many pages can share one `/Annots`, many annotations one appearance.
pub(crate) fn walk(doc: &Document, limit: usize) -> Result<Walk<'_>, Unwalked> {
    let mut out = Walk {
        carriers: Vec::new(),
        annotations: Vec::new(),
        appearances: Vec::new(),
    };
    let mut left = limit;
    let mut seen = BTreeSet::new();
    let mut listed = Listed::new();
    // The resources read last: pages in a row mostly name equal ones, and all that an equal
    // dictionary leads to is `seen`.
    let mut last: Option<(At, Resources<'_>)> = None;
    for number in 1..=doc.page_count() {
        let Some(page) = doc.page(number) else {
            continue;
        };
        let page = page?;
        let mut take = |count: usize| {
            left = left.checked_sub(count).ok_or(Unwalked::Annotations {
                page: number,
                walk: limit,
            })?;
            Ok::<_, Unwalked>(())
        };
        let fallback = page.resources().clone();
        // First in, first out; a stream once.
        let mut queue: Vec<(ObjId, Kind)> = Vec::new();
        let mut push = |queue: &mut Vec<(ObjId, Kind)>, id, kind| {
            if seen.insert(id) {
                queue.push((id, kind));
            }
        };
        let place = shared::at(&fallback);
        let known = last
            .as_ref()
            .is_some_and(|(at, last)| *at == place || last.dict() == fallback.dict());
        if !known {
            discover(doc, &fallback, &mut listed, &mut |id| {
                push(&mut queue, id, Kind::Inherited)
            })?;
            last = Some((place, fallback.clone()));
        }
        out.carriers.push(Carrier {
            id: None,
            page: number,
            kind: Kind::Fresh,
            resources: Some(fallback.clone()),
        });
        let annots = match page.dict().get(b"Annots") {
            Some(annots) => end(doc, annots)?,
            None => None,
        };
        if let Some(Object::Array(items)) = annots.as_ref().and_then(|annots| annots.object()) {
            take(items.len().saturating_mul(ELEMENT))?;
            for item in items {
                let Object::Ref(annot) = item else {
                    continue;
                };
                if let Some(holder) = page.id() {
                    out.annotations.push((number, holder, *annot));
                }
                let held = end(doc, item)?;
                let Some(dict) = held.as_ref().and_then(|held| held.dict()) else {
                    continue;
                };
                let Some(ap) = dict.get(b"AP") else {
                    continue;
                };
                let ap = end(doc, ap)?;
                let Some(ap) = ap.as_ref().and_then(|ap| ap.dict()) else {
                    continue;
                };
                let state = dict.get(b"AS").and_then(Object::as_name);
                for key in [&b"N"[..], b"R", b"D"] {
                    let Some(entry) = ap.get(key) else {
                        continue;
                    };
                    for (id, shown) in views(doc, entry, state, &mut take)? {
                        push(&mut queue, id, Kind::Fresh);
                        out.appearances.push(Appearance {
                            stream: id,
                            shown: shown && key == b"N",
                            page: number,
                            holder: page.id(),
                            annot: *annot,
                        });
                    }
                }
            }
        }
        let mut at = 0;
        while let Some((id, kind)) = queue.get(at).copied() {
            at += 1;
            let Some(value) = doc.value(id)? else {
                continue;
            };
            if value.stream().is_none() {
                continue;
            }
            // Without resources of its own it takes those of the page, which are listed.
            let own = own_resources(doc, &value)?;
            if let Some(resources) = &own {
                discover(doc, resources, &mut listed, &mut |id| {
                    push(&mut queue, id, Kind::Inherited)
                })?;
            }
            out.carriers.push(Carrier {
                id: Some(id),
                page: number,
                kind,
                resources: own.or_else(|| Some(fallback.clone())),
            });
        }
    }
    Ok(out)
}

/// The dictionaries listed by [`discover`]: the object, the path of a direct one in it (one object
/// can hold several), the key it stands under.
type Listed = BTreeSet<(ObjId, Vec<Step>, &'static str)>;

/// Whether the value of `key` in a dictionary at `holder` and `path` is listed for the first time.
fn first(
    doc: &Document,
    listed: &mut Listed,
    dict: &Dict,
    key: &'static str,
    at: Option<(ObjId, &[Step])>,
) -> bool {
    let place = match (dict.get(key.as_bytes()), at) {
        (None, _) => return false,
        (Some(Object::Ref(id)), _) => (end_id(doc, *id), Vec::new(), key),
        (Some(_), Some((holder, path))) => (holder, path.to_vec(), key),
        (Some(_), None) => return true,
    };
    listed.insert(place)
}

fn own_resources<'d>(doc: &'d Document, value: &Value) -> Result<Option<Resources<'d>>, Error> {
    Ok(Resources::of(doc, value)?.value)
}

/// The carriers a resource dictionary names: form XObjects, tiling patterns, soft mask groups of
/// `ExtGState`, Type 3 glyph procedures.
fn discover(
    doc: &Document,
    resources: &Resources<'_>,
    listed: &mut Listed,
    push: &mut dyn FnMut(ObjId),
) -> Result<(), Error> {
    let at = resources.holder().map(|holder| (holder, resources.path()));
    let mut entries = |category, key| -> Result<Vec<_>, Error> {
        if !first(doc, listed, resources.dict(), key, at) {
            return Ok(Vec::new());
        }
        Ok(resources.entries(category)?.value)
    };
    for (_, value) in entries(Category::XObject, "XObject")? {
        if let (Some(id), Some(stream)) = (value.id(), value.stream())
            && stream.dict.get(b"Subtype").and_then(Object::as_name) == Some(b"Form")
        {
            push(id);
        }
    }
    for (_, value) in entries(Category::Pattern, "Pattern")? {
        if let (Some(id), Some(stream)) = (value.id(), value.stream())
            && stream.dict.get(b"PatternType").and_then(Object::as_int) == Some(1)
        {
            push(id);
        }
    }
    for (_, value) in entries(Category::ExtGState, "ExtGState")? {
        let Some(dict) = value.dict() else {
            continue;
        };
        let Some(mask) = dict.get(b"SMask") else {
            continue;
        };
        let mask = end(doc, mask)?;
        let mask = mask.as_ref().and_then(|mask| mask.dict());
        if let Some(Object::Ref(group)) = mask.and_then(|mask| mask.get(b"G")) {
            push(*group);
        }
    }
    for (_, value) in entries(Category::Font, "Font")? {
        let Some(dict) = value.dict() else {
            continue;
        };
        if dict.get(b"Subtype").and_then(Object::as_name) != Some(b"Type3") {
            continue;
        }
        let Some(procs) = dict.get(b"CharProcs") else {
            continue;
        };
        let at = Some((value.holder(), value.path()));
        if !first(doc, listed, dict, "CharProcs", at) {
            continue;
        }
        let procs = end(doc, procs)?;
        if let Some(procs) = procs.as_ref().and_then(|procs| procs.dict()) {
            for (_, glyph) in procs.iter() {
                if let Object::Ref(id) = glyph {
                    push(*id);
                }
            }
        }
    }
    Ok(())
}

/// The edits of the carriers: a span and its new bytes (a space for a removal).
pub(crate) type Edits = BTreeMap<Span, Vec<u8>>;

/// The analysis of a document's optional content.
pub(crate) struct Plan {
    /// The catalog has `/OCProperties`.
    properties: bool,
    edits: Edits,
    /// The content streams are edited; [`Plan::edits`] takes the edits out.
    edited: bool,
    /// Objects losing `/OC` (visible XObjects and annotations, appearance streams).
    keys: BTreeSet<ObjId>,
    /// Annotations removed for a hidden `/OC`: page (from 1), the page object, the annotation.
    removed: Vec<(usize, ObjId, ObjId)>,
    /// One for each carrier and reason.
    refusals: Vec<(Place, &'static str)>,
    /// Carriers with a 16-bit inline image outside hidden content, each once.
    images16: Vec<Place>,
    report: LayersReport,
}

impl Plan {
    pub(crate) fn images16(&self) -> &[Place] {
        &self.images16
    }

    pub(crate) fn refusals(&self) -> &[(Place, &'static str)] {
        &self.refusals
    }

    /// The document has optional content to resolve.
    pub(crate) fn present(&self) -> bool {
        self.properties || self.edited || !self.keys.is_empty()
    }

    pub(crate) fn is_empty(&self) -> bool {
        !self.present() && self.removed.is_empty()
    }

    /// Takes out the edits of the content streams, for [`crate::lists::Plan::prepare`].
    pub(crate) fn edits(&mut self) -> Edits {
        std::mem::take(&mut self.edits)
    }

    /// The edits in the caller's transaction: `/OC` keys, hidden annotations, `/OCProperties`;
    /// the edits of the streams are the caller's. The annotations of the `flattened` pages are left
    /// to the flattening.
    pub(crate) fn commit(
        &self,
        edit: &mut PageEdit<'_>,
        flattened: &[usize],
    ) -> Result<LayersReport, ifpdf_model::Error> {
        let mut report = self.report.clone();
        for id in &self.keys {
            edit.batch().edit(*id, |put| {
                if let Some(dict) = dict_of(put) {
                    dict.remove(b"OC");
                }
                Ok(())
            })?;
        }
        let mut by_page: BTreeMap<ObjId, BTreeSet<ObjId>> = BTreeMap::new();
        let flattened: BTreeSet<_> = flattened.iter().collect();
        // An entry of `removed` for each naming counts, as many as it has.
        let mut counts: BTreeMap<ObjId, usize> = BTreeMap::new();
        for (number, page, annot) in &self.removed {
            if !flattened.contains(number) {
                by_page.entry(*page).or_default().insert(*annot);
                *counts.entry(*page).or_default() += 1;
            }
        }
        for (page, gone) in by_page {
            remove_annotations(edit, page, &gone)?;
            report.annotations += counts.get(&page).copied().unwrap_or(0);
        }
        if self.properties
            && let Some(root) = edit.batch().store().root()
        {
            edit.batch().edit(root, |put| {
                if let Some(dict) = dict_of(put) {
                    dict.remove(b"OCProperties");
                }
                Ok(())
            })?;
        }
        Ok(report)
    }
}

/// Takes the annotations `gone` out of the `/Annots` of the page object `page` (its holder: the
/// page or the array object).
fn remove_annotations(
    edit: &mut PageEdit<'_>,
    page: ObjId,
    gone: &BTreeSet<ObjId>,
) -> Result<(), ifpdf_model::Error> {
    let annots = match edit.batch().get(page)?.as_deref() {
        Some(ifpdf_model::Parsed {
            body: ifpdf_model::Body::Object(Object::Dict(dict)),
            ..
        }) => dict.get(b"Annots").cloned(),
        _ => None,
    };
    let keep = |items: &mut Vec<Object>| {
        items.retain(|item| !matches!(item, Object::Ref(id) if gone.contains(id)));
    };
    match annots {
        Some(Object::Ref(array)) => edit.batch().edit(array, |put| {
            if let Put::Object(Object::Array(items)) = put {
                keep(items);
            }
            Ok(())
        }),
        Some(Object::Array(_)) => edit.batch().edit(page, |put| {
            if let Some(dict) = dict_of(put)
                && let Some(Object::Array(mut items)) = dict.remove(b"Annots")
            {
                keep(&mut items);
                dict.insert(ifpdf_model::Name::new(&b"Annots"[..]), Object::Array(items));
            }
            Ok(())
        }),
        _ => Ok(()),
    }
}

/// The analysis (T306) of every carrier: the edits, the keys, the annotations and the refusals.
pub(crate) fn plan(doc: &Document, limits: &Limits) -> Result<Plan, Error> {
    plan_within(doc, limits, AGAIN)
}

/// [`plan`] with `again` bytes of shared content to read again.
fn plan_within(doc: &Document, limits: &Limits, again: u64) -> Result<Plan, Error> {
    let mut layers = Visibility::new(doc, doc.layers()?, limits.walk);
    let mut plan = Plan {
        properties: doc.catalog().contains_key(b"OCProperties"),
        edits: Edits::new(),
        edited: false,
        keys: BTreeSet::new(),
        removed: Vec::new(),
        refusals: Vec::new(),
        images16: Vec::new(),
        report: LayersReport::default(),
    };
    let walk = walk(doc, limits.walk)?;
    let mut verdicts: BTreeMap<ObjId, bool> = BTreeMap::new();
    let mut inherited: Vec<(Place, Span)> = Vec::new();
    let mut left = limits.walk;
    // What a content gave, for the pages that share it: alone where nothing of the resources was
    // asked for, else with their place.
    let mut answers: BTreeMap<(Content, Option<At>), Answer> = BTreeMap::new();
    let mut again = Again::new(again, limits.content.decoded);
    for carrier in &walk.carriers {
        let place = Place {
            page: Some(carrier.page),
            object: carrier.id,
        };
        let content = match carrier.id {
            Some(_) => None,
            None => shared::content(doc, carrier.page),
        };
        let at = carrier.resources.as_ref().map(shared::at);
        let keys = content
            .clone()
            .map(|content| [(content.clone(), None), (content, at)]);
        let known = keys.iter().flatten().find_map(|key| answers.get(key));
        if let Some(answer) = known {
            answer.repeat(&mut plan, place);
            continue;
        }
        if carrier.id.is_none() && !again.take(doc, carrier.page) {
            return Err(Error::unconvertible(
                "optional content",
                "the content streams that pages share are read again past the limit (image_work)",
            ));
        }
        let mut stream = Stream {
            limits,
            layers: &mut layers,
            resources: carrier.resources.as_ref(),
            verdicts: &mut verdicts,
            plan: &mut plan,
            place,
            inherited: &mut inherited,
            left: &mut left,
            answer: Answer::default(),
            marks: Vec::new(),
            hidden: 0,
            text: false,
            dirty: false,
            mode: match carrier.kind {
                Kind::Fresh => Some(0),
                Kind::Inherited => None,
            },
            saved: Vec::new(),
        };
        // An error of a step waits for the end of the reading, whose own error comes first.
        let mut step = Ok(());
        let mut visit = |record: OpRecord| {
            if step.is_ok() {
                step = stream.step(&record);
            }
            true
        };
        match carrier.id {
            Some(id) => each_operator(doc, OpTarget::Stream(id), &mut visit)?,
            None => match doc.page(carrier.page) {
                Some(page) => each_operator(doc, OpTarget::Page(&page?), &mut visit)?,
                None => continue,
            },
        }
        step?;
        let answer = stream.close();
        answer.repeat(&mut plan, place);
        if let Some([alone, with]) = keys {
            answers.insert(if answer.asked { with } else { alone }, answer);
        }
    }
    for (number, page, annot) in &walk.annotations {
        let annot_ref = Object::Ref(*annot);
        let annotation = end(doc, &annot_ref)?;
        let Some(dict) = annotation.as_ref().and_then(|held| held.dict()) else {
            continue;
        };
        let Some(oc) = dict.get(b"OC") else {
            continue;
        };
        if visible(&mut layers, oc)? {
            plan.keys.insert(*annot);
        } else {
            plan.removed.push((*number, *page, *annot));
        }
    }
    let mut gone: BTreeSet<_> = plan.removed.iter().copied().collect();
    // An appearance's own `/OC` (8.11.3.3): visible — the key goes; hidden on the shown
    // appearance — the annotation goes; hidden on another — refused (the annotation stays).
    for appearance in &walk.appearances {
        let oc = doc
            .value(appearance.stream)?
            .as_ref()
            .and_then(Value::stream)
            .and_then(|stream| stream.dict.get(b"OC").cloned());
        let Some(oc) = oc else {
            continue;
        };
        if visible(&mut layers, &oc)? {
            plan.keys.insert(appearance.stream);
            continue;
        }
        match appearance.holder {
            Some(holder) if appearance.shown => {
                let entry = (appearance.page, holder, appearance.annot);
                if gone.insert(entry) {
                    plan.removed.push(entry);
                }
            }
            _ => plan.refusals.push((
                Place {
                    page: Some(appearance.page),
                    object: Some(appearance.stream),
                },
                "hidden optional content on an annotation appearance other than the one shown",
            )),
        }
    }
    plan.report.keys = plan.keys.len();
    if !inherited.is_empty() {
        let spans = inherited.iter().map(|(_, span)| (*span, 0)).collect();
        let modes = modes(doc, limits, spans)?;
        let mut last = None;
        for (place, span) in inherited {
            let mode = modes.get(&span).copied().unwrap_or(0);
            // The spans of a carrier stand together: one refusal for it.
            if mode & 0xF0 != 0 && last.replace(place) != Some(place) {
                plan.refusals.push((
                    place,
                    "hidden text showing under text rendering mode 4-7 (its glyphs would join the clip, ISO 32000-2, 9.3.6)",
                ));
            }
        }
    }
    plan.edited = !plan.edits.is_empty();
    Ok(plan)
}

fn visible(layers: &mut Visibility<'_>, oc: &Object) -> Result<bool, Error> {
    if !matches!(oc, Object::Ref(_) | Object::Dict(_)) {
        return Ok(true);
    }
    layers.visible(oc).map_err(|unread| match unread {
        Unread::File(error) => error.into(),
        Unread::Limit => Error::unconvertible(
            "optional content",
            "its membership dictionaries have more elements than the limit (Limits::walk)",
        ),
    })
}

/// A marked-content entry of a stream.
struct Mark {
    oc: bool,
    hidden: bool,
}

/// What the reading of a content gives besides the edits and the keys, for each page that has it.
#[derive(Clone, Default)]
struct Answer {
    spans: usize,
    hidden: usize,
    operators: usize,
    images16: bool,
    refused: Vec<&'static str>,
    /// A name was looked up in the resources, or an inline image names a colour space of them.
    asked: bool,
}

impl Answer {
    fn repeat(&self, plan: &mut Plan, place: Place) {
        plan.report.spans += self.spans;
        plan.report.hidden += self.hidden;
        plan.report.operators += self.operators;
        if self.images16 {
            plan.images16.push(place);
        }
        plan.refusals
            .extend(self.refused.iter().map(|why| (place, *why)));
    }
}

struct Stream<'a, 'd> {
    limits: &'a Limits,
    layers: &'a mut Visibility<'d>,
    resources: Option<&'a Resources<'d>>,
    verdicts: &'a mut BTreeMap<ObjId, bool>,
    plan: &'a mut Plan,
    place: Place,
    inherited: &'a mut Vec<(Place, Span)>,
    /// What is left of `Limits::walk` for `inherited` and the edits.
    left: &'a mut usize,
    answer: Answer,
    marks: Vec<Mark>,
    hidden: usize,
    text: bool,
    dirty: bool,
    mode: Option<i64>,
    saved: Vec<Option<i64>>,
}

impl Stream<'_, '_> {
    fn refuse(&mut self, why: &'static str) {
        if !self.answer.refused.contains(&why) {
            self.answer.refused.push(why);
        }
    }

    fn take(&mut self, count: usize) -> Result<(), Error> {
        *self.left = self.left.checked_sub(count).ok_or_else(|| {
            Error::unconvertible(
                "optional content",
                "its hidden operators and marks are more than the limit (Limits::walk)",
            )
        })?;
        Ok(())
    }

    /// The first edit of a span stays: a part that pages share can get another on the second.
    fn edit(&mut self, span: Span, bytes: &[u8]) -> Result<(), Error> {
        if !self.plan.edits.contains_key(&span) {
            self.take(weight(bytes))?;
            self.plan.edits.insert(span, bytes.to_vec());
        }
        Ok(())
    }

    /// Whether one more state or mark may be open.
    fn deeper(&self, open: usize, limit: usize) -> Result<(), Error> {
        if open < limit {
            return Ok(());
        }
        Err(Error::unconvertible(
            "optional content",
            "the graphics states or the marked-content sequences of a stream are nested deeper than the limit",
        ))
    }

    /// The verdict of an XObject's `/OC` for `Do`: `true` — painted. An XObject with `/OC` loses
    /// the key: a hidden one is not invoked any more, a visible one is painted.
    fn xobject(&mut self, name: &[u8]) -> Result<bool, Error> {
        self.answer.asked = true;
        let Some(resources) = self.resources else {
            return Ok(true);
        };
        let Some(value) = resources.lookup(Category::XObject, name)?.value else {
            return Ok(true);
        };
        let (Some(id), Some(stream)) = (value.id(), value.stream()) else {
            return Ok(true);
        };
        if let Some(known) = self.verdicts.get(&id) {
            return Ok(*known);
        }
        let shown = match stream.dict.get(b"OC") {
            Some(oc) => {
                self.plan.keys.insert(id);
                visible(self.layers, oc)?
            }
            None => true,
        };
        self.verdicts.insert(id, shown);
        Ok(shown)
    }

    /// The visibility of a `BDC /OC` properties operand: a name in `/Properties` or a dictionary.
    fn marked(&mut self, operand: Option<&Object>) -> Result<bool, Error> {
        match operand {
            Some(Object::Name(name)) => {
                self.answer.asked = true;
                let Some(resources) = self.resources else {
                    return Ok(true);
                };
                let Some(value) = resources
                    .lookup(Category::Properties, name.as_bytes())?
                    .value
                else {
                    return Ok(true);
                };
                let object = match value.id() {
                    Some(id) => Object::Ref(id),
                    None => value.object().cloned().unwrap_or(Object::Null),
                };
                visible(self.layers, &object)
            }
            Some(object @ Object::Dict(_)) => visible(self.layers, object),
            _ => Ok(true),
        }
    }

    /// One operator.
    fn step(&mut self, record: &OpRecord) -> Result<(), Error> {
        let name = record.name.as_slice();
        let tag = record.operands.first().and_then(Object::as_name);
        self.answer.asked |= shared::names_space(record);
        if self.hidden == 0
            && let Some(dict) = record.inline.as_ref().and_then(|i| i.dict.as_ref())
            && [&b"BPC"[..], b"BitsPerComponent"]
                .iter()
                .any(|key| dict.get(key).and_then(Object::as_int) == Some(16))
        {
            self.answer.images16 = true;
        }
        match name {
            b"BMC" => {
                self.deeper(self.marks.len(), self.limits.content.marks)?;
                self.marks.push(Mark {
                    oc: false,
                    hidden: false,
                });
            }
            b"BDC" => {
                self.deeper(self.marks.len(), self.limits.content.marks)?;
                let oc = tag == Some(b"OC");
                let mut shut = false;
                if oc {
                    shut = !self.marked(record.operands.get(1))?;
                    self.edit(record.span, b" ")?;
                    self.answer.spans += 1;
                    if shut {
                        self.answer.hidden += 1;
                        self.hidden += 1;
                    }
                }
                self.marks.push(Mark { oc, hidden: shut });
            }
            b"EMC" => {
                if let Some(mark) = self.marks.pop() {
                    if mark.oc {
                        self.edit(record.span, b" ")?;
                    }
                    if mark.hidden {
                        self.hidden -= 1;
                        if self.hidden == 0 && self.text && self.dirty {
                            self.refuse("hidden text showing in a text object that continues after EMC (it moves the text position)");
                        }
                    }
                }
            }
            b"DP" if tag == Some(b"OC") => self.edit(record.span, b" ")?,
            b"BT" => {
                self.text = true;
                self.dirty = false;
            }
            b"ET" => {
                self.text = false;
                self.dirty = false;
            }
            b"Td" | b"TD" | b"T*" | b"Tm" => self.dirty = false,
            b"q" => {
                self.deeper(self.saved.len(), self.limits.content.saves)?;
                self.saved.push(self.mode);
            }
            b"Q" => {
                if let Some(previous) = self.saved.pop() {
                    self.mode = previous;
                }
            }
            b"Tr" => self.mode = record.operands.first().and_then(Object::as_int),
            b"Tj" | b"TJ" | b"'" | b"\"" if self.hidden > 0 => {
                match self.mode {
                        Some(4..=7) => self.refuse("hidden text showing under text rendering mode 4-7 (its glyphs would join the clip, ISO 32000-2, 9.3.6)"),
                        Some(_) => {}
                        None => {
                            self.take(4)?;
                            self.inherited.push((self.place, record.span));
                        }
                    }
                let bytes = match name {
                    b"'" => b" T* ".to_vec(),
                    b"\"" => {
                        let mut out = b" ".to_vec();
                        for (operand, op) in record.operands.iter().zip([&b"Tw"[..], b"Tc"]) {
                            out.extend(number(operand));
                            out.push(b' ');
                            out.extend(op);
                            out.push(b' ');
                        }
                        out.extend(b"T* ");
                        out
                    }
                    _ => b" ".to_vec(),
                };
                self.edit(record.span, &bytes)?;
                self.answer.operators += 1;
                if self.text {
                    self.dirty = true;
                }
            }
            b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" if self.hidden > 0 => {
                self.edit(record.span, b" n ")?;
                self.answer.operators += 1;
            }
            b"sh" | b"BI" if self.hidden > 0 => {
                self.edit(record.span, b" ")?;
                self.answer.operators += 1;
            }
            b"Do" => {
                let shown = match tag {
                    Some(xobject) => self.xobject(xobject)?,
                    None => true,
                };
                if self.hidden > 0 || !shown {
                    self.edit(record.span, b" ")?;
                    self.answer.operators += 1;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The end of the stream.
    fn close(mut self) -> Answer {
        if self.marks.iter().any(|mark| mark.oc) {
            self.refuse("an optional content span that does not close in the same stream");
        }
        self.answer
    }
}

/// What an edit takes of `Limits::walk`: 4, and 1 for each whole 32 bytes of its text.
pub(crate) fn weight(bytes: &[u8]) -> usize {
    4 + bytes.len() / 32
}

/// The lexeme of a numeric operand.
fn number(object: &Object) -> Vec<u8> {
    match object {
        Object::Int(value) => value.to_string().into_bytes(),
        Object::Real(real) => real.lexeme().to_vec(),
        _ => b"0".to_vec(),
    }
}

/// The text rendering modes the interpreter met at each text showing of `spans` (a bit per mode),
/// over every page and its printable annotations.
fn modes(
    doc: &Document,
    limits: &Limits,
    spans: BTreeMap<Span, u8>,
) -> Result<BTreeMap<Span, u8>, Error> {
    struct Modes(BTreeMap<Span, u8>);
    impl Sink for Modes {
        fn omitted(&mut self, _: ifpdf_content::Omitted) {}
        fn operator(&mut self, op: &Operator<'_>) -> Flow {
            if matches!(op.name, b"Tj" | b"TJ" | b"'" | b"\"")
                && let Some(modes) = self.0.get_mut(&op.span)
            {
                *modes |= 1u8 << (op.state.text.render & 7);
            }
            Flow::Continue
        }
    }
    let options = Options {
        limits: limits.content,
        ..Options::default()
    };
    let interpreter = ifpdf_content::Interpreter::new(doc, options)?.value;
    let mut sink = Modes(spans);
    for number in 1..=doc.page_count() {
        if let Some(page) = doc.page(number) {
            interpreter.run(&page?, &mut sink)?;
        }
    }
    Ok(sink.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lists::tests::pages;

    /// Pages with one part among parts of their own: what is read again is counted, and past the
    /// count the change stops. Catches: the shared part read for every such page without a count.
    #[test]
    fn what_pages_read_again_is_counted() {
        let shared = "0 0 5 5 re f ".repeat(10);
        let size = shared.len() as u64;
        let streams = [shared, "q Q ".to_owned(), "n ".to_owned()];
        let contents = ["[3 0 R 4 0 R]", "[3 0 R 5 0 R]"];
        let doc = pages(&streams, &contents.map(|content| (content, "/DeviceGray")));
        let limits = Limits::for_ppi(72);
        assert!(plan_within(&doc, &limits, size).is_ok());
        let Err(error) = plan_within(&doc, &limits, size - 1) else {
            panic!("over the count");
        };
        assert_eq!(error.code, crate::LOWER);
        assert!(error.text.contains("image_work"), "{error}");
    }
}
