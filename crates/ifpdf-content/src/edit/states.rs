//! The graphics state parameter dictionaries of a document (ISO 32000-2, 8.4.5, Table 57), for an
//! edit of their entries.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_model::{Body, Dict, Document, ObjId, Object, Store};

/// Nesting of direct values the walk enters; the parser reads no deeper value.
const DEPTH: usize = 64;

/// The changed objects of `doc` after `edit` was called once on every graphics state parameter
/// dictionary, in the order of the numbers; `edit` answers whether it changed the dictionary. For a
/// stream the value is its dictionary. The document is not changed: the caller lays the objects in
/// its own transaction.
///
/// The walk goes over every live object, not over the resources of the pages, so it needs no
/// content that reads and has no limit of its own: its work is linear in the objects. A graphics
/// state is an entry of an `/ExtGState` dictionary, and the `/ExtGState` of a shading pattern
/// itself (Table 75), direct or indirect. A dictionary inside a state, `/SMask` with its `/TR`
/// among them, is not one.
pub fn states(doc: &Document, edit: impl FnMut(&mut Dict) -> bool) -> Vec<(ObjId, Object)> {
    let mut walk = Walk {
        doc,
        edit,
        states: BTreeSet::new(),
        tables: BTreeSet::new(),
        kinds: BTreeMap::new(),
    };
    let mut changed: BTreeMap<ObjId, Object> = BTreeMap::new();
    for (num, r#gen) in live(doc.store()) {
        let id = ObjId::new(num, r#gen);
        let Ok(Some(parsed)) = doc.get(id) else {
            continue;
        };
        let object = match &parsed.body {
            Body::Object(object) => walk.object(object, 0),
            Body::Stream(stream) => walk.dict(&stream.dict, 0).map(Object::Dict),
        };
        if let Some(object) = object {
            changed.insert(id, object);
        }
    }
    // What the walk has changed in the object already stays.
    let now = |changed: &BTreeMap<ObjId, Object>, id: ObjId| {
        changed.get(&id).cloned().or_else(|| body(doc, id))
    };
    for id in std::mem::take(&mut walk.tables) {
        if let Some(Object::Dict(table)) = now(&changed, id)
            && let Some(table) = walk.table(&table)
        {
            changed.insert(id, Object::Dict(table));
        }
    }
    for id in std::mem::take(&mut walk.states) {
        if let Some(Object::Dict(mut state)) = now(&changed, id)
            && (walk.edit)(&mut state)
        {
            changed.insert(id, Object::Dict(state));
        }
    }
    changed.into_iter().collect()
}

/// The walk: the value a method gives is the changed copy, `None` where nothing changed.
struct Walk<'d, F> {
    doc: &'d Document,
    edit: F,
    /// Indirect graphics states.
    states: BTreeSet<ObjId>,
    /// Indirect dictionaries of named graphics states.
    tables: BTreeSet<ObjId>,
    /// Indirect values of `/PatternType`: whether it is 2. Each is read once.
    kinds: BTreeMap<ObjId, bool>,
}

impl<F: FnMut(&mut Dict) -> bool> Walk<'_, F> {
    fn object(&mut self, object: &Object, depth: usize) -> Option<Object> {
        if depth > DEPTH {
            return None;
        }
        match object {
            Object::Dict(dict) => self.dict(dict, depth).map(Object::Dict),
            Object::Array(items) => {
                let mut new: Option<Vec<Object>> = None;
                for (index, item) in items.iter().enumerate() {
                    if let Some(item) = self.object(item, depth + 1)
                        && let Some(slot) = new.get_or_insert_with(|| items.clone()).get_mut(index)
                    {
                        *slot = item;
                    }
                }
                new.map(Object::Array)
            }
            _ => None,
        }
    }

    fn dict(&mut self, dict: &Dict, depth: usize) -> Option<Dict> {
        let mut new: Option<Dict> = None;
        for (key, value) in dict.iter() {
            let value = if key.as_bytes() != b"ExtGState" {
                self.object(value, depth + 1)
            } else if self.shading_pattern(dict) {
                self.state(value)
            } else {
                match value {
                    Object::Dict(table) => self.table(table).map(Object::Dict),
                    Object::Ref(id) => {
                        self.tables.insert(*id);
                        None
                    }
                    _ => None,
                }
            };
            if let Some(value) = value {
                new.get_or_insert_with(|| dict.clone())
                    .insert(key.clone(), value);
            }
        }
        new
    }

    /// `/PatternType 2` (Table 75): its `/ExtGState` is one graphics state, not a dictionary of
    /// named ones.
    fn shading_pattern(&mut self, dict: &Dict) -> bool {
        let shading = |kind: &Object| kind.as_int() == Some(2);
        match dict.get(b"PatternType") {
            Some(Object::Ref(id)) => {
                let doc = self.doc;
                *self.kinds.entry(*id).or_insert_with(|| {
                    doc.get(*id).ok().flatten().is_some_and(
                        |kind| matches!(&kind.body, Body::Object(kind) if shading(kind)),
                    )
                })
            }
            kind => kind.is_some_and(shading),
        }
    }

    /// The graphics states of one dictionary of named ones.
    fn table(&mut self, table: &Dict) -> Option<Dict> {
        let mut new: Option<Dict> = None;
        for (key, value) in table.iter() {
            if let Some(value) = self.state(value) {
                new.get_or_insert_with(|| table.clone())
                    .insert(key.clone(), value);
            }
        }
        new
    }

    fn state(&mut self, value: &Object) -> Option<Object> {
        match value {
            Object::Dict(state) => {
                let mut state = state.clone();
                (self.edit)(&mut state).then_some(Object::Dict(state))
            }
            Object::Ref(id) => {
                self.states.insert(*id);
                None
            }
            _ => None,
        }
    }
}

/// The body of `id` as an object to edit: a dictionary or a stream dictionary.
pub fn body(doc: &Document, id: ObjId) -> Option<Object> {
    match &doc.get(id).ok()??.body {
        Body::Object(object) => Some(object.clone()),
        Body::Stream(stream) => Some(Object::Dict(stream.dict.clone())),
    }
}

/// Live numbers in ascending order with the generation: the keys of the source and edit index,
/// filtered by `live_gen`, without `0`. Not `1..next_id`: the number 4·10⁹ is allowed in the xref,
/// iterating up to it takes hours.
pub fn live(store: &Store) -> Vec<(u32, u16)> {
    let mut numbers: BTreeSet<u32> = store
        .file()
        .map(|file| file.index().entries.keys().copied().collect())
        .unwrap_or_default();
    numbers.extend(store.changes().keys().copied());
    numbers
        .into_iter()
        .filter(|&num| num != 0)
        .filter_map(|num| store.live_gen(num).map(|r#gen| (num, r#gen)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::files::{document, form, stream};
    use super::{body, states};

    /// The expected objects are the same file written without the marked entries.
    #[test]
    fn every_state_is_edited_and_nothing_else() {
        let file = |mark: &str| {
            let state = |rest: &str| format!("<< /Type /ExtGState{mark} {rest} >>");
            let direct = format!("/Resources << /ExtGState << /G {} >> >>", state("/OPM 1"));
            let shared = "/Resources << /ExtGState << /G 3 0 R >> >>";
            let masked = state("/SMask << /S /Luminosity /G 9 0 R /TR 12 0 R >>");
            let objects = [
                state("/OPM 1 /Font [11 0 R 9]"),
                form(shared, "/G gs"),
                stream(
                    &format!("/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 9 9] {shared}"),
                    "/G gs",
                ),
                format!("<< /Named {} /Shared 3 0 R >>", state("/LW 2")),
                form("/Resources << /ExtGState 6 0 R >>", "/Named gs"),
                format!("<< /Type /Font /Subtype /Type3 {direct} >>"),
                form(&format!("/Group << /S /Transparency >> {direct}"), "/G gs"),
                format!("<< /PatternType 2 /Shading 13 0 R /ExtGState {masked} >>"),
                "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /TR /Kept >>".to_string(),
                "<< /FunctionType 2 /Domain [0 1] /N 1 >>".to_string(),
                "<< /ShadingType 2 /ColorSpace /DeviceGray /Function 12 0 R >>".to_string(),
                "<< /PatternType 2 /Shading 13 0 R /ExtGState 15 0 R >>".to_string(),
                state("/SMask /None"),
            ];
            let page = format!(
                "{direct} /Annots [<< /Type /Annot /Subtype /Stamp /Rect [0 0 9 9] \
                 /AP << /N 4 0 R >> >>]"
            );
            document(&objects, &[page])
        };
        let doc = file(" /TR /Identity");
        let bare = file("");
        let found = states(&doc, |state| state.remove(b"TR").is_some());
        let numbers: Vec<u32> = found.iter().map(|(id, _)| id.num).collect();
        assert_eq!(numbers, [3, 6, 8, 9, 10, 15, 16]);
        for (id, object) in found {
            let expected = body(&bare, id).expect("the object without the entry");
            // `/Length` of a stream is the same: the content holds no entry.
            assert_eq!(object, expected, "object {}", id.num);
        }
    }
}
