//! Meshes without `/Function` (types 4–7): vertex colours converted in the stream, cells
//! split until ΔE00 ≤ 1.0 at the control points; type kept.
//!
//! - Layout (ISO 32000-2 §8.7.4.5.5–8): a type 4 vertex is flag, x, y and n components,
//!   padded to a byte; type 5 the same without the flag, `/VerticesPerRow` vertices per
//!   row; a type 6 or 7 patch starts on a byte with its flag, then 12 (type 7: 16) points,
//!   or 8 (12) after a flag 1–3, then 4 colours (2 after a flag 1–3), Tables 84 and 85.
//!   Coordinates keep `/BitsPerCoordinate` and their `/Decode` pairs; colours are written
//!   at 16 bits with `/Decode [0 1 …]` of the model; Flate.
//! - Control points (T8): edge midpoints and centre of a triangle; (½, 0), (1, ½), (½, 1),
//!   (0, ½), (½, ½) of a patch. At each, the source colour interpolated as the type
//!   defines (linear in a triangle, bilinear in a patch), then converted, against the
//!   converted corners interpolated; ΔE00 in Lab of P.
//! - Over 1.0 anywhere: every cell of the mesh is split once more (a round), so a shared
//!   edge splits alike on both sides and no T-junction appears. Type 4: a triangle into
//!   four at its edge midpoints, each written as a new triangle (flag 0). Type 5: the
//!   lattice ×2 (the lattice triangles of §8.7.4.5.6 split at edge midpoints are the
//!   refined lattice's triangles). Types 6, 7: a patch at u, v = ½ by de Casteljau on its
//!   4 × 4 control net, children in order of v, then u (the later patch paints over,
//!   §8.7.4.5.7); a type 6 patch's inner points by §8.7.4.5.8, which a sub-patch of a
//!   Coons patch satisfies again, so they are not written. Without a split the stream keeps
//!   its cells, flags and order.
//! - Rounds beyond `Limits::mesh_rounds`: `transform.not_ready` 'mesh subdivision limit'.

use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_content::ColorSpace;
use ifpdf_model::{Dict, Name, Object};

use crate::error::{Error, code};
use crate::numbers;
use crate::pass::{Colors, Way};
use crate::plan::Model;

/// ΔE00 allowed at a control point (T8).
const THRESHOLD: f64 = 1.0;

/// Refusal: code and kind.
type Refusal = (&'static str, String);

/// Converted mesh: new dictionary entries, raw (unfiltered) data, cells split.
pub(crate) struct Converted {
    pub dict: Dict,
    pub data: Vec<u8>,
    pub splits: usize,
}

/// Point in raw coordinate units (the stream's integers, as `f64`).
type Point = [f64; 2];

#[derive(Clone)]
struct Vertex {
    p: Point,
    c: Vec<f64>,
}

struct Layout {
    coord: u8,
    comp: u8,
    flag: u8,
    n: usize,
    /// Component `/Decode` pairs.
    decode: Vec<(f64, f64)>,
}

struct Bits<'a> {
    data: &'a [u8],
    pos: u64,
}

impl Bits<'_> {
    fn left(&self) -> u64 {
        (self.data.len() as u64 * 8).saturating_sub(self.pos)
    }

    fn read(&mut self, n: u8) -> Option<u64> {
        if self.left() < u64::from(n) {
            return None;
        }
        let mut v = 0u64;
        for _ in 0..n {
            let byte = *self.data.get((self.pos / 8) as usize)?;
            v = (v << 1) | u64::from((byte >> (7 - (self.pos % 8))) & 1);
            self.pos += 1;
        }
        Some(v)
    }

    fn align(&mut self) {
        self.pos = self.pos.div_ceil(8) * 8;
    }
}

#[derive(Default)]
struct Writer {
    out: Vec<u8>,
    acc: u8,
    used: u8,
}

impl Writer {
    fn put(&mut self, v: u64, n: u8) {
        for i in (0..n).rev() {
            self.acc = (self.acc << 1) | ((v >> i) & 1) as u8;
            self.used += 1;
            if self.used == 8 {
                self.out.push(self.acc);
                self.acc = 0;
                self.used = 0;
            }
        }
    }

    fn align(&mut self) {
        if self.used > 0 {
            self.out.push(self.acc << (8 - self.used));
            self.acc = 0;
            self.used = 0;
        }
    }
}

impl Layout {
    fn point(&self, b: &mut Bits<'_>) -> Option<Point> {
        let x = b.read(self.coord)?;
        let y = b.read(self.coord)?;
        Some([x as f64, y as f64])
    }

    fn color(&self, b: &mut Bits<'_>) -> Option<Vec<f64>> {
        let max = ((1u64 << self.comp) - 1) as f64;
        self.decode
            .iter()
            .map(|(d0, d1)| Some(d0 + b.read(self.comp)? as f64 * (d1 - d0) / max))
            .collect()
    }

    fn vertex(&self, b: &mut Bits<'_>) -> Option<Vertex> {
        let p = self.point(b)?;
        let c = self.color(b)?;
        b.align();
        Some(Vertex { p, c })
    }

    fn put_point(&self, w: &mut Writer, p: Point) {
        let max = ((1u128 << self.coord) - 1) as f64;
        for v in p {
            w.put(v.round().clamp(0.0, max) as u64, self.coord);
        }
    }
}

/// Stream order of a patch's points as (column i along u, row j along v), §8.7.4.5.8.
const ORDER: [(usize, usize); 16] = [
    (0, 0),
    (0, 1),
    (0, 2),
    (0, 3),
    (1, 3),
    (2, 3),
    (3, 3),
    (3, 2),
    (3, 1),
    (3, 0),
    (2, 0),
    (1, 0),
    (1, 1),
    (1, 2),
    (2, 2),
    (2, 1),
];

#[derive(Clone)]
struct Patch {
    flag: u64,
    /// `net[i][j]`: column i (u), row j (v).
    net: [[Point; 4]; 4],
    /// c00, c03, c33, c30.
    colors: [Vec<f64>; 4],
}

impl Patch {
    /// Colour at (u, v), bilinear (§8.7.4.5.7).
    fn color(&self, u: f64, v: f64) -> Vec<f64> {
        let [c00, c03, c33, c30] = &self.colors;
        (0..c00.len())
            .map(|k| {
                let at = |c: &Vec<f64>| c.get(k).copied().unwrap_or(0.0);
                (1.0 - u) * (1.0 - v) * at(c00)
                    + (1.0 - u) * v * at(c03)
                    + u * v * at(c33)
                    + u * (1.0 - v) * at(c30)
            })
            .collect()
    }

    /// Four children at u, v = ½, in order (u0 v0), (u1 v0), (u0 v1), (u1 v1).
    fn split(&self) -> [Patch; 4] {
        // Along u: the curve of each row j; along v: the curve of each column i.
        let halves = transpose(self.net).map(half);
        let left = transpose(halves.map(|h| h.0));
        let right = transpose(halves.map(|h| h.1));
        let rows = |net: &[[Point; 4]; 4]| {
            let h = net.map(half);
            (h.map(|x| x.0), h.map(|x| x.1))
        };
        let (l0, l1) = rows(&left);
        let (r0, r1) = rows(&right);
        let child = |net: [[Point; 4]; 4], u0: f64, v0: f64| Patch {
            flag: 0,
            net,
            colors: [
                self.color(u0, v0),
                self.color(u0, v0 + 0.5),
                self.color(u0 + 0.5, v0 + 0.5),
                self.color(u0 + 0.5, v0),
            ],
        };
        [
            child(l0, 0.0, 0.0),
            child(r0, 0.5, 0.0),
            child(l1, 0.0, 0.5),
            child(r1, 0.5, 0.5),
        ]
    }
}

fn mid(a: Point, b: Point) -> Point {
    [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0]
}

fn mid_vertex(a: &Vertex, b: &Vertex) -> Vertex {
    Vertex {
        p: mid(a.p, b.p),
        c: a.c.iter().zip(&b.c).map(|(x, y)| (x + y) / 2.0).collect(),
    }
}

/// De Casteljau at ½ of a cubic Bézier.
fn half(p: [Point; 4]) -> ([Point; 4], [Point; 4]) {
    let [p0, p1, p2, p3] = p;
    let (p01, p12, p23) = (mid(p0, p1), mid(p1, p2), mid(p2, p3));
    let (p012, p123) = (mid(p01, p12), mid(p12, p23));
    let c = mid(p012, p123);
    ([p0, p01, p012, c], [c, p123, p23, p3])
}

/// `net[i][j]` → `out[j][i]`.
fn transpose(net: [[Point; 4]; 4]) -> [[Point; 4]; 4] {
    let [r0, r1, r2, r3] = net;
    let mut out = [[[0.0; 2]; 4]; 4];
    for (o, ((x0, x1), (x2, x3))) in out
        .iter_mut()
        .zip(r0.into_iter().zip(r1).zip(r2.into_iter().zip(r3)))
    {
        *o = [x0, x1, x2, x3];
    }
    out
}

fn at(net: &[[Point; 4]; 4], (i, j): (usize, usize)) -> Point {
    net.get(i)
        .and_then(|column| column.get(j))
        .copied()
        .unwrap_or_default()
}

/// Inner points of a Coons patch (§8.7.4.5.8).
fn coons(net: &mut [[Point; 4]; 4]) {
    let [
        [p00, p01, p02, p03],
        [p10, _, _, p13],
        [p20, _, _, p23],
        [p30, p31, p32, p33],
    ] = *net;
    let sum = |terms: [(f64, Point); 8]| -> Point {
        let mut r = [0.0; 2];
        for (w, p) in terms {
            r[0] += w * p[0] / 9.0;
            r[1] += w * p[1] / 9.0;
        }
        r
    };
    net[1][1] = sum([
        (-4.0, p00),
        (6.0, p01),
        (6.0, p10),
        (-2.0, p03),
        (-2.0, p30),
        (3.0, p31),
        (3.0, p13),
        (-1.0, p33),
    ]);
    net[1][2] = sum([
        (-4.0, p03),
        (6.0, p02),
        (6.0, p13),
        (-2.0, p00),
        (-2.0, p33),
        (3.0, p32),
        (3.0, p10),
        (-1.0, p30),
    ]);
    net[2][1] = sum([
        (-4.0, p30),
        (6.0, p31),
        (6.0, p20),
        (-2.0, p33),
        (-2.0, p00),
        (3.0, p01),
        (3.0, p23),
        (-1.0, p03),
    ]);
    net[2][2] = sum([
        (-4.0, p33),
        (6.0, p32),
        (6.0, p23),
        (-2.0, p30),
        (-2.0, p03),
        (3.0, p02),
        (3.0, p20),
        (-1.0, p00),
    ]);
}

/// Source → plates and Lab of plates through P, with a memo of converted colours.
struct Check<'a, 'd> {
    colors: &'a mut Colors<'d>,
    space: &'a Arc<ColorSpace>,
    way: Way,
    lab: Lab,
    outputs: usize,
    memo: BTreeMap<Vec<u64>, [u16; 4]>,
    /// The most colours that `memo` holds: it is emptied then.
    remembered: usize,
}

impl Check<'_, '_> {
    fn plates(&mut self, c: &[f64]) -> Result<[u16; 4], String> {
        let key: Vec<u64> = c.iter().map(|v| v.to_bits()).collect();
        if let Some(p) = self.memo.get(&key) {
            return Ok(*p);
        }
        let p = self.colors.plates(self.space, c, self.way)?;
        if self.memo.len() >= self.remembered {
            self.memo.clear();
        }
        self.memo.insert(key, p);
        Ok(p)
    }

    /// Whether some control point of a cell with corner colours `corners` (weights of the
    /// corners at each point in `points`) is over [`THRESHOLD`].
    fn over(&mut self, corners: &[&[f64]], points: &[&[f64]]) -> Result<bool, String> {
        let mut plates = Vec::with_capacity(corners.len());
        for c in corners {
            plates.push(self.plates(c)?);
        }
        let n = corners.first().map_or(0, |c| c.len());
        for weights in points {
            let source: Vec<f64> = (0..n)
                .map(|k| {
                    weights
                        .iter()
                        .zip(corners)
                        .map(|(w, c)| w * c.get(k).copied().unwrap_or(0.0))
                        .sum()
                })
                .collect();
            let exact = self.plates(&source)?;
            let mut mixed = [0u16; 4];
            for (k, slot) in mixed.iter_mut().enumerate().take(self.outputs) {
                let v: f64 = weights
                    .iter()
                    .zip(&plates)
                    .map(|(w, p)| w * f64::from(p.get(k).copied().unwrap_or(0)))
                    .sum();
                *slot = v.round().clamp(0.0, 65535.0) as u16;
            }
            if de00(self.lab.of(exact)?, self.lab.of(mixed)?) > THRESHOLD {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn triangle(&mut self, t: [&Vertex; 3]) -> Result<bool, String> {
        const H: f64 = 0.5;
        const T: f64 = 1.0 / 3.0;
        let corners = t.map(|v| &v.c[..]);
        self.over(
            &corners,
            &[&[H, H, 0.0], &[0.0, H, H], &[H, 0.0, H], &[T, T, T]],
        )
    }

    fn patch(&mut self, p: &Patch) -> Result<bool, String> {
        // Weights of c00, c03, c33, c30 at (u, v).
        let w = |u: f64, v: f64| [(1.0 - u) * (1.0 - v), (1.0 - u) * v, u * v, u * (1.0 - v)];
        let points = [
            w(0.5, 0.0),
            w(1.0, 0.5),
            w(0.5, 1.0),
            w(0.0, 0.5),
            w(0.5, 0.5),
        ];
        let corners: Vec<&[f64]> = p.colors.iter().map(|c| &c[..]).collect();
        let refs: Vec<&[f64]> = points.iter().map(|p| &p[..]).collect();
        self.over(&corners, &refs)
    }

    /// Converted colour as the model's 16-bit samples.
    fn put_color(&mut self, w: &mut Writer, c: &[f64], model: Model) -> Result<(), String> {
        let plates = self.plates(c)?;
        for p in plates.iter().take(self.outputs) {
            let sample = match model {
                Model::Cmyk => numbers::sample(*p),
                _ => numbers::unit_sample(*p),
            };
            w.put(u64::from(sample), 16);
        }
        Ok(())
    }
}

/// Values of the target model → Lab D50 through P, relative colorimetric without BPC.
pub(crate) struct Lab {
    link: ifpdf_icc::Transform,
    outputs: usize,
}

impl Lab {
    pub(crate) fn new(target: &crate::plan::ColorTarget) -> Result<Lab, String> {
        let limits = ifpdf_icc::Limits::default();
        let options = ifpdf_icc::Options {
            black_point_compensation: false,
            ..ifpdf_icc::Options::default()
        };
        let p = ifpdf_icc::Profile::from_bytes(&target.destination, &limits)
            .map_err(|e| format!("destination profile: {e:?}"))?;
        let from = match target.model {
            Model::Cmyk => ifpdf_icc::Model::Cmyk,
            Model::Gray => ifpdf_icc::Model::Gray,
            Model::Rgb => ifpdf_icc::Model::Rgb,
        };
        let link = ifpdf_icc::Transform::new(
            &p,
            from,
            &ifpdf_icc::Profile::lab_d50(),
            ifpdf_icc::Model::Lab,
            &options,
            &limits,
        )
        .map_err(|e| format!("destination to Lab: {e:?}"))?;
        Ok(Lab {
            link,
            outputs: target.model.components(),
        })
    }

    pub(crate) fn of(&self, plates: [u16; 4]) -> Result<[f64; 3], String> {
        let mut out = [0u16; 3];
        let input = plates.get(..self.outputs).unwrap_or(&plates[..]);
        self.link
            .apply(input, &mut out)
            .map_err(|e| format!("{e:?}"))?;
        // Lab 16 bits of ICC v4 (ICC.1:2022 §6.3.4.2, Table 12).
        let [l, a, b] = out.map(f64::from);
        Ok([
            l * 100.0 / 65535.0,
            a * 255.0 / 65535.0 - 128.0,
            b * 255.0 / 65535.0 - 128.0,
        ])
    }
}

/// CIEDE2000 (CIE 142-2001; formulas of Sharma, Wu, Dalal 2005), kL = kC = kH = 1.
pub(crate) fn de00(x: [f64; 3], y: [f64; 3]) -> f64 {
    let [l1, a1, b1] = x;
    let [l2, a2, b2] = y;
    let c_bar = (a1.hypot(b1) + a2.hypot(b2)) / 2.0;
    let g = 0.5 * (1.0 - (c_bar.powi(7) / (c_bar.powi(7) + 25f64.powi(7))).sqrt());
    let (a1p, a2p) = (a1 * (1.0 + g), a2 * (1.0 + g));
    let (c1p, c2p) = (a1p.hypot(b1), a2p.hypot(b2));
    let hue = |b: f64, a: f64| {
        if a == 0.0 && b == 0.0 {
            0.0
        } else {
            b.atan2(a).to_degrees().rem_euclid(360.0)
        }
    };
    let (h1p, h2p) = (hue(b1, a1p), hue(b2, a2p));
    let dl = l2 - l1;
    let dc = c2p - c1p;
    let dh = if c1p * c2p == 0.0 {
        0.0
    } else if (h2p - h1p).abs() <= 180.0 {
        h2p - h1p
    } else if h2p - h1p > 180.0 {
        h2p - h1p - 360.0
    } else {
        h2p - h1p + 360.0
    };
    let d_h = 2.0 * (c1p * c2p).sqrt() * (dh.to_radians() / 2.0).sin();
    let l_bar = (l1 + l2) / 2.0;
    let c_bar_p = (c1p + c2p) / 2.0;
    let h_bar = if c1p * c2p == 0.0 {
        h1p + h2p
    } else if (h1p - h2p).abs() <= 180.0 {
        (h1p + h2p) / 2.0
    } else if h1p + h2p < 360.0 {
        (h1p + h2p + 360.0) / 2.0
    } else {
        (h1p + h2p - 360.0) / 2.0
    };
    let t = 1.0 - 0.17 * (h_bar - 30.0).to_radians().cos()
        + 0.24 * (2.0 * h_bar).to_radians().cos()
        + 0.32 * (3.0 * h_bar + 6.0).to_radians().cos()
        - 0.20 * (4.0 * h_bar - 63.0).to_radians().cos();
    let d_theta = 30.0 * (-((h_bar - 275.0) / 25.0).powi(2)).exp();
    let r_c = 2.0 * (c_bar_p.powi(7) / (c_bar_p.powi(7) + 25f64.powi(7))).sqrt();
    let s_l = 1.0 + 0.015 * (l_bar - 50.0).powi(2) / (20.0 + (l_bar - 50.0).powi(2)).sqrt();
    let s_c = 1.0 + 0.045 * c_bar_p;
    let s_h = 1.0 + 0.015 * c_bar_p * t;
    let r_t = -(2.0 * d_theta).to_radians().sin() * r_c;
    ((dl / s_l).powi(2) + (dc / s_c).powi(2) + (d_h / s_h).powi(2) + r_t * (dc / s_c) * (d_h / s_h))
        .sqrt()
}

/// Cells of a parsed mesh.
enum Cells {
    /// Type 4: vertex records (flag, vertex) as read and triangles over them; after a
    /// split, triangles only (`records` empty).
    Free {
        records: Vec<(u64, Vertex)>,
        triangles: Vec<[Vertex; 3]>,
    },
    /// Type 5: rows of the lattice.
    Lattice(Vec<Vec<Vertex>>),
    /// Types 6, 7.
    Patches(Vec<Patch>),
}

impl Cells {
    fn count(&self) -> usize {
        match self {
            Cells::Free { triangles, .. } => triangles.len(),
            Cells::Lattice(rows) => {
                let r = rows.len().saturating_sub(1);
                let c = rows.first().map_or(0, |r| r.len().saturating_sub(1));
                2 * r * c
            }
            Cells::Patches(p) => p.len(),
        }
    }

    fn over(&self, check: &mut Check<'_, '_>) -> Result<bool, String> {
        match self {
            Cells::Free { triangles, .. } => {
                for [a, b, c] in triangles {
                    if check.triangle([a, b, c])? {
                        return Ok(true);
                    }
                }
            }
            Cells::Lattice(rows) => {
                for pair in rows.windows(2) {
                    let [top, bottom] = pair else { continue };
                    for j in 0..top.len().saturating_sub(1) {
                        let (Some(a), Some(b), Some(c), Some(d)) =
                            (top.get(j), top.get(j + 1), bottom.get(j), bottom.get(j + 1))
                        else {
                            continue;
                        };
                        if check.triangle([a, b, c])? || check.triangle([b, c, d])? {
                            return Ok(true);
                        }
                    }
                }
            }
            Cells::Patches(patches) => {
                for p in patches {
                    if check.patch(p)? {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    /// The heap of the cells with colours of `n` components.
    fn heap(&self, n: usize) -> usize {
        match self {
            Cells::Free { records, triangles } => {
                (records.len() * record_heap(n)).saturating_add(triangles.len() * triangle_heap(n))
            }
            Cells::Lattice(rows) => rows.iter().map(Vec::len).sum::<usize>() * vertex_heap(n),
            Cells::Patches(patches) => patches.len() * patch_heap(n),
        }
    }

    fn split(self) -> Cells {
        match self {
            Cells::Free { triangles, .. } => Cells::Free {
                records: Vec::new(),
                triangles: triangles
                    .iter()
                    .flat_map(|[a, b, c]| {
                        let (ab, bc, ca) = (mid_vertex(a, b), mid_vertex(b, c), mid_vertex(c, a));
                        [
                            [a.clone(), ab.clone(), ca.clone()],
                            [ab.clone(), b.clone(), bc.clone()],
                            [ca.clone(), bc.clone(), c.clone()],
                            [ab, bc, ca],
                        ]
                    })
                    .collect(),
            },
            Cells::Lattice(rows) => {
                let mut out: Vec<Vec<Vertex>> = Vec::with_capacity(2 * rows.len());
                for (i, row) in rows.iter().enumerate() {
                    let mut even = Vec::with_capacity(2 * row.len());
                    for (j, v) in row.iter().enumerate() {
                        even.push(v.clone());
                        if let Some(next) = row.get(j + 1) {
                            even.push(mid_vertex(v, next));
                        }
                    }
                    out.push(even);
                    if let Some(below) = rows.get(i + 1) {
                        let mut odd = Vec::with_capacity(2 * row.len());
                        for (j, (v, w)) in row.iter().zip(below).enumerate() {
                            odd.push(mid_vertex(v, w));
                            if let (Some(right), Some(_)) = (row.get(j + 1), below.get(j + 1)) {
                                odd.push(mid_vertex(right, w));
                            }
                        }
                        out.push(odd);
                    }
                }
                Cells::Lattice(out)
            }
            Cells::Patches(patches) => {
                Cells::Patches(patches.iter().flat_map(Patch::split).collect())
            }
        }
    }
}

/// The heap of one vertex, record, triangle and patch with colours of `n` components.
const fn vertex_heap(n: usize) -> usize {
    size_of::<Vertex>() + n * size_of::<f64>()
}

const fn record_heap(n: usize) -> usize {
    size_of::<u64>() + vertex_heap(n)
}

const fn triangle_heap(n: usize) -> usize {
    3 * vertex_heap(n)
}

const fn patch_heap(n: usize) -> usize {
    size_of::<Patch>() + 4 * n * size_of::<f64>()
}

/// The bytes left for the cells that [`parse`] reads.
struct Room {
    left: usize,
    /// A cell did not fit.
    past: bool,
}

impl Room {
    fn take(&mut self, bytes: usize) -> Option<()> {
        match self.left.checked_sub(bytes) {
            Some(left) => {
                self.left = left;
                Some(())
            }
            None => {
                self.past = true;
                None
            }
        }
    }
}

/// Bounds of one mesh: `Limits::mesh_rounds` and the bytes left for its cells and its new data.
pub(crate) struct Bounds {
    pub rounds: u32,
    pub memory: usize,
}

/// Mesh `data` (decoded) of shading `dict` of type `kind` in `space` converted at
/// `way`: new dictionary (the caller sets `/ColorSpace`), raw data and the split count.
pub(crate) fn convert(
    colors: &mut Colors<'_>,
    dict: &Dict,
    data: &[u8],
    kind: i64,
    (space, way): (&Arc<ColorSpace>, Way),
    bounds: &Bounds,
) -> Result<Result<Converted, Refusal>, Error> {
    let Bounds { rounds, memory } = *bounds;
    let not_ready = |why: &str| Ok(Err((code::NOT_READY, why.to_string())));
    let n = space.components();
    let int = |k: &[u8]| dict.get(k).and_then(Object::as_int);
    let coord = int(b"BitsPerCoordinate").filter(|v| [1, 2, 4, 8, 12, 16, 24, 32].contains(v));
    let comp = int(b"BitsPerComponent").filter(|v| [1, 2, 4, 8, 12, 16].contains(v));
    let flag = match kind {
        5 => Some(0),
        _ => int(b"BitsPerFlag").filter(|v| [2, 4, 8].contains(v)),
    };
    let decode: Option<Vec<f64>> = match dict.get(b"Decode") {
        Some(Object::Array(items)) => items
            .iter()
            .map(|o| match o {
                Object::Int(v) => Some(*v as f64),
                Object::Real(v) => Some(v.value()),
                _ => None,
            })
            .collect(),
        _ => None,
    };
    let (Some(coord), Some(comp), Some(flag), Some(decode)) = (coord, comp, flag, decode) else {
        return not_ready("mesh data");
    };
    if decode.len() < 4 + 2 * n {
        return not_ready("mesh data");
    }
    let layout = Layout {
        coord: coord as u8,
        comp: comp as u8,
        flag: flag as u8,
        n,
        decode: decode
            .get(4..4 + 2 * n)
            .unwrap_or_default()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|[d0, d1]| (*d0, *d1))
            .collect(),
    };
    let per_row = match kind {
        5 => match int(b"VerticesPerRow").and_then(|v| usize::try_from(v).ok()) {
            Some(v) if v >= 2 => v,
            _ => return not_ready("mesh data"),
        },
        _ => 0,
    };
    let past = || Err(Error::new(code::LIMIT, "memory limit exceeded"));
    let mut room = Room {
        left: memory.saturating_sub(data.len()),
        past: false,
    };
    let mut cells = match parse(&layout, data, kind, per_row, &mut room) {
        Some(cells) => cells,
        None if room.past => return past(),
        None => return not_ready("mesh data"),
    };
    let model = colors.target.model;
    let outputs = model.components();
    let lab = Lab::new(colors.target).map_err(|e| Error::new(code::NOT_READY, e))?;
    let mut check = Check {
        colors,
        space,
        way,
        lab,
        outputs,
        memo: BTreeMap::new(),
        // A sixteenth of the memory: a map can leave half of its nodes empty.
        remembered: memory / 16 / (2 * size_of::<(Vec<u64>, [u16; 4])>() + n * size_of::<u64>()),
    };
    let fault = "mesh color conversion fault";
    // Bytes per cell after a split: type 4, three vertices; type 5, two vertices per
    // triangle at most; patches, 16 points and 4 colours.
    let vertex_bits = u64::from(layout.flag) + 2 * u64::from(layout.coord) + 16 * outputs as u64;
    let cell_bytes = match kind {
        4 => 3 * vertex_bits.div_ceil(8),
        5 => 2 * vertex_bits.div_ceil(8),
        _ => (u64::from(layout.flag) + 32 * u64::from(layout.coord) + 64 * outputs as u64)
            .div_ceil(8),
    };
    let mut splits = 0usize;
    let mut done = 0u32;
    loop {
        match cells.over(&mut check) {
            Ok(false) => break,
            Ok(true) => {}
            Err(_) => return not_ready(fault),
        }
        if done >= rounds {
            return not_ready("mesh subdivision limit");
        }
        let count = cells.count();
        let next = (count as u64).saturating_mul(4).saturating_mul(cell_bytes);
        // The present cells and the four that each of them becomes are there together.
        if next > memory as u64 || cells.heap(n).saturating_mul(5) > memory {
            return past();
        }
        splits = splits.saturating_add(count);
        cells = cells.split();
        done += 1;
    }
    let mut w = Writer::default();
    let written = write(&mut check, &layout, &cells, kind, model, &mut w);
    if written.is_err() {
        return not_ready(fault);
    }
    w.align();
    if w.out.len() > memory {
        return past();
    }
    let mut new = dict.clone();
    let key = |k: &[u8]| Name::new(k);
    new.insert(key(b"BitsPerComponent"), Object::Int(16));
    let mut decode_out: Vec<Object> = match dict.get(b"Decode") {
        Some(Object::Array(items)) => items.iter().take(4).cloned().collect(),
        _ => Vec::new(),
    };
    for _ in 0..outputs {
        decode_out.extend([Object::Int(0), Object::Int(1)]);
    }
    new.insert(key(b"Decode"), Object::Array(decode_out));
    if let Cells::Lattice(rows) = &cells {
        let per_row = rows.first().map_or(0, Vec::len);
        new.insert(key(b"VerticesPerRow"), Object::Int(per_row as i64));
    }
    new.insert(key(b"Filter"), Object::Name(Name::new(&b"FlateDecode"[..])));
    new.remove(b"DecodeParms");
    Ok(Ok(Converted {
        dict: new,
        data: w.out,
        splits,
    }))
}

/// Cells of the stream as the renderer reads them; `None`: broken data (a cut cell, a
/// first flag other than 0, a flag over 2 (type 4) or 3 (types 6, 7), a cut lattice row), or
/// cells that `room` cannot hold. Each is counted there before it is kept.
fn parse(
    layout: &Layout,
    data: &[u8],
    kind: i64,
    per_row: usize,
    room: &mut Room,
) -> Option<Cells> {
    let mut b = Bits { data, pos: 0 };
    match kind {
        4 => {
            let mut records: Vec<(u64, Vertex)> = Vec::new();
            let mut triangles: Vec<[Vertex; 3]> = Vec::new();
            loop {
                b.align();
                if b.left() < u64::from(layout.flag) {
                    break;
                }
                let flag = b.read(layout.flag)?;
                let v = layout.vertex(&mut b)?;
                let count = if flag == 0 { 3 } else { 1 };
                room.take(count * record_heap(layout.n) + triangle_heap(layout.n))?;
                records.push((flag, v.clone()));
                let tri = match (flag, triangles.last()) {
                    (0, _) => {
                        let mut out = vec![v];
                        for _ in 0..2 {
                            let f = b.read(layout.flag)?;
                            let w = layout.vertex(&mut b)?;
                            records.push((f, w.clone()));
                            out.push(w);
                        }
                        <[Vertex; 3]>::try_from(out).ok()?
                    }
                    (1, Some([_, vb, vc])) => [vb.clone(), vc.clone(), v],
                    (2, Some([va, _, vc])) => [va.clone(), vc.clone(), v],
                    _ => return None,
                };
                triangles.push(tri);
            }
            Some(Cells::Free { records, triangles })
        }
        5 => {
            let mut rows: Vec<Vec<Vertex>> = Vec::new();
            let bits = 2 * u64::from(layout.coord) + layout.n as u64 * u64::from(layout.comp);
            // A row the data cannot hold, or a vertex of no bits, before the row is allocated.
            let fit = b.left().checked_div(bits.div_ceil(8) * 8)?;
            if per_row as u64 > fit {
                return None;
            }
            let mut row = Vec::new();
            while b.left() >= bits {
                if row.is_empty() {
                    room.take(per_row.saturating_mul(vertex_heap(layout.n)))?;
                    row.reserve_exact(per_row);
                }
                row.push(layout.vertex(&mut b)?);
                if row.len() == per_row {
                    rows.push(std::mem::take(&mut row));
                }
            }
            row.is_empty().then_some(Cells::Lattice(rows))
        }
        6 | 7 => {
            let mut patches: Vec<Patch> = Vec::new();
            loop {
                b.align();
                if b.left() < u64::from(layout.flag) {
                    break;
                }
                let flag = b.read(layout.flag)?;
                room.take(patch_heap(layout.n))?;
                let mut points = [[0.0; 2]; 16];
                let mut colors: [Vec<f64>; 4] = Default::default();
                let first = match (flag, patches.last()) {
                    (0, _) => 0,
                    (1..=3, Some(prev)) => {
                        let stream: Vec<Point> =
                            ORDER.iter().map(|ij| at(&prev.net, *ij)).collect();
                        let f = flag as usize;
                        for (k, slot) in points.iter_mut().take(4).enumerate() {
                            *slot = *stream.get((3 * f + k) % 12)?;
                        }
                        for (k, slot) in colors.iter_mut().take(2).enumerate() {
                            *slot = prev.colors.get((f + k) % 4)?.clone();
                        }
                        4
                    }
                    _ => return None,
                };
                let last = if kind == 7 { 16 } else { 12 };
                for slot in points.iter_mut().take(last).skip(first) {
                    *slot = layout.point(&mut b)?;
                }
                for slot in colors.iter_mut().skip(if first == 0 { 0 } else { 2 }) {
                    *slot = layout.color(&mut b)?;
                }
                let mut net = [[[0.0; 2]; 4]; 4];
                for ((i, j), p) in ORDER.iter().zip(points) {
                    if let Some(slot) = net.get_mut(*i).and_then(|column| column.get_mut(*j)) {
                        *slot = p;
                    }
                }
                if kind == 6 {
                    coons(&mut net);
                }
                patches.push(Patch { flag, net, colors });
            }
            Some(Cells::Patches(patches))
        }
        _ => None,
    }
}

/// Writes `cells`: unsplit, as read (flags, implicit values); split, every cell anew.
fn write(
    check: &mut Check<'_, '_>,
    layout: &Layout,
    cells: &Cells,
    kind: i64,
    model: Model,
    w: &mut Writer,
) -> Result<(), String> {
    match cells {
        Cells::Free { records, triangles } => {
            let fresh: Vec<(u64, &Vertex)>;
            let list: Vec<(u64, &Vertex)> = if records.is_empty() {
                fresh = triangles.iter().flatten().map(|v| (0, v)).collect();
                fresh
            } else {
                records.iter().map(|(f, v)| (*f, v)).collect()
            };
            for (flag, v) in list {
                w.put(flag, layout.flag);
                layout.put_point(w, v.p);
                check.put_color(w, &v.c, model)?;
                w.align();
            }
        }
        Cells::Lattice(rows) => {
            for v in rows.iter().flatten() {
                layout.put_point(w, v.p);
                check.put_color(w, &v.c, model)?;
                w.align();
            }
        }
        Cells::Patches(patches) => {
            let last = if kind == 7 { 16 } else { 12 };
            for p in patches {
                let first = if p.flag == 0 { 0 } else { 4 };
                w.put(p.flag, layout.flag);
                for ij in ORDER.iter().take(last).skip(first) {
                    layout.put_point(w, at(&p.net, *ij));
                }
                for c in p.colors.iter().skip(if first == 0 { 0 } else { 2 }) {
                    check.put_color(w, c, model)?;
                }
                w.align();
            }
        }
    }
    Ok(())
}
