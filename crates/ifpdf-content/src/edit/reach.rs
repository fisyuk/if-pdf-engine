//! What a page reaches whose run failed: the objects behind its `/Contents`, its resources and
//! the appearances of its annotations. The converters that take a [`super::Selection`] leave the
//! items found there.
use std::collections::BTreeMap;

use ifpdf_model::{Body, Chain, Document, Error, ErrorKind, ObjId, Object, Page, Step};

/// The walk over all pages that failed: what they share is gone over once.
#[doc(hidden)]
#[derive(Default)]
pub struct Reach {
    /// Objects reached so far, each with the first page that reaches it.
    walked: BTreeMap<ObjId, Option<ObjId>>,
    /// Where the pages begin: what is taken from it in part, or is no object.
    seeds: BTreeMap<(Seed, ObjId, Vec<Step>), Option<ObjId>>,
    /// The page that is walked.
    page: Option<ObjId>,
    /// Values gone over.
    visited: usize,
    /// The bytes of `walked` and `seeds`.
    held: usize,
}

/// What a page gives to the walk, each once.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Seed {
    /// The page object: its `/Contents` and its `/Annots`.
    Page,
    /// Resources written in the object that holds them, the page or a node above it.
    Resources,
    /// An array of annotations, for its elements; an annotation, for its `/AP`.
    Annotations,
    Annotation,
}

/// Whether `/Type` names a page or a node of the page tree. One that is a reference is not followed:
/// the object is then walked as any other.
fn in_tree(object: &Object) -> bool {
    let Object::Dict(dict) = object else {
        return false;
    };
    let kind = dict.get(b"Type").and_then(Object::as_name);
    matches!(kind, Some(b"Page" | b"Pages"))
}

impl Reach {
    /// Walks from `page`; `met` gets each object that no page before reached. The values of all
    /// walks together are at most `limit`.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Limit`] past `limit`.
    pub fn page(
        &mut self,
        doc: &Document,
        page: &Page<'_>,
        limit: usize,
        met: &mut dyn FnMut(ObjId),
    ) -> Result<(), Error> {
        self.page = page.id();
        let mut queue = Vec::new();
        let resources = page.resources();
        match (resources.id(), resources.holder()) {
            (Some(id), _) => queue.push(Object::Ref(id)),
            (None, Some(holder)) => {
                if self.seed(Seed::Resources, holder, resources.path().to_vec()) {
                    queue.push(Object::Dict(resources.dict().clone()));
                }
            }
            (None, None) => {}
        }
        let first = match page.id() {
            Some(id) => self.seed(Seed::Page, id, Vec::new()),
            None => true,
        };
        if first {
            queue.extend(page.dict().get(b"Contents").cloned());
            let annotations = page.dict().get(b"Annots");
            let annotations = annotations.and_then(|o| self.first(doc, Seed::Annotations, o));
            if let Some(Object::Array(all)) = annotations {
                for annotation in &all {
                    self.visit(limit)?;
                    let annotation = self.first(doc, Seed::Annotation, annotation);
                    if let Some(Object::Dict(annotation)) = annotation {
                        queue.extend(annotation.get(b"AP").cloned());
                    }
                }
            }
        }
        while let Some(value) = queue.pop() {
            self.visit(limit)?;
            match value {
                Object::Ref(id) if !self.walked.contains_key(&id) => {
                    self.walked.insert(id, self.page);
                    self.held += 2 * size_of::<(ObjId, Option<ObjId>)>();
                    met(id);
                    match doc.get(id).ok().flatten().map(|parsed| parsed.body.clone()) {
                        // Behind a page or a node stands what this page does not reach.
                        Some(Body::Object(object)) if !in_tree(&object) => queue.push(object),
                        Some(Body::Stream(stream)) => queue.push(Object::Dict(stream.dict)),
                        _ => {}
                    }
                }
                Object::Array(all) => queue.extend(all),
                Object::Dict(dict) => queue.extend(dict.iter().map(|(_, value)| value.clone())),
                _ => {}
            }
        }
        Ok(())
    }

    /// The first failed page that reaches `id`, or whose resources are written in it; the inner
    /// `None`: a page that is no object.
    pub fn by(&self, id: ObjId) -> Option<Option<ObjId>> {
        let from = (Seed::Resources, id, Vec::new());
        let written = || {
            let (key, page) = self.seeds.range(from..).next()?;
            (key.0 == Seed::Resources && key.1 == id).then_some(*page)
        };
        self.walked.get(&id).copied().or_else(written)
    }

    /// The values gone over so far.
    pub fn visited(&self) -> usize {
        self.visited
    }

    /// The bytes that the walk keeps from page to page.
    pub fn held(&self) -> usize {
        self.held
    }

    /// Whether a page gives this for the first time.
    fn seed(&mut self, seed: Seed, id: ObjId, path: Vec<Step>) -> bool {
        let bytes = 2 * size_of::<((Seed, ObjId, Vec<Step>), Option<ObjId>)>()
            + path.capacity() * size_of::<Step>();
        let key = (seed, id, path);
        let new = !self.seeds.contains_key(&key);
        if new {
            self.seeds.insert(key, self.page);
            self.held += bytes;
        }
        new
    }

    /// A value more: an object or a direct one.
    fn visit(&mut self, limit: usize) -> Result<(), Error> {
        self.visited += 1;
        if self.visited > limit {
            return Err(Error::new(
                ErrorKind::Limit,
                "reachable values limit exceeded",
            ));
        }
        Ok(())
    }

    /// What `o` is, past its references; `None` also for an object that a page before gave as `seed`.
    fn first(&mut self, doc: &Document, seed: Seed, o: &Object) -> Option<Object> {
        let Object::Ref(id) = o else {
            return Some(o.clone());
        };
        let Ok(Chain::End(end)) = doc.follow(*id) else {
            return None;
        };
        let first = self.seed(seed, end, Vec::new());
        first
            .then(|| super::resolve(doc, &Object::Ref(end)).ok()?)
            .flatten()
    }
}
