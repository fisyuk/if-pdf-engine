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
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};

use ifpdf_content::{
    Flow, Image, Interpreter, Lookup, Operator, Options, Paint, PaintKind, Scope, Sink, Span, Src,
    StreamRef,
};
use ifpdf_image::resample;
use ifpdf_model::{Body, Category, Document, ObjId, Object};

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
    known: HashSet<[u64; 4]>,
}

impl Painted {
    fn new() -> Painted {
        Painted {
            image: None,
            inline: None,
            matrices: Vec::new(),
            known: HashSet::new(),
        }
    }

    fn add(&mut self, ctm: &[f64; 6], unit: f64) {
        let m = [ctm[0] * unit, ctm[1] * unit, ctm[2] * unit, ctm[3] * unit];
        if self.known.insert(m.map(f64::to_bits)) {
            self.matrices.push(m);
        }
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
    painted: BTreeMap<Target, Painted>,
    /// The last XObject found and whether a drawing followed it.
    pending: Option<ObjId>,
    executed: bool,
    /// A form whose `Do` arrived: executed if the next event is entering it.
    form_check: Option<(ObjId, bool)>,
    hidden_forms: BTreeSet<ObjId>,
}

impl Pass {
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
        let unit = self.unit;
        let ctm = op.state.ctm.exact;
        // The XObject type is decided by the dictionary: an image — the matrix of `Do`, a form —
        // the 'hidden layer'.
        self.form_check = Some((id, false));
        self.painted
            .entry(Target::Object(id))
            .or_insert_with(Painted::new)
            .add(&ctm, unit);
        Flow::Continue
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
        painted.add(&paint.state.ctm.exact, self.unit);
        Flow::Continue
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

fn resolve(doc: &Document, o: &Object) -> Option<Object> {
    match o {
        Object::Ref(r) => match &doc.get(*r).ok()??.body {
            Body::Object(x) => Some(x.clone()),
            Body::Stream(_) => Some(Object::Ref(*r)),
        },
        x => Some(x.clone()),
    }
}

/// Objects reachable from `roots` by value references (stream dictionaries too), except the keys
/// `/Parent` and `/P`: resources with nested forms, patterns, Type 3 fonts.
fn closure(
    doc: &Document,
    roots: Vec<Object>,
    limit: usize,
    out: &mut BTreeSet<ObjId>,
) -> Result<(), Error> {
    let mut queue: VecDeque<Object> = roots.into();
    let mut count = 0usize;
    while let Some(o) = queue.pop_front() {
        count += 1;
        if count > limit {
            return Err(Error::at(
                codes::LIMIT,
                format!("resource walk: more than {limit} values"),
                crate::Place::Plan("limits.reachable"),
            ));
        }
        match o {
            Object::Ref(id) => {
                if !out.insert(id) {
                    continue;
                }
                let Ok(Some(p)) = doc.get(id) else { continue };
                match &p.body {
                    Body::Object(x) => queue.push_back(x.clone()),
                    Body::Stream(s) => queue.push_back(Object::Dict(s.dict.clone())),
                }
            }
            Object::Array(a) => queue.extend(a.iter().cloned()),
            Object::Dict(d) => queue.extend(
                d.iter()
                    .filter(|(k, _)| !matches!(k.as_bytes(), b"Parent" | b"P"))
                    .map(|(_, v)| v.clone()),
            ),
            _ => {}
        }
    }
    Ok(())
}

/// A pass over all pages.
pub(crate) fn scan(doc: &Document, limits: &Limits) -> Result<Scan, Error> {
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
    let layers = doc.layers().ok();
    let mut pass = Pass {
        unit: 1.0,
        page: 0,
        painted: BTreeMap::new(),
        pending: None,
        executed: false,
        form_check: None,
        hidden_forms: BTreeSet::new(),
    };
    let mut hidden_roots = Vec::new();
    for n in 1..=doc.page_count() {
        let Some(Ok(page)) = doc.page(n) else {
            out.all_incomplete = true;
            continue;
        };
        let annots: Vec<Object> = match page.dict().get(b"Annots").and_then(|a| resolve(doc, a)) {
            Some(Object::Array(a)) => a.iter().filter_map(|x| resolve(doc, x)).collect(),
            _ => Vec::new(),
        };
        let mut appearances = Vec::new();
        for a in &annots {
            let a = match a {
                Object::Dict(d) => d.clone(),
                _ => continue,
            };
            let Some(ap) = a.get(b"AP").cloned() else {
                continue;
            };
            let hidden = a.get(b"OC").is_some_and(|oc| {
                layers
                    .as_ref()
                    .and_then(|l| l.visible(oc).ok())
                    .is_some_and(|r| !r.value)
            });
            if hidden {
                hidden_roots.push(ap.clone());
            }
            appearances.push(ap);
        }
        pass.unit = page.user_unit();
        pass.page = n;
        pass.pending = None;
        pass.executed = false;
        pass.form_check = None;
        let failed = interp.run(&page, &mut pass).is_err();
        pass.flush();
        if failed {
            let mut roots = vec![Object::Dict(page.resources().dict().clone())];
            if let Some(c) = page.dict().get(b"Contents") {
                roots.push(c.clone());
            }
            roots.extend(appearances);
            closure(doc, roots, limits.reachable, &mut out.incomplete)?;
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
    closure(doc, hidden_roots, limits.reachable, &mut out.hidden)?;
    out.painted = pass.painted;
    Ok(out)
}
