//! Form fields (ISO 32000-2 §12.7) of joined inputs: every widget of a selected page with its
//! chain of `/Parent`, under a name no other file has, and one `/AcroForm`.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_model::transfer_steps::{Done, PagesStep, Rewriter};
use ifpdf_model::{Batch, Dict, Document, Error, ErrorKind, Name, ObjId, Object, Put, text};

use super::digest::{Digests, Sum};
use super::names::{self, deref};
use super::{Added, Pages};

/// A `/DA` over this many bytes is written once, as an object of its own (D13).
const LONG: usize = 127;

/// The categories of resources (Table 34): one dictionary of `/DR` is not more of them (D13).
const CATEGORIES: usize = 8;

/// The categories of `/DR` whose names stand in `/DA`, with the operators that take them.
const NAMED: [(&[u8], &[&[u8]]); 3] = [
    (b"Font", &[b"Tf"]),
    (b"ColorSpace", &[b"cs", b"CS"]),
    (b"ExtGState", &[b"gs"]),
];

/// New names of an input's `/DR` entries by the category.
type Renamed = BTreeMap<Vec<u8>, BTreeMap<Vec<u8>, Vec<u8>>>;

/// An entry of `/DR`: category, name, value.
type Entry<V = Object> = (Vec<u8>, Vec<u8>, V);

/// A field or a widget.
#[derive(Debug, Default)]
struct Node {
    parent: Option<ObjId>,
    kids: Vec<ObjId>,
}

/// A `/T`. Many fields may share one by reference: it is read once and written once (D13).
#[derive(Debug)]
struct Title {
    text: Vec<u8>,
    by_reference: bool,
}

/// The form of an input.
#[derive(Debug, Default)]
pub(crate) struct Source {
    form: Option<Dict>,
    nodes: BTreeMap<ObjId, Node>,
    /// The nodes in the order of the walk, a parent before its children.
    order: Vec<ObjId>,
    /// Those `/Fields` names.
    roots: Vec<ObjId>,
    /// What comes along: k = 1.
    pub carried: BTreeSet<ObjId>,
    /// The first nodes with a name from the roots down: their `/T` in `titles`.
    named: BTreeMap<ObjId, usize>,
    titles: Vec<Title>,
    /// A selected page has a `FreeText`, whose `/DA` looks into `/DR`.
    free: bool,
    pub broken: bool,
}

/// The items of `/Annots` of page `n` by their objects; nothing of a page or an array in `seen`.
fn on_page(doc: &Document, n: usize, seen: &mut BTreeSet<ObjId>) -> Result<Vec<ObjId>, Error> {
    let Some(page) = doc.page_value(n) else {
        return Ok(Vec::new());
    };
    let page = page?;
    if page.id().is_some_and(|id| !seen.insert(id)) {
        return Ok(Vec::new());
    }
    let items = names::once(doc, page.dict().and_then(|page| page.get(b"Annots")), seen)?
        .unwrap_or_default();
    items
        .iter()
        .filter_map(|item| names::end(doc, item).transpose())
        .collect()
}

/// Pages of `numbers` written directly in `/Kids` become objects of the input's own document, with
/// the other direct pages of their object: a page without a number takes no edit.
pub(crate) fn pages(doc: &mut Document, numbers: &[usize]) -> Result<(), Error> {
    let mut holders = BTreeSet::new();
    for &n in numbers {
        if let Some(page) = doc.page_value(n).transpose()?
            && page.id().is_none()
        {
            holders.insert(page.holder());
        }
    }
    if holders.is_empty() {
        return Ok(());
    }
    let root = doc.store().root();
    doc.batch(|batch| {
        for holder in holders {
            let mut value = names::value_in(batch, Some(&Object::Ref(holder)))?;
            match &mut value {
                // The root of the tree written directly in the catalog.
                Object::Dict(catalog) if Some(holder) == root => {
                    if let Some(mut tree) = catalog.get(b"Pages").cloned() {
                        lift(batch, &mut tree)?;
                        catalog.insert(Name::new("Pages"), tree);
                    }
                }
                value => lift(batch, value)?,
            }
            batch.put(holder, Put::Object(value))?;
        }
        Ok(())
    })?;
    // One array in two nodes: its page now stands twice, and may inherit two values.
    doc.split_repeated_pages().map(drop)
}

/// The direct pages below `node`, a node of the page tree or its `/Kids`, become objects. The
/// nesting is that of a value, which the reader bounds.
fn lift(batch: &mut Batch<'_>, node: &mut Object) -> Result<(), Error> {
    match node {
        Object::Dict(dict) => {
            if let Some(mut kids @ Object::Array(_)) = dict.get(b"Kids").cloned() {
                lift(batch, &mut kids)?;
                dict.insert(Name::new("Kids"), kids);
            }
        }
        Object::Array(items) => {
            for item in items {
                let Object::Dict(dict) = &*item else {
                    continue;
                };
                let kind = names::value_in(batch, dict.get(b"Type"))?;
                if kind.as_name() != Some(b"Page") && dict.contains_key(b"Kids") {
                    lift(batch, item)?;
                } else {
                    *item = Object::Ref(batch.add(Put::Object(item.clone()))?);
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// The annotation `item` gives its `/Subtype`, `Widget`, by reference.
fn widget_by_reference(doc: &Document, item: &Object) -> Result<bool, Error> {
    let subtype = names::look(doc, Some(item), |annotation| {
        annotation.as_dict()?.get(b"Subtype")?.as_ref_id()
    })?;
    names::is(doc, subtype.flatten().map(Object::Ref).as_ref(), b"Widget")
}

/// Widgets written directly in `/Annots` of the selected pages, and fields written directly in
/// `/Fields`, become objects of the input's own document. A widget by its `/Subtype` by reference
/// gets the name itself, so its copy never keeps the reference.
pub(crate) fn objects(doc: &mut Document, pages: &Pages) -> Result<(), Error> {
    let widget = |item: &Object| {
        matches!(item, Object::Dict(d)
            if d.get(b"Subtype").and_then(Object::as_name) == Some(b"Widget"))
    };
    let mut seen = BTreeSet::new();
    // New widgets by their field.
    let mut kids: BTreeMap<ObjId, Vec<Object>> = BTreeMap::new();
    for &n in &pages.numbers {
        let Some(page) = doc.page_value(n) else {
            continue;
        };
        let page = page?;
        let id = page.id();
        let annots = page.dict().and_then(|page| page.get(b"Annots"));
        let holder = annots.map(|annots| names::end(doc, annots)).transpose()?;
        let holder = holder.flatten();
        let Some(at) = holder.or(id).filter(|at| !seen.contains(at)) else {
            continue;
        };
        let mut items = names::once(doc, annots, &mut seen)?.unwrap_or_default();
        seen.insert(at);
        let mut named = BTreeSet::new();
        for item in &mut items {
            if !widget_by_reference(doc, item)? {
                continue;
            }
            if let Object::Dict(d) = item {
                d.insert(Name::new("Subtype"), Object::Name(Name::new("Widget")));
            } else {
                named.extend(names::end(doc, item)?);
            }
        }
        if !named.is_empty() {
            doc.batch(|batch| {
                named.into_iter().try_for_each(|id| {
                    let widget = Object::Name(Name::new("Widget"));
                    set(batch, id, "Subtype", widget)
                })
            })?;
        }
        if !items.iter().any(widget) {
            continue;
        }
        doc.batch(|batch| {
            for item in items.iter_mut().filter(|item| widget(item)) {
                let id = batch.add(Put::Object(item.clone()))?;
                if let Some(parent) = item.as_dict().and_then(|d| d.get(b"Parent")?.as_ref_id()) {
                    kids.entry(parent).or_default().push(Object::Ref(id));
                }
                *item = Object::Ref(id);
            }
            match holder {
                Some(id) => batch.put(id, Put::Object(Object::Array(items))),
                None => set(batch, at, "Annots", Object::Array(items)),
            }
        })?;
    }
    // Its field names it, as it does every other widget; `/Kids` is written once a field, and one
    // array of many fields goes to the first of them (D13).
    let mut fields: BTreeMap<ObjId, Vec<Object>> = BTreeMap::new();
    for (parent, new) in kids {
        if let Some(field) = names::end(doc, &Object::Ref(parent))? {
            fields.entry(field).or_default().extend(new);
        }
    }
    let mut arrays = BTreeSet::new();
    let mut lists = Vec::new();
    for (field, new) in fields {
        let kids = names::look(doc, Some(&Object::Ref(field)), |field| {
            let kids = field.as_dict().and_then(|field| field.get(b"Kids"));
            match names::look(doc, kids, |kids| matches!(kids, Object::Array(_))) {
                Ok(Some(true)) => names::once(doc, kids, &mut arrays),
                // What does not read is told by [`Source::read`].
                _ => Ok(None),
            }
        })?;
        if let Some(mut kids) = kids.transpose()?.flatten() {
            kids.extend(new);
            lists.push((field, kids));
        }
    }
    if !lists.is_empty() {
        doc.batch(|batch| {
            lists
                .into_iter()
                .try_for_each(|(field, kids)| set(batch, field, "Kids", Object::Array(kids)))
        })?;
    }
    // What does not read is told by [`Source::read`].
    let Ok(Some(form)) = names::dict(doc, doc.catalog().get(b"AcroForm")) else {
        return Ok(());
    };
    if let Ok(Some(Object::Array(mut items))) = deref(doc, form.get(b"Fields"))
        && items.iter().any(|item| matches!(item, Object::Dict(_)))
    {
        doc.batch(|batch| {
            for item in &mut items {
                if matches!(item, Object::Dict(_)) {
                    *item = Object::Ref(batch.add(Put::Object(item.clone()))?);
                }
            }
            let mut form = form;
            form.insert(Name::new("Fields"), Object::Array(items));
            names::set_catalog(batch, "AcroForm", Some(Object::Dict(form)))
        })?;
    }
    Ok(())
}

fn set(batch: &mut Batch<'_>, id: ObjId, key: &str, value: Object) -> Result<(), Error> {
    batch.edit(id, |put| {
        if let Put::Object(Object::Dict(d)) = put {
            d.insert(Name::new(key), value);
        }
        Ok(())
    })
}

impl Source {
    pub fn xfa(&self) -> bool {
        self.form
            .as_ref()
            .is_some_and(|form| form.contains_key(b"XFA"))
    }

    /// A field comes along under a name.
    pub fn has_names(&self) -> bool {
        !self.named.is_empty()
    }

    /// The field above a widget or a field.
    pub fn parent(&self, id: ObjId) -> Option<ObjId> {
        #[cfg(test)]
        names::steps::add(1);
        self.nodes.get(&id).and_then(|node| node.parent)
    }

    /// The fields `widgets` belong to, and they themselves.
    pub fn chains(&self, widgets: &[ObjId]) -> BTreeSet<ObjId> {
        let mut out = BTreeSet::new();
        for widget in widgets {
            let mut at = Some(*widget).filter(|id| self.nodes.contains_key(id));
            while let Some(id) = at
                && out.insert(id)
            {
                at = self.parent(id);
            }
        }
        out
    }

    /// The fields of the input and which of them come along: none of the widgets `gone`.
    pub fn read(doc: &Document, pages: &Pages, gone: &BTreeSet<ObjId>) -> Result<Source, Error> {
        let form = names::dict(doc, doc.catalog().get(b"AcroForm"));
        let mut out = Source {
            broken: form.is_err(),
            form: form.unwrap_or_default(),
            ..Source::default()
        };
        // The `/Kids` read, in the tree and outside it.
        let mut lists = BTreeSet::new();
        if let Some(form) = &out.form {
            let fields = deref(doc, form.get(b"Fields"));
            out.broken = fields.is_err();
            let mut stack: Vec<(Option<ObjId>, Object)> = Vec::new();
            if let Ok(Some(Object::Array(items))) = fields {
                stack.extend(items.into_iter().rev().map(|item| (None, item)));
            }
            while let Some((parent, at)) = stack.pop() {
                let id = match names::end(doc, &at) {
                    Ok(Some(id)) => id,
                    // A loop or `null`.
                    Ok(None) if matches!(at, Object::Ref(_) | Object::Null) => continue,
                    _ => {
                        out.broken = true;
                        continue;
                    }
                };
                // Before the read: many items may lead to one large field (D13).
                if out.nodes.contains_key(&id) {
                    out.broken = true;
                    continue;
                }
                let read = |value: &Object| match value {
                    Object::Dict(dict) => {
                        #[cfg(test)]
                        names::steps::add(dict.len());
                        Ok(dict.clone())
                    }
                    value => Err(matches!(value, Object::Null)),
                };
                let dict = match names::look(doc, Some(&at), read) {
                    Ok(Some(Ok(dict))) => dict,
                    Ok(None | Some(Err(true))) => continue,
                    _ => {
                        out.broken = true;
                        continue;
                    }
                };
                out.nodes.insert(
                    id,
                    Node {
                        parent,
                        kids: Vec::new(),
                    },
                );
                out.order.push(id);
                match parent.and_then(|p| out.nodes.get_mut(&p)) {
                    Some(parent) => parent.kids.push(id),
                    None => out.roots.push(id),
                }
                let kids = out.kids(doc, &dict, &mut lists);
                stack.extend(kids.into_iter().rev().map(|kid| (Some(id), kid)));
            }
        }
        let mut arrays = BTreeSet::new();
        let mut shown = Vec::new();
        let mut met = BTreeSet::new();
        for &n in &pages.numbers {
            for id in on_page(doc, n, &mut arrays)? {
                if !met.insert(id) {
                    continue;
                }
                let dict = names::dict(doc, Some(&Object::Ref(id)))?.unwrap_or_default();
                if names::is(doc, dict.get(b"Subtype"), b"Widget")? {
                    shown.push((id, dict));
                } else if names::is(doc, dict.get(b"Subtype"), b"FreeText")? {
                    out.free = true;
                }
            }
        }
        let shown_ids: BTreeSet<ObjId> = shown.iter().map(|(id, _)| *id).collect();
        // Widgets of the pages left out; a page outside the selection that does not read has none.
        let mut left = gone.clone();
        if !out.nodes.is_empty() {
            for n in (1..=pages.all.len()).filter(|n| !pages.numbers.contains(n)) {
                left.extend(on_page(doc, n, &mut arrays).unwrap_or_default());
            }
        }
        for id in out.order.iter().rev() {
            let node = &out.nodes[id];
            let comes = shown_ids.contains(id)
                || match node.kids.is_empty() {
                    true => !left.contains(id),
                    false => node.kids.iter().any(|kid| out.carried.contains(kid)),
                };
            if comes {
                out.carried.insert(*id);
            }
        }
        // Widgets outside the tree with their chains.
        let depth = doc.store().limits().depth;
        let mut tops = out.roots.clone();
        for (id, dict) in shown {
            let (mut id, mut dict) = (id, dict);
            for _ in 0..depth {
                if out.nodes.contains_key(&id) {
                    break;
                }
                let kids = out.kids(doc, &dict, &mut lists);
                let kids = kids.iter().filter_map(Object::as_ref_id).collect();
                let parent = dict.get(b"Parent").map(|parent| names::end(doc, parent));
                let above = match parent.transpose()?.flatten() {
                    // Read before: many widgets may have one large field (D13).
                    Some(parent) if out.nodes.contains_key(&parent) => {
                        Some((parent, Dict::default()))
                    }
                    Some(parent) => {
                        let above = names::dict(doc, Some(&Object::Ref(parent)))?;
                        above.map(|above| (parent, above))
                    }
                    None => None,
                };
                let parent = above.as_ref().map(|(id, _)| *id);
                out.nodes.insert(id, Node { parent, kids });
                out.order.push(id);
                out.carried.insert(id);
                let Some(above) = above else {
                    tops.push(id);
                    break;
                };
                (id, dict) = above;
            }
        }
        let mut seen = BTreeSet::new();
        let mut known = BTreeMap::new();
        while let Some(id) = tops.pop() {
            if !out.carried.contains(&id) || !seen.insert(id) {
                continue;
            }
            let title = names::look(doc, Some(&Object::Ref(id)), |field| {
                let title = field.as_dict().and_then(|field| field.get(b"T"));
                out.take_title(doc, title, &mut known)
            })?;
            match title.transpose()?.flatten() {
                Some(at) => {
                    out.named.insert(id, at);
                }
                None => tops.extend(out.nodes.get(&id).into_iter().flat_map(|n| &n.kids)),
            }
        }
        Ok(out)
    }

    /// The items of `/Kids`, whose array is in `lists` from now on; one that is there already or
    /// does not read is left out.
    fn kids(&mut self, doc: &Document, dict: &Dict, lists: &mut BTreeSet<ObjId>) -> Vec<Object> {
        let kids = names::once(doc, dict.get(b"Kids"), lists);
        self.broken |= !matches!(kids, Ok(Some(_)));
        kids.ok().flatten().unwrap_or_default()
    }

    /// The place of the string `value` in `titles`; `known`: those by reference, by the object.
    fn take_title(
        &mut self,
        doc: &Document,
        value: Option<&Object>,
        known: &mut BTreeMap<ObjId, Option<usize>>,
    ) -> Result<Option<usize>, Error> {
        let id = value.map(|value| names::end(doc, value)).transpose()?;
        let id = id.flatten();
        if let Some(known) = id.and_then(|id| known.get(&id)) {
            return Ok(*known);
        }
        let at = names::look(doc, value, |value| match value {
            Object::Str(text) => {
                self.titles.push(Title {
                    text: text.clone(),
                    by_reference: id.is_some(),
                });
                Some(self.titles.len() - 1)
            }
            _ => None,
        })?;
        if let Some(id) = id {
            known.insert(id, at.flatten());
        }
        Ok(at.flatten())
    }

    /// The bytes of a `/T` by reference: each copy of the field after the first gets its own.
    pub fn title(&self, id: ObjId) -> u64 {
        let title = self.named.get(&id).and_then(|at| self.titles.get(*at));
        title
            .filter(|title| title.by_reference)
            .map_or(0, |title| title.text.len() as u64)
    }
}

/// The decoded name up to the first PERIOD: the field at the top of the full name.
fn first_part(name: &[u8]) -> String {
    let mut name = text(name);
    if let Some(at) = name.find('.') {
        name.truncate(at);
    }
    name
}

/// `_n` after the first part of the name, in the encoding of the string.
fn suffixed(name: &[u8], n: u32) -> Vec<u8> {
    let suffix = format!("_{n}");
    let (at, suffix) = if name.starts_with(&[0xFE, 0xFF]) {
        let at = name.chunks(2).position(|unit| unit == [0, b'.']);
        let wide = suffix.bytes().flat_map(|b| [0, b]).collect();
        (at.map(|at| 2 * at), wide)
    } else {
        (name.iter().position(|b| *b == b'.'), suffix.into_bytes())
    };
    let at = at.unwrap_or(name.len());
    [&name[..at], &suffix, &name[at..]].concat()
}

/// The names given to the fields of one input.
#[derive(Debug, Default)]
pub(crate) struct Names {
    /// The first part → its number, `None`: it stays.
    parts: BTreeMap<String, Option<u32>>,
    /// The first parts of the input's own names.
    own: BTreeSet<String>,
    fonts: Renamed,
    /// The entries of `/DR` that come along: category, new name, value in the input's terms.
    pub entries: Vec<Entry>,
    /// The first pair of a rename and the count of fields renamed.
    first: Option<(String, String)>,
    count: usize,
}

/// The form of the output.
#[derive(Debug, Default)]
pub(crate) struct Output {
    taken: BTreeSet<String>,
    next: BTreeMap<String, u32>,
    /// The defaults of the form, once there is one.
    form: Option<(Option<Vec<u8>>, i64)>,
    categories: BTreeMap<Vec<u8>, Category>,
    fields: Vec<Object>,
    order: Vec<Object>,
    signatures: i64,
    appearances: bool,
    resources: Vec<Entry>,
    /// The bound of the digests, other than the default.
    bound: Option<usize>,
    /// The first input has fields.
    own_fields: bool,
    changed: bool,
}

/// A category of `/DR` in the output.
#[derive(Debug, Default)]
struct Category {
    names: BTreeSet<Vec<u8>>,
    /// The name under which a value stands, by the digest taken in the value's own input.
    values: BTreeMap<Sum, Vec<u8>>,
    next: BTreeMap<Vec<u8>, u32>,
}

/// The entries of `/DR`: category, name, value.
fn resources(doc: &Document, form: &Dict) -> Result<Vec<Entry>, Error> {
    let mut out = Vec::new();
    let Some(all) = names::dict(doc, form.get(b"DR"))? else {
        return Ok(out);
    };
    let mut opened: BTreeMap<ObjId, usize> = BTreeMap::new();
    for (category, entries) in all.iter() {
        if let Some(id) = names::end(doc, entries)? {
            let times = opened.entry(id).or_default();
            *times += 1;
            if *times > CATEGORIES {
                return Err(Error::new(
                    ErrorKind::Limit,
                    format!("one dictionary is more than {CATEGORIES} categories of /DR of a form"),
                ));
            }
        }
        let Some(entries) = names::dict(doc, Some(entries))? else {
            continue;
        };
        for (name, value) in entries.iter() {
            let key = (category.as_bytes().to_vec(), name.as_bytes().to_vec());
            out.push((key.0, key.1, value.clone()));
        }
    }
    Ok(out)
}

fn defaults(doc: &Document, form: &Dict) -> Result<(Option<Vec<u8>>, i64), Error> {
    Ok((
        match deref(doc, form.get(b"DA"))? {
            Some(Object::Str(da)) => Some(da),
            _ => None,
        },
        deref(doc, form.get(b"Q"))?
            .and_then(|q| q.as_int())
            .unwrap_or(0),
    ))
}

impl Output {
    /// The form of the first input.
    pub fn new(target: &Document) -> Result<Output, Error> {
        Self::bounded(target, None)
    }

    /// `bound`: that of the digests ([`Digests::new`]).
    pub fn bounded(target: &Document, bound: Option<usize>) -> Result<Output, Error> {
        let mut out = Output {
            bound,
            ..Output::default()
        };
        let Some(form) = names::dict(target, target.catalog().get(b"AcroForm"))? else {
            return Ok(out);
        };
        out.form = Some(defaults(target, &form)?);
        let mut digests = Digests::new(target, bound);
        for (category, name, value) in resources(target, &form)? {
            let sum = digests.of(&value);
            let known = out.categories.entry(category).or_default();
            if let Some(sum) = sum {
                known.values.entry(sum).or_insert_with(|| name.clone());
            }
            known.names.insert(name);
        }
        // Fields, arrays and names that many refer to are read once (D13).
        let mut lists = BTreeSet::new();
        let mut stack = names::once(target, form.get(b"Fields"), &mut lists)?.unwrap_or_default();
        out.own_fields = !stack.is_empty();
        let mut seen = BTreeSet::new();
        let mut known = BTreeMap::new();
        while let Some(node) = stack.pop() {
            let id = names::end(target, &node)?;
            if id.is_some_and(|id| !seen.insert(id)) {
                continue;
            }
            let kids = names::look(target, Some(&node), |node| {
                let get = |key| node.as_dict().and_then(|dict| dict.get(key));
                if out.take(target, get(b"T"), &mut known)? {
                    return Ok(None);
                }
                names::once(target, get(b"Kids"), &mut lists)
            })?;
            stack.extend(kids.transpose()?.flatten().unwrap_or_default());
        }
        Ok(out)
    }

    /// The name `title` of a field of the first input is taken; `false`: it is no string.
    /// `known`: what those by reference are, by the object.
    fn take(
        &mut self,
        target: &Document,
        title: Option<&Object>,
        known: &mut BTreeMap<ObjId, bool>,
    ) -> Result<bool, Error> {
        let id = title.map(|title| names::end(target, title)).transpose()?;
        let id = id.flatten();
        if let Some(known) = id.and_then(|id| known.get(&id)) {
            return Ok(*known);
        }
        let part = names::look(target, title, |title| match title {
            Object::Str(name) => Some(first_part(name)),
            _ => None,
        })?;
        let part = part.flatten();
        let named = part.is_some();
        self.taken.extend(part);
        if let Some(id) = id {
            known.insert(id, named);
        }
        Ok(named)
    }

    /// No field of a later input takes a name that an action or a lock of the first input uses.
    pub fn reserve(&mut self, used: &BTreeSet<Vec<u8>>) {
        self.taken.extend(used.iter().map(|name| first_part(name)));
    }

    /// The first free number for `part`, in the output and in the input itself.
    fn free(&mut self, part: &str, own: &BTreeSet<String>) -> u32 {
        let next = self.next.entry(part.to_owned()).or_insert(2);
        loop {
            let n = *next;
            *next = next.saturating_add(1);
            let name = format!("{part}_{n}");
            if n == u32::MAX || !(self.taken.contains(&name) || own.contains(&name)) {
                return n;
            }
        }
    }

    /// The new names of the input's fields and of the entries of its `/DR`.
    pub fn names(&mut self, doc: &Document, source: &Source) -> Result<Names, Error> {
        let titles = source.titles.iter();
        let parts: Vec<String> = titles.map(|title| first_part(&title.text)).collect();
        let mut out = Names {
            own: parts.iter().cloned().collect(),
            ..Names::default()
        };
        // The numbers by the titles: many fields may share a long one.
        let mut numbers: BTreeMap<usize, Option<u32>> = BTreeMap::new();
        for at in source.named.values() {
            let n = match numbers.get(at) {
                Some(n) => *n,
                None => {
                    let part = parts[*at].clone();
                    if !out.parts.contains_key(&part) {
                        let taken = self.taken.contains(&part);
                        let n = taken.then(|| self.free(&part, &out.own));
                        out.parts.insert(part.clone(), n);
                    }
                    let n = out.parts[&part];
                    numbers.insert(*at, n);
                    n
                }
            };
            if let Some(n) = n {
                out.count += 1;
                out.first
                    .get_or_insert_with(|| (parts[*at].clone(), format!("{}_{n}", parts[*at])));
            }
        }
        for (part, n) in &out.parts {
            self.taken.insert(match n {
                Some(n) => format!("{part}_{n}"),
                None => part.clone(),
            });
        }
        if let Some(form) = &source.form
            && (source.free || !source.carried.is_empty())
        {
            let entries = resources(doc, form)?;
            let mut own: BTreeMap<&[u8], BTreeSet<&[u8]>> = BTreeMap::new();
            for (category, name, _) in &entries {
                own.entry(category).or_default().insert(name);
            }
            let mut digests = Digests::new(doc, self.bound);
            for (category, name, value) in &entries {
                let sum = digests.of(value);
                let known = self.categories.entry(category.clone()).or_default();
                let as_name = match sum.and_then(|sum| known.values.get(&sum)) {
                    Some(there) => there.clone(),
                    None => {
                        let mut new = name.clone();
                        while known.names.contains(&new) {
                            let next = known.next.entry(name.clone()).or_insert(2);
                            new = [&name[..], format!("_{next}").as_bytes()].concat();
                            *next += 1;
                            if own[&category[..]].contains(&new[..]) {
                                new.clone_from(name);
                            }
                        }
                        known.names.insert(new.clone());
                        if let Some(sum) = sum {
                            known.values.insert(sum, new.clone());
                        }
                        out.entries
                            .push((category.clone(), new.clone(), value.clone()));
                        new
                    }
                };
                if as_name != *name {
                    out.fonts
                        .entry(category.clone())
                        .or_default()
                        .insert(name.clone(), as_name);
                }
            }
        }
        Ok(out)
    }

    /// The new names of the fields and the defaults of the form, written into the private document.
    pub fn settle(
        &mut self,
        doc: &mut Document,
        source: &Source,
        given: &Names,
        added: &mut Added,
    ) -> Result<(), Error> {
        if let Some((from, to)) = &given.first {
            added.line("pdfwrite.join_fields", renamed(given.count, from, to));
        }
        let own = match &source.form {
            Some(form) => defaults(doc, form)?,
            None => (None, 0),
        };
        let own = (own.0.map(|da| given.appearance(&da).unwrap_or(da)), own.1);
        if source.carried.is_empty() {
            return Ok(());
        }
        let form = self.form.get_or_insert_with(|| own.clone()).clone();
        let mut tops = Vec::new();
        for id in source.order.iter().filter(|id| source.carried.contains(id)) {
            if source.nodes[id].parent.is_none() {
                let dict = names::dict(doc, Some(&Object::Ref(*id)))?.unwrap_or_default();
                tops.push((*id, dict.contains_key(b"DA"), dict.contains_key(b"Q")));
            }
        }
        let lacks = tops.iter().any(|(_, has_da, _)| !has_da);
        let mut da = own.0.filter(|da| lacks && form.0.as_ref() != Some(da));
        doc.batch(|batch| {
            // A name by reference stays one object, whatever the number of its fields (D13).
            let mut renamed: BTreeMap<usize, Option<Object>> = BTreeMap::new();
            for (id, at) in &source.named {
                let new = match renamed.get(at) {
                    Some(known) => known.clone(),
                    None => {
                        let title = &source.titles[*at];
                        let mut new = given.known(&title.text).map(Object::Str);
                        if title.by_reference {
                            if let Some(text) = new {
                                new = Some(Object::Ref(batch.add(Put::Object(text))?));
                            }
                            renamed.insert(*at, new.clone());
                        }
                        new
                    }
                };
                if let Some(new) = new {
                    set(batch, *id, "T", new)?;
                }
            }
            let da = match da.take().map(|da| (da.len() > LONG, Object::Str(da))) {
                Some((true, da)) => Some(Object::Ref(batch.add(Put::Object(da))?)),
                da => da.map(|(_, da)| da),
            };
            for (id, has_da, has_q) in tops {
                if let (false, Some(da)) = (has_da, &da) {
                    set(batch, id, "DA", da.clone())?;
                }
                if !has_q && own.1 != form.1 {
                    set(batch, id, "Q", Object::Int(own.1))?;
                }
            }
            Ok(())
        })
    }
}

impl Names {
    /// A field has a new name.
    pub fn renamed(&self) -> bool {
        self.first.is_some()
    }

    /// The new name of a field of the input; `None`: it stays.
    fn known(&self, name: &[u8]) -> Option<Vec<u8>> {
        let n = (*self.parts.get(&first_part(name))?)?;
        Some(suffixed(name, n))
    }

    /// The new name of a field given as a string in an action or a lock. One the input itself does
    /// not have must not find a field of another file, so it is taken from now on.
    pub fn string(&mut self, name: &[u8], output: &mut Output) -> Option<Vec<u8>> {
        let part = first_part(name);
        if !self.parts.contains_key(&part) {
            let taken = output.taken.contains(&part);
            let n = taken.then(|| output.free(&part, &self.own));
            output.taken.insert(match n {
                Some(n) => format!("{part}_{n}"),
                None => part.clone(),
            });
            self.parts.insert(part, n);
        }
        self.known(name)
    }

    /// `/DA` with the new names of `/DR`; `None`: it stays. Only the name tokens change.
    pub fn appearance(&self, da: &[u8]) -> Option<Vec<u8>> {
        if self.fonts.is_empty() {
            return None;
        }
        let mut out = Vec::with_capacity(da.len());
        let (mut copied, mut name) = (0, None);
        for (from, to) in tokens(da) {
            let token = &da[from..to];
            if token.first() == Some(&b'/') {
                name = Some((from, to));
                continue;
            }
            let category = NAMED
                .iter()
                .find(|(_, operators)| operators.contains(&token));
            if let (Some((category, _)), Some((from, to))) = (category, name)
                && let Some(new) = self
                    .fonts
                    .get(*category)
                    .and_then(|names| names.get(&unescaped(&da[from + 1..to])))
            {
                out.extend_from_slice(&da[copied..=from]);
                for &b in new {
                    if b.is_ascii_graphic() && !b"()<>[]{}/%#".contains(&b) {
                        out.push(b);
                    } else {
                        out.extend_from_slice(format!("#{b:02X}").as_bytes());
                    }
                }
                copied = to;
            }
            if token.first().is_some_and(u8::is_ascii_alphabetic) {
                name = None;
            }
        }
        if copied == 0 {
            return None;
        }
        out.extend_from_slice(&da[copied..]);
        Some(out)
    }
}

/// The tokens of a `/DA` string by their places (§7.2); strings and comments are skipped.
fn tokens(da: &[u8]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut at = 0;
    let regular = |b: u8| !b.is_ascii_whitespace() && b != 0 && !b"()<>[]{}/%".contains(&b);
    while let Some(&b) = da.get(at) {
        let from = at;
        at += 1;
        match b {
            b'%' => {
                while da.get(at).is_some_and(|b| !matches!(b, b'\r' | b'\n')) {
                    at += 1;
                }
            }
            b'(' => {
                let mut depth = 1;
                while depth > 0
                    && let Some(b) = da.get(at)
                {
                    at += 1;
                    match b {
                        b'\\' => at += 1,
                        b'(' => depth += 1,
                        b')' => depth -= 1,
                        _ => {}
                    }
                }
            }
            b if b == b'/' || regular(b) => {
                while da.get(at).is_some_and(|b| regular(*b)) {
                    at += 1;
                }
                out.push((from, at));
            }
            _ => {}
        }
    }
    out
}

/// A name without its `#` escapes (§7.3.5).
fn unescaped(name: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(name.len());
    let mut at = 0;
    while let Some(&b) = name.get(at) {
        let code = name
            .get(at + 1..at + 3)
            .filter(|_| b == b'#')
            .and_then(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok());
        out.push(code.unwrap_or(b));
        at += if code.is_some() { 3 } else { 1 };
    }
    out
}

/// A place of a widget: an item of `/Annots` of a page of the call.
struct Widget {
    page: usize,
    k: usize,
    place: usize,
    id: Option<ObjId>,
}

/// The copies of one input's fields in the transaction of its pages.
#[derive(Default)]
pub(crate) struct Placed {
    widgets: Vec<Widget>,
    copies: Vec<(ObjId, usize)>,
    ids: BTreeMap<(ObjId, usize), ObjId>,
    fields: Vec<Object>,
    order: Vec<Object>,
}

impl Placed {
    /// The plan, before the places of the pages: which node has which copies.
    pub fn plan(source: &Source, step: &mut PagesStep<'_, '_>) -> Placed {
        let mut out = Placed {
            widgets: step
                .widgets()
                .iter()
                .map(|w| Widget {
                    page: w.page,
                    k: w.k,
                    place: w.place,
                    id: w.id,
                })
                .collect(),
            ..Placed::default()
        };
        let mut seen: BTreeSet<(ObjId, usize)> = BTreeSet::new();
        for id in source.order.iter().filter(|id| source.carried.contains(id)) {
            seen.insert((*id, 1));
            out.copies.push((*id, 1));
        }
        for widget in &out.widgets {
            let mut at = widget.id;
            while let Some(id) = at
                && seen.insert((id, widget.k))
            {
                out.copies.push((id, widget.k));
                at = source.parent(id);
            }
        }
        for (id, k) in &out.copies {
            step.session().plan_form(*id, *k);
        }
        out
    }

    /// The places of the fields after those of the pages.
    pub fn place(
        &mut self,
        doc: &Document,
        source: &Source,
        output: &mut Output,
        given: &Names,
        batch: &Batch<'_>,
        step: &mut PagesStep<'_, '_>,
    ) -> Result<(), Error> {
        let mut pages: BTreeMap<(ObjId, usize), ObjId> = BTreeMap::new();
        for widget in &self.widgets {
            if let (Some(id), Some(page)) = (widget.id, step.pages().get(widget.page)) {
                pages.entry((id, widget.k)).or_insert(*page);
            }
        }
        let session = step.session();
        let mut slots = Vec::with_capacity(self.copies.len());
        for (id, k) in &self.copies {
            let slot = session.reserve()?;
            session.place_form(*id, *k, slot);
            self.ids.insert((*id, *k), session.id_of(slot)?);
            slots.push(slot);
        }
        let mut kids = self.kids(source);
        // The names of the copies of a page that stands more than once: one for each first part
        // and copy.
        let mut again = Numbers::new();
        for ((id, k), slot) in self.copies.iter().zip(slots) {
            let (id, k) = (*id, *k);
            let dict = names::dict(doc, Some(&Object::Ref(id)))?.unwrap_or_default();
            for (key, value) in dict.iter() {
                if !OWN.contains(&key.as_bytes()) {
                    session.walk_live(batch, value, k)?;
                }
            }
            let title = match source.named.get(&id) {
                Some(at) if k > 1 => {
                    let name = &source.titles[*at].text;
                    let (_, n) = output.once_more(name, k, &given.own, &mut again);
                    Some(suffixed(name, n))
                }
                _ => None,
            };
            let parent = source
                .parent(id)
                .and_then(|parent| self.ids.get(&(parent, k)))
                .copied();
            let kids: Option<Vec<Object>> = dict.contains_key(b"Kids").then(|| {
                let kids = kids.remove(&(id, k)).unwrap_or_default();
                kids.into_iter().map(|(_, id)| Object::Ref(id)).collect()
            });
            let page = pages.get(&(id, k)).copied();
            session.fill(
                slot,
                Box::new(move |rw: &mut Rewriter<'_>| {
                    let before = rw.set_k(k);
                    let mut pairs = Vec::with_capacity(dict.len());
                    for (key, value) in dict.iter() {
                        let value = match key.as_bytes() {
                            b"P" => page.map(Object::Ref),
                            b"Parent" => parent.map(Object::Ref),
                            b"Kids" => kids.clone().map(Object::Array),
                            b"StructParent" => None,
                            b"T" if title.is_some() => title.clone().map(Object::Str),
                            _ => rw.entry(&dict, key, value)?,
                        };
                        if let Some(value) = value.filter(|v| !matches!(v, Object::Null)) {
                            pairs.push((key.clone(), value));
                        }
                    }
                    rw.set_k(before);
                    Ok(Put::Object(Object::Dict(Dict::from_pairs(pairs)?)))
                }),
            );
        }
        let last = self.copies.iter().map(|(_, k)| *k).max().unwrap_or(1);
        let at = |id: ObjId, k: usize| self.ids.get(&(id, k)).map(|id| Object::Ref(*id));
        if last == 1 {
            self.fields = source.roots.iter().filter_map(|id| at(*id, 1)).collect();
        } else {
            let roots: BTreeSet<ObjId> = source.roots.iter().copied().collect();
            let copies = self.copies.iter().filter(|(id, _)| roots.contains(id));
            self.fields = copies.filter_map(|(id, k)| at(*id, *k)).collect();
        }
        if let Some(form) = &source.form
            && let Some(Object::Array(order)) = deref(doc, form.get(b"CO"))?
        {
            let ids = order.iter().filter_map(Object::as_ref_id);
            self.order = ids.filter_map(|id| at(id, 1)).collect();
        }
        Ok(())
    }

    /// The kids of each copy of a field, with their places in the `/Kids` of the source, in that
    /// order. They are found from the copies: a page that stands many times would walk a long
    /// `/Kids` each time (D13).
    fn kids(&self, source: &Source) -> BTreeMap<(ObjId, usize), Vec<(usize, ObjId)>> {
        let mut places: BTreeMap<ObjId, usize> = BTreeMap::new();
        for (parent, node) in &source.nodes {
            #[cfg(test)]
            names::steps::add(node.kids.len());
            for (at, kid) in node.kids.iter().enumerate() {
                if source.parent(*kid) == Some(*parent) {
                    places.entry(*kid).or_insert(at);
                }
            }
        }
        let mut out: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for (id, k) in &self.copies {
            if let (Some(parent), Some(copy)) = (source.parent(*id), self.ids.get(&(*id, *k))) {
                // One that its field does not list stands last.
                let at = places.get(id).copied().unwrap_or(usize::MAX);
                out.entry((parent, *k)).or_default().push((at, *copy));
            }
        }
        out.values_mut()
            .for_each(|kids| kids.sort_by_key(|(at, _)| *at));
        out
    }

    /// The widgets at their places in `/Annots` of the new pages, after the write of the copies.
    pub fn annots(&self, batch: &mut Batch<'_>, pages: &[ObjId]) -> Result<(), Error> {
        let mut by_page: BTreeMap<usize, Vec<(usize, ObjId)>> = BTreeMap::new();
        for widget in &self.widgets {
            if let Some(id) = widget.id.and_then(|id| self.ids.get(&(id, widget.k))) {
                by_page
                    .entry(widget.page)
                    .or_default()
                    .push((widget.place, *id));
            }
        }
        for (page, widgets) in by_page {
            let Some(page) = pages.get(page) else {
                continue;
            };
            batch.edit(*page, |put| {
                if let Put::Object(Object::Dict(d)) = put
                    && let Some(Object::Array(others)) = d.get(b"Annots")
                {
                    let mut out = Vec::with_capacity(others.len() + widgets.len());
                    let mut others = others.iter().cloned();
                    for (place, id) in &widgets {
                        while out.len() < *place
                            && let Some(other) = others.next()
                        {
                            out.push(other);
                        }
                        out.push(Object::Ref(*id));
                    }
                    out.extend(others);
                    d.insert(Name::new("Annots"), Object::Array(out));
                }
                Ok(())
            })?;
        }
        Ok(())
    }
}

/// The numbers of the names of repeated fields, by the first part and the copy.
type Numbers = BTreeMap<(String, usize), u32>;

impl Output {
    /// The first part of `name` and its number in the copy `k` of a page.
    fn once_more(
        &mut self,
        name: &[u8],
        k: usize,
        own: &BTreeSet<String>,
        numbers: &mut Numbers,
    ) -> (String, u32) {
        let part = first_part(name);
        let key = (part, k);
        let n = match numbers.get(&key) {
            Some(n) => *n,
            None => {
                let n = self.free(&key.0, own);
                self.taken.insert(format!("{}_{n}", key.0));
                numbers.insert(key.clone(), n);
                n
            }
        };
        (key.0, n)
    }
}

/// The fields of the pages that the output document takes again from itself.
#[derive(Default)]
pub(crate) struct Again {
    numbers: Numbers,
    /// The first pair of a rename and the count of fields renamed.
    first: Option<(String, String)>,
    count: usize,
    /// A field is copied, not a widget without one alone.
    pub copied: bool,
}

impl Again {
    /// The line `pdfwrite.join_fields`.
    pub fn line(&self) -> Option<String> {
        let (from, to) = self.first.as_ref()?;
        Some(renamed(self.count, from, to))
    }

    /// The copies of the fields `nodes`, one for each: what of their dictionaries is not as in the
    /// original. `ids`: the copies by the originals, `k`: which copy of a page it is.
    pub fn take(
        &mut self,
        source: &Source,
        output: &mut Output,
        nodes: &BTreeSet<ObjId>,
        ids: &BTreeMap<ObjId, ObjId>,
        k: usize,
    ) -> BTreeMap<ObjId, FieldCopy> {
        let own: BTreeSet<String> = source.titles.iter().map(|t| first_part(&t.text)).collect();
        let roots: BTreeSet<ObjId> = source.roots.iter().copied().collect();
        // One walk for all fields, not one for each.
        let mut below: BTreeMap<ObjId, Vec<ObjId>> = BTreeMap::new();
        for kid in nodes {
            if let Some(parent) = source.parent(*kid) {
                below.entry(parent).or_default().push(*kid);
            }
        }
        let mut out = BTreeMap::new();
        for id in source.order.iter().filter(|id| nodes.contains(id)) {
            let title = source.named.get(id).map(|at| {
                let name = &source.titles[*at].text;
                let (part, n) = output.once_more(name, k, &own, &mut self.numbers);
                self.count += 1;
                self.first
                    .get_or_insert_with(|| (part.clone(), format!("{part}_{n}")));
                suffixed(name, n)
            });
            let root = roots.contains(id);
            self.copied |= root || title.is_some();
            if root && let Some(copy) = ids.get(id) {
                output.fields.push(Object::Ref(*copy));
                output.changed = true;
            }
            let copy = |id: &ObjId| ids.get(id).copied();
            let kids = source.nodes.get(id).into_iter().flat_map(|node| &node.kids);
            let mut kids: Vec<ObjId> = kids
                .filter(|kid| nodes.contains(kid) && source.parent(**kid) == Some(*id))
                .copied()
                .collect();
            let mut met = BTreeSet::new();
            kids.retain(|kid| met.insert(*kid));
            // One that its field does not list stands last.
            let others = below.remove(id).unwrap_or_default();
            kids.extend(others.into_iter().filter(|kid| !met.contains(kid)));
            out.insert(
                *id,
                FieldCopy {
                    title,
                    parent: source.parent(*id).and_then(|parent| copy(&parent)),
                    kids: kids.iter().filter_map(copy).map(Object::Ref).collect(),
                },
            );
        }
        out
    }
}

/// What the copy of a field has of its own.
pub(crate) struct FieldCopy {
    title: Option<Vec<u8>>,
    parent: Option<ObjId>,
    kids: Vec<Object>,
}

impl FieldCopy {
    /// The value of the entry `key` in the copy; `None`: it is as that of any other object.
    pub fn entry(&self, key: &[u8]) -> Option<Option<Object>> {
        match key {
            b"T" => self.title.clone().map(|title| Some(Object::Str(title))),
            b"Parent" => Some(self.parent.map(Object::Ref)),
            b"Kids" => Some(Some(Object::Array(self.kids.clone()))),
            _ => None,
        }
    }
}

/// The text of `pdfwrite.join_fields`.
fn renamed(count: usize, from: &str, to: &str) -> String {
    format!("fields renamed, their names are taken: {count}, the first {from:?} to {to:?}")
}

/// The keys of a field that are built anew.
const OWN: [&[u8]; 4] = [b"P", b"Parent", b"Kids", b"StructParent"];

impl Output {
    /// What the input gave, after its transaction: its fields and the entries of `/DR` by their
    /// numbers among the rewritten values.
    pub fn absorb(
        &mut self,
        doc: &Document,
        source: &Source,
        placed: Placed,
        entries: Vec<Entry<usize>>,
        done: &Done,
        added: &mut Added,
    ) -> Result<(), Error> {
        if source.broken {
            added.line(
                "pdfwrite.tree",
                "form fields that repeat or do not read are left out".into(),
            );
        }
        for (category, name, at) in entries {
            if let Some(value) = done.extra().get(at) {
                self.resources.push((category, name, value.clone()));
                self.changed = true;
            }
        }
        self.changed |= !placed.fields.is_empty();
        self.fields.extend(placed.fields);
        self.order.extend(placed.order);
        let Some(form) = &source.form else {
            return Ok(());
        };
        if !source.carried.is_empty() {
            let flags = deref(doc, form.get(b"SigFlags"))?.and_then(|v| v.as_int());
            self.signatures |= flags.unwrap_or(0);
            self.appearances |=
                deref(doc, form.get(b"NeedAppearances"))? == Some(Object::Bool(true));
        }
        Ok(())
    }

    /// `/AcroForm` over all inputs; `needs`: without the XFA of the first input in any case. The
    /// result: that XFA went.
    pub fn write(self, batch: &mut Batch<'_>, needs: bool) -> Result<bool, Error> {
        if !self.changed && !needs {
            return Ok(false);
        }
        let (id, mut form) = names::catalog_dict(batch.store(), "AcroForm")?;
        if !self.changed {
            if form.remove(b"XFA").is_none() {
                return Ok(false);
            }
            put_form(batch, id, form)?;
            return Ok(true);
        }
        let read = names::value_in;
        let grow = |form: &mut Dict, key: &str, new: Vec<Object>, always: bool| {
            let mut all = match read(batch, form.get(key.as_bytes()))? {
                Object::Array(items) => items,
                _ => Vec::new(),
            };
            all.extend(new);
            if always || !all.is_empty() {
                form.insert(Name::new(key), Object::Array(all));
            }
            Ok::<(), Error>(())
        };
        let met = self.own_fields && !self.fields.is_empty();
        grow(&mut form, "Fields", self.fields, true)?;
        grow(&mut form, "CO", self.order, false)?;
        let flags = read(batch, form.get(b"SigFlags"))?.as_int().unwrap_or(0) | self.signatures;
        if flags != 0 {
            form.insert(Name::new("SigFlags"), Object::Int(flags));
        }
        if self.appearances {
            form.insert(Name::new("NeedAppearances"), Object::Bool(true));
        }
        if let Some((da, q)) = self.form {
            if let Some(da) = da {
                form.insert(Name::new("DA"), Object::Str(da));
            }
            if q != 0 {
                form.insert(Name::new("Q"), Object::Int(q));
            }
        }
        let mut new: BTreeMap<Vec<u8>, Vec<(Name, Object)>> = BTreeMap::new();
        for (category, name, value) in self.resources {
            new.entry(category)
                .or_default()
                .push((Name::new(name), value));
        }
        if !new.is_empty() {
            let mut all = match read(batch, form.get(b"DR"))? {
                Object::Dict(d) => d,
                _ => Dict::default(),
            };
            for (category, entries) in new {
                let mut pairs: Vec<(Name, Object)> = match read(batch, all.get(&category))? {
                    Object::Dict(d) => d.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
                    _ => Vec::new(),
                };
                pairs.extend(entries);
                all.insert(Name::new(category), Object::Dict(Dict::from_pairs(pairs)?));
            }
            form.insert(Name::new("DR"), Object::Dict(all));
        }
        let xfa = (met || needs) && form.remove(b"XFA").is_some();
        put_form(batch, id, form)?;
        Ok(xfa)
    }
}

fn put_form(batch: &mut Batch<'_>, id: Option<ObjId>, form: Dict) -> Result<(), Error> {
    match id {
        Some(id) => batch.put(id, Put::Object(Object::Dict(form))),
        None => names::set_catalog(batch, "AcroForm", Some(Object::Dict(form))),
    }
}

/// The text of `pdfwrite.join_form`.
pub(crate) const XFA: &str =
    "/XFA and /NeedsRendering are not in the output: they describe the form of one file";
