//! A page list of the first input that goes back (`3,even:4-`: 3, 2) or takes a page again
//! (`1-3,5-`: 1, 2, 3, 3). The output document is that of the input with the pages of the
//! longest rising start of the list kept in place; the pages after that start come here.
//!
//! A page the output does not have yet is moved (D2): its object keeps its number, so whatever
//! leads to it still does. A page it has is copied (D3) with its annotations, for a dictionary of
//! an annotation "shall be referenced from the Annots array of only one page" (ISO 32000-2,
//! 12.5.2), and with its fields under names of their own (D4). The rest of the document leads to
//! the first of the two.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_model::page_tree::{Inheritable, InsertPlace, PageTree, TreeEntry, rect_object};
use ifpdf_model::{Body, Dict, Document, Error, ErrorKind, Name, ObjId, Object, Put, StreamData};

use super::join::fields::{self, FieldCopy};
use super::join::{Pages, copies, names};
use super::links;

/// How many pages of the list stand before the first one that does not rise.
pub(crate) fn rise(numbers: &[usize]) -> usize {
    numbers
        .chunk_by(|a, b| a < b)
        .next()
        .map_or(0, <[usize]>::len)
}

/// The pages of the list after its rising start, in their order.
pub(crate) struct Rest {
    pages: Vec<Page>,
}

struct Page {
    id: ObjId,
    taken: Taken,
    /// The output has the page object already.
    again: bool,
}

/// What a page takes for its inheritable attributes (ISO 32000-2 §7.7.3.4, Table 31).
struct Taken {
    /// The attributes of which the page has no entry that counts, with what the nodes above it give.
    above: Vec<(Inheritable, Option<Object>)>,
    /// The media box, for a page whose new node gives a crop box and its old ones did not.
    media: Option<Object>,
}

const ATTRIBUTES: [Inheritable; 4] = [
    Inheritable::Resources,
    Inheritable::MediaBox,
    Inheritable::CropBox,
    Inheritable::Rotate,
];

/// The entries from the root of the tree down to page `number`.
fn path(tree: &PageTree<'_>, number: usize) -> Vec<TreeEntry> {
    let mut left = number;
    let mut stack = vec![(tree.root(), 0)];
    let mut path = Vec::new();
    while let Some((entry, depth)) = stack.pop() {
        path.truncate(depth);
        path.push(entry);
        if tree.is_node(entry) {
            let from = stack.len();
            stack.extend(tree.kids(entry).map(|kid| (kid, depth + 1)));
            if let Some(kids) = stack.get_mut(from..) {
                kids.reverse();
            }
            continue;
        }
        left -= 1;
        if left == 0 {
            return path;
        }
    }
    Vec::new()
}

impl Taken {
    /// Read before the nodes above the page leave the tree.
    fn read(doc: &Document, number: usize) -> Result<Taken, Error> {
        let tree = doc.page_tree();
        let path = path(&tree, number);
        // A page kept in place is not refused for a box, nor is this one: the values then go over
        // as they lie.
        let page = doc.page(number).and_then(Result::ok);
        let media = page.as_ref().map(|page| rect_object(&page.media_box()));
        let media = media.transpose()?;
        let mut above = Vec::new();
        for key in ATTRIBUTES {
            let Some((leaf, nodes)) = path.split_last() else {
                break;
            };
            if tree.holds(*leaf, key) {
                continue;
            }
            let value = match nodes.iter().rev().find(|node| tree.holds(**node, key)) {
                Some(node) => match (&page, key) {
                    (Some(page), Inheritable::Rotate) => {
                        Some(Object::Int(i64::from(page.rotate())))
                    }
                    _ => tree.value(*node, key)?,
                },
                None => match key {
                    Inheritable::Resources => Some(Object::Dict(Dict::default())),
                    Inheritable::MediaBox => media.clone(),
                    Inheritable::CropBox | Inheritable::Rotate => None,
                },
            };
            above.push((key, value));
        }
        Ok(Taken { above, media })
    }

    /// Write the attributes into the page dictionary, which goes to `place`: what the page took
    /// from nowhere must not come from the new node.
    fn write(&self, page: &mut Dict, place: &InsertPlace) {
        for (key, value) in &self.above {
            let value = value.clone().or_else(|| match key {
                Inheritable::CropBox if place.crop_given() => self.media.clone(),
                Inheritable::Rotate if place.rotate_given() => Some(Object::Int(0)),
                _ => None,
            });
            page.remove(key.name().as_bytes());
            if let Some(value) = value {
                page.insert(Name::new(key.name()), value);
            }
        }
        page.insert(Name::new("Parent"), Object::Ref(place.node()));
    }

    /// The `/Resources` of the page `page`.
    fn resources<'a>(&'a self, page: &'a Dict) -> Option<&'a Object> {
        let above = self.above.iter();
        let mut above = above.filter(|(key, _)| *key == Inheritable::Resources);
        match above.next() {
            Some((_, value)) => value.as_ref(),
            None => page.get(b"Resources"),
        }
    }
}

/// What came with the pages taken again.
#[derive(Default)]
pub(crate) struct Copied {
    /// The text of `pdfwrite.join_fields`.
    pub fields: Option<String>,
    /// `/XFA` or `/NeedsRendering` went.
    pub form: bool,
}

impl Rest {
    /// The pages `rest` of the list, which `rise` is the start of, read before any page leaves.
    pub fn read(doc: &Document, rise: &[usize], rest: &[usize]) -> Result<Rest, Error> {
        let object = |number: usize| -> Result<ObjId, Error> {
            let page = doc.page_value(number).transpose()?;
            page.and_then(|page| page.id()).ok_or_else(|| {
                Error::new(
                    ErrorKind::Unsupported,
                    format!("page {number} is no object of its own"),
                )
            })
        };
        if rest.is_empty() {
            return Ok(Rest { pages: Vec::new() });
        }
        let mut there = BTreeSet::new();
        for number in rise {
            there.insert(object(*number)?);
        }
        let pages = rest.iter().map(|&number| {
            let id = object(number)?;
            Ok(Page {
                id,
                taken: Taken::read(doc, number)?,
                again: !there.insert(id),
            })
        });
        Ok(Rest {
            pages: pages.collect::<Result<_, Error>>()?,
        })
    }

    /// Put the pages the output does not have behind its last one, in the order of the list.
    pub fn moved(&self, doc: &mut Document) -> Result<(), Error> {
        for page in self.pages.iter().filter(|page| !page.again) {
            doc.insert_with(doc.page_count() + 1, |batch, place| {
                batch.edit(page.id, |put| {
                    if let Put::Object(Object::Dict(dict)) = put {
                        page.taken.write(dict, place);
                    }
                    Ok(())
                })?;
                Ok(vec![page.id])
            })?;
        }
        Ok(())
    }
    /// Copy the pages the output has already, each to its place in the list; `before`: the pages
    /// of the list before these.
    pub fn copies(&self, doc: &mut Document, before: usize) -> Result<Copied, Error> {
        let mut out = Copied::default();
        let again = self.pages.iter().enumerate().filter(|(_, page)| page.again);
        let again: Vec<(usize, &Page)> = again.map(|(at, page)| (before + at + 1, page)).collect();
        if again.is_empty() {
            return Ok(out);
        }
        let mut numbers = BTreeMap::new();
        for number in 1..=doc.page_count() {
            if let Some(id) = doc
                .page_value(number)
                .transpose()?
                .and_then(|page| page.id())
            {
                numbers.entry(id).or_insert(number);
            }
        }
        let copied = again.iter().filter_map(|(_, page)| numbers.get(&page.id));
        let copied: Vec<usize> = copied.copied().collect();
        let selected = Pages::new(doc, &copied);
        fields::objects(doc, &selected)?;
        let source = fields::Source::read(doc, &selected, &BTreeSet::new())?;
        // Each once more than it is copied: the first one is in the output already.
        let once: BTreeSet<usize> = copied.iter().copied().collect();
        let all: Vec<usize> = once.into_iter().chain(copied).collect();
        copies::weigh(doc, &all, &source, doc.store().limits().file_bytes)?;
        let mut form = None;
        let mut names = fields::Again::default();
        for (k, (place, page)) in again.into_iter().enumerate() {
            let mut copy = PageCopy::read(doc, page)?;
            let nodes = source.chains(&copy.widgets);
            let mut nodes_copied = BTreeMap::new();
            if !nodes.is_empty() {
                for id in &nodes {
                    copy.give(*id);
                }
                let form = match &mut form {
                    Some(form) => form,
                    None => {
                        let mut new = fields::Output::new(doc)?;
                        if source.has_names() {
                            new.reserve(&links::unknown_names(doc)?.fields);
                        }
                        form.insert(new)
                    }
                };
                nodes_copied = names.take(&source, form, &nodes, &copy.ids, k);
            }
            copy.write(doc, place, page, &nodes_copied)?;
        }
        out.fields = names.line();
        if let Some(form) = form.filter(|_| names.copied) {
            let needs = doc.catalog().contains_key(b"NeedsRendering");
            let xfa = doc.batch(|batch| {
                if needs {
                    names::set_catalog(batch, "NeedsRendering", None)?;
                }
                form.write(batch, true)
            })?;
            out.form = xfa || needs;
        }
        Ok(out)
    }
}

/// A page taken again, before the write.
struct PageCopy {
    dict: Dict,
    /// The items of `/Annots`; `None`: it is no array.
    items: Option<Vec<Object>>,
    /// The widgets among them.
    widgets: Vec<ObjId>,
    /// The annotations among them.
    notes: BTreeSet<ObjId>,
    /// The copies by the originals: the page, the annotations, the fields.
    ids: BTreeMap<ObjId, ObjId>,
    /// The originals in the order of the numbers of their copies.
    order: Vec<ObjId>,
    next: ObjId,
}

impl PageCopy {
    fn read(doc: &Document, page: &Page) -> Result<PageCopy, Error> {
        let dict = names::dict(doc, Some(&Object::Ref(page.id)))?.unwrap_or_default();
        let items = names::look(doc, dict.get(b"Annots"), |annots| match annots {
            Object::Array(items) => Some(items.clone()),
            _ => None,
        })?;
        let mut out = PageCopy {
            dict,
            items: items.flatten(),
            widgets: Vec::new(),
            notes: BTreeSet::new(),
            ids: BTreeMap::new(),
            order: Vec::new(),
            next: doc.store().next_id(),
        };
        out.give(page.id);
        for item in out.items.clone().into_iter().flatten() {
            let Some(id) = names::end(doc, &item)? else {
                continue;
            };
            let widget = names::look(doc, Some(&item), |item| {
                item.as_dict()
                    .map(|item| names::is(doc, item.get(b"Subtype"), b"Widget"))
            })?;
            let Some(widget) = widget.flatten().transpose()? else {
                continue;
            };
            if id != page.id && out.notes.insert(id) {
                out.give(id);
                if widget {
                    out.widgets.push(id);
                }
            }
        }
        Ok(out)
    }

    /// The object `id` gets a copy, if it has none.
    fn give(&mut self, id: ObjId) {
        if self.ids.contains_key(&id) {
            return;
        }
        let at = u32::try_from(self.order.len()).unwrap_or(u32::MAX);
        let copy = ObjId::new(self.next.num.saturating_add(at), 0);
        self.ids.insert(id, copy);
        self.order.push(id);
    }

    /// The value with the copies in place of the originals.
    fn led(&self, doc: &Document, value: &Object) -> Result<Object, Error> {
        Ok(match value {
            Object::Ref(id) => {
                let end = match self.ids.contains_key(id) {
                    true => Some(*id),
                    // One that does not read stays as it is.
                    false => names::end(doc, value).unwrap_or_default(),
                };
                let copy = end.and_then(|end| self.ids.get(&end));
                copy.map_or_else(|| value.clone(), |copy| Object::Ref(*copy))
            }
            Object::Array(items) => {
                let items = items.iter().map(|item| self.led(doc, item));
                Object::Array(items.collect::<Result<_, Error>>()?)
            }
            Object::Dict(dict) => {
                let pairs = dict.iter();
                let pairs = pairs.map(|(key, value)| Ok((key.clone(), self.led(doc, value)?)));
                Object::Dict(Dict::from_pairs(pairs.collect::<Result<_, Error>>()?)?)
            }
            value => value.clone(),
        })
    }

    /// The copy of an annotation of the copy `page`, or of a field above a widget (`None`).
    fn note(
        &self,
        doc: &Document,
        dict: &Dict,
        field: Option<&FieldCopy>,
        page: Option<ObjId>,
    ) -> Result<Object, Error> {
        let mut pairs = Vec::with_capacity(dict.len());
        for (key, value) in dict.iter() {
            let value = match (key.as_bytes(), page) {
                (b"StructParent", _) => None,
                (b"P", Some(page)) => Some(Object::Ref(page)),
                (key, _) => match field.and_then(|field| field.entry(key)) {
                    Some(own) => own,
                    None => Some(self.led(doc, value)?),
                },
            };
            pairs.extend(value.map(|value| (key.clone(), value)));
        }
        Ok(Object::Dict(Dict::from_pairs(pairs)?))
    }

    fn write(
        self,
        doc: &mut Document,
        place: usize,
        page: &Page,
        nodes: &BTreeMap<ObjId, FieldCopy>,
    ) -> Result<(), Error> {
        let own = self.ids.get(&page.id).copied();
        let mut new = Vec::with_capacity(self.order.len());
        for id in self.order.iter().filter(|id| **id != page.id) {
            let dict = names::dict(doc, Some(&Object::Ref(*id)))?.unwrap_or_default();
            let on_page = own.filter(|_| self.notes.contains(id));
            new.push(Put::Object(self.note(
                doc,
                &dict,
                nodes.get(id),
                on_page,
            )?));
        }
        let mut pairs = Vec::with_capacity(self.dict.len());
        for (key, value) in self.dict.iter() {
            let value = match (key.as_bytes(), &self.items) {
                // Each names the page from one place outside it (14.7.5.4, 12.4.3, 14.12).
                (b"StructParents" | b"B" | b"DPart" | b"Parent", _) => continue,
                (b"Annots", Some(items)) => {
                    let items = items.iter().map(|item| match item {
                        Object::Dict(dict) => self.note(doc, dict, None, own),
                        item => self.led(doc, item),
                    });
                    Object::Array(items.collect::<Result<_, Error>>()?)
                }
                _ => self.led(doc, value)?,
            };
            pairs.push((key.clone(), value));
        }
        let mut dict = Dict::from_pairs(pairs)?;
        let mut resources = None;
        if doc.catalog().contains_key(b"StructTreeRoot")
            && let Some(value) = page.taken.resources(&dict)
        {
            let from = u32::try_from(self.order.len()).unwrap_or(u32::MAX);
            let forms = Forms::read(doc, value, self.next.num.saturating_add(from));
            if !forms.copies.is_empty() {
                resources = Some(forms.lead(Kind::Resources, value));
                for id in &forms.order {
                    new.extend(forms.copy(doc, *id)?);
                }
            }
        }
        doc.insert_with(place, |batch, place| {
            page.taken.write(&mut dict, place);
            if let Some(resources) = resources {
                dict.insert(Name::new("Resources"), resources);
            }
            debug_assert_eq!(Some(batch.next_id()), own);
            let id = batch.add(Put::Object(Object::Dict(dict)))?;
            for value in new {
                batch.add(value)?;
            }
            Ok(vec![id])
        })?;
        Ok(())
    }
}

/// What an object below `/Resources` is.
#[derive(Clone, Copy)]
enum Kind {
    Resources,
    /// The `/XObject` of resources.
    XObjects,
    Form,
}

/// The forms below the resources of a page that stand in the structure by `/StructParents`, with
/// the objects that lead to them. A form painted again is not of the structure there: it "shall be
/// incorporated into the document's logical structure only by the first method" (ISO 32000-2,
/// 14.7.5.2).
struct Forms {
    kinds: BTreeMap<ObjId, Kind>,
    copies: BTreeMap<ObjId, ObjId>,
    /// The originals in the order of the numbers of their copies.
    order: Vec<ObjId>,
}

impl Forms {
    /// `next`: the number of the first copy.
    fn read(doc: &Document, resources: &Object, next: u32) -> Forms {
        let mut out = Forms {
            kinds: BTreeMap::new(),
            copies: BTreeMap::new(),
            order: Vec::new(),
        };
        // What leads to an object; the walk has its own stack, so a loop or a deep nest ends.
        let mut above: BTreeMap<ObjId, Vec<ObjId>> = BTreeMap::new();
        let mut found = Vec::new();
        let mut queue = vec![(None, Kind::Resources, resources.clone())];
        while let Some((mut from, kind, value)) = queue.pop() {
            // What does not read leads to no form.
            let end = names::end(doc, &value).unwrap_or_default();
            if let Some(id) = end {
                if let Some(from) = from {
                    above.entry(id).or_default().push(from);
                }
                if out.kinds.contains_key(&id) {
                    continue;
                }
                out.kinds.insert(id, kind);
                from = Some(id);
            }
            let next = |dict: &Dict, key: &[u8], kind| {
                let value = dict.get(key).cloned();
                value.map(|value| (from, kind, value)).into_iter()
            };
            match kind {
                Kind::Form => {
                    let form = end.and_then(|id| doc.get(id).ok().flatten());
                    if let Some(Body::Stream(form)) = form.as_deref().map(|form| &form.body)
                        && names::is(doc, form.dict.get(b"Subtype"), b"Form").unwrap_or(false)
                    {
                        let parents = form.dict.get(b"StructParents");
                        if parents.is_some_and(|parents| *parents != Object::Null) {
                            found.extend(end);
                        }
                        queue.extend(next(&form.dict, b"Resources", Kind::Resources));
                    }
                }
                Kind::Resources => {
                    let dict = names::look(doc, Some(&value), |value| {
                        value
                            .as_dict()
                            .map(|dict| next(dict, b"XObject", Kind::XObjects))
                    });
                    queue.extend(dict.unwrap_or_default().flatten().into_iter().flatten());
                }
                Kind::XObjects => {
                    let forms = names::look(doc, Some(&value), |value| {
                        let forms = value.as_dict().into_iter().flat_map(Dict::iter);
                        let forms = forms.map(|(_, form)| (from, Kind::Form, form.clone()));
                        forms.collect::<Vec<_>>()
                    });
                    queue.extend(forms.unwrap_or_default().unwrap_or_default());
                }
            }
        }
        while let Some(id) = found.pop() {
            if !out.copies.contains_key(&id) {
                let at = u32::try_from(out.order.len()).unwrap_or(u32::MAX);
                out.copies
                    .insert(id, ObjId::new(next.saturating_add(at), 0));
                out.order.push(id);
                found.extend(above.remove(&id).unwrap_or_default());
            }
        }
        out
    }

    /// The value with the copies in place of the originals.
    fn lead(&self, kind: Kind, value: &Object) -> Object {
        match value {
            Object::Ref(id) => Object::Ref(self.copies.get(id).copied().unwrap_or(*id)),
            Object::Dict(dict) => Object::Dict(self.dict(kind, dict)),
            value => value.clone(),
        }
    }

    fn dict(&self, kind: Kind, dict: &Dict) -> Dict {
        let mut out = dict.clone();
        for (key, value) in dict.iter() {
            let below = match (kind, key.as_bytes()) {
                (Kind::Form, b"Resources") => Kind::Resources,
                (Kind::Resources, b"XObject") => Kind::XObjects,
                (Kind::XObjects, _) => Kind::Form,
                _ => continue,
            };
            out.insert(key.clone(), self.lead(below, value));
        }
        if matches!(kind, Kind::Form) {
            out.remove(b"StructParents");
        }
        out
    }

    /// The copy of the object `id`; the data of a form are the same buffer.
    fn copy(&self, doc: &Document, id: ObjId) -> Result<Option<Put>, Error> {
        let kind = self.kinds.get(&id).copied().unwrap_or(Kind::Form);
        let parsed = doc.get(id)?;
        Ok(parsed.as_deref().map(|parsed| match &parsed.body {
            Body::Stream(stream) => Put::Stream {
                dict: self.dict(kind, &stream.dict),
                data: StreamData::Encoded(stream.data.clone()),
            },
            Body::Object(value) => Put::Object(self.lead(kind, value)),
        }))
    }
}
