//! Decision about pages and annotations and neutralization of residual keys (T2, T10, T12,
//! T15).
//!
//! Preparation ([`prepare`]) — on `&Document`: detection on all pages; the raster of the pages to
//! flatten (by Q or `force`); decisions about annotations; a traversal of the objects reachable
//! from the pages not to flatten, from the kept annotations and from `/AcroForm /DR`; warnings.
//! Writing ([`Plan::commit`]) — in the caller's transaction (`edit_pages`; P3, R2): key edits in
//! place, removal of annotations, then the raster of the flattened pages; on refusal the document
//! stays as before.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_content::edit::annots::{self as content_annots, Unlink};
use ifpdf_content::edit::{buffer_names, category_key};
use ifpdf_model::{
    Annotation, Body, Category, Dict, Document, ErrorKind, Name, ObjId, Object, Page, PageEdit,
    Put, Resources,
};

use crate::detect::{Detection, Detector, Reason, charge_annotations};
use crate::error::{
    ANNOTATION, ANNOTATION_DROPPED, ANNOTATION_VIEW, Error, FORM, INPUT, LAYERS, LIMIT,
    NEED_APPEARANCES, NOT_READY, STRUCTURE, Warning,
};
use crate::raster::{self, Raster};
use crate::read::{Held, held, readable};
use crate::walk::{self, Change, Role, Step, Target, Walker, locate, navigate};
use crate::{AnnotRef, Annotations, Flatten, Limits, PageReport, Report};

/// What to write.
#[derive(Default)]
pub(crate) struct Plan {
    /// Key edits by holders.
    changes: BTreeMap<ObjId, Vec<Change>>,
    /// Removed from `/Annots` by number in the array (and popups at markup): page (from 0) →
    /// numbers. The write is one rewrite of `/Annots` per page.
    dropped: BTreeMap<u32, BTreeSet<usize>>,
    /// Rasters of the flattened pages in page order and the names of page resources that the
    /// appearances of kept annotations take, with the place of those resources: the object that
    /// holds the dictionary and the path in it.
    rasters: Vec<(Raster, BTreeSet<Vec<u8>>, ResourcesAt)>,
    /// Links of the annotations painted into the raster at `Render` (P4, D7): fields of widgets,
    /// `/Popup` of parents of popups.
    unlink: Option<Unlink>,
    report: Report,
    /// [`keys_only`]: the annotations [`prepare`] would remove, kept with their keys; `None`: they
    /// are removed.
    spared: Option<Vec<AnnotRef>>,
}

/// Where the resources of a page lie; `None`: the page has none.
type ResourcesAt = Option<(ObjId, Vec<Step>)>;

/// Key edits alone, for a document without a page to flatten: as [`prepare`], but an annotation it
/// removes stays and keeps its keys. The document does not change. `detections`: one for each page.
///
pub(crate) fn keys_only(
    doc: &Document,
    detections: &[Detection],
    limits: &Limits,
) -> Result<Plan, Error> {
    if detections.len() != doc.page_count() {
        return Err(Error::new(
            INPUT,
            format!(
                "{} detections for {} pages",
                detections.len(),
                doc.page_count()
            ),
        ));
    }
    let mut plan = Plan {
        spared: Some(Vec::new()),
        ..Plan::default()
    };
    walk_document(doc, detections, &BTreeSet::new(), false, limits, &mut plan)?;
    Ok(plan)
}

/// Preparation: detection, decisions, edits. The document does not change.
pub(crate) fn prepare(doc: &Document, flatten: &Flatten, limits: &Limits) -> Result<Plan, Error> {
    let count =
        u32::try_from(doc.page_count()).map_err(|_| Error::new(INPUT, "pages exceed u32"))?;
    let render = flatten.annotations == Annotations::Render;
    charge_annotations(doc, 0..count, limits)?;
    let mut detector = Detector::new(doc, limits, render)?;
    let mut detections = Vec::with_capacity(doc.page_count());
    let mut flat = Vec::new();
    for number in 0..count {
        let detection = detector.page(number)?;
        let forced = flatten.force.contains(&number);
        if forced || detection.transparent() {
            flat.push((number, forced));
        }
        detections.push(detection);
    }
    // Step 7: a drawn transparent annotation of a page to flatten with `Keep` — it cannot be
    // stamped in without a raster (T10).
    let drawn: Vec<(u32, String)> = flat
        .iter()
        .filter_map(|(number, _)| {
            let detection = detections.get(*number as usize)?;
            let index = detection
                .annotations
                .iter()
                .find(|annotation| annotation.drawn_transparent)
                .map(|annotation| annotation.at.index)?;
            Some((
                *number,
                format!("annotation {index}: the drawn appearance is transparent"),
            ))
        })
        .collect();
    if !drawn.is_empty() && flatten.annotations == Annotations::Keep {
        let mut error = Error::new(
            ANNOTATION,
            "Annotations::Keep: drawn transparent annotation on a flattenable page",
        );
        error.pages = drawn;
        return Err(error);
    }
    // P4, D7: at `Render` a painted widget leaves with its field and a painted popup leaves the
    // `/Popup` of its staying parent; decided and refused before rendering (T12).
    let (unlink, widgets, viewed) = if render {
        unlink_rendered(doc, &flat, &detections)?
    } else {
        (None, 0, 0)
    };

    let mut plan = Plan::default();
    if let Some(unlink) = unlink {
        let unlinked = unlink.report().clone();
        if !unlinked.fields.is_empty() {
            let removed = if unlinked.acroform_removed {
                "/AcroForm removed: no field stays"
            } else {
                "/AcroForm kept"
            };
            plan.report.warnings.push(Warning {
                code: FORM,
                text: format!(
                    "{} nodes taken out of the form field tree (fields and widget kids): their \
                     widgets ({widgets}) are painted into the raster; {removed}",
                    unlinked.fields.len()
                ),
                page: None,
                object: None,
            });
        }
        plan.report.fields = unlinked.fields;
        plan.report.acroform_removed = unlinked.acroform_removed;
        plan.report
            .warnings
            .extend(unlinked.warnings.into_iter().map(|warning| Warning {
                code: warning.code,
                text: warning.text,
                page: None,
                object: warning.object,
            }));
        plan.unlink = Some(unlink);
    }
    if viewed > 0 && need_appearances(doc)? {
        plan.report.warnings.push(Warning {
            code: NEED_APPEARANCES,
            text: format!(
                "/NeedAppearances true: {viewed} widgets painted into the raster as their \
                 appearance streams are, not built from /V (ISO 32000-2 table 224: the key is \
                 deprecated in PDF 2.0)"
            ),
            page: None,
            object: None,
        });
    }
    // The raster of the pages to flatten: everything before the write (T12).
    let mut spent = 0u64;
    let mut search = Search::new(limits);
    let mut flattened = BTreeSet::new();
    for (number, forced) in &flat {
        let page = page_of(doc, *number)?;
        let detection = detections
            .get(*number as usize)
            .ok_or_else(|| Error::new(INPUT, "page outside the document"))?;
        let raster = raster::render(doc, &page, *number, flatten, limits, spent)?;
        let bytes = raster.data.len() as u64;
        spent = spent.saturating_add(bytes);
        let names = carried(doc, &page, detection, render, &mut search)
            .map_err(|error| error.on_page(*number))?;
        plan.report.pages.push(PageReport {
            page: *number,
            reasons: detection.content.clone(),
            forced: *forced,
            width: raster.width,
            height: raster.height,
            ppi: flatten.ppi,
            spots: raster.spots(),
            bytes,
            unavailable: raster.unavailable.clone(),
            rendered_annotations: Vec::new(),
            rendered_popups: Vec::new(),
        });
        flattened.insert(*number);
        let resources = page.resources();
        let path = resources.path().iter().map(|step| match step {
            ifpdf_model::Step::Key(key) => Step::Key(key.name().as_bytes().to_vec()),
            ifpdf_model::Step::Index(index) => Step::Index(*index),
        });
        let at = resources.holder().map(|holder| (holder, path.collect()));
        plan.rasters.push((raster, names, at));
    }

    walk_document(doc, &detections, &flattened, render, limits, &mut plan)?;
    Ok(plan)
}

/// The key edits, the removals and the warnings of a document whose pages `flattened` have their
/// rasters in `plan`.
fn walk_document(
    doc: &Document,
    detections: &[Detection],
    flattened: &BTreeSet<u32>,
    render: bool,
    limits: &Limits,
    plan: &mut Plan,
) -> Result<(), Error> {
    let mut walker = Walker::new(doc, limits.walk, false);
    // Remainder of the limit of the search for direct dictionary places per document.
    let mut left = limits.walk;
    let mut claims = Claims::new();
    // Indirect `/Annots` arrays: page number → array.
    let mut arrays: BTreeMap<u32, (ObjId, Option<ObjId>)> = BTreeMap::new();
    acroform_root(doc, &mut walker)?;
    walker.run()?;
    let naming: BTreeSet<u32> = plan
        .rasters
        .iter()
        .filter(|(_, names, _)| !names.is_empty())
        .map(|(raster, ..)| raster.page)
        .collect();
    // Page roots — and the traversal at once: a refusal by limit or place carries the page
    // number; what was passed earlier is not traversed again (`seen`).
    for (number, detection) in (0u32..).zip(detections) {
        // The resources of a flattened page are no longer taken by the raster; they are traversed
        // only if the appearances of kept annotations take names from them (they are carried into a
        // new dictionary).
        let walk_resources = !flattened.contains(&number) || naming.contains(&number);
        page_roots(
            doc,
            (number, walk_resources, flattened.contains(&number), render),
            detection,
            &mut walker,
            plan,
            &mut arrays,
            (&mut left, &mut claims),
        )
        .and_then(|()| walker.run())
        .map_err(|error| error.on_page(number))?;
    }
    plan.changes = std::mem::take(&mut walker.changes);
    move_to_pages(plan, &arrays);
    let neutralized: BTreeSet<(ObjId, Name)> = plan
        .changes
        .iter()
        .flat_map(|(holder, list)| {
            list.iter()
                .map(move |change| (*holder, Name::new(change.key)))
        })
        .collect();
    plan.report.neutralized = neutralized.into_iter().collect();
    Ok(())
}

/// Traversal roots of page `number` (resources, kept annotations), removal of annotations and
/// warnings.
fn page_roots(
    doc: &Document,
    (number, walk_resources, flat, render): (u32, bool, bool, bool),
    detection: &Detection,
    walker: &mut Walker<'_>,
    plan: &mut Plan,
    arrays: &mut BTreeMap<u32, (ObjId, Option<ObjId>)>,
    (left, claims): (&mut usize, &mut Claims),
) -> Result<(), Error> {
    let page = page_of(doc, number)?;
    let key = page.id().map_or(PageKey::Number(number), PageKey::Object);
    let mut places = Places {
        left,
        claims,
        page: number,
    };
    if walk_resources {
        resources_root(doc, &page, key, walker, &mut places)?;
    }
    if let Some(Object::Ref(array)) = page.dict().get(b"Annots") {
        arrays.insert(number, (*array, page.id()));
    }
    let annots = page.annotations()?.value;
    let removed = removal(&annots, detection, flat && render);
    // R7: an annotation removed at `Render` is a structure element.
    let mut structure = false;
    for (index, annotation) in annots.iter().enumerate() {
        let at = AnnotRef {
            page: number,
            index,
            id: annotation.id,
        };
        if let Some(spared) = &mut plan.spared {
            if matches!(removed.get(&index), Some(Cause::Transparent)) {
                spared.push(at);
                continue;
            }
        } else if let Some(cause) = removed.get(&index) {
            plan.dropped.entry(number).or_default().insert(index);
            if let Some(list) = rendered_list(&mut plan.report, number, *cause) {
                list.push(at);
                structure |= annotation.dict().get(b"StructParent").is_some();
                continue;
            }
            let subtype = String::from_utf8_lossy(annotation.subtype.as_bytes());
            let text = match cause {
                Cause::PopupOf(parent) => format!(
                    "popup annotation {index} /{subtype} removed from /Annots together with its markup {parent}"
                ),
                _ => format!(
                    "annotation {index} /{subtype} is not drawn when printing, appearance is transparent: removed from /Annots"
                ),
            };
            plan.report.dropped_annotations.push(at);
            plan.report.warnings.push(Warning {
                code: ANNOTATION_DROPPED,
                text,
                page: Some(number),
                object: annotation.id,
            });
            continue;
        }
        annotation_root(doc, annotation, (key, index), walker, &mut places)?;
        if let Some(found) = detection.annotations.get(index) {
            plan.report
                .warnings
                .extend(annotation_warnings(doc, annotation, found)?);
        }
    }
    // Neutralized hidden content. On a flattened page the hidden content went into the raster
    // (layers are covered by `flat_warnings`, R6); the appearances of kept drawn annotations remain
    // — with `Keep`; with `Render` the drawn ones are removed.
    let hidden: &[Reason] = match (flat, render) {
        (false, _) => &detection.hidden,
        (true, false) => &detection.hidden_views,
        (true, true) => &[],
    };
    if !hidden.is_empty() {
        plan.report.warnings.push(Warning {
            code: LAYERS,
            text: format!(
                "transparency in hidden content ({}) neutralised: the appearance changes when the layer is switched on",
                labels(hidden)
            ),
            page: Some(number),
            object: None,
        });
    }
    if flat {
        flat_warnings(
            &page,
            detection,
            (number, render, structure),
            &mut plan.report,
        );
    }
    Ok(())
}

/// Warnings of a flattened page about layers (R6) and structure (R7, T15). The parts about
/// annotations — only with `Render`: with `Keep` the appearances are not in the raster.
fn flat_warnings(
    page: &Page<'_>,
    detection: &Detection,
    (number, render, removed): (u32, bool, bool),
    report: &mut Report,
) {
    if detection.layers.rastered(render) {
        report.warnings.push(Warning {
            code: LAYERS,
            text: "flattened page touches optional content: hidden content did not reach the raster, visible content lost its layer; /OCProperties not touched"
                .to_string(),
            page: Some(number),
            object: None,
        });
    }
    if page.dict().get(b"StructParents").is_some()
        || detection.structure.rastered(render)
        || removed
    {
        report.warnings.push(Warning {
            code: STRUCTURE,
            text: "flattened page carries structure: marked content went into the raster, the structure tree and /StructParents not touched"
                .to_string(),
            page: Some(number),
            object: None,
        });
    }
}

/// The report list of a flattened page for an annotation removed at `Render` (R8); those removed by
/// the neutralization — `None` (they are in `Report::dropped_annotations`).
fn rendered_list(report: &mut Report, number: u32, cause: Cause) -> Option<&mut Vec<AnnotRef>> {
    let page = report.pages.iter_mut().find(|page| page.page == number)?;
    match cause {
        Cause::Rendered => Some(&mut page.rendered_annotations),
        Cause::RenderedPopup(_) => Some(&mut page.rendered_popups),
        Cause::Transparent | Cause::PopupOf(_) => None,
    }
}

/// D7: annotations painted into the raster of flattened pages at `Render` (causes
/// `Rendered`, `RenderedPopup`) leave the document with their links
/// ([`content_annots::unlink`]); and the number of widgets painted, and of those among them painted
/// from an appearance stream. An `unlink` refusal is
/// `flatten.not_ready` on the page of the first pair with the refused object.
fn unlink_rendered(
    doc: &Document,
    flat: &[(u32, bool)],
    detections: &[Detection],
) -> Result<(Option<Unlink>, usize, usize), Error> {
    let mut gone = Vec::new();
    let mut widgets = 0usize;
    let mut viewed = 0usize;
    for (number, _) in flat {
        let page = page_of(doc, *number)?;
        let annots = page
            .annotations()
            .map_err(|error| Error::from(error).on_page(*number))?
            .value;
        let Some(detection) = detections.get(*number as usize) else {
            continue;
        };
        for (index, cause) in removal(&annots, detection, true) {
            let Some(annotation) = annots.get(index) else {
                continue;
            };
            match cause {
                Cause::Rendered if annotation.subtype.as_bytes() == b"Widget" => {
                    widgets += 1;
                    viewed += usize::from(annotation.appearance.is_some());
                }
                Cause::Rendered | Cause::RenderedPopup(_) => {}
                Cause::Transparent | Cause::PopupOf(_) => continue,
            }
            // Direct dictionaries need nothing: fields and `/Popup` refer by reference.
            if let Some(id) = annotation.id {
                gone.push((*number as usize + 1, id));
            }
        }
    }
    let unlink = content_annots::unlink(doc, &gone).map_err(|failure| {
        let mut error = Error::new(NOT_READY, failure.message.clone());
        error.object = failure.object;
        if let Some((page, _)) = failure
            .object
            .and_then(|object| gone.iter().find(|(_, id)| *id == object))
        {
            error.pages.push(((*page - 1) as u32, failure.message));
        }
        error
    })?;
    Ok(((!unlink.is_empty()).then_some(unlink), widgets, viewed))
}

/// `/AcroForm /NeedAppearances` is true (a reference resolved one level).
fn need_appearances(doc: &Document) -> Result<bool, Error> {
    let resolve = |object: Option<&Object>| -> Result<Option<Object>, Error> {
        Ok(match object {
            Some(Object::Ref(id)) => match doc.get(*id)? {
                Some(parsed) => match &parsed.body {
                    Body::Object(object) => Some(object.clone()),
                    Body::Stream(_) => None,
                },
                None => None,
            },
            other => other.cloned(),
        })
    };
    let Some(Object::Dict(form)) = resolve(doc.catalog().get(b"AcroForm"))? else {
        return Ok(false);
    };
    Ok(matches!(
        resolve(form.get(b"NeedAppearances"))?,
        Some(Object::Bool(true))
    ))
}

impl Plan {
    /// Nothing to write: no key edits, removals or rasters (P3, R2).
    pub(crate) fn is_empty(&self) -> bool {
        self.changes.is_empty()
            && self.dropped.is_empty()
            && self.rasters.is_empty()
            && self.unlink.is_none()
    }

    /// The pages to flatten (from 0) in order: their content is replaced by a raster.
    pub(crate) fn pages(&self) -> Vec<usize> {
        self.rasters
            .iter()
            .map(|(raster, ..)| raster.page as usize)
            .collect()
    }

    /// The annotations [`keys_only`] left with their keys.
    pub(crate) fn spared(&self) -> &[AnnotRef] {
        self.spared.as_deref().unwrap_or_default()
    }

    /// The warnings so far: all of them without rasters.
    pub(crate) fn warnings(&self) -> &[Warning] {
        &self.report.warnings
    }

    /// Result without writing.
    pub(crate) fn into_report(self) -> Report {
        self.report
    }

    /// Writes into the transaction `edit`: key changes, then removal of annotations by number in
    /// `/Annots` (one rewrite of the array per page), then the links of the removed annotations
    /// (P4, D7: fields, `/Popup`), then the raster of the flattened pages (T12). `/LastModified` is
    /// not set: the caller sets it (P3, R2).
    pub(crate) fn commit(self, edit: &mut PageEdit<'_>) -> Result<Report, ifpdf_model::Error> {
        let Plan {
            changes,
            dropped,
            rasters,
            unlink,
            mut report,
            spared: _,
        } = self;
        // Pages with removal: their edits go together with the rewrite of `/Annots`.
        let mut pages = BTreeMap::new();
        for (page, indices) in &dropped {
            let number = *page as usize + 1;
            pages.insert(edit.page_id(number)?, (number, indices));
        }
        for (holder, list) in &changes {
            if pages.contains_key(holder) {
                continue;
            }
            edit.batch().edit(*holder, |put| {
                for change in list {
                    if !walk::apply(put, change) {
                        return Err(misplaced(*holder));
                    }
                }
                Ok(())
            })?;
        }
        for (id, (number, indices)) in &pages {
            let list = changes.get(id).map_or(&[][..], Vec::as_slice);
            drop_annots(edit, *number, indices, list)?;
        }
        // No new objects before the rasters: their numbering stays (P3).
        if let Some(unlink) = unlink {
            unlink.commit(edit)?;
        }
        // The raster of flattened pages in page order: the alternate's function, the image, the
        // content, the page dictionary.
        let mut images = Vec::with_capacity(rasters.len());
        for (mut raster, names, at) in rasters {
            images.push(put_raster(edit, &mut raster, &names, &at)?);
        }
        report.images = images;
        Ok(report)
    }
}

/// Write a page raster: new objects, new content `q … cm /ImN Do Q` (T18), a new direct
/// `/Resources` (the image and the carried-over appearance names of annotations), without `/Group`
/// (T9); `/Rotate`, boxes, `/Annots` — as they were. The resources of the page are read at `at`,
/// where many pages can share them: only the entries it keeps are copied.
fn put_raster(
    edit: &mut PageEdit<'_>,
    raster: &mut Raster,
    names: &BTreeSet<Vec<u8>>,
    at: &ResourcesAt,
) -> Result<ObjId, ifpdf_model::Error> {
    let number = raster.page as usize + 1;
    let function = match raster.function() {
        Some(function) => Some(edit.batch().add(function)?),
        None => None,
    };
    let space = raster.space(function);
    let mut resources = Dict::default();
    if !names.is_empty()
        && let Some((holder, path)) = at
    {
        let source = edit.batch().get(*holder)?;
        let Some(source) = source
            .as_deref()
            .and_then(|parsed| navigate(parsed, path))
            .and_then(|place| place.dict())
        else {
            return Err(misplaced(*holder));
        };
        for (category, value) in source.iter() {
            let found = category_dict(edit, value)?;
            let Some(entries) = found.as_ref().and_then(Held::dict) else {
                continue;
            };
            let kept: Vec<(Name, Object)> = entries
                .iter()
                .filter(|(name, _)| names.contains(name.as_bytes()))
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect();
            if !kept.is_empty() {
                resources.insert(category.clone(), Object::Dict(Dict::from_pairs(kept)?));
            }
        }
    }
    let mut xobjects = match resources.remove(b"XObject") {
        Some(Object::Dict(dict)) => dict,
        _ => Dict::default(),
    };
    let name = (0u32..)
        .map(|i| Name::new(format!("Im{i}")))
        .find(|name| xobjects.get(name.as_bytes()).is_none())
        .unwrap_or_else(|| Name::new("Im"));
    let image = edit.batch().add(raster.image(space))?;
    let content = edit.batch().add(raster.content(&name))?;
    xobjects.insert(name, Object::Ref(image));
    resources.insert(Name::new("XObject"), Object::Dict(xobjects));
    let id = edit.page_id(number)?;
    let mut dict = edit.page_dict(number)?;
    dict.insert(Name::new("Contents"), Object::Ref(content));
    dict.insert(Name::new("Resources"), Object::Dict(resources));
    dict.remove(b"Group");
    edit.batch().put(id, Put::Object(Object::Dict(dict)))?;
    Ok(image)
}

/// A resource category dictionary, direct or at the end of its references; a value of another
/// kind, a missing object or a chain that loops — `None`.
fn category_dict<'v>(
    edit: &mut PageEdit<'_>,
    value: &'v Object,
) -> Result<Option<Held<'v>>, ifpdf_model::Error> {
    let mut next = match value {
        Object::Dict(_) => return Ok(Some(Held::Here(value))),
        Object::Ref(id) => *id,
        _ => return Ok(None),
    };
    let mut seen = BTreeSet::new();
    while seen.insert(next) {
        let Some(parsed) = edit.batch().get(next)? else {
            return Ok(None);
        };
        next = match &parsed.body {
            Body::Object(Object::Dict(_)) => return Ok(Some(Held::At(next, parsed))),
            Body::Object(Object::Ref(id)) => *id,
            _ => return Ok(None),
        };
    }
    Ok(None)
}

/// The names that the appearances of kept annotations of a page to flatten take from the page
/// resources: the resource names of the operators of every stream they draw that has no
/// `/Resources` of its own ([`Taken`]); a stream that is not read — `flatten.not_ready`.
/// `search`: what the pages before left of the limits, and what they read.
fn carried(
    doc: &Document,
    page: &Page<'_>,
    detection: &Detection,
    render: bool,
    search: &mut Search,
) -> Result<BTreeSet<Vec<u8>>, Error> {
    let annots = page.annotations()?.value;
    let removed = removal(&annots, detection, render);
    let mut taken = Taken::new(doc, page.resources(), search);
    for (index, annotation) in annots.iter().enumerate() {
        if removed.contains_key(&index) {
            continue;
        }
        let Some(ap) = annotation.dict().get(b"AP") else {
            continue;
        };
        let (streams, _) = walk::appearance_streams(doc, ap)?;
        for id in streams {
            taken.queue.push((Drawn::Form, Object::Ref(id)));
        }
        taken.run(index)?;
    }
    Ok(taken.names)
}

/// How many times the bytes of one stream (`Limits::content`, `decoded`) the search for the names of
/// kept appearances decodes per document: 1 GiB with the default limits. Each stream is read once, so
/// a book of 5,000 pages with an appearance of its own on each stays under it up to 200 KB of
/// operators a page.
const DECODED_STREAMS: usize = 4;

/// The search for the names of kept appearances over all flattened pages of a document: what is left
/// of its limits, and the streams read so far.
struct Search {
    /// `Limits::walk`, for the message.
    walk: usize,
    /// Dictionary items and names.
    left: usize,
    /// Bytes of one decoded stream.
    stream: usize,
    /// Decoded bytes, the output of every filter of a chain.
    decoded: usize,
    /// Bytes for the names of one stream.
    held: usize,
    read: BTreeMap<ObjId, Names>,
}

/// The names a stream looks up in the page resources, each once: category and name.
struct Names {
    names: BTreeSet<(&'static [u8], Vec<u8>)>,
    /// The names of colour spaces of its inline images, each with the `/ColorSpace` entry of the
    /// page the stream was read for: its components give the length of an image, and so the names
    /// after it.
    spaces: Vec<(Vec<u8>, Option<Entry>)>,
}

/// Which `/ColorSpace` entry of a page a name stands for, without its value, which can be large: two
/// pages with the same one read a stream alike. An identity and not a digest: names kept for the
/// wrong space would take a resource from the output.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Entry {
    /// A reference to the space.
    Object(ObjId),
    /// A direct value in the `/ColorSpace` object with this number.
    InCategory(ObjId),
    /// A direct value in a direct `/ColorSpace` of the resources at this place.
    InResources(Arc<Place>),
    /// A direct value of resources whose place is not known: never the same as another.
    Unknown,
}

/// Where resources lie: the object and the whole way to them in it. One object can hold several,
/// those of `/Pages` nodes written directly in one `/Kids`.
type Place = (ObjId, Vec<ifpdf_model::Step>);

impl Search {
    fn new(limits: &Limits) -> Search {
        let stream = limits.content.decoded;
        Search {
            walk: limits.walk,
            left: limits.walk,
            stream,
            decoded: stream.saturating_mul(DECODED_STREAMS),
            held: limits.content.held,
            read: BTreeMap::new(),
        }
    }

    /// The bytes of the stream `id`, taken from the limit of the document.
    fn decode(&mut self, doc: &Document, id: ObjId) -> Result<Vec<u8>, ifpdf_model::Error> {
        let mut bytes = Vec::new();
        if let Some(value) = doc.value(id)?
            && let Some(stream) = value.stream()
        {
            let most = self.stream.min(self.decoded);
            let mut work = ifpdf_model::filter::Work::new(most);
            doc.decode(stream, most, &mut work, |block| {
                bytes.extend_from_slice(block)
            })?;
            // A stream without a filter takes nothing from `Work`.
            let spent = most.saturating_sub(work.left()).max(bytes.len());
            self.decoded = self.decoded.saturating_sub(spent);
        }
        Ok(bytes)
    }
}

/// What an appearance draws by a name, as far as a content stream can lie behind it: the edges of
/// [`Role`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Drawn {
    /// An appearance stream.
    Form,
    /// An `/XObject` entry.
    XObject,
    Pattern,
    Font,
    /// A glyph of a Type 3 font without `/Resources`.
    Glyph,
    ExtGState,
}

/// The categories of a resource dictionary that lead to a content stream.
const DRAWN: [(&[u8], Drawn); 4] = [
    (b"XObject", Drawn::XObject),
    (b"Pattern", Drawn::Pattern),
    (b"Font", Drawn::Font),
    (b"ExtGState", Drawn::ExtGState),
];

/// The names the streams of kept appearances look up in the page resources. A form, a tiling cell and
/// the glyphs of a Type 3 font without `/Resources` take those of the page, from wherever they are
/// drawn (ISO 32000-2, 7.8.3 and 9.6.4); a `/Resources` that is null, an undefined object or a loop of
/// references is none (7.3.9, 7.3.10). No recursion: a queue, each object once.
struct Taken<'a> {
    doc: &'a Document,
    page: &'a Resources<'a>,
    /// Where `page` lies, one copy for all streams read with it; `None`: empty resources.
    place: Option<Arc<Place>>,
    /// The page's `/ColorSpace` entries already asked for, by name.
    spaces: BTreeMap<Vec<u8>, Option<Entry>>,
    names: BTreeSet<Vec<u8>>,
    /// The page's own entries already followed: category and name.
    asked: BTreeSet<(&'static [u8], Vec<u8>)>,
    seen: BTreeSet<(ObjId, Drawn)>,
    queue: Vec<(Drawn, Object)>,
    search: &'a mut Search,
}

impl<'a> Taken<'a> {
    fn new(doc: &'a Document, page: &'a Resources<'a>, search: &'a mut Search) -> Taken<'a> {
        let place = page
            .holder()
            .map(|holder| Arc::new((holder, page.path().to_vec())));
        Taken {
            doc,
            page,
            place,
            spaces: BTreeMap::new(),
            names: BTreeSet::new(),
            asked: BTreeSet::new(),
            seen: BTreeSet::new(),
            queue: Vec::new(),
            search,
        }
    }

    /// Follow everything in the queue; `index` is the annotation it comes from.
    fn run(&mut self, index: usize) -> Result<(), Error> {
        while let Some((kind, value)) = self.queue.pop() {
            // An object that cannot be read draws nothing.
            let Some(found) = readable(held(self.doc, Some(&value)))? else {
                continue;
            };
            if let Held::At(id, _) = &found
                && !self.seen.insert((*id, kind))
            {
                continue;
            }
            self.spend(1)?;
            let stream = found.stream();
            let Some(dict) = found.dict().or(stream.map(|(_, dict)| dict)) else {
                continue;
            };
            let id = stream.map(|(id, _)| id);
            match (kind, id) {
                (Drawn::Glyph, Some(id)) => self.content(id, index)?,
                (Drawn::Form, Some(id)) => self.scope(dict, id, index)?,
                (Drawn::XObject, Some(id)) => {
                    let subtype = readable(held(self.doc, dict.get(b"Subtype")))?;
                    if matches!(subtype.as_ref().and_then(Held::name), Some(b"Form") | None) {
                        self.scope(dict, id, index)?;
                    }
                }
                (Drawn::Pattern, _) => match (self.int(dict.get(b"PatternType"))?, id) {
                    (Some(1), Some(id)) => self.scope(dict, id, index)?,
                    (Some(2), _) => self.push(Drawn::ExtGState, dict.get(b"ExtGState")),
                    _ => {}
                },
                (Drawn::Font, _) => {
                    let subtype = readable(held(self.doc, dict.get(b"Subtype")))?;
                    if subtype.as_ref().and_then(Held::name) == Some(b"Type3") && !self.own(dict)? {
                        let glyphs = readable(held(self.doc, dict.get(b"CharProcs")))?;
                        if let Some(glyphs) = glyphs.as_ref().and_then(Held::dict) {
                            self.entries(Drawn::Glyph, glyphs)?;
                        }
                    }
                }
                (Drawn::ExtGState, _) => {
                    // `/Font [font size]` (Table 57).
                    let font = readable(held(self.doc, dict.get(b"Font")))?;
                    if let Some(Object::Array(items)) = font.as_ref().and_then(Held::object) {
                        self.push(Drawn::Font, items.first());
                    }
                }
                (Drawn::Form | Drawn::XObject | Drawn::Glyph, None) => {}
            }
        }
        Ok(())
    }

    fn spend(&mut self, count: usize) -> Result<(), Error> {
        self.search.left = self.search.left.checked_sub(count).ok_or_else(|| {
            Error::new(
                LIMIT,
                format!(
                    "resource names of kept appearances: more than {} dictionary items and names per document (Limits::walk)",
                    self.search.walk
                ),
            )
        })?;
        Ok(())
    }

    fn int(&self, value: Option<&Object>) -> Result<Option<i64>, Error> {
        let value = readable(held(self.doc, value))?;
        Ok(value
            .as_ref()
            .and_then(Held::object)
            .and_then(Object::as_int))
    }

    fn push(&mut self, kind: Drawn, value: Option<&Object>) {
        if let Some(value @ (Object::Ref(_) | Object::Dict(_))) = value {
            self.queue.push((kind, value.clone()));
        }
    }

    fn entries(&mut self, kind: Drawn, entries: &Dict) -> Result<(), Error> {
        self.spend(entries.len())?;
        for (_, value) in entries.iter() {
            self.push(kind, Some(value));
        }
        Ok(())
    }

    /// Whether `dict` has `/Resources` of its own; what they lead to goes into the queue.
    fn own(&mut self, dict: &Dict) -> Result<bool, Error> {
        let Some(own) = held(self.doc, dict.get(b"Resources"))? else {
            return Ok(false);
        };
        if let Some(own) = own.dict() {
            for (category, kind) in DRAWN {
                let entries = readable(held(self.doc, own.get(category)))?;
                if let Some(entries) = entries.as_ref().and_then(Held::dict) {
                    self.entries(kind, entries)?;
                }
            }
        }
        Ok(true)
    }

    /// The stream `id` with the dictionary `dict`: its own resources, else its names.
    fn scope(&mut self, dict: &Dict, id: ObjId, index: usize) -> Result<(), Error> {
        if self.own(dict)? {
            return Ok(());
        }
        self.content(id, index)
    }

    /// The names the stream `id` looks up in the page resources; it is read once per document, and
    /// again only for a page where a colour space of its inline images is another entry.
    fn content(&mut self, id: ObjId, index: usize) -> Result<(), Error> {
        let known = match self.search.read.remove(&id) {
            Some(known) if self.same_spaces(&known.spaces)? => known,
            _ => self.read(id, index)?,
        };
        self.spend(known.names.len())?;
        for (key, name) in &known.names {
            if let Some((_, kind)) = DRAWN.iter().find(|(category, _)| category == key)
                && self.asked.insert((*key, name.clone()))
            {
                let entries = readable(held(self.doc, self.page.dict().get(key)))?;
                let entries = entries.as_ref().and_then(Held::dict);
                self.push(*kind, entries.and_then(|entries| entries.get(name)));
            }
            self.names.insert(name.clone());
        }
        self.search.read.insert(id, known);
        Ok(())
    }

    /// The scanner takes the components of a named colour space of an inline image from the page
    /// resources, whatever the stream says of its own.
    fn read(&mut self, id: ObjId, index: usize) -> Result<Names, Error> {
        let refused = |code, message: &str| {
            let mut error = Error::new(
                code,
                format!(
                    "resource names of the appearance of annotation {index} cannot be determined: {message}"
                ),
            );
            error.object = Some(id);
            error
        };
        let bytes = self.search.decode(self.doc, id).map_err(|error| {
            if error.kind == ErrorKind::Limit {
                let message = format!(
                    "{}; the limit is {} bytes per stream and {DECODED_STREAMS} times that per document",
                    error.message, self.search.stream
                );
                refused(LIMIT, &message)
            } else {
                refused(NOT_READY, &error.message)
            }
        })?;
        let held = self.search.held;
        let scan = buffer_names(self.doc, &bytes, self.page.dict(), held).map_err(|error| {
            let message = format!(
                "{}; the limit is {held} bytes for the names of one stream (Limits::content, held)",
                error.message
            );
            refused(LIMIT, &message)
        })?;
        if scan.broken {
            return Err(refused(NOT_READY, "the stream ends with a truncated token"));
        }
        let mut names = BTreeSet::new();
        let mut inline = BTreeSet::new();
        for used in &scan.names {
            let name = used.name.as_bytes().to_vec();
            // The name of an inline image's space alone stands at `BI`; the scan asks the page for
            // no other.
            let from = usize::try_from(used.span.from.offset).ok();
            if used.category == Category::ColorSpace
                && from
                    .and_then(|from| bytes.get(from..))
                    .is_some_and(|rest| rest.starts_with(b"BI"))
            {
                inline.insert(name.clone());
            }
            names.insert((category_key(used.category), name));
        }
        let mut spaces = Vec::with_capacity(inline.len());
        for name in inline {
            let entry = self.entry(&name)?;
            spaces.push((name, entry));
        }
        Ok(Names { names, spaces })
    }

    /// Whether the names of `spaces` stand on this page for the entries given with them.
    fn same_spaces(&mut self, spaces: &[(Vec<u8>, Option<Entry>)]) -> Result<bool, Error> {
        for (name, known) in spaces {
            let entry = self.entry(name)?;
            if entry != *known || entry == Some(Entry::Unknown) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The page's `/ColorSpace` entry `name`, looked up once per page.
    fn entry(&mut self, name: &[u8]) -> Result<Option<Entry>, Error> {
        if let Some(entry) = self.spaces.get(name) {
            return Ok(entry.clone());
        }
        let category = readable(held(self.doc, self.page.dict().get(b"ColorSpace")))?;
        let entry = category.as_ref().and_then(|category| {
            let value = category.dict()?.get(name)?;
            Some(match (value, category) {
                (Object::Ref(id), _) => Entry::Object(*id),
                (_, Held::At(id, _)) => Entry::InCategory(*id),
                (_, Held::Here(_)) => {
                    let place = self.place.clone();
                    place.map_or(Entry::Unknown, Entry::InResources)
                }
            })
        });
        self.spaces.insert(name.to_vec(), entry.clone());
        Ok(entry)
    }
}

fn misplaced(holder: ObjId) -> ifpdf_model::Error {
    let mut error =
        ifpdf_model::Error::new(ErrorKind::Malformed, "neutralisation edit place not found");
    error.object = Some(holder);
    error
}

/// A page with removal gets a direct `/Annots` array (as `remove_annotation`): edits of direct
/// dictionaries in its indirect array move into the page dictionary (the `/Annots` path, the number
/// in the array), the holder in `neutralized` is the page. An array that a page without removal
/// also refers to is edited itself too.
fn move_to_pages(plan: &mut Plan, arrays: &BTreeMap<u32, (ObjId, Option<ObjId>)>) {
    let mut kept: BTreeSet<ObjId> = BTreeSet::new();
    let mut moves: Vec<(ObjId, ObjId)> = Vec::new();
    for (number, (array, page)) in arrays {
        match page {
            Some(page) if plan.dropped.contains_key(number) => moves.push((*array, *page)),
            _ => {
                kept.insert(*array);
            }
        }
    }
    for (array, page) in &moves {
        let Some(list) = plan.changes.get(array) else {
            continue;
        };
        let moved: Vec<Change> = list
            .iter()
            .map(|change| {
                let mut path = vec![Step::Key(b"Annots".to_vec())];
                path.extend(change.path.iter().cloned());
                Change {
                    path,
                    key: change.key,
                    value: change.value.clone(),
                }
            })
            .collect();
        plan.changes.entry(*page).or_default().extend(moved);
    }
    for (array, _) in &moves {
        if !kept.contains(array) {
            plan.changes.remove(array);
        }
    }
}

/// Remove from `/Annots` the elements with numbers `indices` (indirect and direct dictionaries,
/// popups at markup): by a new array entry in the page dictionary (a direct array, as
/// `remove_annotation`); an empty one — the key is removed. The edits `changes` of the page holder
/// (and those carried over from the indirect array, path `/Annots`) are applied before the removal,
/// by the previous numbers.
fn drop_annots(
    edit: &mut PageEdit<'_>,
    page: usize,
    indices: &BTreeSet<usize>,
    changes: &[Change],
) -> Result<(), ifpdf_model::Error> {
    let id = edit.page_id(page)?;
    let before = edit.page_dict(page)?;
    let malformed = || {
        let mut error = ifpdf_model::Error::new(ErrorKind::Malformed, "/Annots is not an array");
        error.object = Some(id);
        error
    };
    let items = match before.get(b"Annots") {
        Some(Object::Array(items)) => items.clone(),
        Some(Object::Ref(target)) => match edit.batch().get(*target)?.as_deref() {
            Some(parsed) => match &parsed.body {
                Body::Object(Object::Array(items)) => items.clone(),
                _ => return Err(malformed()),
            },
            None => return Err(malformed()),
        },
        _ => return Err(malformed()),
    };
    let mut dict = before;
    dict.insert(Name::new("Annots"), Object::Array(items));
    let mut put = Put::Object(Object::Dict(dict));
    for change in changes {
        if !walk::apply(&mut put, change) {
            return Err(misplaced(id));
        }
    }
    let Put::Object(Object::Dict(mut dict)) = put else {
        return Err(malformed());
    };
    // A copy, not `remove`: the `/Annots` key stays in its place in the dictionary.
    let Some(Object::Array(items)) = dict.get(b"Annots").cloned() else {
        return Err(malformed());
    };
    let kept: Vec<Object> = items
        .into_iter()
        .enumerate()
        .filter(|(index, _)| !indices.contains(index))
        .map(|(_, item)| item)
        .collect();
    if kept.is_empty() {
        dict.remove(b"Annots");
    } else {
        dict.insert(Name::new("Annots"), Object::Array(kept));
    }
    edit.batch().put(id, Put::Object(Object::Dict(dict)))
}

/// The annotations of a page to remove (T10), number → reason: `None` — not drawn with a
/// transparent appearance, except Widget, Popup and one hidden by a layer; `Some(markup)` — the
/// popup of a removed markup (as `remove_annotation`).
///
fn dropped(annots: &[Annotation], detection: &Detection) -> BTreeMap<usize, Option<usize>> {
    let mut out = BTreeMap::new();
    for found in &detection.annotations {
        if found.drawn || found.other_transparent.is_empty() || found.layer_hidden {
            continue;
        }
        if matches!(found.subtype.as_bytes(), b"Widget" | b"Popup") {
            continue;
        }
        out.insert(found.at.index, None);
    }
    let mut popups: BTreeMap<ObjId, usize> = BTreeMap::new();
    for index in out.keys() {
        if let Some(popup) = annots
            .get(*index)
            .and_then(|annotation| annotation.dict().get(b"Popup"))
            .and_then(Object::as_ref_id)
        {
            popups.entry(popup).or_insert(*index);
        }
    }
    for (index, annotation) in annots.iter().enumerate() {
        if let Some(parent) = annotation.id.and_then(|id| popups.get(&id)) {
            out.entry(index).or_insert(Some(*parent));
        }
    }
    out
}

/// Why an annotation is removed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cause {
    /// Not drawn with a transparent appearance (T10).
    Transparent,
    /// The popup of a removed markup (the markup's number).
    PopupOf(usize),
    /// `Render`: drawn, stamped into the raster (R1, R2).
    Rendered,
    /// `Render`: the popup of a markup removed at `Render` (the markup's number; §12.5.6.14).
    RenderedPopup(usize),
}

/// Annotations of a page to remove. Without `render`: the removals of the neutralization ([`dropped`]). With `render`
/// (a flattened page, `Annotations::Render`): also the painted ones not removed by it, widgets and
/// popups included (P4, D7: their links leave by `unlink`); and the popups of markups removed,
/// found by `/Popup` (§12.5.6.14: "It shall not appear alone").
fn removal(annots: &[Annotation], detection: &Detection, render: bool) -> BTreeMap<usize, Cause> {
    let mut out: BTreeMap<usize, Cause> = dropped(annots, detection)
        .into_iter()
        .map(|(index, parent)| (index, parent.map_or(Cause::Transparent, Cause::PopupOf)))
        .collect();
    if !render {
        return out;
    }
    for found in &detection.annotations {
        let index = found.at.index;
        if !found.drawn || out.contains_key(&index) {
            continue;
        }
        out.insert(index, Cause::Rendered);
    }
    let mut parents: BTreeMap<ObjId, usize> = BTreeMap::new();
    for (index, cause) in &out {
        if *cause == Cause::Rendered
            && let Some(popup) = annots.get(*index).and_then(popup_of)
        {
            parents.entry(popup).or_insert(*index);
        }
    }
    for (index, annotation) in annots.iter().enumerate() {
        let Some(&parent) = annotation.id.and_then(|id| parents.get(&id)) else {
            continue;
        };
        if parent != index && matches!(out.get(&index), None | Some(Cause::Rendered)) {
            out.insert(index, Cause::RenderedPopup(parent));
        }
    }
    out
}

/// The `/Popup` reference of an annotation.
fn popup_of(annotation: &Annotation) -> Option<ObjId> {
    annotation.dict().get(b"Popup").and_then(Object::as_ref_id)
}

/// Warnings of a kept annotation.
fn annotation_warnings(
    doc: &Document,
    annotation: &Annotation,
    found: &crate::AnnotDetection,
) -> Result<Vec<Warning>, Error> {
    let mut out = Vec::new();
    let page = Some(found.at.page);
    let index = found.at.index;
    let subtype = String::from_utf8_lossy(annotation.subtype.as_bytes()).into_owned();
    if !found.other_transparent.is_empty() {
        let streams = found
            .other_transparent
            .iter()
            .map(|id| format!("{} {}", id.num, id.r#gen))
            .collect::<Vec<_>>()
            .join(", ");
        let (code, text) = if found.layer_hidden {
            (
                LAYERS,
                format!(
                    "annotation {index} /{subtype} is hidden by a layer, appearance is transparent: streams {streams} neutralised; the appearance changes when the layer is switched on"
                ),
            )
        } else if found.drawn {
            (
                ANNOTATION_VIEW,
                format!(
                    "annotation {index} /{subtype}: appearance streams on screen neutralised ({streams})"
                ),
            )
        } else {
            (
                ANNOTATION_VIEW,
                format!(
                    "annotation {index} /{subtype} is not drawn when printing and stays: appearance streams neutralised ({streams})"
                ),
            )
        };
        out.push(Warning {
            code,
            text,
            page,
            object: annotation.id,
        });
    }
    // Beside a stream `/CA`, `/ca` are not used (ISO 32000-2 Table 166), `/BM` is.
    let taken = walk::alpha_blend(doc, annotation.dict())?;
    let keys = match annotation.appearance {
        None if !taken.is_empty() => Some(" without appearance: /CA, /ca, /BM"),
        Some(_) if taken.iter().any(|(name, _)| *name == b"BM") => Some(": /BM"),
        _ => None,
    };
    if let Some(keys) = keys {
        out.push(Warning {
            code: ANNOTATION_VIEW,
            text: format!("annotation {index} /{subtype}{keys} of the dictionary neutralised"),
            page,
            object: annotation.id,
        });
    }
    Ok(out)
}

fn page_of(doc: &Document, number: u32) -> Result<Page<'_>, Error> {
    match doc.page(number as usize + 1) {
        Some(page) => Ok(page?),
        None => Err(Error::new(
            INPUT,
            format!("page {number} (from 0) does not exist"),
        )),
    }
}

/// The page is the owner of the place: an object number, for a direct dictionary in `/Kids` — a
/// page number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PageKey {
    Object(ObjId),
    Number(u32),
}

/// Whose direct dictionary lies in the place: page resources (own — the page's, inherited —
/// common) or an annotation (page, number in `/Annots`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Claim {
    Resources(Option<PageKey>),
    Annotation(PageKey, usize),
}

impl PageKey {
    fn label(self) -> String {
        match self {
            PageKey::Object(id) => format!("page {} {}", id.num, id.r#gen),
            PageKey::Number(number) => format!("page {number} (from 0)"),
        }
    }
}

impl Claim {
    fn label(self) -> String {
        match self {
            Claim::Resources(None) => "inherited resources".to_string(),
            Claim::Resources(Some(page)) => format!("resources: {}", page.label()),
            Claim::Annotation(page, index) => format!("annotation {index}: {}", page.label()),
        }
    }
}

/// Places of direct dictionaries found by equality: holder and path → owner.
type Claims = BTreeMap<(ObjId, Vec<Step>), Claim>;

/// Search for the places of a page's direct dictionaries: the remainder of the limit per document,
/// owners of places, the page number (from 0) — for the refusal address.
struct Places<'a> {
    left: &'a mut usize,
    claims: &'a mut Claims,
    page: u32,
}

/// The place of direct dictionary `target` in a holder: candidate paths first, then a search. The
/// place is found by dictionary equality: if one place goes to two owners (two direct dictionaries
/// with the same value, the input is invalid), an edit of one of them would be lost —
/// `flatten.not_ready` (M2).
fn place(
    doc: &Document,
    holder: ObjId,
    target: &Dict,
    candidates: &[Vec<Step>],
    places: &mut Places<'_>,
    claim: Claim,
) -> Result<Vec<Step>, Error> {
    let mut found = None;
    if let Some(parsed) = doc.get(holder)? {
        for path in candidates {
            if let Some(Target::Object(Object::Dict(dict))) = navigate(&parsed, path)
                && walk::same(dict, target, places.left)?
            {
                found = Some(path.clone());
                break;
            }
        }
    }
    let path = match found {
        Some(path) => path,
        None => locate(doc, holder, target, places.left)?,
    };
    match places.claims.get(&(holder, path.clone())) {
        Some(owner) if *owner != claim => {
            let text = match (*owner, claim) {
                // R9 P2: one `/Annots` array of two pages — the same direct dictionary.
                (Claim::Annotation(first, at), Claim::Annotation(second, index))
                    if first != second && at == index =>
                {
                    format!(
                        "one /Annots array on two pages (object {} {}): the direct dictionary of annotation {index} ({} and {}) is edited for both",
                        holder.num,
                        holder.r#gen,
                        first.label(),
                        second.label()
                    )
                }
                _ => format!(
                    "place of a direct dictionary in object {} {} is that of two dictionaries with the same value ({} and {}): which of them is edited cannot be determined",
                    holder.num,
                    holder.r#gen,
                    owner.label(),
                    claim.label()
                ),
            };
            let mut error = Error::new(NOT_READY, text.clone());
            error.object = Some(holder);
            error.pages.push((places.page, text));
            Err(error)
        }
        Some(_) => Ok(path),
        None => {
            places.claims.insert((holder, path.clone()), claim);
            Ok(path)
        }
    }
}

/// The page resources — a traversal root.
fn resources_root(
    doc: &Document,
    page: &Page<'_>,
    key: PageKey,
    walker: &mut Walker<'_>,
    places: &mut Places<'_>,
) -> Result<(), Error> {
    let resources = page.resources();
    if let Some(id) = resources.id() {
        return walker.root(Role::Resources, id, Vec::new());
    }
    let Some(holder) = resources.holder() else {
        return Ok(());
    };
    let owner = page.dict().get(b"Resources").map(|_| key);
    let path = place(
        doc,
        holder,
        resources.dict(),
        &[vec![Step::Key(b"Resources".to_vec())]],
        places,
        Claim::Resources(owner),
    )?;
    walker.root(Role::Resources, holder, path)
}

/// A kept annotation is a traversal root: an indirect one — the object, a direct one — a place in
/// the holder (the `/Annots` array or the page dictionary).
fn annotation_root(
    doc: &Document,
    annotation: &Annotation,
    (key, index): (PageKey, usize),
    walker: &mut Walker<'_>,
    places: &mut Places<'_>,
) -> Result<(), Error> {
    if let Some(id) = annotation.id {
        return walker.root(Role::Annotation, id, Vec::new());
    }
    let holder = annotation.value.holder();
    let candidates = [
        vec![Step::Index(index)],
        vec![Step::Key(b"Annots".to_vec()), Step::Index(index)],
    ];
    let path = place(
        doc,
        holder,
        annotation.dict(),
        &candidates,
        places,
        Claim::Annotation(key, index),
    )?;
    walker.root(Role::Annotation, holder, path)
}

/// The catalog's `/AcroForm /DR` — a traversal root (field resources).
fn acroform_root(doc: &Document, walker: &mut Walker<'_>) -> Result<(), Error> {
    let Some(catalog) = doc.store().root() else {
        return Ok(());
    };
    let form = held(doc, doc.catalog().get(b"AcroForm"))?;
    let (holder, mut path) = match &form {
        Some(Held::At(id, _)) => (*id, Vec::new()),
        _ => (catalog, vec![Step::Key(b"AcroForm".to_vec())]),
    };
    match form
        .as_ref()
        .and_then(Held::dict)
        .and_then(|form| form.get(b"DR"))
    {
        Some(Object::Ref(id)) => walker.root(Role::Resources, *id, Vec::new()),
        Some(Object::Dict(_)) => {
            path.push(Step::Key(b"DR".to_vec()));
            walker.root(Role::Resources, holder, path)
        }
        _ => Ok(()),
    }
}

fn labels(reasons: &[Reason]) -> String {
    reasons.iter().map(label).collect::<Vec<_>>().join(", ")
}

/// Kind of reason and object: `alpha 5 0`.
fn label(reason: &Reason) -> String {
    let object = match reason {
        Reason::Alpha { stream } | Reason::Blend { stream } | Reason::SoftMask { stream } => {
            *stream
        }
        Reason::Group { form } => Some(*form),
        Reason::ImageMask { image } => Some(*image),
        Reason::PatternState { pattern } => *pattern,
    };
    match object {
        Some(id) => format!("{} {} {}", reason.kind(), id.num, id.r#gen),
        None => reason.kind().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use ifpdf_cos::testing::{flat, stream_object};
    use ifpdf_model::Bytes;

    use super::*;

    /// Many small streams that name one direct colour space of the page. What is remembered of
    /// them is as large for a space of 768 bytes as for one of 3: no copy of it.
    #[test]
    fn remembered_streams_keep_no_copy_of_a_colour_space() {
        const STREAMS: u32 = 8;
        let kept = |hival: usize| {
            let table = "00".repeat(3 * (hival + 1));
            let mut objects = vec![
                b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
                b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
                format!(
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Resources \
                     << /ColorSpace << /C [/Indexed /DeviceRGB {hival} <{table}>] >> >> >>"
                )
                .into_bytes(),
            ];
            objects.extend((0..STREAMS).map(|_| {
                stream_object(
                    b"BI /W 1 /H 1 /BPC 8 /CS /C ID a EI",
                    "/Type /XObject /Subtype /Form /BBox [0 0 1 1]",
                )
            }));
            let numbered: Vec<(u32, u16, &[u8])> = (1..)
                .zip(&objects)
                .map(|(number, body)| (number, 0, body.as_slice()))
                .collect();
            let bytes = Bytes::from(flat("1.7", &numbered));
            let doc = Document::open(bytes, &ifpdf_model::Limits::default()).expect("opens");
            let page = doc.page(1).expect("page").expect("readable");
            let mut search = Search::new(&Limits::for_ppi(72));
            let mut taken = Taken::new(&doc, page.resources(), &mut search);
            for number in 4..4 + STREAMS {
                taken.content(ObjId::new(number, 0), 0).expect("read");
            }
            assert!(search.read.values().all(|known| known.spaces.len() == 1));
            assert_eq!(search.read.len(), STREAMS as usize);
            // The text of what is remembered grows with every byte that is kept.
            let texts = search.read.values();
            texts
                .map(|known| format!("{:?}", known.spaces).len())
                .sum::<usize>()
        };
        assert_eq!(kept(255), kept(0));
    }

    /// Names of one appearance beyond the memory for them are refused by that limit.
    /// Catches: a limit told as a truncated token.
    #[test]
    fn names_beyond_their_limit_are_refused_by_it() {
        let form = stream_object(
            b"/A gs /B gs",
            "/Type /XObject /Subtype /Form /BBox [0 0 1 1]",
        );
        let bytes = Bytes::from(flat(
            "1.7",
            &[
                (1, 0, b"<< /Type /Catalog /Pages 2 0 R >>"),
                (2, 0, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
                (3, 0, b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>"),
                (4, 0, &form),
            ],
        ));
        let doc = Document::open(bytes, &ifpdf_model::Limits::default()).expect("opens");
        let page = doc.page(1).expect("page").expect("readable");
        let read = |held: usize| {
            let mut limits = Limits::for_ppi(72);
            limits.content.held = held;
            let mut search = Search::new(&limits);
            Taken::new(&doc, page.resources(), &mut search).content(ObjId::new(4, 0), 0)
        };
        read(Limits::for_ppi(72).content.held).expect("read");
        let error = read(100).expect_err("over the limit");
        assert_eq!(error.code, LIMIT, "{error}");
        assert!(error.text.contains("100 bytes"), "{error}");
        assert!(error.text.contains("Limits::content, held"), "{error}");
    }
}
