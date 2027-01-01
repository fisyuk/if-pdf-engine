//! Drawings pass (T1, T14, T15).
//!
//! `Interpreter::run` over all pages with printed annotations; for each image — the matrices of its
//! drawings (a, b, c, d with `UserUnit`), from them — the smallest resolution for any dimensions
//! (`Painted::ppi`: a mask has its own W, H on the drawings of the parent, T5). Drawings under a
//! switched-off `BDC /OC` (`visible = false`) are counted. A hidden `Do` (an XObject with `/OC` off
//! is not executed by the interpreter): for an image — the matrix of `Do` (the object — by the last
//! `Lookup` of the category `XObject`), for a form — everything in it (with nested forms, patterns,
//! glyphs, inline images), into the 'hidden layer'; likewise an annotation with `/OC` off. A page
//! whose run returned `Err` — everything from its resources, streams and annotation appearances
//! into the 'incomplete run'.
//!
//! The order of interpreter events at `Do` (census, 'Part 2, step 0'): for a form the `Operator`
//! `Do` comes before `enter`, `Lookup`s are possible between them; for an image `Paint` comes
//! before the `Operator` `Do`. The `Do` of a form without a following `enter` — not executed.
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ops::RangeInclusive;

use ifpdf_content::{
    Flow, Image, Interpreter, Lookup, Operator, Options, Paint, PaintKind, Scope, Sink, Span, Src,
    StreamRef, Unread, Visibility,
};
use ifpdf_image::resample;
use ifpdf_model::{Body, Category, Dict, Document, ObjId, Object, Page, Step};

use crate::{Error, Limits, Target, codes};

/// Drawings of one image.
pub(crate) struct Painted {
    /// The event of the first drawing; `None` — only a hidden `Do`.
    pub image: Option<Image>,
    /// An inline image: the span `BI … EI` of the first drawing and the page number (from 1) if the
    /// stream is part of `/Contents` (re-reading after writing, T10).
    pub inline: Option<(Span, Option<usize>)>,
    /// Matrices of drawings (a, b, c, d multiplied by `UserUnit`), without repeats.
    pub matrices: Vec<[f64; 4]>,
    /// The pages with a drawing (from 1), ascending, those that follow each other as one range; only
    /// in a run over a list of images.
    pub pages: Vec<RangeInclusive<usize>>,
    known: HashSet<[u64; 4]>,
}

impl Painted {
    fn new() -> Painted {
        Painted {
            image: None,
            inline: None,
            matrices: Vec::new(),
            pages: Vec::new(),
            known: HashSet::new(),
        }
    }

    /// Notes a drawing; `page`: its page, where the run has a list. A new matrix takes 8 of `left`, a
    /// new range of pages 1, before it is kept; `false`: `left` has no more.
    fn add(&mut self, ctm: &[f64; 6], unit: f64, page: Option<usize>, left: &mut usize) -> bool {
        let mut take = |count: usize| {
            let rest = left.checked_sub(count);
            *left = rest.unwrap_or(0);
            rest.is_some()
        };
        if let Some(page) = page {
            // The pages come in ascending order.
            match self.pages.last_mut() {
                Some(last) if *last.end() == page => {}
                Some(last) if *last.end() + 1 == page => *last = *last.start()..=page,
                _ if !take(1) => return false,
                _ => self.pages.push(page..=page),
            }
        }
        let m = [ctm[0] * unit, ctm[1] * unit, ctm[2] * unit, ctm[3] * unit];
        let bits = m.map(f64::to_bits);
        if !self.known.contains(&bits) {
            if !take(8) {
                return false;
            }
            self.known.insert(bits);
            self.matrices.push(m);
        }
        true
    }

    /// The smallest resolution of an image `width × height` over the drawings `matrices` (T1, T2:
    /// the drawing ppi — as in gs, `resample::ppi`); drawings without area (ppi 0) are not counted;
    /// `None` — no drawing with area.
    pub fn ppi(matrices: &[[f64; 4]], width: u32, height: u32) -> Option<f64> {
        matrices
            .iter()
            .map(|m| resample::ppi([m[0], m[1], m[2], m[3], 0.0, 0.0], width, height))
            .filter(|p| *p > 0.0 && p.is_finite())
            .reduce(f64::min)
    }
}

/// Result of the pass.
pub(crate) struct Scan {
    pub painted: BTreeMap<Target, Painted>,
    /// In a form or an annotation with `/OC` off (T1).
    pub hidden: BTreeSet<ObjId>,
    /// Objects of pages with an incomplete run: resources, streams, annotation appearances (T1).
    pub incomplete: BTreeSet<ObjId>,
    /// The page did not open: the whole document is incomplete.
    pub all_incomplete: bool,
}

impl Scan {
    /// The reason to keep an image by the pass (T1).
    pub fn kept(&self, target: &Target) -> Option<crate::Reason> {
        let id = match target {
            Target::Object(id) => *id,
            Target::Inline { stream, .. } => *stream,
        };
        if self.all_incomplete || self.incomplete.contains(&id) {
            Some(crate::Reason::IncompleteRun)
        } else if self.hidden.contains(&id) {
            Some(crate::Reason::HiddenLayer)
        } else {
            None
        }
    }
}

struct Pass {
    unit: f64,
    /// Page number of the run (from 1).
    page: usize,
    /// The run is over a list of images.
    listed: bool,
    /// What the drawings of all images may still take of `Limits::reachable`.
    left: usize,
    /// They asked for more: the run has stopped.
    over: bool,
    painted: BTreeMap<Target, Painted>,
    /// The last XObject found and whether a drawing followed it.
    pending: Option<ObjId>,
    executed: bool,
    /// A form whose `Do` arrived: executed if the next event is entering it.
    form_check: Option<(ObjId, bool)>,
    hidden_forms: BTreeSet<ObjId>,
}

impl Pass {
    /// Notes a drawing of `target`; stops the run where there is no room for it.
    fn add(&mut self, target: Target, ctm: &[f64; 6]) -> Flow {
        let page = self.listed.then_some(self.page);
        let painted = self.painted.entry(target).or_insert_with(Painted::new);
        if painted.add(ctm, self.unit, page, &mut self.left) {
            return Flow::Continue;
        }
        self.over = true;
        Flow::Stop
    }

    fn flush(&mut self) {
        if let Some((id, visible)) = self.form_check.take()
            && !visible
        {
            self.hidden_forms.insert(id);
        }
    }
}

impl Sink for Pass {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn lookup(&mut self, l: &Lookup<'_>) {
        // Lookups between the `Do` of a form and the entry into it (group, resources) do not change
        // the decision.
        if l.category == Category::XObject {
            self.pending = l.found.and_then(|(v, _)| v.id());
            self.executed = false;
        }
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        if let Scope::Form { form, .. } = scope
            && self.form_check.is_some_and(|(id, _)| form.id() == Some(id))
        {
            self.form_check = None;
        }
        self.flush();
        self.pending = None;
        Flow::Continue
    }

    fn leave(&mut self, _: &Scope<'_>) {
        self.flush();
        self.pending = None;
    }

    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        self.flush();
        if op.name != b"Do" {
            return Flow::Continue;
        }
        let Some(id) = self.pending.take() else {
            return Flow::Continue;
        };
        if self.executed {
            return Flow::Continue;
        }
        // A `Do` without drawing: an XObject not executed (`/OC` off) or a form whose entry comes
        // as the next event.
        if op.visible {
            // A visible `Do` without drawing is a form (entry follows or a zero `BBox`).
            self.form_check = Some((id, true));
            return Flow::Continue;
        }
        let ctm = op.state.ctm.exact;
        // The XObject type is decided by the dictionary: an image — the matrix of `Do`, a form —
        // the 'hidden layer'.
        self.form_check = Some((id, false));
        self.add(Target::Object(id), &ctm)
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        self.flush();
        self.executed = true;
        let PaintKind::Image(image) = &paint.kind else {
            return Flow::Continue;
        };
        let image: &Image = image;
        let (target, inline) = match &image.dict {
            Src::Value(v) if !image.inline() => match v.id() {
                Some(id) => (Target::Object(id), None),
                None => return Flow::Continue,
            },
            _ => match paint.spans.first() {
                Some(span) => {
                    let page =
                        matches!(span.from.stream, StreamRef::Contents { .. }).then_some(self.page);
                    (
                        Target::Inline {
                            stream: span.from.stream.id(),
                            offset: span.from.offset,
                        },
                        Some((*span, page)),
                    )
                }
                None => return Flow::Continue,
            },
        };
        let painted = self.painted.entry(target).or_insert_with(Painted::new);
        if painted.image.is_none() {
            painted.image = Some(image.clone());
            painted.inline = inline;
        }
        self.add(target, &paint.state.ctm.exact)
    }
}

fn stream_subtype(doc: &Document, id: ObjId) -> Option<Vec<u8>> {
    match &doc.get(id).ok()??.body {
        Body::Stream(s) => s
            .dict
            .get(b"Subtype")
            .and_then(Object::as_name)
            .map(<[u8]>::to_vec),
        Body::Object(_) => None,
    }
}

/// A walk over what values reach, with one count for the document: `Limits::reachable`.
struct Reach<'d> {
    doc: &'d Document,
    left: usize,
    limit: usize,
}

impl Reach<'_> {
    fn take(&mut self, count: usize) -> Result<(), Error> {
        self.left = self.left.checked_sub(count).ok_or_else(|| {
            Error::at(
                codes::LIMIT,
                format!("resource walk: more than {} values", self.limit),
                crate::Place::Plan("limits.reachable"),
            )
        })?;
        Ok(())
    }

    /// Adds to `out` the objects reachable from `root` by value references (stream dictionaries too),
    /// except the keys `/Parent` and `/P`: resources with nested forms, patterns, Type 3 fonts. What
    /// `out` has already is not entered.
    fn object(&mut self, root: &Object, out: &mut BTreeSet<ObjId>) -> Result<(), Error> {
        self.take(1)?;
        let mut queue = Vec::new();
        self.values(vec![root], out, &mut queue)?;
        self.objects(queue, out)
    }

    fn dict(&mut self, root: &Dict, out: &mut BTreeSet<ObjId>) -> Result<(), Error> {
        self.take(1)?;
        let mut queue = Vec::new();
        self.entries(root, out, &mut queue)?;
        self.objects(queue, out)
    }

    fn objects(&mut self, mut queue: Vec<ObjId>, out: &mut BTreeSet<ObjId>) -> Result<(), Error> {
        while let Some(id) = queue.pop() {
            let Ok(Some(parsed)) = self.doc.get(id) else {
                continue;
            };
            self.take(1)?;
            match &parsed.body {
                Body::Object(object) => self.values(vec![object], out, &mut queue)?,
                Body::Stream(stream) => self.entries(&stream.dict, out, &mut queue)?,
            }
        }
        Ok(())
    }

    fn entries(
        &mut self,
        dict: &Dict,
        out: &mut BTreeSet<ObjId>,
        queue: &mut Vec<ObjId>,
    ) -> Result<(), Error> {
        self.take(dict.len())?;
        self.values(children(dict).collect(), out, queue)
    }

    /// The values in one object, `stack` first: they are borrowed, and counted before they are
    /// stacked. New objects go to `out` and to `queue`.
    fn values(
        &mut self,
        mut stack: Vec<&Object>,
        out: &mut BTreeSet<ObjId>,
        queue: &mut Vec<ObjId>,
    ) -> Result<(), Error> {
        while let Some(value) = stack.pop() {
            match value {
                Object::Ref(id) => {
                    if out.insert(*id) {
                        queue.push(*id);
                    }
                }
                Object::Array(items) => {
                    self.take(items.len())?;
                    stack.extend(items);
                }
                Object::Dict(dict) => {
                    self.take(dict.len())?;
                    stack.extend(children(dict));
                }
                _ => {}
            }
        }
        Ok(())
    }
}

fn children(dict: &Dict) -> impl Iterator<Item = &Object> {
    dict.iter()
        .filter(|(key, _)| !matches!(key.as_bytes(), b"Parent" | b"P"))
        .map(|(_, value)| value)
}

/// The annotations looked through: pages can share a list, and lists an annotation.
#[derive(Default)]
struct Annotations {
    /// The arrays that are objects, and the pages whose array is direct.
    lists: BTreeSet<ObjId>,
    annotations: BTreeSet<ObjId>,
}

impl Annotations {
    /// The dictionaries of the annotations of `page` that were not looked at before, one at a time.
    fn each(
        &mut self,
        doc: &Document,
        page: &Page<'_>,
        look: &mut dyn FnMut(&Dict) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let Some(list) = page.dict().get(b"Annots") else {
            return Ok(());
        };
        // The page tree can name one page many times.
        if let Some(id) = list.as_ref_id().or(page.id())
            && !self.lists.insert(id)
        {
            return Ok(());
        }
        let mut one = |item: &Object| match item {
            Object::Ref(id) if self.annotations.insert(*id) => {
                match doc.get(*id).ok().flatten().as_deref().map(|p| &p.body) {
                    Some(Body::Object(Object::Dict(dict))) => look(dict),
                    _ => Ok(()),
                }
            }
            Object::Dict(dict) => look(dict),
            _ => Ok(()),
        };
        match list {
            Object::Array(items) => items.iter().try_for_each(&mut one),
            Object::Ref(id) => match doc.get(*id).ok().flatten().as_deref().map(|p| &p.body) {
                Some(Body::Object(Object::Array(items))) => items.iter().try_for_each(&mut one),
                _ => Ok(()),
            },
            _ => Ok(()),
        }
    }
}

/// A pass over all pages; `listed`: for a run over a list of images, which tells their pages.
pub(crate) fn scan(doc: &Document, limits: &Limits, listed: bool) -> Result<Scan, Error> {
    let mut out = Scan {
        painted: BTreeMap::new(),
        hidden: BTreeSet::new(),
        incomplete: BTreeSet::new(),
        all_incomplete: false,
    };
    let options = Options {
        limits: limits.content,
        ..Options::default()
    };
    let Ok(interp) = Interpreter::new(doc, options) else {
        out.all_incomplete = true;
        return Ok(out);
    };
    let interp = interp.value;
    let mut layers = doc
        .layers()
        .ok()
        .map(|layers| Visibility::new(doc, layers, limits.reachable));
    let mut pass = Pass {
        unit: 1.0,
        page: 0,
        listed,
        left: limits.reachable,
        over: false,
        painted: BTreeMap::new(),
        pending: None,
        executed: false,
        form_check: None,
        hidden_forms: BTreeSet::new(),
    };
    let mut reach = Reach {
        doc,
        left: limits.reachable,
        limit: limits.reachable,
    };
    let (mut looked, mut failures) = (Annotations::default(), Annotations::default());
    // The resources of failed pages, by their place: pages can share them.
    let mut resources: BTreeSet<(ObjId, Vec<Step>)> = BTreeSet::new();
    let mut hidden_roots: Vec<Object> = Vec::new();
    for n in 1..=doc.page_count() {
        let Some(Ok(page)) = doc.page(n) else {
            out.all_incomplete = true;
            continue;
        };
        looked.each(doc, &page, &mut |annotation| {
            let (Some(ap), Some(oc), Some(layers)) =
                (annotation.get(b"AP"), annotation.get(b"OC"), &mut layers)
            else {
                return Ok(());
            };
            match layers.visible(oc) {
                Ok(true) | Err(Unread::File(_)) => Ok(()),
                Ok(false) => {
                    hidden_roots.push(ap.clone());
                    Ok(())
                }
                Err(Unread::Limit) => Err(Error::at(
                    codes::LIMIT,
                    format!(
                        "optional content of the annotations: more than {} elements of membership dictionaries",
                        limits.reachable
                    ),
                    crate::Place::Plan("limits.reachable"),
                )),
            }
        })?;
        pass.unit = page.user_unit();
        pass.page = n;
        pass.pending = None;
        pass.executed = false;
        pass.form_check = None;
        let failed = interp.run(&page, &mut pass).is_err();
        pass.flush();
        if pass.over {
            return Err(Error::at(
                codes::LIMIT,
                format!(
                    "drawings of the images: more than {} (8 for each matrix of an image)",
                    limits.reachable
                ),
                crate::Place::Plan("limits.reachable"),
            ));
        }
        if failed {
            let shared = page.resources();
            let new = shared
                .holder()
                .is_none_or(|id| resources.insert((id, shared.path().to_vec())));
            if new {
                reach.dict(shared.dict(), &mut out.incomplete)?;
            }
            if let Some(contents) = page.dict().get(b"Contents") {
                reach.object(contents, &mut out.incomplete)?;
            }
            failures.each(doc, &page, &mut |annotation| match annotation.get(b"AP") {
                Some(ap) => reach.object(ap, &mut out.incomplete),
                None => Ok(()),
            })?;
        }
    }
    // A hidden `Do`: forms go to the 'hidden layer', images stay with the matrix of `Do`.
    let mut forms = BTreeSet::new();
    for id in std::mem::take(&mut pass.hidden_forms) {
        if stream_subtype(doc, id).as_deref() == Some(b"Image") {
            continue;
        }
        forms.insert(id);
        pass.painted.remove(&Target::Object(id));
    }
    hidden_roots.extend(forms.into_iter().map(Object::Ref));
    for root in &hidden_roots {
        reach.object(root, &mut out.hidden)?;
    }
    out.painted = pass.painted;
    Ok(out)
}
