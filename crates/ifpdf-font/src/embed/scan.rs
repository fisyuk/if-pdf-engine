//! The interpreter pass (targets, T8) and the walk of the document from the trailer (back
//! references — T7).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_content::{Flow, Font, Interpreter, Options, Paint, PaintKind, Sink};
use ifpdf_model::{Body, Document, ObjId, Object, Step, Value};

use super::Error;

/// A Type0 string code before the CMap: the value and the length in bytes.
pub(crate) type Raw = (u64, u8);

/// Where a font dictionary lies: an object of its own, or a direct dictionary by its holder and the
/// path in it. The order is that of the targets: the objects first.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum At {
    Object(ObjId),
    Direct(ObjId, Vec<Step>),
}

impl At {
    pub(crate) fn of(value: &Value) -> Self {
        match value.id() {
            Some(id) => At::Object(id),
            None => At::Direct(value.holder(), value.path().to_vec()),
        }
    }

    /// The number of the font dictionary; a direct one has none.
    pub(crate) fn id(&self) -> Option<ObjId> {
        match self {
            At::Object(id) => Some(*id),
            At::Direct(..) => None,
        }
    }
}

/// A font met by the pass: its dictionary and the codes used (for Type0, the CID).
pub(crate) struct Seen {
    pub font: Arc<Font>,
    pub codes: BTreeSet<u32>,
    /// Type0: the CID codes of a string, the first on a page for their `Arc<Font>`; by them the
    /// renderer picks the CID glyph to the end of the page (`Fonts::cid_code`).
    ///
    pub firsts: BTreeMap<u32, BTreeSet<Raw>>,
    /// Type0: all the CID codes of a string (`ToUnicode`, T6).
    pub raws: BTreeMap<u32, BTreeSet<Raw>>,
}

/// Result of the pass: the font dictionaries by place.
#[derive(Default)]
pub(crate) struct Pass {
    pub fonts: BTreeMap<At, Seen>,
}

struct Collect<'a> {
    pass: &'a mut Pass,
    /// CIDs already picked on the current page: (address of `Arc<Font>`, CID) — the render's pick
    /// memory (`Fonts` per page, state by font address).
    page: BTreeSet<(usize, u32)>,
}

impl Sink for Collect<'_> {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        // Text events come also with `visible = false` (T8).
        // The font of a `Tf` whose name is not found is no font of the document.
        if let PaintKind::Text { font, glyphs } = &paint.kind
            && !font.stands_in()
        {
            let seen = self
                .pass
                .fonts
                .entry(At::of(&font.value))
                .or_insert_with(|| Seen {
                    font: Arc::clone(font),
                    codes: BTreeSet::new(),
                    firsts: BTreeMap::new(),
                    raws: BTreeMap::new(),
                });
            seen.codes.extend(glyphs.iter().map(|g| g.code));
            if !font.single_byte() {
                let key = Arc::as_ptr(font) as *const () as usize;
                for g in glyphs.iter() {
                    let raw = (g.raw, g.len);
                    if self.page.insert((key, g.code)) {
                        seen.firsts.entry(g.code).or_default().insert(raw);
                    }
                    seen.raws.entry(g.code).or_default().insert(raw);
                }
            }
        }
        Flow::Continue
    }
}

fn model_error(e: &ifpdf_model::Error) -> Error {
    let code = if e.kind == ifpdf_model::ErrorKind::Limit {
        super::LIMIT
    } else {
        super::PDF
    };
    Error::new(code, e.to_string(), Vec::new())
}

/// A pass over all pages with printable annotations (T8).
pub(crate) fn pass(doc: &Document, limits: &ifpdf_content::Limits) -> Result<Pass, Error> {
    let options = Options {
        limits: *limits,
        annotations: ifpdf_model::AnnotationChoice::Print,
        ..Options::default()
    };
    let interpreter = Interpreter::new(doc, options)
        .map_err(|e| model_error(&e))?
        .value;
    let mut pass = Pass::default();
    for number in 1..=doc.page_count() {
        let Some(page) = doc.page(number) else {
            continue;
        };
        let page = page.map_err(|e| model_error(&e))?;
        let mut collect = Collect {
            pass: &mut pass,
            page: BTreeSet::new(),
        };
        interpreter
            .run(&page, &mut collect)
            .map_err(|e| model_error(&e))?;
    }
    Ok(pass)
}

/// A walk from the trailer: each indirect object once.
#[derive(Default)]
pub(crate) struct Graph {
    /// Object → the objects whose values refer to it.
    pub parents: BTreeMap<ObjId, BTreeSet<ObjId>>,
    /// Subset tags of the `/BaseFont` and `/FontName` names of the document (T5).
    pub tags: BTreeSet<[u8; 6]>,
}

fn refs(object: &Object, out: &mut BTreeSet<ObjId>, names: &mut Vec<Vec<u8>>) {
    match object {
        Object::Ref(id) => {
            out.insert(*id);
        }
        Object::Array(items) => items.iter().for_each(|o| refs(o, out, names)),
        Object::Dict(dict) => {
            for (key, value) in dict.iter() {
                if matches!(key.as_bytes(), b"BaseFont" | b"FontName")
                    && let Some(name) = value.as_name()
                {
                    names.push(name.to_vec());
                }
                refs(value, out, names);
            }
        }
        _ => {}
    }
}

pub(crate) fn walk(doc: &Document) -> Result<Graph, Error> {
    let mut graph = Graph::default();
    let mut seen: BTreeSet<ObjId> = BTreeSet::new();
    let mut names = Vec::new();
    let mut start = BTreeSet::new();
    refs(
        &Object::Dict(doc.store().trailer().clone()),
        &mut start,
        &mut names,
    );
    let mut stack: Vec<ObjId> = start.into_iter().rev().collect();
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(parsed) = doc.get(id).map_err(|e| model_error(&e))? else {
            continue;
        };
        let mut children = BTreeSet::new();
        match &parsed.body {
            Body::Object(o) => refs(o, &mut children, &mut names),
            Body::Stream(s) => refs(&Object::Dict(s.dict.clone()), &mut children, &mut names),
        }
        for child in children.into_iter().rev() {
            graph.parents.entry(child).or_default().insert(id);
            if !seen.contains(&child) {
                stack.push(child);
            }
        }
    }
    for name in names {
        if ifpdf_content::substitute::subset_prefix(&name)
            && let Some(tag) = name.get(..6).and_then(|t| <[u8; 6]>::try_from(t).ok())
        {
            graph.tags.insert(tag);
        }
    }
    Ok(graph)
}

/// The value behind a reference (one step).
pub(crate) fn resolve(doc: &Document, object: &Object) -> Option<Object> {
    match object {
        Object::Ref(id) => match &doc.get(*id).ok()??.body {
            Body::Object(o) => Some(o.clone()),
            Body::Stream(s) => Some(Object::Dict(s.dict.clone())),
        },
        other => Some(other.clone()),
    }
}

/// Font dictionaries of `/AcroForm /DR /Font`.
pub(crate) fn acroform(doc: &Document) -> BTreeSet<At> {
    let next = |value: &Value, key: &[u8]| -> Option<Value> {
        let value = value.key(key)?;
        match value.object().and_then(Object::as_ref_id) {
            Some(id) => doc.value(id).ok()?,
            None => Some(value),
        }
    };
    let fonts = || -> Option<BTreeSet<At>> {
        let root = doc.store().trailer().get(b"Root")?.as_ref_id()?;
        let form = next(&doc.value(root).ok()??, b"AcroForm")?;
        let fonts = next(&next(&form, b"DR")?, b"Font")?;
        let keys = fonts.dict()?.iter().map(|(key, _)| key);
        Some(
            keys.filter_map(|key| next(&fonts, key.as_bytes()))
                .map(|value| At::of(&value))
                .collect(),
        )
    };
    fonts().unwrap_or_default()
}
