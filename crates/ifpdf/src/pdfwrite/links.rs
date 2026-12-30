//! Links to removed pages: after the page selection no object reachable from the trailer refers to
//! a removed page, so `strip_unreachable` removes the page and its content. A destination that
//! names the page (ISO 32000-2 §12.3.2.2) goes where it stands, as in `Transfer`: a name leaves the
//! name tree or `/Dests`; a GoTo action, whose `/D` is required (§12.6.4.2), goes whole with its
//! `/Next`, direct or by reference; a `/Dest` and a destination in `/OpenAction` go. Any other
//! reference to the page: the dictionary key goes (§7.3.7: `null` equals absence), an array item
//! becomes `null`.
//!
//! Exception: a page the mend of the page tree gave a new object (`Document::drop_null_kids`). A
//! reference to the old object, which stays in the file, is not one to a removed page: it stays,
//! the old object stays reachable by it, and no `pdfwrite.page_ref` tells of it.

use std::collections::{BTreeMap, BTreeSet};

use ifpdf_model::{Body, Dict, Document, Error, Name, ObjId, Object, Put};

use super::join::names::{self, Names};

/// Names of destinations, by the two kinds of §12.3.2.4.
#[derive(Debug, Default)]
pub struct Used {
    pub strings: BTreeSet<Vec<u8>>,
    pub names: BTreeSet<Vec<u8>>,
    /// Keys of `/Names /EmbeddedFiles` in embedded go-to actions.
    pub files: BTreeSet<Vec<u8>>,
    /// Names of fields given as strings in actions and in locks of signature fields, those the
    /// document has too.
    pub fields: BTreeSet<Vec<u8>>,
}

/// What [`drop_refs`] did.
#[derive(Debug, Default)]
pub struct Dropped {
    /// Places changed.
    pub count: usize,
    /// Names that left.
    pub gone: Used,
}

/// Remove the destinations on the pages `removed` and the references to them.
pub fn drop_refs(doc: &mut Document, removed: &BTreeSet<ObjId>) -> Result<Dropped, Error> {
    let mut out = Dropped::default();
    let mut own = Names::new(doc)?;
    let mut gone = Gone {
        removed,
        objects: BTreeMap::new(),
        names: BTreeMap::new(),
    };
    let (tree, _, error) = own.tree(doc)?;
    if let Some(e) = error {
        // The write strips and has to read it.
        return Err(e.clone());
    }
    let mut kept = Vec::new();
    for (key, value) in tree {
        if gone.has(doc, Some(value), true)? {
            out.gone.strings.insert(key.clone());
        } else {
            kept.push((Object::Str(key.clone()), value.clone()));
        }
    }
    let mut dests = Vec::new();
    for (key, value) in own.dests.iter() {
        if gone.has(doc, Some(value), true)? {
            out.gone.names.insert(key.as_bytes().to_vec());
        } else {
            dests.push((key.clone(), value.clone()));
        }
    }
    if !out.gone.strings.is_empty() || !out.gone.names.is_empty() {
        doc.batch(|batch| {
            if !out.gone.strings.is_empty() {
                let root = match kept.is_empty() {
                    true => None,
                    false => Some(Object::Dict(names::write(batch, "Names", kept)?)),
                };
                names::set_in(batch, "Names", "Dests", root)?;
            }
            if !out.gone.names.is_empty() {
                let value = match dests.is_empty() {
                    true => None,
                    false => Some(Object::Dict(Dict::from_pairs(dests)?)),
                };
                names::set_catalog(batch, "Dests", value)?;
            }
            Ok(())
        })?;
    }
    out.count = out.gone.strings.len() + out.gone.names.len();
    let mut fixer = Fixer {
        doc,
        removed,
        own,
        gone,
        links: BTreeMap::new(),
        dead: BTreeMap::new(),
        count: 0,
    };
    let mut edits: Vec<(ObjId, Object)> = Vec::new();
    let mut queue: Vec<ObjId> = Vec::new();
    refs(&Object::Dict(doc.store().trailer().clone()), &mut queue);
    let mut seen: BTreeSet<ObjId> = BTreeSet::new();
    while let Some(id) = queue.pop() {
        if removed.contains(&id) || !seen.insert(id) {
            continue;
        }
        let Some(parsed) = doc.get(id)? else {
            continue;
        };
        // What the fixed value refers to is walked: what hangs on a dead link alone goes with it.
        match &parsed.body {
            Body::Object(object) => match fixer.fix(object)? {
                Some(new) => {
                    refs(&new, &mut queue);
                    edits.push((id, new));
                }
                None => refs(object, &mut queue),
            },
            Body::Stream(stream) => match fixer.fix_dict(&stream.dict)? {
                Some(new) => {
                    let new = Object::Dict(new);
                    refs(&new, &mut queue);
                    edits.push((id, new));
                }
                None => stream.dict.iter().for_each(|(_, v)| refs(v, &mut queue)),
            },
        }
    }
    out.count += fixer.count;
    put(doc, edits)?;
    Ok(out)
}

/// Write changed values; for a stream the value is its dictionary.
pub(super) fn put(doc: &mut Document, edits: Vec<(ObjId, Object)>) -> Result<(), Error> {
    if edits.is_empty() {
        return Ok(());
    }
    doc.batch(|batch| {
        for (id, new) in edits {
            batch.edit(id, |put| {
                match (put, new) {
                    (Put::Stream { dict, .. }, Object::Dict(new)) => *dict = new,
                    (Put::Object(old), new) => *old = new,
                    _ => {}
                }
                Ok(())
            })?;
        }
        Ok(())
    })
}

/// References of the value go to the walk queue.
pub(super) fn refs(object: &Object, queue: &mut Vec<ObjId>) {
    match object {
        Object::Ref(id) => queue.push(*id),
        Object::Array(items) => items.iter().for_each(|item| refs(item, queue)),
        Object::Dict(dict) => dict.iter().for_each(|(_, value)| refs(value, queue)),
        _ => {}
    }
}

/// Which destinations are on the pages `removed`. Many links may share one long array: each object
/// and name is read once and not cloned (D13).
struct Gone<'a> {
    removed: &'a BTreeSet<ObjId>,
    /// By the end of the reference and `named` of [`Gone::has`].
    objects: BTreeMap<(ObjId, bool), bool>,
    /// By the kind of the key (a name) and its bytes.
    names: BTreeMap<(bool, Vec<u8>), bool>,
}

impl Gone<'_> {
    /// `value` is or refers to an array with a removed page; `named`: it is the value of a name,
    /// which may also be a dictionary with that array as `/D`.
    fn has(&mut self, doc: &Document, value: Option<&Object>, named: bool) -> Result<bool, Error> {
        let Some(at) = value else { return Ok(false) };
        let end = names::end(doc, at)?;
        if let Some(known) = end.and_then(|id| self.objects.get(&(id, named))) {
            return Ok(*known);
        }
        let has = names::look(doc, value, |value| match value {
            Object::Array(items) => {
                #[cfg(test)]
                names::steps::add(items.len());
                let gone =
                    |item: &Object| matches!(item, Object::Ref(id) if self.removed.contains(id));
                Ok(items.iter().any(gone))
            }
            Object::Dict(dict) if named => self.has(doc, dict.get(b"D"), false),
            _ => Ok(false),
        })?;
        let has = has.unwrap_or(Ok(false))?;
        if let Some(id) = end {
            self.objects.insert((id, named), has);
        }
        Ok(has)
    }

    /// The destination of a name or a string is on a removed page.
    fn name(&mut self, doc: &Document, own: &mut Names, name: &Object) -> Result<bool, Error> {
        let at = match name {
            Object::Name(n) => (true, n.as_bytes().to_vec()),
            Object::Str(s) => (false, s.clone()),
            _ => return Ok(false),
        };
        if let Some(known) = self.names.get(&at) {
            return Ok(*known);
        }
        let has = self.has(doc, own.value(doc, name)?, true)?;
        self.names.insert(at, has);
        Ok(has)
    }
}

/// An outline item or an annotation: its `/Dest` is a destination, by name too (Tables 151, 176);
/// elsewhere the name is foreign data.
fn has_dest(dict: &Dict) -> bool {
    dict.contains_key(b"Title") || dict.contains_key(b"Subtype")
}

struct Fixer<'a> {
    doc: &'a Document,
    removed: &'a BTreeSet<ObjId>,
    own: Names,
    gone: Gone<'a>,
    /// Whether a destination by reference, an array or a name, goes: by the end of the reference.
    links: BTreeMap<ObjId, bool>,
    /// Whether the object at the end of the reference is a GoTo action that goes.
    dead: BTreeMap<ObjId, bool>,
    count: usize,
}

impl Fixer<'_> {
    /// The destination, an array or a name, is on a removed page.
    fn dead_dest(&mut self, value: &Object, by_name: bool) -> Result<bool, Error> {
        if !by_name {
            return self.gone.has(self.doc, Some(value), false);
        }
        let end = names::end(self.doc, value)?;
        if let Some(known) = end.and_then(|id| self.links.get(&id)) {
            return Ok(*known);
        }
        let dead = match names::atom(self.doc, Some(value))? {
            Some(name) => self.gone.name(self.doc, &mut self.own, &name)?,
            None => self.gone.has(self.doc, Some(value), false)?,
        };
        if let Some(id) = end {
            self.links.insert(id, dead);
        }
        Ok(dead)
    }

    /// A GoTo action whose destination goes.
    fn dead_action(&mut self, dict: &Dict) -> Result<bool, Error> {
        let goto = names::kind(self.doc, dict)?.is_some_and(|kind| kind.as_bytes() == b"GoTo");
        Ok(match dict.get(b"D") {
            Some(dest) if goto => self.dead_dest(dest, true)?,
            _ => false,
        })
    }

    /// The value is an action that goes, direct or by reference.
    fn dead_value(&mut self, value: &Object) -> Result<bool, Error> {
        match value {
            Object::Dict(dict) => self.dead_action(dict),
            Object::Ref(id) if !self.removed.contains(id) => {
                let doc = self.doc;
                let Some(end) = names::end(doc, value)? else {
                    return Ok(false);
                };
                if let Some(known) = self.dead.get(&end) {
                    return Ok(*known);
                }
                let dead = names::look(doc, Some(&Object::Ref(end)), |action| {
                    action.as_dict().map(|action| self.dead_action(action))
                })?;
                let dead = dead.flatten().unwrap_or(Ok(false))?;
                self.dead.insert(end, dead);
                Ok(dead)
            }
            _ => Ok(false),
        }
    }

    /// The value with replacement; `None` — no replacements.
    fn fix(&mut self, object: &Object) -> Result<Option<Object>, Error> {
        Ok(match object {
            Object::Ref(id) if self.removed.contains(id) => {
                self.count += 1;
                Some(Object::Null)
            }
            Object::Array(items) => {
                let mut changed = false;
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    if self.dead_value(item)? {
                        self.count += 1;
                        changed = true;
                        continue;
                    }
                    match self.fix(item)? {
                        Some(new) => {
                            changed = true;
                            out.push(new);
                        }
                        None => out.push(item.clone()),
                    }
                }
                changed.then_some(Object::Array(out))
            }
            Object::Dict(dict) => self.fix_dict(dict)?.map(Object::Dict),
            _ => None,
        })
    }

    /// The dictionary with replacement; `None` — no replacements. The order of other keys is as
    /// before.
    fn fix_dict(&mut self, dict: &Dict) -> Result<Option<Dict>, Error> {
        let mut out: Option<Dict> = None;
        for (key, value) in dict.iter() {
            let gone = matches!(value, Object::Ref(id) if self.removed.contains(id))
                || match key.as_bytes() {
                    b"Dest" => self.dead_dest(value, has_dest(dict))?,
                    b"D" | b"OpenAction" => self.dead_dest(value, false)?,
                    _ => false,
                }
                || self.dead_value(value)?;
            if gone {
                out.get_or_insert_with(|| dict.clone())
                    .remove(key.as_bytes());
                self.count += 1;
            } else if let Some(new) = self.fix(value)? {
                out.get_or_insert_with(|| dict.clone())
                    .insert(key.clone(), new);
            }
        }
        Ok(out)
    }
}

/// The names that links of the document use without having them: a name of another file
/// under such a key would bring the dead link to life.
pub fn unknown_names(doc: &Document) -> Result<Used, Error> {
    let mut own = Names::new(doc)?;
    let files = names::named(doc, b"EmbeddedFiles");
    if let Some(e) = files.error {
        return Err(e);
    }
    let files = names::strings(files.pairs);
    let mut out = Used::default();
    // A value by reference is read once under a key: many links, fields and actions may share it.
    let mut read: BTreeSet<(ObjId, &str)> = BTreeSet::new();
    let mut first = |value: &Object, key| -> Result<bool, Error> {
        Ok(names::end(doc, value)?.is_none_or(|id| read.insert((id, key))))
    };
    let mut queue: Vec<ObjId> = Vec::new();
    refs(&Object::Dict(doc.store().trailer().clone()), &mut queue);
    let mut seen: BTreeSet<ObjId> = BTreeSet::new();
    while let Some(id) = queue.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(parsed) = doc.get(id)? else {
            continue;
        };
        let mut dicts: Vec<&Dict> = Vec::new();
        let mut stack: Vec<&Object> = Vec::new();
        match &parsed.body {
            Body::Object(object) => stack.push(object),
            Body::Stream(stream) => dicts.push(&stream.dict),
        }
        loop {
            while let Some(object) = stack.pop() {
                match object {
                    Object::Ref(id) => queue.push(*id),
                    Object::Array(items) => stack.extend(items),
                    Object::Dict(dict) => dicts.push(dict),
                    _ => {}
                }
            }
            let Some(dict) = dicts.pop() else { break };
            stack.extend(dict.iter().map(|(_, value)| value));
            let action = names::kind(doc, dict)?;
            let kind = action.as_ref().map(Name::as_bytes);
            let used = match kind {
                Some(b"Hide") => dict.get(b"T").cloned(),
                Some(b"SubmitForm" | b"ResetForm") => dict.get(b"Fields").cloned(),
                _ => None,
            };
            let locked = match dict.get(b"Lock") {
                Some(lock) if first(lock, "Lock")? => names::look(doc, Some(lock), |lock| {
                    lock.as_dict().and_then(|lock| lock.get(b"Fields")).cloned()
                })?
                .flatten(),
                _ => None,
            };
            for used in [used, locked].into_iter().flatten() {
                if !first(&used, "Fields")? {
                    continue;
                }
                names::look(doc, Some(&used), |used| {
                    let names = match used {
                        Object::Array(items) => items.as_slice(),
                        one => std::slice::from_ref(one),
                    };
                    out.fields
                        .extend(names.iter().filter_map(|name| match name {
                            Object::Str(name) => Some(name.clone()),
                            _ => None,
                        }));
                })?;
            }
            let dest = match kind {
                Some(b"GoTo") => dict.get(b"D"),
                Some(b"GoToE") if !dict.contains_key(b"F") => {
                    if let Some(target) = dict.get(b"T")
                        && first(target, "T")?
                        && let Some(Some(key)) = names::look(doc, Some(target), |target| {
                            target
                                .as_dict()
                                .and_then(|target| target.get(b"N"))
                                .cloned()
                        })?
                        && first(&key, "N")?
                        && let Some(Object::Str(key)) = names::atom(doc, Some(&key))?
                        && !files.contains_key(&key)
                    {
                        out.files.insert(key);
                    }
                    None
                }
                _ if has_dest(dict) => dict.get(b"Dest"),
                _ => None,
            };
            let Some(dest) = dest else { continue };
            if !first(dest, "Dest")? {
                continue;
            }
            let Some(name) = names::atom(doc, Some(dest))? else {
                continue;
            };
            if own.head(doc, &name)?.is_none() {
                match name {
                    Object::Name(name) => out.names.insert(name.as_bytes().to_vec()),
                    Object::Str(name) => out.strings.insert(name),
                    _ => false,
                };
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::join::tests::pdf;
    use super::*;

    /// D10: a GoTo to a removed page goes whole, with `/Next`, from every place that refers to it.
    #[test]
    fn dead_actions_go_whole() {
        let page =
            |more: &str| format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] {more} >>");
        let mut doc = pdf(&[
            // By a reference to a reference.
            "<< /Type /Catalog /Pages 2 0 R /OpenAction 8 0 R >>".into(),
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".into(),
            page("/AA << /O 5 0 R /C 6 0 R >> /Annots [7 0 R]"),
            page(""),
            "<< /S /GoTo /D [4 0 R /Fit] >>".into(),
            "<< /S /GoTo /D [3 0 R /Fit] /Next [5 0 R << /S /Named /N /NextPage >>] >>".into(),
            "<< /Subtype /Link /Rect [0 0 9 9] /A << /S /GoTo /D [4 0 R /Fit] /Next 6 0 R >> >>"
                .into(),
            "5 0 R".into(),
        ]);
        let removed = BTreeSet::from([ObjId::new(4, 0)]);
        doc.remove_pages(&[2]).expect("two pages");
        let dropped = drop_refs(&mut doc, &removed).expect("reads");
        let dict = |n| {
            names::dict(&doc, Some(&Object::Ref(ObjId::new(n, 0))))
                .expect("reads")
                .expect("a dictionary")
        };
        assert!(!doc.catalog().contains_key(b"OpenAction"));
        let actions = names::dict(&doc, dict(3).get(b"AA"))
            .expect("reads")
            .expect("/AA");
        assert!(!actions.contains_key(b"O") && actions.contains_key(b"C"));
        assert!(!dict(7).contains_key(b"A"));
        let Some(Object::Array(next)) = dict(6).get(b"Next").cloned() else {
            panic!("{:?}", dict(6));
        };
        assert_eq!(next.len(), 1, "{next:?}");
        // `/OpenAction`, `/O`, `/A` and the item of `/Next`.
        assert_eq!(dropped.count, 4);
    }

    /// D13: 400 links share long destinations by a name, a string and a reference: each is read
    /// once, in the walk of a selection and in the search for names used in vain.
    #[test]
    fn long_destinations_are_read_once() {
        const LONG: usize = 1_000;
        let long = |page: u32| format!("[{page} 0 R /Fit {}]", "0 ".repeat(LONG));
        let page = |more: &str| {
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Resources << >> {more} >>")
        };
        let kinds = [
            "/Dest /x",
            "/Dest (y)",
            "/Dest 5 0 R",
            "/A << /S /GoTo /D 5 0 R >>",
            "/A << /S 6 0 R /D /x >>",
            "/A << /S /GoToE /T 7 0 R >>",
            "/Dest /kept",
            "/Dest 6 0 R",
        ];
        let links: Vec<String> = (0..400)
            .map(|n| {
                let keys = kinds[n % kinds.len()];
                format!("<< /Subtype /Link /Rect [0 0 9 9] {keys} >>")
            })
            .collect();
        let annots: String = (0..400).map(|n| format!("{} 0 R ", n + 8)).collect();
        let mut objs = vec![
            format!(
                "<< /Type /Catalog /Pages 2 0 R /Dests << /x {} /kept {} >> \
                 /Names << /Dests << /Names [(y) << /D 5 0 R >>] >> >> >>",
                long(4),
                long(3)
            ),
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".into(),
            page(&format!("/Annots [{annots}]")),
            page(""),
            long(4),
            long(4),
            format!("<< /R /C /N (no) /X [{}] >>", "0 ".repeat(LONG)),
        ];
        objs.extend(links);
        let mut doc = pdf(&objs);
        // The items written in the file, each read a few times, against 50 links of each kind.
        let bound = 5 * (6 * LONG);
        names::steps::take();
        let used = unknown_names(&doc).expect("reads");
        let steps = names::steps::take();
        assert!(steps < bound, "{steps}");
        assert_eq!(used.files, BTreeSet::from([b"no".to_vec()]));
        assert!(used.names.is_empty() && used.strings.is_empty(), "{used:?}");
        let removed = BTreeSet::from([ObjId::new(4, 0)]);
        doc.remove_pages(&[2]).expect("two pages");
        names::steps::take();
        let dropped = drop_refs(&mut doc, &removed).expect("reads");
        let steps = names::steps::take();
        assert!(steps < bound, "{steps}");
        assert_eq!(dropped.gone.names, BTreeSet::from([b"x".to_vec()]));
        assert_eq!(dropped.gone.strings, BTreeSet::from([b"y".to_vec()]));
        for n in 0..400 {
            let id = Object::Ref(ObjId::new(n + 8, 0));
            let link = names::dict(&doc, Some(&id))
                .expect("reads")
                .expect("a link");
            let has = link.contains_key(b"Dest") || link.contains_key(b"A");
            // The action with an array as `/S` is none, and `/kept` is on the page that stays.
            assert_eq!(has, matches!(n % 8, 4..=6), "{n}: {link:?}");
        }
    }
}
