//! Writing in one `Document::edit_pages` transaction (T18).
//!
//! An image XObject — `Batch::put` to the same number; then, in the same transaction, — freeing
//! everything live outside what is reachable from the trailer by the state of `Batch::store` (what
//! became unreachable and what was unreachable in the input): a walk over value
//! references, without recursion, with a limit.
use std::collections::{BTreeMap, BTreeSet, VecDeque};

use ifpdf_cos::Entry;
use ifpdf_model::{Body, Bytes, Document, EditOptions, ObjId, Object, Put, Store, StreamData};

use crate::decide::Change;
use crate::inline::{self, Batch};
use crate::{Error, Place, Report, codes};

/// Trailer keys that the write produces: their references do not give reachability.
const WRITER_KEYS: [&[u8]; 18] = [
    b"Size",
    b"Prev",
    b"XRefStm",
    b"Encrypt",
    b"ID",
    b"Type",
    b"W",
    b"Index",
    b"Length",
    b"Filter",
    b"DecodeParms",
    b"F",
    b"FFilter",
    b"FDecodeParms",
    b"DL",
    b"N",
    b"First",
    b"Extends",
];

fn refs(o: &Object, push: &mut impl FnMut(ObjId)) {
    let mut stack = vec![o];
    while let Some(o) = stack.pop() {
        match o {
            Object::Ref(r) => push(*r),
            Object::Array(a) => stack.extend(a.iter()),
            Object::Dict(d) => stack.extend(d.iter().map(|(_, v)| v)),
            _ => {}
        }
    }
}

/// Reachable from the trailer by the state of `store`.
pub(crate) fn reachable(store: &Store, limit: usize) -> Result<BTreeSet<ObjId>, usize> {
    let mut seen = BTreeSet::new();
    let mut queue = VecDeque::new();
    for (k, v) in store.trailer().iter() {
        if !WRITER_KEYS.contains(&k.as_bytes()) {
            refs(v, &mut |id| queue.push_back(id));
        }
    }
    while let Some(id) = queue.pop_front() {
        if seen.contains(&id) {
            continue;
        }
        let Ok(Some(p)) = store.get(id) else {
            continue;
        };
        seen.insert(id);
        if seen.len() > limit {
            return Err(limit);
        }
        match &p.body {
            Body::Object(o) => refs(o, &mut |r| queue.push_back(r)),
            Body::Stream(s) => {
                for (_, v) in s.dict.iter() {
                    refs(v, &mut |r| queue.push_back(r));
                }
            }
        }
    }
    Ok(seen)
}

fn live_id(store: &Store, n: u32) -> Option<ObjId> {
    match store.file()?.index().entries.get(&n)? {
        Entry::Direct { r#gen, .. } => Some(ObjId::new(n, *r#gen)),
        Entry::Packed { .. } => Some(ObjId::new(n, 0)),
        _ => None,
    }
}

/// Write the changes and free the unreachable (`keep_unreachable`: only what the input reached);
/// without changes the document is not touched.
pub(crate) fn write(
    doc: &mut Document,
    changes: Vec<Change>,
    inline: Option<Batch>,
    keep_unreachable: bool,
    limit: usize,
    report: &mut Report,
) -> Result<(), Error> {
    if changes.is_empty() && inline.is_none() {
        return Ok(());
    }
    let (prepared, checks) = match inline {
        Some(b) => (Some(b.prepared), b.checks),
        None => (None, Vec::new()),
    };
    // Input numbers (without object stream containers) and the numbers reachable in the input.
    let entries: Vec<(u32, Option<u32>)> = doc
        .store()
        .file()
        .map(|f| {
            f.index()
                .entries
                .iter()
                .filter_map(|(n, e)| match e {
                    Entry::Direct { .. } => Some((*n, None)),
                    Entry::Packed { stream, .. } => Some((*n, Some(*stream))),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    let input = reachable(doc.store(), limit).map_err(limit_error)?;
    let mut freed = (0u64, 0u64);
    doc.edit_pages(|edit| {
        for c in changes {
            let bytes = Bytes::from(c.data);
            let len = bytes.as_ref().len();
            edit.batch().put(
                c.id,
                Put::Stream {
                    dict: c.dict,
                    data: StreamData::Encoded(bytes.slice(0..len)),
                },
            )?;
        }
        if let Some(p) = prepared {
            // Inline images — in place of the streams; `/LastModified` — from `commit` (T10).
            p.commit(edit, &EditOptions::default(), &[], &[])?;
        }
        let store = edit.batch().store();
        let reached = reachable(store, limit)
            .map_err(|l| ifpdf_model::Error::new(ifpdf_model::ErrorKind::Limit, limit_text(l)))?;
        let containers: BTreeSet<u32> = entries.iter().filter_map(|e| e.1).collect();
        let mut candidates: BTreeSet<u32> = entries
            .iter()
            .map(|e| e.0)
            .filter(|n| !containers.contains(n))
            .collect();
        let changed: BTreeMap<u32, ObjId> = store.changed().map(|id| (id.num, id)).collect();
        candidates.extend(changed.keys().copied());
        let reached_nums: BTreeSet<u32> = reached.iter().map(|id| id.num).collect();
        let input_nums: BTreeSet<u32> = input.iter().map(|id| id.num).collect();
        let mut free = Vec::new();
        for n in candidates {
            let was_reached = input_nums.contains(&n);
            if reached_nums.contains(&n) || (keep_unreachable && !was_reached) {
                continue;
            }
            let Some(id) = changed.get(&n).copied().or_else(|| live_id(store, n)) else {
                continue;
            };
            let Ok(Some(p)) = store.get(id) else { continue };
            if let Body::Stream(s) = &p.body
                && matches!(
                    s.dict.get(b"Type").and_then(Object::as_name),
                    Some(b"XRef" | b"ObjStm")
                )
            {
                continue;
            }
            free.push((id, was_reached));
        }
        for (id, was_reached) in free {
            edit.batch().free(id)?;
            if was_reached {
                freed.0 += 1;
            } else {
                freed.1 += 1;
            }
        }
        Ok(())
    })
    .map_err(|e| {
        let code = if e.kind == ifpdf_model::ErrorKind::Limit {
            codes::LIMIT
        } else {
            codes::IMAGE_PLAN
        };
        Error::at(code, e.to_string(), Place::Plan("write"))
    })?;
    report.freed_became += freed.0;
    report.freed_input += freed.1;
    inline::verify(doc, &checks)
}

fn limit_text(limit: usize) -> String {
    format!("reachable walk: more than {limit} objects")
}

pub(crate) fn limit_error(limit: usize) -> Error {
    Error::at(
        codes::LIMIT,
        limit_text(limit),
        Place::Plan("limits.reachable"),
    )
}
