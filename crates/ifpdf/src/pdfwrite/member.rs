//! A member of an object stream whose value is a single reference, under a page key. ISO 32000-2
//! §7.5.7: "An object in an object stream shall not consist solely of an object reference." gs
//! reads such a member as the integer N under `/CropBox`, `/BleedBox`, `/TrimBox`, `/ArtBox`,
//! `/Rotate`, `/UserUnit` and a box item, and as no `/MediaBox` under `/MediaBox`, where an
//! integer also reads as no `/MediaBox`. So the member referred to only from those page tree
//! entries is written as the integer N, with a note; a reference from anywhere else keeps the
//! refusal of the read. Under `/MediaBox` and `/CropBox` gs reads such a member so also at the end
//! of a reference chain (`cos_mb`, `cos_crop`, `rp_os1`, `rp_os2`): the objects on that chain are
//! the key's own reach. Also at the end of a chain from any box key of any page tree object (the
//! integer N there is no rectangle, read as absent as on the input), and from a node's `/Rotate`
//! or an item of a node's box (gs and the engine read N there on the input); a page's own
//! `/Rotate`, `/UserUnit` or box item chain keeps the refusal: written, it would end at a valid N
//! where the input reads as absent.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_model::{Body, Document, ObjId, Object, Put};

use super::model;
use crate::CliError;
use crate::gs::exec::Report;

/// The page tree entries a candidate member may stand at: the five boxes, `/Rotate`, `/UserUnit`.
const KEYS: [&[u8]; 7] = [
    b"MediaBox",
    b"CropBox",
    b"BleedBox",
    b"TrimBox",
    b"ArtBox",
    b"Rotate",
    b"UserUnit",
];

/// The box keys whose array items may be a candidate.
const BOXES: [&[u8]; 5] = [b"MediaBox", b"CropBox", b"BleedBox", b"TrimBox", b"ArtBox"];

/// The keys whose reference chain may end at a candidate on any page tree object.
///
const CHAINED: [&[u8]; 5] = [b"MediaBox", b"CropBox", b"BleedBox", b"TrimBox", b"ArtBox"];

/// The key whose reference chain may end at a candidate on a node, not on a page.
const NODE_CHAINED: &[u8] = b"Rotate";

/// The objects on walked reference chains from [`CHAINED`] keys, each with the candidate member
/// and its reference at the chain's end, `None` for another end ([`chain_end`]).
type Ends = BTreeMap<ObjId, Option<(ObjId, ObjId)>>;

/// Write each candidate member as the integer it refers to (D4): the members named by a direct
/// reference at [`KEYS`] or a box item of a page tree object of the open view, or at the end of a
/// reference chain from [`CHAINED`], from a node's [`NODE_CHAINED`] or an item of a node's box,
/// whatever the selection. When there is one, one scan of every object of the document and its
/// trailer but the objects on those chains: a reference to a candidate elsewhere keeps the refusal
/// of the read. Without a candidate nothing is scanned. The notes go to the report once per run.
///
pub(super) fn integers(
    doc: &mut Document,
    label: &str,
    report: &mut Report,
) -> Result<(), CliError> {
    let tree = doc.page_tree_objects();
    //
    //
    let pages: BTreeSet<ObjId> = (1..=doc.page_count())
        .filter_map(|number| doc.page(number)?.ok()?.id())
        .collect();
    let mut candidates: BTreeMap<ObjId, ObjId> = BTreeMap::new();
    // The objects on chains from a `CHAINED` key: those that end at a candidate are its reach.
    let mut links = Ends::new();
    let mut dicts = Vec::with_capacity(tree.len());
    for &id in &tree {
        let Ok(Some(parsed)) = doc.get(id) else {
            continue;
        };
        let Body::Object(Object::Dict(dict)) = &parsed.body else {
            continue;
        };
        for (key, value) in dict.iter() {
            if !KEYS.contains(&key.as_bytes()) {
                continue;
            }
            let items: &[Object] = match value {
                Object::Array(items) if BOXES.contains(&key.as_bytes()) => items,
                other => std::slice::from_ref(other),
            };
            for item in items {
                if let Object::Ref(member) = item
                    && let Some(to) = doc.store().single_reference(*member)
                {
                    candidates.insert(*member, to);
                }
            }
            let node = !pages.contains(&id);
            if let Object::Ref(start) = value
                && (CHAINED.contains(&key.as_bytes()) || node && key.as_bytes() == NODE_CHAINED)
                && let Some((member, to)) = chain_end(doc, *start, &mut links)
            {
                candidates.insert(member, to);
            }
            // The chains from an item of a node's box.
            if node
                && let Object::Array(items) = value
                && BOXES.contains(&key.as_bytes())
            {
                for item in items {
                    if let Object::Ref(start) = item
                        && let Some((member, to)) = chain_end(doc, *start, &mut links)
                    {
                        candidates.insert(member, to);
                    }
                }
            }
        }
        dicts.push(id);
    }
    if candidates.is_empty() {
        return Ok(());
    }
    // The scan: every in-use object but the candidates themselves, then the trailer.
    let store = doc.store();
    for number in 1..store.next_id().num {
        if store.is_service(number) {
            continue;
        }
        let Some(generation) = store.live_gen(number) else {
            continue;
        };
        let id = ObjId::new(number, generation);
        if candidates.contains_key(&id) || links.get(&id).is_some_and(Option::is_some) {
            continue;
        }
        // An object that does not read is judged by the write, as before.
        let Ok(Some(parsed)) = store.get(id) else {
            continue;
        };
        let found = match &parsed.body {
            Body::Object(Object::Dict(dict)) if dicts.binary_search(&id).is_ok() => {
                dict.iter().find_map(|(key, value)| {
                    let key = key.as_bytes();
                    if !KEYS.contains(&key) {
                        return foreign(value, &candidates);
                    }
                    match value {
                        Object::Array(items) if BOXES.contains(&key) => {
                            items.iter().find_map(|item| match item {
                                Object::Ref(_) => None,
                                other => foreign(other, &candidates),
                            })
                        }
                        Object::Ref(_) => None,
                        other => foreign(other, &candidates),
                    }
                })
            }
            Body::Object(object) => foreign(object, &candidates),
            Body::Stream(stream) => stream
                .dict
                .iter()
                .find_map(|(_, value)| foreign(value, &candidates)),
        };
        if let Some(member) = found {
            return refuse(doc, member, label);
        }
    }
    if let Some(member) = store
        .trailer()
        .iter()
        .find_map(|(_, value)| foreign(value, &candidates))
    {
        return refuse(doc, member, label);
    }
    doc.batch(|batch| {
        for (member, to) in &candidates {
            batch.put(*member, Put::Object(Object::Int(i64::from(to.num))))?;
        }
        Ok(())
    })
    .map_err(|e| model(label, e))?;
    for (member, to) in &candidates {
        let line = format!(
            "Warning: pdf.gs_repair: {label}: object {} {} is a compressed object that is a single \
             reference to {} {}: written as the integer {}",
            member.num, member.r#gen, to.num, to.r#gen, to.num
        );
        report.once(line);
    }
    Ok(())
}

/// The member of an object stream whose value is a single reference, and that reference, at the end
/// of the reference chain from `start`. `None` for no chain, a loop, an object that does not read
/// or another end. `ends` keeps the answer for every object on a walked chain: each object is
/// walked once per run.
fn chain_end(doc: &Document, start: ObjId, ends: &mut Ends) -> Option<(ObjId, ObjId)> {
    let store = doc.store();
    if store.single_reference(start).is_some() {
        return None;
    }
    let mut path = Vec::new();
    let mut seen = BTreeSet::new();
    let mut at = start;
    let found = loop {
        if let Some(known) = ends.get(&at) {
            break *known;
        }
        if let Some(to) = store.single_reference(at) {
            break Some((at, to));
        }
        if !seen.insert(at) {
            break None;
        }
        let Ok(Some(parsed)) = doc.get(at) else {
            break None;
        };
        let Body::Object(Object::Ref(next)) = &parsed.body else {
            break None;
        };
        path.push(at);
        at = *next;
    };
    for link in path {
        ends.insert(link, found);
    }
    found
}

/// The first candidate a reference anywhere in `object` names, depth first, without recursion.
fn foreign(object: &Object, candidates: &BTreeMap<ObjId, ObjId>) -> Option<ObjId> {
    let mut stack = vec![object];
    while let Some(object) = stack.pop() {
        match object {
            Object::Ref(id) if candidates.contains_key(id) => return Some(*id),
            Object::Array(items) => stack.extend(items.iter().rev()),
            Object::Dict(dict) => stack.extend(dict.iter().map(|(_, value)| value)),
            _ => {}
        }
    }
    None
}

/// The refusal of the read of `member`: the text of today's write.
fn refuse(doc: &Document, member: ObjId, label: &str) -> Result<(), CliError> {
    match doc.get(member) {
        Err(e) => Err(model(label, e)),
        Ok(_) => Err(CliError::new(
            "pdf.malformed",
            format!(
                "{label}: compressed object of /ObjStm is a single reference (object {} {})",
                member.num, member.r#gen
            ),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::super::join::names::steps;
    use super::*;
    use ifpdf_cos::testing::{Builder, Row, object_stream};

    /// The lines of a thousand members are not compared by pairs.
    #[test]
    fn the_lines_of_many_members_are_looked_up() {
        const MANY: usize = 1_000;
        let items: String = (0..MANY).map(|n| format!("{} 0 R ", n + 5)).collect();
        let page = format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /ArtBox [{items}] >>");
        let members: Vec<(u32, &[u8])> = (5..).take(MANY).map(|n| (n, &b"3 0 R"[..])).collect();
        let mut file = Builder::new("1.7");
        let objects = [
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            page.into_bytes(),
            object_stream(&members),
        ];
        let mut rows = vec![(0, Row::Free(u16::MAX))];
        for (n, body) in (1..).zip(&objects) {
            rows.push((n, Row::At(file.obj(n, 0, body), 0)));
        }
        rows.extend(
            (5..)
                .zip(0..)
                .take(MANY)
                .map(|(n, at)| (n, Row::Packed(4, at))),
        );
        let size = MANY + 6;
        let dict = format!("/Size {size} /Root 1 0 R");
        let at = file.stream(u32::try_from(size - 1).expect("small"), &rows, &dict, true);
        file.startxref(at);
        let limits = ifpdf_model::Limits::default();
        let mut doc = Document::open(file.0.into(), &limits).expect("synthetics");
        let mut report = Report::default();
        steps::take();
        integers(&mut doc, "x", &mut report).expect("writes");
        let steps = steps::take();
        assert_eq!(report.warnings.len(), MANY);
        assert!(steps <= 2 * MANY, "{steps}");
    }
}
