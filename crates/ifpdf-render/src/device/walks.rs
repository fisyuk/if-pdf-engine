//! The facts of tall clips found by the passes of a render before.
//!
//! A tall node's facts take a walk of all its rows, and every pass of a render walks the clips of
//! the same page again. A render of several passes keeps the walks of a pass and hands them on:
//! the next pass has other nodes, so a node is found by its paths and those of the nodes above it.
//! No node is held here, as the clip cache drops the areas of the nodes that nothing else holds.
//! The answer is charged as the walk, by the rule of the prepared page's records
//! (`Device::take_kept`), so the work counts do not tell the two apart.

use std::sync::Arc;

use ifpdf_content::{Clip, FillRule, Path};
use ifpdf_raster::{Frame, PixelRect};

use super::areas::KeptArea;

/// The most walks kept.
const WALKS: usize = 1024;

/// The most bytes of the walks kept: the areas, and the paths, each counted with the nodes above it.
/// They are outside the render's memory estimate, so the bound is small beside a pass.
const BYTES: u64 = 1 << 20;

/// The most nodes from a kept one up to the page.
const DEPTH: usize = 32;

#[cfg(test)]
thread_local! {
    /// The passes of this thread's renders hand no walks on.
    pub(crate) static OFF: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The walks found by this thread's renders.
    pub(crate) static FOUND: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What a walk depends on beside the paths: the page's area, the shift and the box of the paths,
/// the rows of the held area, the rows walked, and the nodes known by rows above the node.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Place {
    pub(super) page: PixelRect,
    pub(super) offset: (i32, i32),
    pub(super) frame: Frame,
    pub(super) held: (i32, i32),
    pub(super) rows: (i32, i32),
    pub(super) nest: usize,
}

#[derive(Clone, Debug)]
struct Walk {
    place: Place,
    /// The node's path and those of the nodes above it.
    paths: Vec<Shape>,
    kept: KeptArea,
}

/// The path of a clip node with what its fill reads beside it.
#[derive(Clone, Debug)]
struct Shape {
    path: Arc<Path>,
    ctm: [f32; 6],
    rule: FillRule,
    flatness: f64,
}

/// The walks of a render of several passes, in the order of the first pass; none are kept in
/// a render of one.
#[derive(Clone, Debug, Default)]
pub(crate) struct Walks {
    list: Vec<Walk>,
    /// Of the areas and the paths, as [`BYTES`] counts them.
    bytes: u64,
    /// The place in `list` after the walk found last: the next pass asks in the same order.
    next: usize,
    on: bool,
}

impl Walks {
    /// The walks for a pass, one of `several`.
    pub(crate) fn pass(self, several: bool) -> Walks {
        #[cfg(test)]
        let several = several && !OFF.with(std::cell::Cell::get);
        match several {
            true => Walks {
                next: 0,
                on: true,
                ..self
            },
            false => Walks::default(),
        }
    }

    /// The facts of `node` at `place`, if a node of the same paths was walked there.
    pub(super) fn find(&mut self, node: &Arc<Clip>, place: &Place) -> Option<KeptArea> {
        let (before, after) = self.list.split_at_checked(self.next)?;
        let at = (after.iter().chain(before))
            .position(|walk| walk.place == *place && same(&walk.paths, node))?;
        let at = (self.next + at) % self.list.len();
        self.next = at + 1;
        #[cfg(test)]
        FOUND.with(|found| found.set(found.get() + 1));
        self.list.get(at).map(|walk| walk.kept.clone())
    }

    /// Keeps the facts of `node`, which [`Walks::find`] did not find, where there is room.
    pub(super) fn add(&mut self, node: &Arc<Clip>, place: Place, kept: KeptArea) {
        if !self.on || self.list.len() >= WALKS {
            return;
        }
        let Some(paths) = paths(node) else {
            return;
        };
        let bytes = (paths.iter())
            .map(|shape| size_of_val(&shape.path.segments[..]) as u64)
            .fold(
                self.bytes.saturating_add(kept.memory()),
                u64::saturating_add,
            );
        if bytes > BYTES {
            return;
        }
        self.bytes = bytes;
        self.list.push(Walk { place, paths, kept });
        self.next = self.list.len();
    }
}

/// The paths from `node` up to the page. `None` where the chain is long or has a text clip, which
/// holds its glyphs and fonts.
fn paths(node: &Arc<Clip>) -> Option<Vec<Shape>> {
    let (mut node, mut paths) = (node, Vec::new());
    loop {
        match &**node {
            Clip::Page => return Some(paths),
            Clip::Path {
                parent,
                path,
                ctm,
                rule,
                flatness,
            } if paths.len() < DEPTH => {
                paths.push(Shape {
                    path: Arc::clone(path),
                    ctm: ctm.gs,
                    rule: *rule,
                    flatness: *flatness,
                });
                node = parent;
            }
            _ => return None,
        }
    }
}

/// Whether `paths` are the paths from `node` up to the page.
fn same(paths: &[Shape], node: &Arc<Clip>) -> bool {
    let mut node = node;
    for shape in paths {
        let Clip::Path {
            parent,
            path,
            ctm,
            rule,
            flatness,
        } = &**node
        else {
            return false;
        };
        let known = (Arc::ptr_eq(path, &shape.path) || path.segments == shape.path.segments)
            && ctm.gs == shape.ctm
            && *rule == shape.rule
            && *flatness == shape.flatness;
        if !known {
            return false;
        }
        node = parent;
    }
    matches!(**node, Clip::Page)
}
