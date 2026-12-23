//! The taken resource names of the pages (decision 2026-11-28): the names of the active
//! `/Resources`, the name operands of the content, and the names that the streams reachable from
//! the page take from it, being absent from the stream's own `/Resources`.
use std::cell::RefCell;
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use ifpdf_model::{
    Body, Category, Dict, Document, Error, ErrorKind, Name, ObjId, Object, Page, Resources,
};

use super::scan::{Scan, scan_content};
use super::{
    Budget, CATEGORIES, Frame, Lookup, Steps, inline_components, limits, page_content, resolve,
    resolve_dict,
};
use crate::content::Content;
use crate::events::StreamRef;

/// The answers of the inline image space lookup beyond its own resources that the pass gave: the
/// `/CS` name → the number of components (`None` means not found, the data end is by `EI`). The
/// result of a pass fits another frame if the answers there are the same.
type Answers = BTreeMap<Vec<u8>, Option<usize>>;

/// The results of a stream pass with their answers at the callers.
type Variants<'d> = Vec<(Reached<'d>, Answers)>;

/// A stream reachable from the page: its names without its own resource, the streams that it
/// reaches by its own `/Resources`, and those resources themselves (the resources of the frame of
/// its children).
#[derive(Clone, Debug)]
struct Reached<'d> {
    borrowed: BTreeSet<(Category, Name)>,
    children: Vec<Child>,
    own: Option<Resources<'d>>,
}

/// A stream and the holder of its own `/Resources`: the stream itself (a form, a pattern, a mask
/// group, `/AP`) or a Type 3 font for a glyph procedure; `None` means the holder is a direct
/// dictionary (there are no own resources). `bound` is a bound frame of the interpreter (a pattern,
/// a glyph, a mask group, an annotation appearance): a name absent from its own resources is looked
/// up first at the page.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Child {
    pub(crate) id: ObjId,
    pub(crate) holder: Option<ObjId>,
    pub(crate) bound: bool,
}

/// The union of the taken names of the pages `pages` (numbers from 1). A number out of range is
/// `edit.argument`; a page that cannot be read gives its error. The decompression budget is per
/// page, the stream cache per call.
pub fn taken_names(doc: &Document, pages: &[usize]) -> Result<BTreeSet<(Category, Name)>, Error> {
    let mut walk = Taken::new(doc, pages)?;
    let mut taken = BTreeSet::new();
    for &number in pages {
        let page = doc.page(number).ok_or_else(|| {
            Error::new(
                ErrorKind::Argument,
                format!("page number {number} is outside 1..={}", doc.page_count()),
            )
        })??;
        let mut budget = Budget::new(walk.limits.decoded);
        taken.extend(walk.page(&page, None, &mut budget)?);
    }
    Ok(taken)
}

/// A scanner pass over the page content: what the edit needs: the end and isolation classes; the
/// names are without repeats and without places (`unknown` is empty).
fn compact(scan: &Scan) -> Scan {
    let mut seen = BTreeSet::new();
    Scan {
        names: scan
            .names
            .iter()
            .filter(|used| seen.insert((used.category, used.name.clone())))
            .cloned()
            .collect(),
        unknown: Vec::new(),
        ..scan.clone()
    }
}

/// The walk of the taken names of the pages of one call (`taken_names`, the isolation plan). The
/// cache per call (R12):
/// - of the streams `(stream, holder)`: the result of the pass with its lookup answers at the
///   callers ([`Answers`]); for another frame the result is taken if the answers are the same,
///   otherwise the stream is read again;
/// - of the page content with a shared set of `/Contents` parts (several pages of the call): the
///   same, by the answers at the page;
/// - a re-read of what the call has already read (the answers are different) is from the shared
///   budget of the call `Limits::decoded`; the first read is from the page budget. So a stream
///   shared by many pages is unpacked once, and the repeats are limited.
pub(crate) struct Taken<'d> {
    doc: &'d Document,
    pub(crate) limits: crate::Limits,
    steps: Rc<Steps>,
    cache: BTreeMap<(ObjId, Option<ObjId>), Variants<'d>>,
    /// The sets of parts that stand with several pages of the call, and their passes.
    shared: BTreeMap<Vec<ObjId>, Vec<(Scan, Answers)>>,
    repeat: Budget,
}

impl<'d> Taken<'d> {
    /// The walk of the pages `pages` (out-of-range numbers and unreadable pages are skipped here:
    /// their error comes from the walk of the page).
    pub(crate) fn new(doc: &'d Document, pages: &[usize]) -> Result<Taken<'d>, Error> {
        let limits = limits(doc);
        let mut count: BTreeMap<Vec<ObjId>, usize> = BTreeMap::new();
        for &number in pages {
            let Some(Ok(page)) = doc.page(number) else {
                continue;
            };
            let Ok(parts) = page.contents() else {
                continue;
            };
            let parts = parts_of(&parts.value);
            if !parts.is_empty() {
                *count.entry(parts).or_default() += 1;
            }
        }
        let shared = count
            .into_iter()
            .filter(|(_, pages)| *pages > 1)
            .map(|(parts, _)| (parts, Vec::new()))
            .collect();
        Ok(Taken {
            doc,
            limits,
            steps: Steps::new(),
            cache: BTreeMap::new(),
            shared,
            repeat: Budget::repeats(limits.decoded),
        })
    }

    /// A scanner pass over the content of the page `page` (the page frame); a shared set of parts
    /// comes from the cache of the call with the same answers. Unpacking is charged to the page
    /// budget `budget`.
    pub(crate) fn content(&mut self, page: &Page<'d>, budget: &mut Budget) -> Result<Scan, Error> {
        let doc = self.doc;
        let frame = Frame::page(page, &self.steps);
        let parts = parts_of(&page.contents()?.value);
        if let Some(variants) = self.shared.get(&parts) {
            for (scan, answers) in variants {
                if same_answers(doc, &frame, answers) {
                    self.steps.check()?;
                    return Ok(scan.clone());
                }
            }
        }
        let content = page_content(doc, page, budget)?;
        let (scan, answers) = scan_in(doc, &content, &frame, &self.limits);
        self.steps.check()?;
        if let Some(variants) = self.shared.get_mut(&parts) {
            if !variants.is_empty() {
                self.repeat.charge(content.bytes.len(), None)?;
            }
            variants.push((compact(&scan), answers));
        }
        Ok(scan)
    }

    /// The taken names of the page `page`; `known` is an already finished scanner pass over its
    /// content (the isolation plan scans it): it is not read a second time. Unpacking is charged to
    /// the page budget `budget`.
    pub(crate) fn page(
        &mut self,
        page: &Page<'d>,
        known: Option<&Scan>,
        budget: &mut Budget,
    ) -> Result<BTreeSet<(Category, Name)>, Error> {
        let doc = self.doc;
        let mut taken = BTreeSet::new();
        let resources = page.resources().dict().clone();
        for (category, name) in dict_names(doc, &resources)? {
            taken.insert((category, name));
        }
        match known {
            Some(scan) => {
                taken.extend(scan.names.iter().map(|u| (u.category, u.name.clone())));
            }
            None => {
                let scan = self.content(page, budget)?;
                taken.extend(scan.names.into_iter().map(|u| (u.category, u.name)));
            }
        }
        // A walk of the reachable streams without recursion and without repeats on a page; each has
        // the caller's frame (the lookup of the inline image space name).
        let page_frame = Rc::new(Frame::page(page, &self.steps));
        let mut stack: Vec<(Child, Rc<Frame<'d>>)> = children(doc, Some(page.resources()))?
            .into_iter()
            .chain(appearances(doc, page.dict())?)
            .map(|child| (child, Rc::clone(&page_frame)))
            .collect();
        let mut seen = BTreeSet::new();
        while let Some((child, caller)) = stack.pop() {
            if !seen.insert(child.id) {
                continue;
            }
            let key = (child.id, child.holder);
            let variants = self.cache.get(&key);
            let repeated = variants.is_some_and(|variants| !variants.is_empty());
            let mut hit = None;
            if let Some(variants) = variants {
                // The frame for checking the answers: its own resources are the same as the
                // variant's.
                let own = variants
                    .first()
                    .and_then(|(reached, _)| reached.own.clone());
                let frame = Frame::called(own, child.bound, &caller, &self.limits)?;
                hit = variants
                    .iter()
                    .find(|(_, answers)| same_answers(doc, &frame, answers))
                    .map(|(reached, _)| (reached.clone(), frame));
                self.steps.check()?;
            }
            let (reached, frame) = match hit {
                Some(found) => found,
                None => {
                    let own = own_resources(doc, child.holder)?;
                    let frame = Frame::called(own, child.bound, &caller, &self.limits)?;
                    let repeat = repeated.then_some(&mut self.repeat);
                    let Some((reached, answers)) =
                        reach(doc, child, &frame, &self.limits, budget, repeat)?
                    else {
                        continue;
                    };
                    self.steps.check()?;
                    self.cache
                        .entry(key)
                        .or_default()
                        .push((reached.clone(), answers));
                    (reached, frame)
                }
            };
            taken.extend(reached.borrowed.iter().cloned());
            let frame = Rc::new(frame);
            stack.extend(reached.children.iter().map(|kid| (*kid, Rc::clone(&frame))));
        }
        Ok(taken)
    }
}

/// The numbers of the `/Contents` parts (a direct part is the holder's number).
fn parts_of(parts: &[ifpdf_model::Value]) -> Vec<ObjId> {
    parts
        .iter()
        .map(|part| part.id().unwrap_or_else(|| part.holder()))
        .collect()
}

/// The answers `answers` in the frame `frame` are the same.
fn same_answers(doc: &Document, frame: &Frame<'_>, answers: &Answers) -> bool {
    let lookup = Lookup::Frame(frame);
    answers.iter().all(|(name, components)| {
        inline_components(doc, &lookup, &Object::Name(Name::new(name.clone()))) == *components
    })
}

/// A scanner pass over `content` in the frame `frame` and the lookup answers at the callers.
fn scan_in(
    doc: &Document,
    content: &Content,
    frame: &Frame<'_>,
    limits: &crate::Limits,
) -> (Scan, Answers) {
    let answers = RefCell::new(Answers::new());
    let lookup = Lookup::Frame(frame);
    let space = |object: &Object| {
        let before = frame.borrowed.replace(false);
        let components = inline_components(doc, &lookup, object);
        if frame.borrowed.get()
            && let Object::Name(name) = object
        {
            answers
                .borrow_mut()
                .insert(name.as_bytes().to_vec(), components);
        }
        frame.borrowed.set(before || frame.borrowed.get());
        components
    };
    let scan = scan_content(content, &limits.operands, &space);
    (scan, answers.into_inner())
}

/// The holder's own `/Resources`; no holder or no resources gives `None`.
fn own_resources(doc: &Document, holder: Option<ObjId>) -> Result<Option<Resources<'_>>, Error> {
    Ok(match holder {
        Some(holder) => match doc.value(holder)? {
            Some(value) => Resources::of(doc, &value)?.value,
            None => None,
        },
        None => None,
    })
}

/// The resource names of a `/Resources` dictionary by category.
fn dict_names(doc: &Document, resources: &Dict) -> Result<Vec<(Category, Name)>, Error> {
    let mut names = Vec::new();
    for (category, key) in CATEGORIES {
        let Some(value) = resources.get(key) else {
            continue;
        };
        if let Some(entries) = resolve_dict(doc, value)? {
            names.extend(entries.iter().map(|(name, _)| (category, name.clone())));
        }
    }
    Ok(names)
}

/// The stream `child` in the frame `frame`: the scanner of its data, the names without its own
/// resource, the children by its own resources, the lookup answers at the callers. Not a stream
/// gives `None`. Unpacking is charged to the page budget `budget` and, if the call has already read
/// this stream, also to the repeat budget `repeat`.
fn reach<'d>(
    doc: &'d Document,
    child: Child,
    frame: &Frame<'d>,
    limits: &crate::Limits,
    budget: &mut Budget,
    repeat: Option<&mut Budget>,
) -> Result<Option<(Reached<'d>, Answers)>, Error> {
    let Some(parsed) = doc.get(child.id)? else {
        return Ok(None);
    };
    let Body::Stream(stream) = &parsed.body else {
        return Ok(None);
    };
    let bytes = budget.decode(doc, stream, child.id)?;
    if let Some(repeat) = repeat {
        repeat.charge(bytes.len(), Some(child.id))?;
    }
    let content = Content::single(bytes, StreamRef::Object(child.id));
    // The inline image space: its own resources, then the callers (decision 2026-11-28: the name is
    // taken from the calling streams, as in the interpreter).
    let (scan, answers) = scan_in(doc, &content, frame, limits);
    let own = frame.resources.clone();
    let mut borrowed = BTreeSet::new();
    for used in scan.names {
        let present = match &own {
            Some(own) => own
                .lookup(used.category, used.name.as_bytes())?
                .value
                .is_some(),
            None => false,
        };
        if !present {
            borrowed.insert((used.category, used.name));
        }
    }
    let children = children(doc, own.as_ref())?;
    Ok(Some((
        Reached {
            borrowed,
            children,
            own,
        },
        answers,
    )))
}

/// The streams that the resources reach: the forms `/XObject`, the soft mask groups `/ExtGState …
/// /SMask /G`, the pattern fills `/Pattern`, the Type 3 glyph procedures `/Font`.
fn children(doc: &Document, resources: Option<&Resources<'_>>) -> Result<Vec<Child>, Error> {
    let mut out = Vec::new();
    let Some(resources) = resources else {
        return Ok(out);
    };
    let resources = resources.dict();
    let entries = |key: &[u8]| -> Result<Vec<Object>, Error> {
        Ok(match resources.get(key) {
            Some(value) => resolve_dict(doc, value)?
                .map(|dict| dict.iter().map(|(_, value)| value.clone()).collect())
                .unwrap_or_default(),
            None => Vec::new(),
        })
    };
    for value in entries(b"XObject")? {
        if let Some(id) = value.as_ref_id()
            && stream_subtype(doc, id)?.as_deref() == Some(b"Form")
        {
            out.push(Child {
                id,
                holder: Some(id),
                bound: false,
            });
        }
    }
    for value in entries(b"Pattern")? {
        if let Some(id) = value.as_ref_id()
            && is_stream(doc, id)?
        {
            out.push(Child {
                id,
                holder: Some(id),
                bound: true,
            });
        }
    }
    for value in entries(b"ExtGState")? {
        let Some(state) = resolve_dict(doc, &value)? else {
            continue;
        };
        let Some(mask) = state.get(b"SMask") else {
            continue;
        };
        let Some(mask) = resolve_dict(doc, mask)? else {
            continue;
        };
        if let Some(id) = mask.get(b"G").and_then(Object::as_ref_id) {
            out.push(Child {
                id,
                holder: Some(id),
                bound: true,
            });
        }
    }
    for value in entries(b"Font")? {
        let Some(font) = resolve_dict(doc, &value)? else {
            continue;
        };
        if font.get(b"Subtype").and_then(Object::as_name) != Some(b"Type3") {
            continue;
        }
        // The resources of the glyph procedures are the `/Resources` of the font (§9.6.5); a direct
        // font dictionary has no holder object.
        let font_id = value.as_ref_id();
        let Some(procs) = font.get(b"CharProcs") else {
            continue;
        };
        let Some(procs) = resolve_dict(doc, procs)? else {
            continue;
        };
        for (_, proc) in procs.iter() {
            if let Some(id) = proc.as_ref_id() {
                out.push(Child {
                    id,
                    holder: font_id,
                    bound: true,
                });
            }
        }
    }
    Ok(out)
}

/// The `/AP` appearances of the page annotations (`/N`, `/R`, `/D`, all states).
fn appearances(doc: &Document, page: &Dict) -> Result<Vec<Child>, Error> {
    let mut out = Vec::new();
    let Some(annots) = page.get(b"Annots") else {
        return Ok(out);
    };
    let Some(Object::Array(annots)) = resolve(doc, annots)? else {
        return Ok(out);
    };
    for annot in &annots {
        let Some(annot) = resolve_dict(doc, annot)? else {
            continue;
        };
        let Some(ap) = annot.get(b"AP") else {
            continue;
        };
        let Some(ap) = resolve_dict(doc, ap)? else {
            continue;
        };
        for key in [&b"N"[..], b"R", b"D"] {
            let Some(view) = ap.get(key) else {
                continue;
            };
            let mut ids = Vec::new();
            match view.as_ref_id() {
                Some(id) if is_stream(doc, id)? => ids.push(id),
                _ => {
                    if let Some(states) = resolve_dict(doc, view)? {
                        ids.extend(states.iter().filter_map(|(_, value)| value.as_ref_id()));
                    }
                }
            }
            for id in ids {
                if is_stream(doc, id)? {
                    out.push(Child {
                        id,
                        holder: Some(id),
                        bound: true,
                    });
                }
            }
        }
    }
    Ok(out)
}

fn is_stream(doc: &Document, id: ObjId) -> Result<bool, Error> {
    Ok(matches!(
        doc.get(id)?.as_deref().map(|parsed| &parsed.body),
        Some(Body::Stream(_))
    ))
}

fn stream_subtype(doc: &Document, id: ObjId) -> Result<Option<Vec<u8>>, Error> {
    Ok(match doc.get(id)?.as_deref().map(|parsed| &parsed.body) {
        Some(Body::Stream(stream)) => stream
            .dict
            .get(b"Subtype")
            .and_then(Object::as_name)
            .map(<[u8]>::to_vec),
        _ => None,
    })
}

/// The children of a stream by its own resources: the key is the stream and the holder of the
/// resources.
pub(crate) type StreamMemo = BTreeMap<(ObjId, Option<ObjId>), Vec<Child>>;

/// The first path to a stream in the by-span edit index: the page where it was found first (by
/// ascending numbers), the holder of its resources, whether the frame is bound, and the calling
/// stream (`None` is the page). The chain of callers ends at this page: the caller was found
/// earlier on the same page.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Link {
    pub(crate) page: usize,
    pub(crate) holder: Option<ObjId>,
    pub(crate) bound: bool,
    pub(crate) caller: Option<ObjId>,
}

/// The streams reachable from the page `number` through its resources and the `/AP` of its
/// annotations (forms, patterns, soft mask groups, Type 3 glyph procedures, annotation appearances
/// and their forms), without the `/Contents` parts: the 'stream → pages' index of the by-span edit
/// (R14). Without recursion; `memo` holds the children of a stream by its own resources, shared by
/// all pages; `links` holds the first path to each stream (the name lookup at the callers).
pub(crate) fn page_streams(
    doc: &Document,
    number: usize,
    page: &Page<'_>,
    memo: &mut StreamMemo,
    links: &mut BTreeMap<ObjId, Link>,
) -> Result<BTreeSet<ObjId>, Error> {
    let mut stack: Vec<(Child, Option<ObjId>)> = children(doc, Some(page.resources()))?
        .into_iter()
        .chain(appearances(doc, page.dict())?)
        .map(|child| (child, None))
        .collect();
    let mut seen = BTreeSet::new();
    while let Some((child, caller)) = stack.pop() {
        if !seen.insert(child.id) {
            continue;
        }
        links.entry(child.id).or_insert(Link {
            page: number,
            holder: child.holder,
            bound: child.bound,
            caller,
        });
        let key = (child.id, child.holder);
        let kids = match memo.entry(key) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let own = own_resources(doc, child.holder)?;
                entry.insert(children(doc, own.as_ref())?)
            }
        };
        stack.extend(kids.iter().map(|kid| (*kid, Some(child.id))));
    }
    Ok(seen)
}

/// The frame of the stream `id` by the first path of the index (`links`): the chain of callers up
/// to the page of the path; no path gives `None`. A path deeper than `limits.depth` gives `Limit`.
pub(crate) fn frame_of<'d>(
    doc: &'d Document,
    links: &BTreeMap<ObjId, Link>,
    id: ObjId,
    steps: &Rc<Steps>,
    limits: &crate::Limits,
) -> Result<Option<Frame<'d>>, Error> {
    let Some(first) = links.get(&id) else {
        return Ok(None);
    };
    // The path from a stream to a page; its length is at most the number of paths (protection
    // against a loop).
    let mut path = vec![*first];
    let mut at = first.caller;
    while let Some(caller) = at {
        let Some(link) = links.get(&caller) else {
            break;
        };
        if path.len() > links.len() {
            break;
        }
        path.push(*link);
        at = link.caller;
    }
    let Some(page) = doc.page(first.page).transpose()? else {
        return Ok(None);
    };
    let mut frame = Rc::new(Frame::page(&page, steps));
    let mut path = path.into_iter().rev().peekable();
    while let Some(link) = path.next() {
        let own = own_resources(doc, link.holder)?;
        let next = Frame::called(own, link.bound, &frame, limits)?;
        if path.peek().is_none() {
            return Ok(Some(next));
        }
        frame = Rc::new(next);
    }
    Ok(None)
}
