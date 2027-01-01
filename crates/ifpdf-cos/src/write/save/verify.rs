//! The write checks its own output: the output opens by its own parse with the same limits; the
//! index, `/Size`, `/Root` and the section offsets are those that were written; the structural
//! warnings of the output by code are a subset of the input warnings; the objects whose bytes the
//! writer composed are read with the same value, and the data of the written streams with the
//! same length. A divergence is a code error, not a client file error.
use std::collections::BTreeSet;

use crate::bytes::Bytes;
use crate::error::{Error, ErrorKind, limit};
use crate::file::{Entry, File};
use crate::object::{Body, Dict, ObjId};
use crate::store::Store;

use super::{Expected, internal};

/// The kind of the entry of an in-use number in the output.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Direct,
    Packed,
}

/// What was written.
pub struct Expect {
    pub size: u32,
    pub root: ObjId,
    /// The in-use numbers of the output, ascending: generation and kind of entry.
    pub entries: Vec<(u32, (u16, Kind))>,
    /// Offsets of the output sections, from new to old.
    pub sections: Vec<usize>,
    /// Objects whose bytes the writer composed.
    pub composed: Vec<(ObjId, Expected)>,
    /// Incremental: the `/Prev` of the new section.
    pub previous: Option<usize>,
}

pub fn check(store: &Store, bytes: &Bytes, expect: &Expect) -> Result<(), Error> {
    // The own output opens with the same limits (R13): a limit is `Limit`, anything else is a code
    // error. The value cache is not needed for the check — each object is read once; without it the
    // memory peak of writing 10⁶ objects is lower by ~0.5 GB (A8). The cache does not affect the
    // parse.
    let limits = crate::error::Limits {
        cache_items: 0,
        ..store.limits_given()
    };
    let file = File::open(bytes.clone(), &limits).map_err(|error| {
        if error.kind == ErrorKind::Limit {
            limit(format!(
                "output does not open with the same limits: {error}"
            ))
        } else {
            internal(format!("output does not open: {error}"))
        }
    })?;
    let index = file.index();
    if index.size != expect.size {
        return Err(internal(format!(
            "output /Size {} instead of {}",
            index.size, expect.size
        )));
    }
    if file.root() != expect.root {
        return Err(internal("wrong output /Root"));
    }
    let mut live = 0usize;
    for (number, entry) in &index.entries {
        let found = match entry {
            Entry::Direct { r#gen, .. } => Some((*r#gen, Kind::Direct)),
            Entry::Packed { .. } => Some((0, Kind::Packed)),
            _ => None,
        };
        let Some(found) = found else {
            continue;
        };
        // Both go by ascending number, so the first difference is at the same place of the two.
        let written = expect.entries.get(live);
        live += 1;
        if written != Some(&(*number, found)) {
            return Err(internal(format!(
                "entry of object {number} in the output is {found:?}, written {written:?}"
            )));
        }
    }
    if live != expect.entries.len() {
        return Err(internal(format!(
            "in-use entries in the output {live}, written {}",
            expect.entries.len()
        )));
    }
    let sections: Vec<usize> = index
        .revisions
        .iter()
        .map(|revision| revision.offset)
        .collect();
    if sections != expect.sections {
        return Err(internal(format!(
            "output section offsets {sections:?}, written {:?}",
            expect.sections
        )));
    }
    if let Some(previous) = expect.previous {
        let prev = index
            .revisions
            .first()
            .and_then(|revision| revision.trailer.get(b"Prev"))
            .and_then(crate::object::Object::as_int);
        if prev != i64::try_from(previous).ok() {
            return Err(internal(format!(
                "/Prev of the update {prev:?}, written {previous}"
            )));
        }
    }
    let allowed: BTreeSet<&str> = store
        .warnings()
        .iter()
        .map(|warning| warning.code)
        .collect();
    if let Some(warning) = file
        .warnings()
        .iter()
        .find(|warning| !allowed.contains(warning.code))
    {
        return Err(internal(format!("new warning in the output: {warning}")));
    }
    for (id, expected) in &expect.composed {
        let parsed = file
            .get(*id)
            .map_err(|error| {
                internal(format!(
                    "object {} {} is unreadable: {error}",
                    id.num, id.r#gen
                ))
            })?
            .ok_or_else(|| {
                internal(format!(
                    "object {} {} is absent from the output",
                    id.num, id.r#gen
                ))
            })?;
        let same = match (expected, &parsed.body) {
            (Expected::Object(value), Body::Object(object)) => {
                matches!(&value.body, Body::Object(written) if written == object)
            }
            (Expected::Stream { dict, length }, Body::Stream(stream)) => {
                same_without_length(dict, &stream.dict) && stream.data.len() == *length
            }
            _ => false,
        };
        if !same {
            return Err(internal(format!(
                "object {} {} reads with a value different from the one written",
                id.num, id.r#gen
            )));
        }
    }
    Ok(())
}

/// The dictionaries are equal without `/Length`.
pub fn same_without_length(left: &Dict, right: &Dict) -> bool {
    let mut left = left
        .pairs()
        .iter()
        .filter(|(key, _)| key.as_bytes() != b"Length");
    let mut right = right
        .pairs()
        .iter()
        .filter(|(key, _)| key.as_bytes() != b"Length");
    loop {
        match (left.next(), right.next()) {
            (None, None) => return true,
            (Some(a), Some(b)) if a == b => {}
            _ => return false,
        }
    }
}
