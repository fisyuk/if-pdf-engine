//! Reading the stream of mesh shadings 4–7: numbers most significant bit first, the flag — from a
//! new byte, after a vertex — byte alignment; coordinates and components — by `Decode` in `f64`,
//! then `f32`. Here only parsing: the conversion to `fixed`, the vertex colour and drawing —
//! [`draw`].

use super::batch::{Painter, Points};
use super::cells::{Point, Poles};
use super::color::{adjust, confine};
use super::num::{self, P};
use super::patch::{Filler, coons};

/// The vertex layout: bit depths and the `Decode` pairs (x, y, then the components).
#[derive(Clone, Debug)]
pub(crate) struct Layout {
    pub(crate) coord: u8,
    pub(crate) comp: u8,
    /// `BitsPerFlag`; for type 5 it is not read.
    pub(crate) flag: u8,
    /// `4 + 2·n` numbers.
    pub(crate) decode: Vec<f64>,
    /// Components per vertex: 1 with `Function`, otherwise — of the space.
    pub(crate) n: usize,
}

/// A vertex in the shading space: the coordinates and components after `Decode`.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Vertex {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) c: Vec<f32>,
}

/// The result of the next parsing step.
#[derive(Debug, PartialEq)]
pub(crate) enum Next<T> {
    Item(T),
    /// The data ended between elements — a normal end (§11.1).
    End,
    /// The stream is violated: a kind for the refusal (R8).
    Broken(&'static str),
}

/// Reading bits most significant first.
pub(crate) struct Bits<'a> {
    data: &'a [u8],
    /// The position in bits.
    pos: u64,
}

impl<'a> Bits<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Bits<'a> {
        Bits { data, pos: 0 }
    }

    /// Bits left.
    pub(crate) fn left(&self) -> u64 {
        (self.data.len() as u64 * 8).saturating_sub(self.pos)
    }

    /// `n` bits (1…32) most significant first; not enough — `None`, the position does not change.
    pub(crate) fn read(&mut self, n: u8) -> Option<u32> {
        if n == 0 || n > 32 || self.left() < u64::from(n) {
            return None;
        }
        let mut v: u64 = 0;
        for _ in 0..n {
            let byte = *self.data.get((self.pos / 8) as usize)?;
            let bit = (byte >> (7 - (self.pos % 8))) & 1;
            v = (v << 1) | u64::from(bit);
            self.pos += 1;
        }
        Some(v as u32)
    }

    /// Byte alignment.
    pub(crate) fn align(&mut self) {
        self.pos = self.pos.div_ceil(8) * 8;
    }
}

/// A number of `bits` bits by a `Decode` pair (§11.2): `D0 + v·(D1 − D0)/(2^bits − 1)` in `f64`,
/// then `f32`.
pub(crate) fn decode(v: u32, bits: u8, d0: f64, d1: f64) -> f32 {
    let max = ((1u64 << bits) - 1) as f64;
    (d0 + f64::from(v) * (d1 - d0) / max) as f32
}

impl Layout {
    /// The `Decode` pair of the number `k`; no pair — (0, 0): the component 0, as gs (measurement
    /// M35).
    fn pair(&self, k: usize) -> (f64, f64) {
        (
            self.decode.get(2 * k).copied().unwrap_or(0.0),
            self.decode.get(2 * k + 1).copied().unwrap_or(0.0),
        )
    }

    /// Bits per point (x, y).
    pub(crate) fn point_bits(&self) -> u64 {
        2 * u64::from(self.coord)
    }

    /// Bits per vertex colour.
    pub(crate) fn color_bits(&self) -> u64 {
        self.n as u64 * u64::from(self.comp)
    }

    /// A point (x, y) without alignment.
    pub(crate) fn point(&self, b: &mut Bits<'_>) -> Option<(f32, f32)> {
        let (x0, x1) = self.pair(0);
        let (y0, y1) = self.pair(1);
        let x = decode(b.read(self.coord)?, self.coord, x0, x1);
        let y = decode(b.read(self.coord)?, self.coord, y0, y1);
        Some((x, y))
    }

    /// A vertex colour without alignment — at the end of `out`; not enough data — `false`.
    fn color_into(&self, b: &mut Bits<'_>, out: &mut Vec<f32>) -> bool {
        for k in 0..self.n {
            let (d0, d1) = self.pair(2 + k);
            let Some(v) = b.read(self.comp) else {
                return false;
            };
            out.push(decode(v, self.comp, d0, d1));
        }
        true
    }

    /// A vertex colour without alignment.
    pub(crate) fn color(&self, b: &mut Bits<'_>) -> Option<Vec<f32>> {
        (0..self.n)
            .map(|k| {
                let (d0, d1) = self.pair(2 + k);
                Some(decode(b.read(self.comp)?, self.comp, d0, d1))
            })
            .collect()
    }

    /// A vertex and the alignment after it (§11.1).
    pub(crate) fn vertex(&self, b: &mut Bits<'_>) -> Option<Vertex> {
        let (x, y) = self.point(b)?;
        let c = self.color(b)?;
        b.align();
        Some(Vertex { x, y, c })
    }

    /// A flag from a new byte.
    fn flag(&self, b: &mut Bits<'_>) -> Option<u32> {
        b.align();
        b.read(self.flag)
    }
}

/// Type 4 (§11.1): triangles by flags.
pub(crate) struct FreeForm<'a> {
    layout: &'a Layout,
    bits: Bits<'a>,
    /// The vertices a, b, c of the previous triangle; `None` — there have been no triangles yet.
    last: Option<[Vertex; 3]>,
    /// The flag of the last triangle has bits above its two lowest.
    high: bool,
}

impl<'a> FreeForm<'a> {
    pub(crate) fn new(layout: &'a Layout, data: &'a [u8]) -> FreeForm<'a> {
        FreeForm {
            layout,
            bits: Bits::new(data),
            last: None,
            high: false,
        }
    }

    /// The next triangle, by the two lowest bits of its flag (ISO 32000-2 Table 81). Flag 0 — three vertices (the flags of the second and third are read and
    /// not used); 1 — (b, c, new); 2 — (a, c, new); a first flag ≠ 0 — a refusal always (R8: in gs
    /// the result is not reproducible).
    pub(crate) fn next(&mut self) -> Next<[Vertex; 3]> {
        let l = self.layout;
        self.bits.align();
        if self.bits.left() < u64::from(l.flag) {
            return Next::End;
        }
        let Some(flag) = l.flag(&mut self.bits) else {
            return Next::End;
        };
        self.high = flag > 3;
        let tri = match (flag & 3, self.last.take()) {
            (0, _) => {
                let mut out: Vec<Vertex> = Vec::with_capacity(3);
                for k in 0..3 {
                    if k > 0 && l.flag(&mut self.bits).is_none() {
                        return Next::Broken("mesh stream is cut in the middle of a triangle");
                    }
                    let Some(v) = l.vertex(&mut self.bits) else {
                        return Next::Broken("mesh stream is cut in the middle of a triangle");
                    };
                    out.push(v);
                }
                let Ok(tri) = <[Vertex; 3]>::try_from(out) else {
                    return Next::Broken("mesh stream is cut in the middle of a triangle");
                };
                tri
            }
            (1 | 2, None) => return Next::Broken("type 4: the first flag is not 0"),
            (1, Some([_, vb, vc])) => {
                let Some(v) = l.vertex(&mut self.bits) else {
                    return Next::Broken("mesh stream is cut in the middle of a triangle");
                };
                [vb, vc, v]
            }
            (2, Some([va, _, vc])) => {
                let Some(v) = l.vertex(&mut self.bits) else {
                    return Next::Broken("mesh stream is cut in the middle of a triangle");
                };
                [va, vc, v]
            }
            _ => return Next::Broken("type 4: the flag is above 2"),
        };
        self.last = Some(tri.clone());
        Next::Item(tri)
    }
}

/// A vertex of a [`Row`]: in `fixed` for the geometry, exact for the colour.
pub(crate) type RowPoint = (P, [f64; 2]);

/// A row of a type 5 lattice (§11.4) without a `Vec` per vertex (R13): the device points, in
/// `fixed` and exact, and the colour components in a row, `n` per vertex. The capacity is exactly a
/// row, allocated once ([`lattice_memory`]).
pub(crate) struct Row {
    pub(crate) points: Vec<RowPoint>,
    pub(crate) comps: Vec<f32>,
}

impl Row {
    pub(crate) fn with_capacity(row_vertices: usize, n: usize) -> Row {
        Row {
            points: Vec::with_capacity(row_vertices),
            comps: Vec::with_capacity(row_vertices.saturating_mul(n)),
        }
    }

    /// The components of vertex `i`.
    fn color(&self, i: usize, n: usize) -> &[f32] {
        self.comps.get(i * n..(i + 1) * n).unwrap_or_default()
    }
}

/// The memory of the rows held by the lattice drawing (the row above and the row below, [`Row`]):
/// `row_vertices` × 2 × (a [`RowPoint`] + `n` `f32` components). A lattice that [`Lattice::new`]
/// will refuse — 0: a refusal (R8) without allocation.
pub(crate) fn lattice_memory(mesh: &Mesh) -> u64 {
    if mesh.kind != 5 || Lattice::new(&mesh.layout, &mesh.data, mesh.row_vertices).is_err() {
        return 0;
    }
    let vertex = std::mem::size_of::<RowPoint>() as u64 + 4 * mesh.layout.n as u64;
    (mesh.row_vertices as u64).saturating_mul(2 * vertex)
}

/// Type 5 (§11.4): a lattice by rows of `row_vertices` vertices, row after row (without assembling
/// the whole lattice in memory, R13). A row longer than the data and `row_vertices` < 2 — before
/// allocation.
pub(crate) struct Lattice<'a> {
    layout: &'a Layout,
    bits: Bits<'a>,
    row_vertices: usize,
    /// Full rows left.
    rows: u64,
    /// The whole vertices after the full rows: a cut last row, until it is read.
    rest: usize,
    /// The cut row was given.
    cut: bool,
}

impl<'a> Lattice<'a> {
    pub(crate) fn new(
        layout: &'a Layout,
        data: &'a [u8],
        row_vertices: usize,
    ) -> Result<Lattice<'a>, &'static str> {
        let vertex_bits = (layout.point_bits() + layout.color_bits()).div_ceil(8) * 8;
        let total = data.len() as u64 * 8;
        let row_bits = vertex_bits.saturating_mul(row_vertices as u64);
        if row_vertices < 2 {
            return Err("type 5: VerticesPerRow is less than 2");
        }
        if row_bits == 0 || row_bits > total {
            return Err("type 5: a lattice row is longer than the data");
        }
        Ok(Lattice {
            layout,
            bits: Bits::new(data),
            row_vertices,
            rows: total / row_bits,
            rest: (total % row_bits / vertex_bits) as usize,
            cut: false,
        })
    }

    /// The next row — into `row` (the points — through `to_p`); after the full rows — `End`, if
    /// less than a vertex is left after them. Otherwise, once, the cut row, as gs draws it: the
    /// vertices read, then the one of the row above, `above`, in the place of the first vertex not
    /// read, where the row ends; after it `Broken`.
    pub(crate) fn next_row(
        &mut self,
        row: &mut Row,
        above: &Row,
        to_p: &mut impl FnMut(f32, f32) -> RowPoint,
    ) -> Next<()> {
        let count = if self.rows > 0 {
            self.rows -= 1;
            self.row_vertices
        } else if self.rest > 0 {
            self.cut = true;
            std::mem::take(&mut self.rest)
        } else if self.cut {
            return Next::Broken("type 5: an incomplete lattice row");
        } else {
            return Next::End;
        };
        row.points.clear();
        row.comps.clear();
        for _ in 0..count {
            let Some((x, y)) = self.layout.point(&mut self.bits) else {
                return Next::Broken("type 5: a lattice row is cut");
            };
            if !self.layout.color_into(&mut self.bits, &mut row.comps) {
                return Next::Broken("type 5: a lattice row is cut");
            }
            self.bits.align();
            row.points.push(to_p(x, y));
        }
        if self.cut {
            row.points.extend(above.points.get(count));
            row.comps
                .extend_from_slice(above.color(count, self.layout.n));
        }
        Next::Item(())
    }
}

/// A patch of types 6 and 7 in stream order: 12 boundary points (curve k — points 3k…3k + 3 in
/// circular order), 4 vertex colours 0…3, for type 7 — 4 interior ones in stream order.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RawPatch {
    pub(crate) points: [(f32, f32); 12],
    pub(crate) colors: [Vec<f32>; 4],
    pub(crate) inner: Option<[(f32, f32); 4]>,
}

/// Types 6 and 7 (§12.1): patches by flags.
pub(crate) struct Patches<'a> {
    layout: &'a Layout,
    bits: Bits<'a>,
    tensor: bool,
    last: Option<RawPatch>,
}

impl<'a> Patches<'a> {
    pub(crate) fn new(layout: &'a Layout, data: &'a [u8], tensor: bool) -> Patches<'a> {
        Patches {
            layout,
            bits: Bits::new(data),
            tensor,
            last: None,
        }
    }

    /// The next patch, by the two lowest bits of its flag (ISO 32000-2 Table 83; gs too). Flag 0 — all points and 4 colours; 1, 2, 3 — an edge of the previous patch
    /// (ISO 32000-1 §8.7.4.5.7): its points 3…6, 6…9, 9…11 and 0 with the colours 1–2, 2–3, 3–0
    /// become the points 0…3 and the colours 0–1. A first patch with these bits not 0 — `Broken`.
    pub(crate) fn next(&mut self) -> Next<RawPatch> {
        let l = self.layout;
        self.bits.align();
        if self.bits.left() < u64::from(l.flag) {
            return Next::End;
        }
        let Some(flag) = l.flag(&mut self.bits) else {
            return Next::End;
        };
        const CUT: &str = "mesh stream is cut in the middle of a patch";
        let mut points = [(0f32, 0f32); 12];
        let mut colors: [Vec<f32>; 4] = Default::default();
        let first = match (flag & 3, &self.last) {
            (0, _) => 0,
            (_, None) => return Next::Broken("the first patch has a flag other than 0"),
            (_, Some(prev)) => {
                let k = (flag & 3) as usize * 3;
                for (j, slot) in points.iter_mut().take(4).enumerate() {
                    *slot = prev.points.get((k + j) % 12).copied().unwrap_or_default();
                }
                let c = (flag & 3) as usize;
                for (j, slot) in colors.iter_mut().take(2).enumerate() {
                    *slot = prev.colors.get((c + j) % 4).cloned().unwrap_or_default();
                }
                4
            }
        };
        for slot in points.iter_mut().skip(first) {
            let Some(p) = l.point(&mut self.bits) else {
                return Next::Broken(CUT);
            };
            *slot = p;
        }
        let inner = if self.tensor {
            let mut inner = [(0f32, 0f32); 4];
            for slot in &mut inner {
                let Some(p) = l.point(&mut self.bits) else {
                    return Next::Broken(CUT);
                };
                *slot = p;
            }
            Some(inner)
        } else {
            None
        };
        let from = if first == 0 { 0 } else { 2 };
        for slot in colors.iter_mut().skip(from) {
            let Some(c) = l.color(&mut self.bits) else {
                return Next::Broken(CUT);
            };
            *slot = c;
        }
        let patch = RawPatch {
            points,
            colors,
            inner,
        };
        self.last = Some(patch.clone());
        Next::Item(patch)
    }
}

/// The poles `P[v][u]` of a patch from the stream points (§6.1): curve 0 — points 0…3 (vertex 0,
/// control points `P[1][0]`, `P[2][0]`, vertex 1), curve 1 — 3…6, curve 2 — 6…9, curve 3 — 9…11 and
/// 0; the interior ones of type 7 — `P11 = i0`, `P12 = i3`, `P22 = i2`, `P21 = i1` (§12.1). `None`
/// in the interior ones — by Coons at the caller.
pub(crate) fn poles<T: Copy + Default>(s: &[T; 12], inner: Option<&[T; 4]>) -> ([[T; 4]; 4], bool) {
    let mut p = [[T::default(); 4]; 4];
    p[0][0] = s[0];
    p[1][0] = s[1];
    p[2][0] = s[2];
    p[3][0] = s[3];
    p[3][1] = s[4];
    p[3][2] = s[5];
    p[3][3] = s[6];
    p[2][3] = s[7];
    p[1][3] = s[8];
    p[0][3] = s[9];
    p[0][2] = s[10];
    p[0][1] = s[11];
    match inner {
        Some(&[i0, i1, i2, i3]) => {
            p[1][1] = i0;
            p[1][2] = i3;
            p[2][2] = i2;
            p[2][1] = i1;
            (p, true)
        }
        None => (p, false),
    }
}

// ---- drawing ----

/// A parsed mesh (§2): the type, the vertex layout, `VerticesPerRow`, the decompressed stream.
pub(crate) struct Mesh {
    pub(crate) kind: u8,
    pub(crate) layout: Layout,
    pub(crate) row_vertices: usize,
    /// The decompressed stream — from the page mesh cache (R13).
    pub(crate) data: std::sync::Arc<Vec<u8>>,
}

/// An Indexed table (§10.2): `width` bytes of the base per index; a base component — by its domain:
/// `lo + byte·(hi − lo)/255` (ISO 32000-1 §8.6.6.3).
pub(crate) struct Palette {
    pub(crate) table: Vec<u8>,
    pub(crate) width: usize,
    pub(crate) hival: u8,
}

/// The base components of the table record `index`: `lo + byte·(hi − lo)/255` (ISO 32000-1
/// §8.6.6.3); `ranges` — what the bytes 0 and 255 stand for ([`super::Limits::entry`]).
fn palette_comps(p: &Palette, index: usize, ranges: &[(f32, f32)]) -> Vec<f32> {
    let at = index * p.width;
    (0..p.width)
        .map(|j| {
            let byte = f32::from(p.table.get(at + j).copied().unwrap_or(0));
            let (lo, hi) = ranges.get(j).copied().unwrap_or((0.0, 1.0));
            lo + byte * (hi - lo) / 255.0
        })
        .collect()
}

/// The `Background` colour of Indexed by the index `value`, and whether the index is not the
/// truncated number ([`palette_index`]).
pub(crate) fn palette_entry(p: &Palette, value: f32, ranges: &[(f32, f32)]) -> (Vec<f32>, bool) {
    let (index, adjusted) = palette_index(p, value);
    (palette_comps(p, index, ranges), adjusted)
}

/// The `pdf.by_standard` text: an Indexed index of a mesh or of a `/Background` that is not the
/// truncated number of gs.
pub(crate) const INDEX_BY_STANDARD: &str = "shading: by the standard (ISO 32000-2 8.6.6.3, 8.7.4.4): an Indexed index is rounded to the nearest integer and adjusted to the nearest one in the range 0 to hival";

/// The `pdf.by_standard` text: `t` of a vertex outside the domain of a function.
const DOMAIN_BY_STANDARD: &str = "shading: by the standard (ISO 32000-2 7.10.1, 8.7.4.5.5, 8.7.4.5.7): t of a mesh vertex outside the function domain is interpolated as it is, and the function clips each interpolated value";

/// The `pdf.by_standard` text: a flag of type 4 with more than its two lowest bits.
const FLAG_BY_STANDARD: &str = "shading: by the standard (ISO 32000-2 Table 81): only the two lowest bits of an edge flag of type 4 are used";

/// What the reading of a mesh met where the standard and gs differ: each a `pdf.by_standard` for
/// the whole shading, from all its elements in every window, and no record of the draw.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Read {
    /// An Indexed index of a vertex is not the truncated number of gs.
    index: bool,
    /// `t` of a vertex is outside the domain of a function.
    domain: bool,
    /// A flag that starts a triangle has bits above the two lowest.
    flag: bool,
}

impl Read {
    /// The texts of the notes.
    pub(crate) fn notes(self) -> impl Iterator<Item = &'static str> {
        [
            (self.index, INDEX_BY_STANDARD),
            (self.domain, DOMAIN_BY_STANDARD),
            (self.flag, FLAG_BY_STANDARD),
        ]
        .into_iter()
        .filter_map(|(met, text)| met.then_some(text))
    }

    pub(crate) fn any(self) -> bool {
        self.index || self.domain || self.flag
    }
}

/// The Indexed index by the standard (ISO 32000-2 8.6.6.3), as at a solid fill: rounded to the
/// nearest integer, adjusted into [0, `hival`]; and whether it is not the truncated number.
///
fn palette_index(p: &Palette, value: f32) -> (usize, bool) {
    let index = ifpdf_color::indexed_index(f64::from(value), p.hival);
    (usize::from(index), f32::from(index) != value.trunc())
}

/// The components of a vertex without a function, after the last ones of `out`: of Indexed the
/// entry of the index by the standard, inside its ranges already and so past the pair of the
/// space, else those of the data, clamped to the space. Whether the bound of the encoding changed
/// a value ([`adjust`]).
fn components(
    f: &Filler<'_, '_, '_>,
    c: &[f32],
    palette: Option<&Palette>,
    out: &mut Vec<f32>,
) -> bool {
    let from = out.len();
    match palette {
        Some(p) => {
            let (index, _) = palette_index(p, c.first().copied().unwrap_or(0.0));
            out.extend(palette_comps(p, index, &f.colors.entry));
            let own = out.get_mut(from..).unwrap_or_default();
            confine(own, &f.colors.bound)
        }
        None => {
            out.extend_from_slice(c);
            let own = out.get_mut(from..).unwrap_or_default();
            adjust(own, &f.colors.pair, &f.colors.bound)
        }
    }
}

/// Whether the index of a vertex of Indexed is the truncated number, for the note.
fn note_index(f: &mut Filler<'_, '_, '_>, c: &[f32], palette: Option<&Palette>) {
    if let Some(p) = palette {
        f.read.index |= palette_index(p, c.first().copied().unwrap_or(0.0)).1;
    }
}

/// A mesh point in `fixed` (§11.2, §1.1); outside `fixed` — saturated, outside the reference (R13),
/// and `true`.
fn fixed(m: &[f32; 6], x: f32, y: f32) -> (P, bool) {
    let (x, y) = (f64::from(x), f64::from(y));
    match num::to_fixed(m, x, y) {
        Some(p) => (p, false),
        None => (num::to_fixed_saturated(m, x, y), true),
    }
}

/// [`fixed`] of a triangle's vertex.
fn point(f: &mut Filler<'_, '_, '_>, m: &[f32; 6], x: f32, y: f32) -> P {
    let (p, saturated) = fixed(m, x, y);
    f.far |= saturated;
    p
}

/// The exact device point (D1) by the chain `to_raster`.
fn exact(to_raster: &[f64; 6], x: f32, y: f32) -> Point {
    let [a, b, c, d, e, g] = *to_raster;
    let (x, y) = (f64::from(x), f64::from(y));
    [a * x + c * y + e, b * x + d * y + g]
}

/// Drawing a mesh (§11.3, §11.4, §12): the elements in stream order, later — on top. `Some(kind)` —
/// the stream is violated (R8); what was drawn before the violation stays (a 'draft' — as gs).
/// `to_raster` — the exact chain of the vertices to the raster of the geometry
/// ([`super::func::chain`]).
pub(crate) fn draw(
    f: &mut Filler<'_, '_, '_>,
    mesh: &Mesh,
    m: &[f32; 6],
    to_raster: &[f64; 6],
    palette: Option<&Palette>,
) -> Option<&'static str> {
    let mut elements = Elements::begin(f, mesh, to_raster, palette);
    let broken = match mesh.kind {
        4 => elements.free_form(f, mesh, m),
        5 => elements.lattice(f, mesh, m),
        _ => elements.patches(f, mesh, m),
    };
    elements.painter.end(f);
    broken
}

/// The poles `P[v][u]` of a patch in the raster of the geometry.
pub(super) struct Shape {
    /// In `fixed`, for the coverage; the interior ones of type 6 by [`coons`].
    pub(super) fixed: [[P; 4]; 4],
    /// Exact, for the colour. Where a point does not fit into `fixed`, all of them are the saturated
    /// ones of the coverage: pixels and colours belong to one patch, and its grid has an end.
    pub(super) exact: Poles,
    pub(super) far: bool,
}

impl Shape {
    pub(super) fn new(raw: &RawPatch, m: &[f32; 6], to_raster: &[f64; 6]) -> Shape {
        let mut far = false;
        let mut place = |(x, y): (f32, f32)| {
            let (p, saturated) = fixed(m, x, y);
            far |= saturated;
            (p, exact(to_raster, x, y))
        };
        let points = raw.points.map(&mut place);
        let inner = raw.inner.map(|inner| inner.map(&mut place));
        let (all, given) = poles(&points, inner.as_ref());
        let mut fixed = all.map(|row| row.map(|(p, _)| p));
        if !given {
            coons(&mut fixed);
        }
        let mut exact = all.map(|row| {
            row.map(|(p, exact)| match far {
                true => [p.x, p.y].map(|v| v as f64 / 256.0),
                false => exact,
            })
        });
        if !given {
            exact = interior(&exact);
        }
        Shape { fixed, exact, far }
    }
}

/// The patch with the interior poles of type 6 by its border (ISO 32000-2, 8.7.4.5.8).
fn interior(p: &Poles) -> Poles {
    let [
        [p00, p01, p02, p03],
        [p10, _, _, p13],
        [p20, _, _, p23],
        [p30, p31, p32, p33],
    ] = *p;
    // The corner beside the pole, the two points of the border beside it, the ends of these two
    // sides, the points across from the pole, the corner across.
    let pole =
        |near: Point, beside: [Point; 2], ends: [Point; 2], across: [Point; 2], far: Point| {
            let of = |k: usize| {
                let of = |p: Point| p.get(k).copied().unwrap_or_default();
                let sum = |[a, b]: [Point; 2]| of(a) + of(b);
                (-4.0 * of(near) + 6.0 * sum(beside) - 2.0 * sum(ends) + 3.0 * sum(across)
                    - of(far))
                    / 9.0
            };
            [of(0), of(1)]
        };
    let mut out = *p;
    out[1][1] = pole(p00, [p01, p10], [p03, p30], [p31, p13], p33);
    out[1][2] = pole(p03, [p02, p13], [p00, p33], [p32, p10], p30);
    out[2][1] = pole(p30, [p31, p20], [p33, p00], [p01, p23], p03);
    out[2][2] = pole(p33, [p32, p23], [p30, p03], [p02, p20], p00);
    out
}

/// The elements of a mesh: each pixel of a triangle or a patch has the colour of the standard,
/// by the [`Painter`]; here the numbers of the vertices and the notes of the reading.
struct Elements<'m> {
    painter: Painter,
    to_raster: &'m [f64; 6],
    palette: Option<&'m Palette>,
    /// The common part of the domains of the functions.
    domain: Option<(f32, f32)>,
    /// The numbers of the vertices of the element in hand.
    values: Vec<f32>,
}

impl<'m> Elements<'m> {
    fn begin(
        f: &mut Filler<'_, '_, '_>,
        mesh: &Mesh,
        to_raster: &'m [f64; 6],
        palette: Option<&'m Palette>,
    ) -> Elements<'m> {
        let numbers = if f.colors.funcs.some() { 1 } else { f.colors.n };
        let domain = (f.colors.funcs.list().iter())
            .filter_map(|function| function.domain().first_chunk::<2>())
            .copied()
            .reduce(|a, b| [a[0].max(b[0]), a[1].min(b[1])]);
        Elements {
            painter: Painter::begin(f, numbers, mesh.kind),
            to_raster,
            palette,
            domain: domain.map(|[lo, hi]| (lo, hi)),
            values: Vec::new(),
        }
    }

    /// The notes of a vertex that was read, painted or not.
    fn read(&self, f: &mut Filler<'_, '_, '_>, c: &[f32]) {
        if let Some((lo, hi)) = self.domain {
            let t = c.first().copied().unwrap_or(0.0);
            f.read.domain |= !(lo..=hi).contains(&t);
        } else {
            note_index(f, c, self.palette);
        }
    }

    fn exact(&self, x: f32, y: f32) -> Point {
        exact(self.to_raster, x, y)
    }

    /// A triangle with the numbers `c` of its vertices.
    fn triangle(
        &mut self,
        f: &mut Filler<'_, '_, '_>,
        p: [P; 3],
        exact: impl FnOnce(&Self) -> Points,
        c: [&[f32]; 3],
    ) {
        if self.painter.covers(f, p) {
            let points = exact(self);
            self.add(f, &points, c);
        }
    }

    /// The covered element with its exact points and the numbers `c` of its corners: `t` as decoded
    /// (each function clips it to its own domain at its call, ISO 32000-2 7.10.1), or the
    /// components.
    fn add<const N: usize>(
        &mut self,
        f: &mut Filler<'_, '_, '_>,
        points: &[Point],
        c: [&[f32]; N],
    ) {
        self.values.clear();
        let mut limited = false;
        for c in c {
            if f.colors.funcs.some() {
                self.values.push(c.first().copied().unwrap_or(0.0));
            } else {
                limited |= components(f, c, self.palette, &mut self.values);
            }
        }
        self.painter.add(f, points, &self.values, limited);
    }

    fn patches(
        &mut self,
        f: &mut Filler<'_, '_, '_>,
        mesh: &Mesh,
        m: &[f32; 6],
    ) -> Option<&'static str> {
        let mut reader = Patches::new(&mesh.layout, &mesh.data, mesh.kind == 7);
        loop {
            if f.stopped() {
                return None;
            }
            let raw = match reader.next() {
                Next::Item(raw) => raw,
                Next::End => return None,
                Next::Broken(kind) => return Some(kind),
            };
            for c in &raw.colors {
                self.read(f, c);
            }
            let shape = Shape::new(&raw, m, self.to_raster);
            f.far |= shape.far;
            if self.painter.covers_patch(f, &shape.fixed, &shape.exact) {
                // The vertex colours 0…3 stand at (u, v) = (0, 0), (0, 1), (1, 1), (1, 0) (§6.1).
                let [c00, c01, c11, c10] = raw.colors.each_ref().map(|c| &**c);
                self.add(f, shape.exact.as_flattened(), [c00, c10, c01, c11]);
            }
        }
    }

    fn free_form(
        &mut self,
        f: &mut Filler<'_, '_, '_>,
        mesh: &Mesh,
        m: &[f32; 6],
    ) -> Option<&'static str> {
        let mut reader = FreeForm::new(&mesh.layout, &mesh.data);
        loop {
            if f.stopped() {
                return None;
            }
            match reader.next() {
                Next::Item(tri) => {
                    f.read.flag |= reader.high;
                    let p = tri.each_ref().map(|v| point(f, m, v.x, v.y));
                    for v in &tri {
                        self.read(f, &v.c);
                    }
                    let exact = |own: &Self| tri.each_ref().map(|v| own.exact(v.x, v.y));
                    self.triangle(f, p, exact, tri.each_ref().map(|v| &*v.c));
                }
                Next::End => return None,
                Next::Broken(kind) => return Some(kind),
            }
        }
    }

    fn lattice(
        &mut self,
        f: &mut Filler<'_, '_, '_>,
        mesh: &Mesh,
        m: &[f32; 6],
    ) -> Option<&'static str> {
        let mut rows = match Lattice::new(&mesh.layout, &mesh.data, mesh.row_vertices) {
            Ok(rows) => rows,
            Err(kind) => return Some(kind),
        };
        // Two rows, the memory checked before reading ([`lattice_memory`]).
        let n = mesh.layout.n;
        let mut prev = Row::with_capacity(mesh.row_vertices, n);
        let mut cur = Row::with_capacity(mesh.row_vertices, n);
        loop {
            if f.stopped() {
                return None;
            }
            let mut place = |x, y| (point(f, m, x, y), self.exact(x, y));
            match rows.next_row(&mut cur, &prev, &mut place) {
                Next::Item(()) => {}
                Next::End => return None,
                Next::Broken(kind) => return Some(kind),
            }
            for i in 0..cur.points.len() {
                self.read(f, cur.color(i, n));
            }
            // §11.4: the cell between rows r and r + 1, columns i − 1 and i — the diagonal
            // (r, i) → (r + 1, i − 1); the upper triangle first.
            for i in 1..prev.points.len().min(cur.points.len()) {
                if f.stopped() {
                    return None;
                }
                let corners = [(&prev, i - 1), (&prev, i), (&cur, i - 1), (&cur, i)];
                let [a, b, c, d] = corners.map(|(row, i)| row.points.get(i).copied());
                let (Some(a), Some(b), Some(c), Some(d)) = (a, b, c, d) else {
                    break;
                };
                let [ca, cb, cc, cd] = corners.map(|(row, i)| row.color(i, n));
                for (v, c) in [([a, b, c], [ca, cb, cc]), ([b, c, d], [cb, cc, cd])] {
                    self.triangle(f, v.map(|v| v.0), |_| v.map(|v| v.1), c);
                }
            }
            std::mem::swap(&mut prev, &mut cur);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writing numbers most significant bit first: (value, bits), `None` — alignment.
    fn pack(items: &[Option<(u32, u8)>]) -> Vec<u8> {
        let mut out: Vec<u8> = Vec::new();
        let mut pos = 0u64;
        for item in items {
            match item {
                None => pos = pos.div_ceil(8) * 8,
                Some((v, n)) => {
                    for k in (0..*n).rev() {
                        let bit = (u64::from(*v) >> k) & 1;
                        let byte = (pos / 8) as usize;
                        if out.len() <= byte {
                            out.resize(byte + 1, 0);
                        }
                        if bit == 1 {
                            out[byte] |= 0x80 >> (pos % 8);
                        }
                        pos += 1;
                    }
                }
            }
        }
        out.resize(pos.div_ceil(8) as usize, 0);
        out
    }

    #[test]
    fn bits_all_widths() {
        for n in [1u8, 2, 4, 8, 12, 16, 24, 32] {
            let max = if n == 32 { u32::MAX } else { (1u32 << n) - 1 };
            let values = [0, max, max / 3, 1.min(max)];
            let data = pack(&values.map(|v| Some((v, n))));
            let mut b = Bits::new(&data);
            for v in values {
                assert_eq!(b.read(n), Some(v), "{n} bits");
            }
        }
    }

    #[test]
    fn decode_endpoints() {
        for n in [1u8, 8, 16, 32] {
            let max = if n == 32 { u32::MAX } else { (1u32 << n) - 1 };
            assert_eq!(decode(0, n, -5.0, 7.0), -5.0);
            assert_eq!(decode(max, n, -5.0, 7.0), 7.0);
        }
        assert_eq!(decode(128, 8, 0.0, 255.0), 128.0);
    }

    fn layout(coord: u8, comp: u8, flag: u8, n: usize) -> Layout {
        let mut decode = vec![0.0, 1000.0, 0.0, 1000.0];
        for _ in 0..n {
            decode.extend([0.0, 1.0]);
        }
        Layout {
            coord,
            comp,
            flag,
            decode,
            n,
        }
    }

    /// Type 4: a flag from a new byte, alignment after a vertex; flags 1 and 2 take the vertices of
    /// the previous triangle by ISO 32000-1 §8.7.4.5.5.
    #[test]
    fn free_form_flags_and_alignment() {
        let l = layout(4, 2, 2, 1);
        let v = |x: u32, y: u32, c: u32| [Some((x, 4)), Some((y, 4)), Some((c, 2)), None];
        // A flag — right before a vertex, alignment — after it.
        let mut items = vec![Some((0, 2))];
        items.extend(v(1, 2, 0));
        items.push(Some((3, 2)));
        items.extend(v(3, 4, 1));
        items.push(Some((0, 2)));
        items.extend(v(5, 6, 2));
        items.push(Some((1, 2)));
        items.extend(v(7, 8, 3));
        items.push(Some((2, 2)));
        items.extend(v(9, 10, 3));
        let data = pack(&items);
        let mut f = FreeForm::new(&l, &data);
        let xs = |t: &[Vertex; 3]| t.clone().map(|v| (v.x / (1000.0 / 15.0)).round() as i32);
        let Next::Item(t0) = f.next() else { panic!() };
        assert_eq!(xs(&t0), [1, 3, 5]);
        let Next::Item(t1) = f.next() else { panic!() };
        assert_eq!(xs(&t1), [3, 5, 7]);
        let Next::Item(t2) = f.next() else { panic!() };
        assert_eq!(xs(&t2), [3, 7, 9]);
        assert_eq!(f.next(), Next::End);
    }

    #[test]
    fn free_form_first_flag_and_cut() {
        let l = layout(8, 8, 8, 1);
        let data = pack(&[Some((1, 8)), Some((1, 8)), Some((1, 8)), Some((1, 8))]);
        assert!(matches!(FreeForm::new(&l, &data).next(), Next::Broken(_)));
        // Flag 0 and one and a half vertices.
        let data = pack(&[
            Some((0, 8)),
            Some((1, 8)),
            Some((1, 8)),
            Some((1, 8)),
            Some((0, 8)),
        ]);
        assert!(matches!(FreeForm::new(&l, &data).next(), Next::Broken(_)));
    }

    #[test]
    fn lattice_rows_checked_before_allocation() {
        let l = layout(8, 8, 8, 1);
        let data = vec![0u8; 3 * 4];
        let mut rows = Lattice::new(&l, &data, 2).unwrap();
        let mut row = Row::with_capacity(2, 1);
        let above = Row::with_capacity(2, 1);
        let mut to_p = |x: f32, y: f32| (P::new(x as i64, y as i64), [x, y].map(f64::from));
        for _ in 0..2 {
            assert_eq!(rows.next_row(&mut row, &above, &mut to_p), Next::Item(()));
            assert_eq!((row.points.len(), row.comps.len()), (2, 2));
        }
        assert_eq!(rows.next_row(&mut row, &above, &mut to_p), Next::End);
        assert!(Lattice::new(&l, &data, 2_147_483_647).is_err());
        assert!(Lattice::new(&l, &data, 1).is_err());
        // A cut row against the same row whole: 9 bytes, a row of 2 (6) and a vertex more (3); 13
        // bytes, a row of 3 (9), a vertex more and a byte of the next. It is that vertex and the
        // second one of the row above, whatever a full row holds, and it comes once.
        //
        let data: [u8; 18] = std::array::from_fn(|i| 14 * i as u8);
        for (width, short) in [(2, 9), (3, 13)] {
            let mut whole = Lattice::new(&l, &data[..6 * width], width).unwrap();
            let mut rows = Lattice::new(&l, &data[..short], width).unwrap();
            let [mut above, mut full, mut cut] = [0; 3].map(|_| Row::with_capacity(width, 1));
            whole.next_row(&mut above, &row, &mut to_p);
            whole.next_row(&mut full, &above, &mut to_p);
            assert_eq!(rows.next_row(&mut cut, &row, &mut to_p), Next::Item(()));
            assert_eq!(cut.points, above.points);
            assert_eq!(rows.next_row(&mut cut, &above, &mut to_p), Next::Item(()));
            assert_eq!(cut.points, [full.points[0], above.points[1]]);
            assert_eq!(cut.comps, [full.comps[0], above.comps[1]]);
            assert_eq!(
                rows.next_row(&mut cut, &above, &mut to_p),
                Next::Broken("type 5: an incomplete lattice row")
            );
        }
    }

    /// Four patches of type 6 with the flags 0 to 3, `high` added to each.
    fn flagged_patches(high: u32) -> Vec<u8> {
        let mut items = vec![Some((high, 8u8))];
        for k in 0..12 {
            items.extend([Some((k, 8)), Some((100 + k, 8))]);
        }
        for c in 0..4 {
            items.push(Some((c * 60, 8)));
        }
        for flag in 1..=3u32 {
            items.extend([None, Some((flag + high, 8))]);
            for k in 0..8 {
                items.extend([Some((20 * flag + k, 8)), Some((0, 8))]);
            }
            items.extend([Some((10, 8)), Some((20, 8))]);
        }
        pack(&items)
    }

    /// Flags 1–3 of a patch: the points 0…3 and the colours 0–1 — an edge of the previous one (ISO
    /// 32000-1 §8.7.4.5.7). Of a flag, the first one too, the two lowest bits alone count (ISO
    /// 32000-2 Table 83): the bits above them give equal patches.
    #[test]
    fn patch_flags_share_edges() {
        let l = layout(8, 8, 8, 1);
        let data = flagged_patches(0);
        let high = flagged_patches(0xfc);
        let (mut p, mut own) = (
            Patches::new(&l, &data, false),
            Patches::new(&l, &high, false),
        );
        for k in 0..5 {
            let next = p.next();
            assert_eq!(matches!(next, Next::Item(_)), k < 4);
            assert_eq!(own.next(), next, "patch {k}");
        }
        let mut p = Patches::new(&l, &data, false);
        let Next::Item(first) = p.next() else {
            panic!()
        };
        let mut prev = first;
        for flag in 1..=3usize {
            let Next::Item(next) = p.next() else { panic!() };
            for j in 0..4 {
                assert_eq!(
                    next.points[j],
                    prev.points[(3 * flag + j) % 12],
                    "flag {flag}"
                );
            }
            assert_eq!(next.colors[0], prev.colors[flag]);
            assert_eq!(next.colors[1], prev.colors[(flag + 1) % 4]);
            prev = next;
        }
        assert_eq!(p.next(), Next::End);
    }

    /// Type 7: the stream interior points i0…i3 — `P11`, `P21`, `P22`, `P12` (§12.1).
    #[test]
    fn tensor_inner_order() {
        let s: [u8; 12] = std::array::from_fn(|k| k as u8);
        let (p, given) = poles(&s, Some(&[100, 101, 102, 103]));
        assert!(given);
        assert_eq!([p[1][1], p[2][1], p[2][2], p[1][2]], [100, 101, 102, 103]);
        assert_eq!([p[0][0], p[3][0], p[3][3], p[0][3]], [0, 3, 6, 9]);
        assert_eq!([p[1][0], p[2][0], p[3][1], p[0][1]], [1, 2, 4, 11]);
    }
}
