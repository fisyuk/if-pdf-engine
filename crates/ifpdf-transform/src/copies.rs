//! Copy on write along references.
//!
//! An object the translatable region edits that a soft mask also reaches is copied, and the
//! region's holders point at the copy. A shared holder is copied too, up to the first holder
//! only the region reaches, which is edited in place. Masks keep the originals byte for byte.
//! A shared region root (a page dictionary, a `/Contents` part) or a shared object without a holder in the region gives
//! `transform.context`. New numbers follow the source numbers in order (principle 5).
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_content::Span;
use ifpdf_model::filter::Work;
use ifpdf_model::{
    Body, Bytes, Dict, Document, ErrorKind, Name, ObjId, Object, PageEdit, Put, StreamData,
};

use crate::error::{Error, code};
use crate::pass::{Collected, EntryDict, PROFILE, ResDict, ShadingAt, Unit};

/// Resource category keys whose values may be indirect dictionaries of named resources.
const CATEGORIES: [&[u8]; 7] = [
    b"ExtGState",
    b"ColorSpace",
    b"Pattern",
    b"Shading",
    b"XObject",
    b"Font",
    b"Properties",
];

/// Copies of one `run`: planned in `decide`, written first in the transaction.
#[derive(Default)]
pub(crate) struct Copies {
    /// Source number → copy number.
    pub route: BTreeMap<ObjId, ObjId>,
    /// Holders only the region reaches: references to copied objects rewritten in place.
    pub holders: BTreeSet<ObjId>,
    /// Content edits of copied streams on their decoded data: `(from, to, bytes)`.
    edits: BTreeMap<ObjId, Vec<(usize, usize, Vec<u8>)>>,
    /// New decoded data of copied streams with content edits.
    data: BTreeMap<ObjId, Vec<u8>>,
    /// Copies by kind, for `Report::copies`.
    pub kinds: BTreeMap<String, usize>,
    /// The first number after the copies.
    pub next: u32,
}

/// Where the edits of a shared object come from.
#[derive(Clone)]
pub(crate) struct Seeds {
    /// Edited objects (streams, colour space objects, images, shadings, group holders).
    pub objects: BTreeSet<ObjId>,
    /// Resource dictionaries with edited entries and the category key of the entries.
    pub dicts: BTreeSet<(ResDict, &'static [u8])>,
}

impl Copies {
    pub(crate) fn is_empty(&self) -> bool {
        self.route.is_empty() && self.holders.is_empty()
    }

    /// The number writes of `id` go to.
    pub(crate) fn id(&self, id: ObjId) -> ObjId {
        self.route.get(&id).copied().unwrap_or(id)
    }

    pub(crate) fn dict(&self, dict: ResDict) -> ResDict {
        ResDict {
            holder: self.id(dict.holder),
            indirect: dict.indirect,
        }
    }

    /// A content edit of a copied stream is kept for the copy (`true`); others go to the
    /// caller's `Rewrite` (`false`).
    pub(crate) fn take(&mut self, span: Span, bytes: &[u8]) -> bool {
        let id = span.from.stream.id();
        if !self.route.contains_key(&id) {
            return false;
        }
        let offset = |offset: u64| usize::try_from(offset).unwrap_or(usize::MAX);
        self.edits.entry(id).or_default().push((
            offset(span.from.offset),
            offset(span.to.offset),
            bytes.to_vec(),
        ));
        true
    }

    /// New data of the copied streams with content edits. `left`: what the run has left of
    /// `Limits::memory`. Each stream is decoded up to what is still left, and the running
    /// total of new data past it stops at once with `pdf.limit`.
    ///
    pub(crate) fn splice(&mut self, doc: &Document, left: usize) -> Result<(), Error> {
        let mut bytes = 0usize;
        for (id, edits) in std::mem::take(&mut self.edits) {
            let data = splice(doc, id, edits, left.saturating_sub(bytes))?;
            bytes = bytes.saturating_add(data.len());
            if bytes > left {
                return Err(Error::new(code::LIMIT, "memory limit exceeded"));
            }
            self.data.insert(id, data);
        }
        Ok(())
    }

    /// Copies (numbers checked against the prediction), then the references of the
    /// region-only holders, before every other write of the transaction.
    pub(crate) fn write(&self, edit: &mut PageEdit<'_>) -> Result<(), ifpdf_model::Error> {
        let malformed = |text: &str| {
            ifpdf_model::Error::new(ifpdf_model::ErrorKind::Malformed, text.to_string())
        };
        for (source, copy) in &self.route {
            let Some(parsed) = edit.batch().get(*source)? else {
                return Err(malformed("copied object is missing"));
            };
            let put = match &parsed.body {
                Body::Stream(stream) => {
                    let mut dict = stream.dict.clone();
                    redirect_dict(&mut dict, &self.route);
                    match self.data.get(source) {
                        Some(data) => {
                            dict.remove(b"Filter");
                            dict.remove(b"DecodeParms");
                            dict.remove(b"DL");
                            Put::Stream {
                                dict,
                                data: StreamData::Plain(Bytes::from(data.clone())),
                            }
                        }
                        None => Put::Stream {
                            dict,
                            data: StreamData::Encoded(stream.data.clone()),
                        },
                    }
                }
                Body::Object(object) => {
                    let mut object = object.clone();
                    redirect(&mut object, &self.route);
                    Put::Object(object)
                }
            };
            if edit.batch().add(put)? != *copy {
                return Err(malformed("copy number differs from the predicted one"));
            }
        }
        for holder in &self.holders {
            edit.batch().edit(*holder, |put| {
                match put {
                    Put::Object(object) => redirect(object, &self.route),
                    Put::Stream { dict, .. } => redirect_dict(dict, &self.route),
                }
                Ok(())
            })?;
        }
        Ok(())
    }
}

/// [`plan`] with the objects of the streams that no page shows and that stay as written
/// ([`Collected::originals`]) on the side of the masks. Where that plan refuses, passes a limit or
/// copies an object that the inks step writes, the plan without them: the shared object is edited in
/// place, which [`Collected::gave_up`] tells.
pub(crate) fn plan_named(
    doc: &Document,
    out: &mut Collected,
    seeds: Seeds,
    next: u32,
    work_limit: u64,
) -> Result<Copies, Error> {
    let named = std::mem::take(&mut out.originals);
    if named.streams.is_empty() && named.images.is_empty() && named.shadings.is_empty() {
        return plan(doc, out, seeds, next, work_limit);
    }
    let before = (out.refusals.clone(), out.units.clone(), out.work);
    let masks = (
        out.mask_streams.clone(),
        out.mask_objs.clone(),
        out.mask_dicts.clone(),
        out.mask_spaces.clone(),
        out.mask_images.clone(),
        out.mask_shadings.clone(),
    );
    out.mask_streams.extend(named.streams);
    out.mask_objs.extend(named.objs);
    out.mask_dicts.extend(named.dicts);
    out.mask_spaces.extend(named.spaces);
    out.mask_images.extend(named.images);
    out.mask_shadings.extend(named.shadings);
    let copies = plan(doc, out, seeds.clone(), next, work_limit);
    (
        out.mask_streams,
        out.mask_objs,
        out.mask_dicts,
        out.mask_spaces,
        out.mask_images,
        out.mask_shadings,
    ) = masks;
    if let Ok(copies) = copies
        && out.refusals == before.0
        && !copies.route.keys().any(|id| out.ink_objects.contains(id))
    {
        return Ok(copies);
    }
    (out.refusals, out.units, out.work) = before;
    out.gave_up = true;
    plan(doc, out, seeds, next, work_limit)
}

/// Plan the copies of `seeds` (numbers from `next`); a shared region root or an object
/// without a region holder refuses with `transform.context`. The walk over the region's
/// holders counts against `work_limit` (`pdf.limit` past it).
pub(crate) fn plan(
    doc: &Document,
    out: &mut Collected,
    seeds: Seeds,
    next: u32,
    work_limit: u64,
) -> Result<Copies, Error> {
    let spend = |work: &mut u64, units: u64| {
        *work = work.saturating_add(units);
        if *work > work_limit {
            return Err(Error::new(code::LIMIT, "work limit exceeded"));
        }
        Ok(())
    };
    let mut copies = Copies {
        next,
        ..Copies::default()
    };
    // Objects reached by masks.
    let mut masked: BTreeSet<ObjId> = BTreeSet::new();
    masked.extend(out.mask_streams.iter().copied());
    masked.extend(out.mask_objs.iter().copied());
    masked.extend(out.mask_spaces.iter().copied());
    masked.extend(out.mask_images.iter().copied());
    let mut masked_dicts: BTreeSet<ResDict> = out.mask_dicts.clone();
    for at in &out.mask_shadings {
        match at {
            ShadingAt::Object(id) | ShadingAt::Pattern(id) => {
                masked.insert(*id);
            }
            ShadingAt::Entry {
                dict: EntryDict::Res(dict),
                ..
            } => {
                masked_dicts.insert(*dict);
            }
            ShadingAt::Entry {
                dict: EntryDict::Sub(id),
                ..
            } => {
                masked.insert(*id);
            }
        }
    }
    for dict in &masked_dicts {
        masked.insert(dict.holder);
        if let Some(res) = resource_dict(doc, *dict) {
            masked.extend(subdicts(&res));
        }
    }
    let mut start: BTreeSet<ObjId> = seeds
        .objects
        .into_iter()
        .filter(|id| masked.contains(id))
        .collect();
    for (dict, category) in seeds.dicts {
        if masked_dicts.contains(&dict) {
            start.insert(dict.holder);
        }
        if let Some(Object::Ref(id)) = resource_dict(doc, dict)
            .as_ref()
            .and_then(|d| d.get(category))
            && masked.contains(id)
        {
            start.insert(*id);
        }
    }
    if start.is_empty() {
        return Ok(copies);
    }
    // Region roots: page dictionaries and their `/Contents` parts → the pages they keep. A kept
    // page and its parts leave the region; under the key a page-tree node is a root too, never
    // copied: what is shared through it keeps every page under it.
    let mut roots: BTreeMap<ObjId, BTreeSet<usize>> = BTreeMap::new();
    let mut pages: BTreeSet<ObjId> = BTreeSet::new();
    let mut nodes: BTreeSet<ObjId> = BTreeSet::new();
    for number in 1..=doc.page_count() {
        let Some(Ok(page)) = doc.page(number) else {
            continue;
        };
        let contents: Vec<ObjId> = page
            .contents()
            .map(|read| read.value.iter().filter_map(|part| part.id()).collect())
            .unwrap_or_default();
        if out.unconverted.page(number, &contents) {
            continue;
        }
        pages.extend(page.id());
        let mut held_by = page.id().into_iter().chain(contents).collect::<Vec<_>>();
        if out.unconverted.on {
            let parents = parents(doc, page.id());
            nodes.extend(parents.iter().copied());
            held_by.extend(parents);
        }
        for id in held_by {
            roots.entry(id).or_default().insert(number);
        }
    }
    // Holders the region reaches, with the category sub-dictionaries of their resources.
    let mut region: BTreeSet<ObjId> = pages.clone();
    region.extend(out.region_streams.iter().copied());
    region.extend(out.region_objs.iter().copied());
    region.extend(nodes.iter().copied());
    let mut holds: BTreeMap<ObjId, BTreeSet<ObjId>> = BTreeMap::new();
    let mut queue: Vec<ObjId> = region.into_iter().collect();
    while let Some(id) = queue.pop() {
        if holds.contains_key(&id) {
            continue;
        }
        // One unit per holder and per value visited in it.
        let mut visited = 1u64;
        let Some(dict) = holder_dict(doc, id) else {
            let mut refs = BTreeSet::new();
            if let Ok(Some(parsed)) = doc.get(id)
                && let Body::Object(object) = &parsed.body
            {
                visited = visited.saturating_add(collect_refs(object, &mut refs));
            }
            spend(&mut out.work, visited)?;
            holds.insert(id, refs);
            continue;
        };
        let mut refs = BTreeSet::new();
        for (_, value) in region_entries(&dict) {
            visited = visited.saturating_add(collect_refs(value, &mut refs));
        }
        spend(&mut out.work, visited)?;
        let own = dict.get(b"Resources").and_then(Object::as_dict);
        for res in [Some(&dict), own].into_iter().flatten() {
            queue.extend(subdicts(res).filter(|sub| !holds.contains_key(sub)));
        }
        holds.insert(id, refs);
    }
    // Referenced object → its holders in the region, in number order: built once, so an
    // object's holders are not searched in every holder again.
    let mut held: BTreeMap<ObjId, Vec<ObjId>> = BTreeMap::new();
    for (holder, refs) in &holds {
        for id in refs {
            if id != holder {
                held.entry(*id).or_default().push(*holder);
            }
        }
    }
    let mut set: BTreeSet<ObjId> = BTreeSet::new();
    let mut refused: BTreeMap<ObjId, (&'static str, Vec<Unit>)> = BTreeMap::new();
    let mut work: Vec<ObjId> = start.into_iter().rev().collect();
    while let Some(id) = work.pop() {
        if !set.insert(id) {
            continue;
        }
        if let Some(kept) = roots.get(&id) {
            // T14: a region root keeps its pages.
            let units = kept.iter().map(|number| Unit::Page(*number)).collect();
            refused.insert(id, ("shared region root", units));
            continue;
        }
        let holders: &[ObjId] = held.get(&id).map_or(&[], Vec::as_slice);
        spend(&mut out.work, (holders.len() as u64).saturating_add(1))?;
        if holders.is_empty() {
            refused.insert(
                id,
                (
                    "shared object without a holder in the region",
                    vec![Unit::Object(id)],
                ),
            );
            continue;
        }
        for &holder in holders {
            if masked.contains(&holder) || set.contains(&holder) || nodes.contains(&holder) {
                work.push(holder);
            } else {
                copies.holders.insert(holder);
            }
        }
    }
    if !refused.is_empty() {
        for (id, (kind, units)) in refused {
            let place = format!("obj {} {}", id.num, id.r#gen);
            out.refuse_all(code::CONTEXT, kind, [place], units);
        }
        return Ok(Copies {
            next,
            ..Copies::default()
        });
    }
    copies.next = next.saturating_add(u32::try_from(set.len()).unwrap_or(u32::MAX));
    copies.holders.retain(|holder| !set.contains(holder));
    for (number, id) in (next..).zip(&set) {
        copies.route.insert(*id, ObjId::new(number, 0));
        *copies.kinds.entry(kind(doc, *id)).or_default() += 1;
    }
    Ok(copies)
}

/// The dictionary of a resource dictionary record: the object itself or the holder's direct
/// `/Resources`.
fn resource_dict(doc: &Document, dict: ResDict) -> Option<Dict> {
    let holder = holder_dict(doc, dict.holder)?;
    if dict.indirect {
        Some(holder)
    } else {
        holder.get(b"Resources").and_then(Object::as_dict).cloned()
    }
}

/// The dictionary of an object: a dictionary or a stream dictionary.
fn holder_dict(doc: &Document, id: ObjId) -> Option<Dict> {
    let parsed = doc.get(id).ok()??;
    match &parsed.body {
        Body::Object(Object::Dict(dict)) => Some(dict.clone()),
        Body::Stream(stream) => Some(stream.dict.clone()),
        Body::Object(_) => None,
    }
}

/// The page-tree nodes above a page, by `/Parent` (ISO 32000-2 7.7.3.3, Table 31), nearest
/// first; a loop or a depth past 64 ends the walk.
fn parents(doc: &Document, page: Option<ObjId>) -> Vec<ObjId> {
    let mut found: Vec<ObjId> = Vec::new();
    let mut at = page;
    while let Some(id) = at {
        at = holder_dict(doc, id)
            .and_then(|dict| dict.get(b"Parent").and_then(Object::as_ref_id))
            .filter(|parent| !found.contains(parent) && Some(*parent) != page && found.len() < 64);
        found.extend(at);
    }
    found
}

/// Indirect category sub-dictionaries of a resource dictionary.
fn subdicts(res: &Dict) -> impl Iterator<Item = ObjId> + '_ {
    CATEGORIES
        .iter()
        .filter_map(|key| res.get(key).and_then(Object::as_ref_id))
}

/// References inside `object` into `out`; the number of values visited.
fn collect_refs(object: &Object, out: &mut BTreeSet<ObjId>) -> u64 {
    match object {
        Object::Ref(id) => {
            out.insert(*id);
            1
        }
        Object::Array(items) => items.iter().fold(1u64, |visited, item| {
            visited.saturating_add(collect_refs(item, out))
        }),
        Object::Dict(dict) => region_entries(dict).fold(1u64, |visited, (_, value)| {
            visited.saturating_add(collect_refs(value, out))
        }),
        _ => 1,
    }
}

/// Entries of a dictionary on the region's side: the `/G` group of a soft-mask dictionary
/// (ISO 32000-2 §11.6.5.2, `/S` `/Luminosity` or `/Alpha`) is the mask's entry and keeps
/// its reference.
fn region_entries(dict: &Dict) -> impl Iterator<Item = (&Name, &Object)> {
    let mask = dict
        .get(b"S")
        .and_then(Object::as_name)
        .is_some_and(|s| s == b"Luminosity" || s == b"Alpha");
    dict.iter()
        .filter(move |(key, _)| !(mask && key.as_bytes() == b"G"))
}

/// References to copied objects inside `object` point at the copies.
pub(crate) fn redirect(object: &mut Object, route: &BTreeMap<ObjId, ObjId>) {
    match object {
        Object::Ref(id) => {
            if let Some(copy) = route.get(id) {
                *id = *copy;
            }
        }
        Object::Array(items) => items.iter_mut().for_each(|item| redirect(item, route)),
        Object::Dict(dict) => redirect_dict(dict, route),
        _ => {}
    }
}

pub(crate) fn redirect_dict(dict: &mut Dict, route: &BTreeMap<ObjId, ObjId>) {
    let changed: Vec<(Name, Object)> = region_entries(dict)
        .filter_map(|(key, value)| {
            let mut refs = BTreeSet::new();
            collect_refs(value, &mut refs);
            refs.iter().any(|id| route.contains_key(id)).then(|| {
                let mut value = value.clone();
                redirect(&mut value, route);
                (key.clone(), value)
            })
        })
        .collect();
    for (key, value) in changed {
        dict.insert(key, value);
    }
}

/// Kind of a copied object for the report.
fn kind(doc: &Document, id: ObjId) -> String {
    let Ok(Some(parsed)) = doc.get(id) else {
        return "object".to_string();
    };
    let name = |dict: &Dict, key: &[u8]| {
        dict.get(key)
            .and_then(Object::as_name)
            .map(|name| name.to_vec())
    };
    match &parsed.body {
        Body::Stream(stream) => match name(&stream.dict, b"Subtype").as_deref() {
            Some(b"Form") => "form",
            Some(b"Image") => "image",
            _ if stream.dict.contains_key(b"ShadingType") => "shading",
            _ if stream.dict.contains_key(b"PatternType") => "pattern",
            _ => "stream",
        },
        Body::Object(Object::Array(_)) => "color space",
        Body::Object(Object::Dict(dict)) if dict.contains_key(b"ShadingType") => "shading",
        Body::Object(Object::Dict(dict)) if dict.contains_key(b"PatternType") => "pattern",
        Body::Object(Object::Dict(dict)) if dict.contains_key(b"Type") => "dictionary",
        Body::Object(_) => "resources",
    }
    .to_string()
}

/// PDF regular character (ISO 32000-2 §7.2.3): neither white space nor a delimiter.
fn regular(byte: u8) -> bool {
    !matches!(
        byte,
        b' ' | b'\t'
            | b'\r'
            | b'\n'
            | b'\x0c'
            | 0
            | b'('
            | b')'
            | b'<'
            | b'>'
            | b'['
            | b']'
            | b'{'
            | b'}'
            | b'/'
            | b'%'
    )
}

/// Decoded data of `id` with `edits` (replacements and insertions in source order); a
/// space keeps a regular character of an edit apart from a regular neighbour. The data is
/// decoded up to `left` bytes of the memory limit: more is `pdf.limit`.
fn splice(
    doc: &Document,
    id: ObjId,
    mut edits: Vec<(usize, usize, Vec<u8>)>,
    left: usize,
) -> Result<Vec<u8>, Error> {
    let fail = || {
        Error::new(
            code::NOT_READY,
            format!(
                "copy of shared stream obj {} {}: data unreadable",
                id.num, id.r#gen
            ),
        )
    };
    let parsed = doc.get(id).ok().flatten().ok_or_else(fail)?;
    let Body::Stream(stream) = &parsed.body else {
        return Err(fail());
    };
    let cap = left.min(PROFILE);
    let mut source = Vec::new();
    let mut work = Work::new(cap);
    if let Err(error) = doc.decode(stream, cap, &mut work, |chunk| {
        source.extend_from_slice(chunk);
    }) {
        return Err(if error.kind == ErrorKind::Limit && left < PROFILE {
            Error::new(code::LIMIT, "memory limit exceeded")
        } else {
            fail()
        });
    }
    edits.sort_by_key(|(from, to, _)| (*from, *to));
    let mut out = Vec::with_capacity(source.len());
    let mut at = 0usize;
    for (from, to, bytes) in edits {
        if from < at || from > to || to > source.len() {
            return Err(fail());
        }
        out.extend_from_slice(source.get(at..from).unwrap_or_default());
        if out.last().is_some_and(|b| regular(*b)) && bytes.first().is_some_and(|b| regular(*b)) {
            out.push(b' ');
        }
        out.extend_from_slice(&bytes);
        if bytes.last().is_some_and(|b| regular(*b)) && source.get(to).is_some_and(|b| regular(*b))
        {
            out.push(b' ');
        }
        at = to;
    }
    out.extend_from_slice(source.get(at..).unwrap_or_default());
    Ok(out)
}
