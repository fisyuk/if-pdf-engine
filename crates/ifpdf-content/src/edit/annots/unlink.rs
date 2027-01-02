//! Links of removed annotations: a widget that leaves the document leaves the form field tree, a
//! popup that leaves the document leaves the `/Popup` key of its staying parent.
//!
//!
//! Verbs as [`super::prepare`] and [`super::Prepared::commit`]: [`unlink`] reads, decides and
//! refuses on `&Document`; [`Unlink::commit`] applies exactly its decisions in the caller's
//! transaction and refuses nothing but memory and limits.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_model::{
    Body, Dict, Document, Error, ErrorKind, Name, ObjId, Object, PageEdit, Put, Warning,
};

use super::{Present, asked, end_or, error, page_of, removal_warnings};

/// What [`Unlink::commit`] does, decided by [`unlink`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Unlinked {
    /// Nodes taken out of the form field tree (fields and widget kids), ascending.
    pub fields: Vec<ObjId>,
    /// Annotations that lose their `/Popup` key, ascending.
    pub popup_keys: Vec<ObjId>,
    /// `/AcroForm` leaves the catalog: no node of its `/Fields` stays.
    pub acroform_removed: bool,
    /// `annots.signature`, `annots.xfa` when `/AcroForm` leaves.
    pub warnings: Vec<Warning>,
}

/// Decided edits of [`unlink`], written by [`Unlink::commit`].
#[derive(Debug)]
pub struct Unlink {
    /// Edits by holder object, the catalog excluded.
    edits: BTreeMap<ObjId, Vec<Edit>>,
    /// Edits of the catalog: written last.
    catalog: Option<(ObjId, Vec<Edit>)>,
    report: Unlinked,
}

/// One edit inside a holder object, at `path` (dictionary keys from the holder).
#[derive(Debug)]
enum Edit {
    /// Remove every reference to these objects from the array at `path`.
    Refs {
        path: Vec<&'static [u8]>,
        gone: BTreeSet<ObjId>,
    },
    /// Remove `key` from the dictionary at `path`.
    Key {
        path: Vec<&'static [u8]>,
        key: &'static [u8],
    },
}

impl Edit {
    fn path(&self) -> &[&'static [u8]] {
        match self {
            Edit::Refs { path, .. } | Edit::Key { path, .. } => path,
        }
    }
}

impl Unlink {
    /// Nothing to write.
    pub fn is_empty(&self) -> bool {
        self.edits.is_empty() && self.catalog.is_none()
    }

    /// Exactly what [`Unlink::commit`] applies.
    pub fn report(&self) -> &Unlinked {
        &self.report
    }

    /// Write the decisions in the caller's transaction, by difference: each holder is read
    /// from the transaction and only the decided references or keys leave it, so earlier
    /// edits of the same transaction stay. Caller contract: no references were added to
    /// `/Fields`, `/Kids` or `/CO` earlier in the same transaction. The catalog is edited
    /// last. A holder or a place that the transaction no longer has is skipped.
    pub fn commit(self, edit: &mut PageEdit<'_>) -> Result<(), Error> {
        let Unlink { edits, catalog, .. } = self;
        for (holder, list) in edits
            .iter()
            .chain(catalog.iter().map(|(id, list)| (id, list)))
        {
            if edit.batch().get(*holder)?.is_none() {
                continue;
            }
            edit.batch().edit(*holder, |put| {
                for one in list {
                    apply(put, one);
                }
                Ok(())
            })?;
        }
        Ok(())
    }
}

/// Plan the links of removed annotations (D2–D6).
///
/// `gone` lists pairs (page from 1, indirect annotation) that the caller removes from that
/// page's `/Annots` in the same transaction; `unlink` adds no removals and does not edit
/// `/Annots`. The caller also removes the popup of a removed markup annotation; `unlink`
/// does not check that a leaving markup annotation keeps no staying popup.
///
/// An annotation of `gone` leaves the document iff no page's `/Annots` keeps it: an object
/// also listed by a page it is not paired with stays and gets no edits.
///
/// - A leaving widget leaves the form field tree (ISO 32000-2 §12.7.3, §12.7.4.1): its
///   reference leaves `/Fields` or the `/Kids` of its parent, a parent whose every `/Kids`
///   entry leaves is taken out too, `/CO` loses the nodes taken out; when `/Fields` is
///   emptied, `/AcroForm` leaves the catalog. The tree is walked from `/Fields` along
///   `/Kids`; `/Parent` is not used. A leaving widget with a non-empty `/Kids` is refused
///   (`annots.widget_kids`), and so is a parent that some page's `/Annots` keeps and that
///   every entry of its `/Kids` leaves: a staying widget would lose its field. Actions
///   and structure elements that refer to a node taken out, `/Perms` and the XFA template
///   are not edited.
/// - A leaving popup (§12.5.6.14) leaves the `/Popup` key of every staying indirect
///   annotation that refers to it; a parent written as a direct dictionary in `/Annots` is
///   not edited and keeps its `/Popup`.
///
/// References are compared by the object at the end of their chain (ISO 32000-2, 7.3.10): a number
/// of `gone` may be any reference of the chain, and the report names the ends. What leaves an
/// array is the reference that stands there.
pub fn unlink(doc: &Document, gone: &[(usize, ObjId)]) -> Result<Unlink, Error> {
    let mut report = Unlinked::default();
    let mut paired: BTreeMap<ObjId, BTreeSet<usize>> = BTreeMap::new();
    let mut widgets = BTreeSet::new();
    let mut popups = BTreeSet::new();
    for (page, id) in gone {
        let id = end_or(doc, *id)?;
        let pages = paired.entry(id).or_default();
        let known = !pages.is_empty();
        pages.insert(*page);
        if known {
            continue;
        }
        if let Some(parsed) = doc.get(id)?
            && let Body::Object(Object::Dict(dict)) = &parsed.body
        {
            let subtype = asked(doc, dict.get(b"Subtype"))?;
            match subtype.as_ref().and_then(Present::object) {
                Some(Object::Name(name)) if name.as_bytes() == b"Widget" => {
                    widgets.insert(id);
                }
                Some(Object::Name(name)) if name.as_bytes() == b"Popup" => {
                    popups.insert(id);
                }
                _ => {}
            }
        }
    }
    let empty = |report| Unlink {
        edits: BTreeMap::new(),
        catalog: None,
        report,
    };
    if widgets.is_empty() && popups.is_empty() {
        return Ok(empty(report));
    }
    // D3: the lists that hold each object of `gone`, and all other objects; parents of leaving
    // popups (D5). A list is read once by the place of its array, with the pages that have it.
    //
    let mut lists: Vec<BTreeSet<usize>> = Vec::new();
    let mut places: BTreeMap<(ObjId, bool), usize> = BTreeMap::new();
    let mut holders: BTreeMap<ObjId, Vec<usize>> = BTreeMap::new();
    let mut others: BTreeSet<ObjId> = BTreeSet::new();
    let mut parents: BTreeMap<ObjId, ObjId> = BTreeMap::new();
    for number in 1..=doc.page_count() {
        let page = page_of(doc, number)?;
        let annots = page.dict().get(b"Annots");
        let place = match annots {
            Some(Object::Array(_)) => page.id().map(|id| (id, true)),
            Some(Object::Ref(id)) => Some((end_or(doc, *id)?, false)),
            _ => continue,
        };
        let known = place.and_then(|place| places.get(&place));
        if let Some(pages) = known.and_then(|at| lists.get_mut(*at)) {
            pages.insert(number);
            continue;
        }
        let at = lists.len();
        lists.push(BTreeSet::from([number]));
        if let Some(place) = place {
            places.insert(place, at);
        }
        for target in annot_refs(doc, annots)? {
            let first = if paired.contains_key(&target) {
                let lists = holders.entry(target).or_default();
                let first = lists.is_empty();
                if lists.last() != Some(&at) {
                    lists.push(at);
                }
                first
            } else {
                others.insert(target)
            };
            if popups.is_empty() || !first {
                continue;
            }
            if let Some(parsed) = doc.get(target)?
                && let Body::Object(Object::Dict(dict)) = &parsed.body
                && let Some(popup) = dict.get(b"Popup").and_then(Object::as_ref_id)
            {
                let popup = end_or(doc, popup)?;
                if popups.contains(&popup) {
                    parents.insert(target, popup);
                }
            }
        }
    }
    // A page has one list, so the pages looked at are at most the pairs given.
    let leaves = |id: &ObjId| {
        let Some(paired) = paired.get(id) else {
            return true;
        };
        let held = holders.get(id).into_iter().flatten();
        held.filter_map(|at| lists.get(*at))
            .all(|pages| pages.len() <= paired.len() && pages.is_subset(paired))
    };
    let leaving: BTreeSet<ObjId> = paired.keys().copied().filter(leaves).collect();
    widgets.retain(|id| leaving.contains(id));
    popups.retain(|id| leaving.contains(id));
    let Some(root) = doc.store().root() else {
        return Ok(empty(report));
    };
    let mut edits: BTreeMap<ObjId, Vec<Edit>> = BTreeMap::new();
    let mut catalog = Vec::new();
    for (parent, popup) in &parents {
        if popups.contains(popup) && !leaving.contains(parent) {
            let one = Edit::Key {
                path: Vec::new(),
                key: b"Popup",
            };
            push(&mut edits, &mut catalog, root, *parent, one);
            report.popup_keys.push(*parent);
        }
    }
    if !widgets.is_empty() {
        // Annotations some page's `/Annots` keeps: a field node among them is a staying widget.
        let held = holders.keys().filter(|id| !leaving.contains(id));
        let staying: BTreeSet<ObjId> = others.iter().chain(held).copied().collect();
        fields(
            doc,
            root,
            &widgets,
            &staying,
            &mut edits,
            &mut catalog,
            &mut report,
        )?;
    }
    let catalog = (!catalog.is_empty()).then_some((root, catalog));
    Ok(Unlink {
        edits,
        catalog,
        report,
    })
}

/// The annotations of a page's `/Annots` (D3), by the ends of its references: an array or a
/// reference to one; anything else holds nothing.
fn annot_refs(doc: &Document, annots: Option<&Object>) -> Result<Vec<ObjId>, Error> {
    let found = match annots {
        Some(annots @ (Object::Array(_) | Object::Ref(_))) => array(doc, annots)?,
        _ => None,
    };
    let Some(items) = found.as_ref().and_then(items_of) else {
        return Ok(Vec::new());
    };
    let ends = ends(doc, items)?;
    Ok(ends.into_iter().map(|(_, end)| end).collect())
}

/// The references among `items`, each with the end of its chain.
fn ends(doc: &Document, items: &[Object]) -> Result<Vec<(ObjId, ObjId)>, Error> {
    items
        .iter()
        .filter_map(Object::as_ref_id)
        .map(|id| Ok((id, end_or(doc, id)?)))
        .collect()
}

/// What stands at `object` if it may be an array; the array is [`items_of`] it, and it is not
/// copied.
fn array<'o>(doc: &Document, object: &'o Object) -> Result<Option<Present<'o>>, Error> {
    Ok(match object {
        Object::Array(_) => Some(Present::Direct(object)),
        Object::Ref(id) => doc.value(end_or(doc, *id)?)?.map(Present::Object),
        _ => None,
    })
}

fn items_of<'p>(found: &'p Present<'_>) -> Option<&'p [Object]> {
    match found.object()? {
        Object::Array(items) => Some(items),
        _ => None,
    }
}

/// The place of an array: holder object, dictionary keys from it to the array.
type Place = (ObjId, Vec<&'static [u8]>);

/// An array of the field tree: `/Fields` or a `/Kids`.
struct Container {
    /// Holder object and dictionary keys from it to the array.
    holder: ObjId,
    path: Vec<&'static [u8]>,
    /// Nodes whose array it is; `None` — `/Fields`.
    owners: Vec<Option<ObjId>>,
    /// Entries: references with the ends of their chains; `others` — entries that are not
    /// references.
    refs: Vec<(ObjId, ObjId)>,
    others: usize,
}

/// The place of the array at `object` (direct) or of the indirect array it refers to, which is not
/// read. Neither: `None` (no tree there).
fn place_of(
    doc: &Document,
    object: Option<&Object>,
    holder: ObjId,
    path: Vec<&'static [u8]>,
) -> Result<Option<Place>, Error> {
    Ok(match object {
        Some(Object::Array(_)) => Some((holder, path)),
        Some(Object::Ref(id)) => Some((end_or(doc, *id)?, Vec::new())),
        _ => None,
    })
}

/// The arrays of the field tree, each read once by its place.
#[derive(Default)]
struct Tree {
    containers: Vec<Container>,
    /// `None`: no array stands there.
    places: BTreeMap<Place, Option<usize>>,
}

impl Tree {
    /// The array at `object`, whose node is `owner`: its entries go to `stack` when it is met
    /// first. The number of its entries; no array gives `None`.
    fn register(
        &mut self,
        doc: &Document,
        object: Option<&Object>,
        place: Option<Place>,
        owner: Option<ObjId>,
        stack: &mut Vec<ObjId>,
    ) -> Result<Option<usize>, Error> {
        let (Some(object), Some(place)) = (object, place) else {
            return Ok(None);
        };
        if let Some(known) = self.places.get(&place) {
            let container = known.and_then(|at| self.containers.get_mut(at));
            return Ok(container.map(|container| {
                container.owners.push(owner);
                container.refs.len() + container.others
            }));
        }
        let found = array(doc, object)?;
        let Some(items) = found.as_ref().and_then(items_of) else {
            self.places.insert(place, None);
            return Ok(None);
        };
        let refs = ends(doc, items)?;
        stack.extend(refs.iter().rev().map(|(_, end)| *end));
        self.places
            .insert(place.clone(), Some(self.containers.len()));
        self.containers.push(Container {
            holder: place.0,
            path: place.1,
            owners: vec![owner],
            others: items.len() - refs.len(),
            refs,
        });
        Ok(Some(items.len()))
    }
}

/// D4: walk the field tree from `/Fields`, take out the leaving widgets and the emptied
/// parents, plan the container, `/CO` and catalog edits. An emptied parent in `staying`
/// is refused (`annots.widget_kids`).
fn fields(
    doc: &Document,
    root: ObjId,
    widgets: &BTreeSet<ObjId>,
    staying: &BTreeSet<ObjId>,
    edits: &mut BTreeMap<ObjId, Vec<Edit>>,
    catalog: &mut Vec<Edit>,
    report: &mut Unlinked,
) -> Result<(), Error> {
    // `/AcroForm`: holder and path of its dictionary.
    let (acro_holder, acro_path, acro): (ObjId, Vec<&'static [u8]>, Dict) =
        match doc.catalog().get(b"AcroForm") {
            Some(Object::Ref(id)) => {
                let id = end_or(doc, *id)?;
                match doc.get(id)? {
                    Some(parsed) => match &parsed.body {
                        Body::Object(Object::Dict(dict)) => (id, Vec::new(), dict.clone()),
                        _ => return Ok(()),
                    },
                    None => return Ok(()),
                }
            }
            Some(Object::Dict(dict)) => (root, vec![b"AcroForm".as_slice()], dict.clone()),
            _ => return Ok(()),
        };
    let mut path = acro_path.clone();
    path.push(b"Fields");
    let mut tree = Tree::default();
    let mut stack: Vec<ObjId> = Vec::new();
    let top = acro.get(b"Fields");
    let place = place_of(doc, top, acro_holder, path)?;
    if tree.register(doc, top, place, None, &mut stack)?.is_none() {
        return Ok(());
    }
    // Explicit stack, each object once: a cycle or a second listing is not walked again.
    let mut seen = BTreeSet::new();
    let mut refused = None;
    let mut found = BTreeSet::new();
    while let Some(node) = stack.pop() {
        if !seen.insert(node) {
            continue;
        }
        let Some(parsed) = doc.get(node)? else {
            continue;
        };
        let Body::Object(Object::Dict(dict)) = &parsed.body else {
            continue;
        };
        let kids = dict.get(b"Kids");
        let place = place_of(doc, kids, node, vec![b"Kids"])?;
        let count = tree.register(doc, kids, place, Some(node), &mut stack)?;
        if widgets.contains(&node) {
            found.insert(node);
            if count.is_some_and(|count| count > 0) {
                refused = Some(refused.map_or(node, |other: ObjId| other.min(node)));
            }
        }
    }
    let containers = tree.containers;
    if let Some(widget) = refused {
        return Err(error(
            ErrorKind::Unsupported,
            "annots.widget_kids",
            Some(widget),
            format!(
                "widget {} {} also has a non-empty /Kids: removing it would take its kids \
                 out of the form field tree (ISO 32000-2 §12.7.4.1)",
                widget.num, widget.r#gen
            ),
        ));
    }
    // Taken-out set R, bottom-up: a container whose every entry is a reference in R
    // empties its owners. Counts per container, one decrement per entry.
    let mut left: Vec<usize> = containers
        .iter()
        .map(|container| container.refs.len() + container.others)
        .collect();
    let mut entries: BTreeMap<ObjId, Vec<usize>> = BTreeMap::new();
    for (at, container) in containers.iter().enumerate() {
        for (_, end) in &container.refs {
            entries.entry(*end).or_default().push(at);
        }
    }
    let mut taken: BTreeSet<ObjId> = found.clone();
    let mut work: Vec<ObjId> = found.into_iter().collect();
    let mut emptied_fields = false;
    let mut kept_widget = None;
    while let Some(child) = work.pop() {
        for at in entries.get(&child).map_or(&[][..], Vec::as_slice) {
            let Some(count) = left.get_mut(*at) else {
                continue;
            };
            *count = count.saturating_sub(1);
            if *count != 0 {
                continue;
            }
            for owner in containers.get(*at).map_or(&[][..], |c| c.owners.as_slice()) {
                match owner {
                    None => emptied_fields = true,
                    Some(node) => {
                        if staying.contains(node) {
                            kept_widget =
                                Some(kept_widget.map_or(*node, |other: ObjId| other.min(*node)));
                        }
                        if taken.insert(*node) {
                            work.push(*node);
                        }
                    }
                }
            }
        }
    }
    if let Some(widget) = kept_widget {
        return Err(error(
            ErrorKind::Unsupported,
            "annots.widget_kids",
            Some(widget),
            format!(
                "annotation {} {} stays in a page's /Annots while every entry of its /Kids \
                 leaves: taking it out of the form field tree would leave a staying widget \
                 without its field (ISO 32000-2 §12.7.4.1)",
                widget.num, widget.r#gen
            ),
        ));
    }
    if taken.is_empty() {
        return Ok(());
    }
    report.fields = taken.iter().copied().collect();
    if emptied_fields {
        report.acroform_removed = true;
        report.warnings = removal_warnings(doc, &acro);
        catalog.push(Edit::Key {
            path: Vec::new(),
            key: b"AcroForm",
        });
        return Ok(());
    }
    for container in &containers {
        let kept = container
            .owners
            .iter()
            .any(|owner| owner.is_none_or(|node| !taken.contains(&node)));
        let gone: BTreeSet<ObjId> = container
            .refs
            .iter()
            .filter(|(_, end)| taken.contains(end))
            .map(|(id, _)| *id)
            .collect();
        if kept && !gone.is_empty() {
            push(
                edits,
                catalog,
                root,
                container.holder,
                Edit::Refs {
                    path: container.path.clone(),
                    gone,
                },
            );
        }
    }
    // `/CO` (table 224): loses the nodes taken out; emptied — the key leaves.
    let mut path = acro_path.clone();
    path.push(b"CO");
    let order = acro.get(b"CO");
    let found = match order {
        Some(order) => array(doc, order)?,
        None => None,
    };
    if let Some((holder, path)) = place_of(doc, order, acro_holder, path)?
        && let Some(items) = found.as_ref().and_then(items_of)
    {
        let gone: BTreeSet<ObjId> = ends(doc, items)?
            .into_iter()
            .filter(|(_, end)| taken.contains(end))
            .map(|(id, _)| id)
            .collect();
        let emptied = items
            .iter()
            .all(|item| item.as_ref_id().is_some_and(|id| gone.contains(&id)));
        if !gone.is_empty() {
            let one = if emptied {
                Edit::Key {
                    path: acro_path,
                    key: b"CO",
                }
            } else {
                Edit::Refs { path, gone }
            };
            let at = if emptied { acro_holder } else { holder };
            push(edits, catalog, root, at, one);
        }
    }
    Ok(())
}

/// Add an edit of `holder`: the catalog's go to `catalog` (written last).
fn push(
    edits: &mut BTreeMap<ObjId, Vec<Edit>>,
    catalog: &mut Vec<Edit>,
    root: ObjId,
    holder: ObjId,
    one: Edit,
) {
    if holder == root {
        catalog.push(one);
    } else {
        edits.entry(holder).or_default().push(one);
    }
}

/// Apply one edit to the holder's value in the transaction; a missing place is skipped.
fn apply(put: &mut Put, one: &Edit) {
    match put {
        Put::Object(object) => at_path(object, one.path(), one),
        Put::Stream { dict, .. } => {
            let mut object = Object::Dict(std::mem::take(dict));
            at_path(&mut object, one.path(), one);
            if let Object::Dict(back) = object {
                *dict = back;
            }
        }
    }
}

/// Apply `one` to the value at `path` (dictionary keys); the key keeps its place.
fn at_path(object: &mut Object, path: &[&'static [u8]], one: &Edit) {
    let Some((key, rest)) = path.split_first() else {
        match (one, object) {
            (Edit::Refs { gone, .. }, Object::Array(items)) => {
                items.retain(|item| item.as_ref_id().is_none_or(|id| !gone.contains(&id)));
            }
            (Edit::Key { key, .. }, Object::Dict(dict)) => {
                dict.remove(key);
            }
            _ => {}
        }
        return;
    };
    let Object::Dict(dict) = object else {
        return;
    };
    let Some(mut inner) = dict.get(key).cloned() else {
        return;
    };
    at_path(&mut inner, rest, one);
    dict.insert(Name::new(*key), inner);
}
