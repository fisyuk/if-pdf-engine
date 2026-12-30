//! What a prepared page stores per object (D19): paths as curves in default user space, a stroke's
//! user path with its matrix and line state, the clip node of the paint.
use std::sync::Arc;

use ifpdf_content::FillRule;

/// A path segment; a rectangle is stored as its closed subpath.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Seg {
    Move([f64; 2]),
    Line([f64; 2]),
    Cubic([f64; 2], [f64; 2], [f64; 2]),
    Close,
}

/// The line state of a stroke (ISO 32000-2, 8.4.3), as the interpreter reads it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LineState {
    pub(crate) width: f64,
    pub(crate) cap: u8,
    pub(crate) join: u8,
    pub(crate) miter: f64,
    pub(crate) dash: Vec<f64>,
    pub(crate) phase: f64,
}

/// A stroke: the path in user space, the CTM that maps it to default user space (the pen follows
/// it, D10) and the line state.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Stroke {
    pub(crate) user: Arc<[Seg]>,
    pub(crate) ctm: [f64; 6],
    pub(crate) line: LineState,
}

/// A glyph placed on the page: its outline (by index into the page's outline store) and the
/// matrix from the outline's space to default user space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Placed {
    pub(crate) outline: u32,
    pub(crate) matrix: [f64; 6],
}

/// A glyph outline, once per (font, code): the segments and the lone points (a stroke takes them,
/// ISO 32000-2, 9.3.6, NOTE 3) in the program's units.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct GlyphOutline {
    pub(crate) segs: Arc<[Seg]>,
    pub(crate) points: Vec<[f64; 2]>,
    /// From the program's units to text space.
    pub(crate) matrix: [f64; 6],
}

/// The geometry of an object.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Geometry {
    /// A path in default user space and its fill rule (`None`: not filled).
    Path {
        segs: Arc<[Seg]>,
        fill: Option<FillRule>,
    },
    /// The glyphs of a show; the CTM of the show for a stroke.
    Text { glyphs: Vec<Placed>, ctm: [f64; 6] },
    /// An image or a form: a parallelogram in default user space.
    Quad([[f64; 2]; 4]),
    /// `sh`: the shading's `/BBox` through the CTM, when present.
    Shading(Option<[[f64; 2]; 4]>),
}

/// What an object holds besides its public [`crate::Object`].
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Stored {
    pub(crate) geometry: Geometry,
    pub(crate) stroke: Option<Stroke>,
    /// The clip node of the paint; `None`: no clip.
    pub(crate) clip: Option<u32>,
    /// The fill's or the stroke's space, or the base of its Indexed space or uncoloured tiling
    /// pattern, is a Separation: its one ink reaches at any tint (D4).
    pub(crate) separation: [bool; 2],
    /// The plain colours of the fill and the stroke of a path or a text, by index into the page's
    /// colour list; `None`: a pattern, another kind of paint, or the page is not from
    /// [`crate::PageGeometry::for_extent`].
    pub(crate) tones: [Option<u32>; 2],
}

/// `a` then `b`, row vectors as in the standard.
pub(crate) fn mul(a: &[f64; 6], b: &[f64; 6]) -> [f64; 6] {
    let [a0, a1, a2, a3, a4, a5] = *a;
    let [b0, b1, b2, b3, b4, b5] = *b;
    [
        a0 * b0 + a1 * b2,
        a0 * b1 + a1 * b3,
        a2 * b0 + a3 * b2,
        a2 * b1 + a3 * b3,
        a4 * b0 + a5 * b2 + b4,
        a4 * b1 + a5 * b3 + b5,
    ]
}

/// The point `p` through `m`.
pub(crate) fn apply(m: &[f64; 6], p: [f64; 2]) -> [f64; 2] {
    let [a, b, c, d, e, f] = *m;
    let [x, y] = p;
    [a * x + c * y + e, b * x + d * y + f]
}

/// The segments through `m`.
pub(crate) fn transform(segs: &[Seg], m: &[f64; 6]) -> Vec<Seg> {
    segs.iter()
        .map(|seg| match *seg {
            Seg::Move(p) => Seg::Move(apply(m, p)),
            Seg::Line(p) => Seg::Line(apply(m, p)),
            Seg::Cubic(a, b, c) => Seg::Cubic(apply(m, a), apply(m, b), apply(m, c)),
            Seg::Close => Seg::Close,
        })
        .collect()
}

/// The box of the control points, `None` for no point.
pub(crate) fn control_box(segs: &[Seg]) -> Option<[f64; 4]> {
    let mut found: Option<[f64; 4]> = None;
    let mut add = |[x, y]: [f64; 2]| {
        found = Some(match found {
            None => [x, y, x, y],
            Some([x0, y0, x1, y1]) => [x0.min(x), y0.min(y), x1.max(x), y1.max(y)],
        });
    };
    for seg in segs {
        match *seg {
            Seg::Move(p) | Seg::Line(p) => add(p),
            Seg::Cubic(a, b, c) => {
                add(a);
                add(b);
                add(c);
            }
            Seg::Close => {}
        }
    }
    found
}

/// The number of control points.
pub(crate) fn point_count(segs: &[Seg]) -> u64 {
    segs.iter()
        .map(|seg| match seg {
            Seg::Move(_) | Seg::Line(_) => 1,
            Seg::Cubic(..) => 3,
            Seg::Close => 0,
        })
        .sum()
}

/// Every control point is finite.
pub(crate) fn finite(segs: &[Seg]) -> bool {
    control_box(segs).is_none_or(|b| b.iter().all(|v| v.is_finite()))
}

/// The box of a parallelogram.
pub(crate) fn quad_box(quad: &[[f64; 2]; 4]) -> [f64; 4] {
    let mut b = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for [x, y] in quad {
        b = [b[0].min(*x), b[1].min(*y), b[2].max(*x), b[3].max(*y)];
    }
    b
}

/// The rectangle `[x0, y0, x1, y1]` through `m` as a parallelogram.
pub(crate) fn rect_quad(r: [f64; 4], m: &[f64; 6]) -> [[f64; 2]; 4] {
    let [x0, y0, x1, y1] = r;
    [[x0, y0], [x1, y0], [x1, y1], [x0, y1]].map(|p| apply(m, p))
}

/// Half the width of a stroke in default user space: half the width times the larger singular
/// value of the CTM's linear part.
pub(crate) fn half_width(line: &LineState, ctm: &[f64; 6]) -> f64 {
    let [a, b, c, d, ..] = *ctm;
    // The larger singular value of [[a, b], [c, d]].
    let s = (a * a + b * b + c * c + d * d) / 2.0;
    let det = a * d - b * c;
    let sigma = (s + (s * s - det * det).max(0.0).sqrt()).sqrt();
    line.width / 2.0 * sigma
}

/// The reach of a stroke beyond its path in default user space (D10): [`half_width`] times the
/// larger of √2 and, for miter joins, the miter limit.
pub(crate) fn reach(line: &LineState, ctm: &[f64; 6]) -> f64 {
    let corner = if line.join == 0 {
        line.miter.max(1.0).max(std::f64::consts::SQRT_2)
    } else {
        std::f64::consts::SQRT_2
    };
    half_width(line, ctm) * corner
}
