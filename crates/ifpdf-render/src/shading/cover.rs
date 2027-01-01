//! The pixels of a mesh element: the geometry of a triangle of types 4 and 5 or of a patch of types
//! 6 and 7 (§6, §12) with a constant colour, whose writers record their segments in one flat list
//! instead of writing them. Nothing here knows a colour.

use ifpdf_raster::PixelRect;

use super::color::{Args, Col};
use super::func::{near, strips};
use super::num::P;
use super::patch::{Filler, Patch};

/// The segments of the element in hand, device `(row, x0, x1)`. One list for all elements, emptied
/// for each: no allocation per element or per row.
#[derive(Default)]
pub(crate) struct Spans {
    list: Vec<(i32, i32, i32)>,
    /// The length at which the list is merged while its element is still recorded, so that it
    /// follows the rows of the region and not the strips painted over them.
    room: usize,
}

/// The least [`Spans::room`].
const ROOM: usize = 1 << 12;

impl Spans {
    /// The segment `[x0, x1)` of the device row `row`, joined with the last one where they touch.
    pub(super) fn record(&mut self, row: i32, x0: i32, x1: i32) {
        if x0 >= x1 {
            return;
        }
        match self.list.last_mut() {
            Some(last) if last.0 == row && x0 <= last.2 && x1 >= last.1 => {
                *last = (row, last.1.min(x0), last.2.max(x1));
            }
            _ => self.list.push((row, x0, x1)),
        }
        if self.list.len() >= self.room.max(ROOM) {
            self.merge();
            self.room = self.list.len().saturating_mul(2);
        }
    }

    /// Sorts the list and joins what touches: disjoint segments, top down and left to right.
    fn merge(&mut self) {
        self.list.sort_unstable();
        self.list.dedup_by(|next, kept| {
            let join = next.0 == kept.0 && next.1 <= kept.2;
            if join {
                kept.2 = kept.2.max(next.2);
            }
            join
        });
    }
}

/// The coverage of the elements of one mesh, and the state of the [`Filler`] it replaces, which
/// [`Cover::end`] puts back.
pub(super) struct Cover {
    args: Args,
    cull: [i64; 4],
    r: PixelRect,
    uncut: PixelRect,
    /// The rectangles the elements are looked for in, each with its culling rectangle: the drawing
    /// rectangle; in the probe of a group's edge the parts of it outside the frame. None: the mesh
    /// is read alone.
    aims: Vec<(PixelRect, [i64; 4])>,
    /// The one colour of the geometry.
    col: Col,
}

impl Cover {
    pub(super) fn begin(f: &mut Filler<'_, '_, '_>) -> Cover {
        let r = f.canvas.r;
        let aims = if f.canvas.probe {
            strips(&f.canvas).map(|s| (s, near(f.r, s))).collect()
        } else if r.is_empty() {
            Vec::new()
        } else {
            vec![(r, near(f.r, r))]
        };
        if !f.canvas.probe {
            f.canvas.flat = Some(Spans::default());
        }
        f.colors.coverage = true;
        Cover {
            args: std::mem::replace(&mut f.colors.args, Args::None),
            cull: f.cull,
            r,
            uncut: f.canvas.uncut,
            aims,
            col: Col::direct(Vec::new()),
        }
    }

    /// Walks the triangle `p`, its three strips and itself. `true`: it has pixels, for
    /// [`Cover::take`]. In the probe the first segment outside the frame stops the draw.
    pub(super) fn triangle(&self, f: &mut Filler<'_, '_, '_>, p: [P; 3]) -> bool {
        self.walk(f, |f| f.grid_triangle(p, &self.col))
    }

    /// [`Cover::triangle`] of the patch with the poles `p`.
    pub(super) fn patch(&self, f: &mut Filler<'_, '_, '_>, p: &[[P; 4]; 4]) -> bool {
        let col = || self.col.clone();
        let patch = Patch {
            p: *p,
            c: [[col(), col()], [col(), col()]],
        };
        self.walk(f, |f| f.patch(&patch))
    }

    fn walk<'c, 'a, 'd>(
        &self,
        f: &mut Filler<'c, 'a, 'd>,
        mut draw: impl FnMut(&mut Filler<'c, 'a, 'd>),
    ) -> bool {
        for &(r, cull) in &self.aims {
            f.canvas.r = r;
            f.canvas.uncut = r;
            f.cull = cull;
            draw(f);
        }
        (f.canvas.flat.as_ref()).is_some_and(|spans| !spans.list.is_empty())
    }

    /// The recorded segments, handed to `each` until it says `false`; none is left after it.
    /// Meanwhile the canvas writes.
    pub(super) fn take<'c, 'a, 'd>(
        f: &mut Filler<'c, 'a, 'd>,
        mut each: impl FnMut(&mut Filler<'c, 'a, 'd>, (i32, i32, i32)) -> bool,
    ) {
        let Some(mut spans) = f.canvas.flat.take() else {
            return;
        };
        spans.merge();
        for &span in &spans.list {
            if !each(f, span) {
                break;
            }
        }
        spans.list.clear();
        spans.room = 0;
        f.canvas.flat = Some(spans);
    }

    pub(super) fn end(self, f: &mut Filler<'_, '_, '_>) {
        f.canvas.flat = None;
        f.canvas.r = self.r;
        f.canvas.uncut = self.uncut;
        f.cull = self.cull;
        f.colors.args = self.args;
        f.colors.coverage = false;
    }
}
