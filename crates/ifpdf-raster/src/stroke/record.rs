//! Recording the contours of stroke pieces — for the gs-equivalent input in tests.
//!
//!
//!
//! A non-zero width thinner than a pixel by ISO 32000-1 §10.6.4 paints every touched pixel, gs
//! draws it as a thin path. The same picture in gs — a fill of the stroke contour: each piece
//! with its own 'any part of the pixel' fill, the result a union (§12). While recording is on in
//! this thread (`recorded`), the stroker puts here the contour of each piece and the ends of each
//! thin zero-width segment (§4.2: in gs it depends only on the ends in `fixed`), and draws as
//! usual. Outside recording — one check.

use std::cell::RefCell;

use super::piece::Outline;

/// A contour element in device `fixed` (1/256 pixel).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Element {
    Line((i64, i64)),
    Curve((i64, i64), (i64, i64), (i64, i64)),
}

/// A closed subpath of the piece contour.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Contour {
    pub start: (i64, i64),
    pub items: Vec<Element>,
}

/// Recording in drawing order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Mark {
    /// A piece: at most two subpaths — the contour and, at a join, 'under the join'.
    Piece(Vec<Contour>),
    /// A thin zero-width segment: the ends (for a point — the same one).
    Thin((i64, i64), (i64, i64)),
}

thread_local! {
    static PIECES: RefCell<Option<Vec<Mark>>> = const { RefCell::new(None) };
}

/// `f` with recording: the result of `f` and the records in drawing order. A nested recording is a
/// call error. Test machinery, not a working API.
#[doc(hidden)]
pub fn recorded<T>(f: impl FnOnce() -> T) -> (T, Vec<Mark>) {
    PIECES.with(|p| {
        let mut p = p.borrow_mut();
        assert!(p.is_none(), "outline recording is already in progress");
        *p = Some(Vec::new());
    });
    let value = f();
    let pieces = PIECES.with(|p| p.borrow_mut().take()).unwrap_or_default();
    (value, pieces)
}

pub(crate) fn push(outline: &Outline) {
    PIECES.with(|p| {
        if let Some(pieces) = p.borrow_mut().as_mut() {
            pieces.push(Mark::Piece(outline.snapshot()));
        }
    });
}

pub(crate) fn thin(a: (i64, i64), b: (i64, i64)) {
    PIECES.with(|p| {
        if let Some(pieces) = p.borrow_mut().as_mut() {
            pieces.push(Mark::Thin(a, b));
        }
    });
}
