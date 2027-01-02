//! Steps the tests count instead of time: what a walk stands on and what is copied, by thread.
//! Nothing of it is in a build of the engine.
use std::cell::Cell;

use ifpdf_cos::testing::flat;

use crate::{Bytes, Document, Limits, ObjId};

thread_local! {
    static WALKED: Cell<usize> = const { Cell::new(0) };
    static COPIED: Cell<usize> = const { Cell::new(0) };
}

/// A walk stands on `steps` links or nodes of the page tree, or updates as many counts of it.
pub(crate) fn walked(steps: usize) {
    WALKED.with(|cell| cell.set(cell.get() + steps));
}

/// `items` array items or dictionary entries are cloned, or as many bytes of names and strings are
/// cloned or compared.
pub(crate) fn copied(items: usize) {
    COPIED.with(|cell| cell.set(cell.get() + items));
}

/// What `run` counts on this thread: its value, the steps walked, the items and bytes copied.
pub(crate) fn of<T>(run: impl FnOnce() -> T) -> (T, usize, usize) {
    WALKED.with(|cell| cell.set(0));
    COPIED.with(|cell| cell.set(0));
    let value = run();
    (value, WALKED.with(Cell::get), COPIED.with(Cell::get))
}

/// The object number `number` of generation 0.
pub(crate) fn id(number: u32) -> ObjId {
    ObjId::new(number, 0)
}

/// The bytes of a file with the catalog in object 1 and these bodies, by their numbers.
pub(crate) fn bytes(bodies: &[(u32, String)]) -> Bytes {
    let objects: Vec<(u32, u16, &[u8])> = bodies
        .iter()
        .map(|(number, body)| (*number, 0, body.as_bytes()))
        .collect();
    Bytes::from(flat("1.7", &objects))
}

/// [`bytes`] opened with the default limits.
pub(crate) fn open(bodies: &[(u32, String)]) -> Document {
    Document::open(bytes(bodies), &Limits::default()).expect("the file opens")
}

/// The number of the first node and of the first page of [`deep`].
pub(crate) const NODE: u32 = 100;
pub(crate) const PAGE: u32 = 10_000;

/// A page tree with a chain of `nodes` nodes under the root and `pages` pages under the last one:
/// the entries of the root, of each node and of each page, and further objects.
pub(crate) fn deep(
    (nodes, pages): (u32, u32),
    [root, node, page]: [&str; 3],
    extra: &[(u32, &str)],
) -> Vec<(u32, String)> {
    let mut bodies = vec![
        (1, String::from("<< /Type /Catalog /Pages 2 0 R >>")),
        (
            2,
            format!("<< /Type /Pages /Count {pages} /Kids [{NODE} 0 R] {root} >>"),
        ),
    ];
    bodies.extend(
        extra
            .iter()
            .map(|(number, body)| (*number, String::from(*body))),
    );
    let last = NODE + nodes - 1;
    for number in NODE..=last {
        let parent = if number == NODE { 2 } else { number - 1 };
        let kids = if number == last {
            refs(PAGE..PAGE + pages)
        } else {
            format!("{} 0 R", number + 1)
        };
        bodies.push((
            number,
            format!("<< /Type /Pages /Parent {parent} 0 R /Count {pages} /Kids [{kids}] {node} >>"),
        ));
    }
    for number in PAGE..PAGE + pages {
        bodies.push((
            number,
            format!("<< /Type /Page /Parent {last} 0 R {page} >>"),
        ));
    }
    bodies
}

/// References to the objects `numbers`.
pub(crate) fn refs(numbers: std::ops::Range<u32>) -> String {
    numbers.map(|number| format!("{number} 0 R ")).collect()
}
