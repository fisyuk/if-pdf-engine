//! Type 1 — a function-based shading: the pixels of one patch in the parameter space, each
//! with the colour of the function at its centre.
//!

use ifpdf_color::Painted;
use ifpdf_raster::{Area, PixelRect};

use super::axial::straight;
use super::color::{Args, Col};
use super::fill::{Canvas, Coverage};
use super::num::{self, Inverse, P};
use super::patch::Filler;

/// A parsed type 1 dictionary (§2).
pub(crate) struct Functional {
    /// `/Domain` — `[x0 x1 y0 y1]`, default `[0 1 0 1]`.
    pub(crate) domain: [f32; 4],
    /// `/Matrix` — parameters → the shading space, default identity.
    pub(crate) matrix: ifpdf_content::Matrix,
}

/// Drawing: the coverage pass, then the paint pass.
///
/// The probe of the group edge (`Canvas::probe`) runs the coverage pass alone, on the parts of the
/// drawing rectangle outside the frame.
///
///
///
///
///
///
///
/// The paint pass (D1, D2, D6) writes each covered pixel once with the colour of the function at
/// its centre (ISO 32000-2 8.7.4.5.2).
pub(crate) fn draw(
    f: &mut Filler<'_, '_, '_>,
    s: &Functional,
    ctm: &ifpdf_content::Matrix,
    to_raster: &[f64; 6],
    rect_user: [f64; 4],
) {
    let full = s.matrix.then(ctm);
    let Some(inverse) = Inverse::of(&s.matrix.gs) else {
        return;
    };
    let [px0, py0, px1, py1] = inverse.rect(rect_user[0], rect_user[1], rect_user[2], rect_user[3]);
    let domain = s.domain.map(f64::from);
    let [d0, d1, d2, d3] = domain;
    let (x0, x1) = (px0.max(d0), px1.min(d1));
    let (y0, y1) = (py0.max(d2), py1.min(d3));
    if !(x0 <= x1 && y0 <= y1) {
        return;
    }
    // D1: the pixel centre goes back through `/Matrix` × CTM × the device matrix, all from their
    // operands, the product in `f64` ([`chain`]).
    let Some(back) = ifpdf_content::Matrix::new(s.matrix.exact)
        .then(&ifpdf_content::Matrix::new(*to_raster))
        .inverse()
    else {
        return;
    };
    // Vertices 0…3 — the corners of §9 item 3 in their order: curve 0 (v) goes along x.
    let params = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)];
    let corners = params.map(|(x, y)| point(f, &full.gs, x, y));
    if f.canvas.probe {
        for strip in strips(&f.canvas) {
            f.canvas.r = strip;
            cover(f, corners);
            if f.stopped() {
                return;
            }
        }
        return;
    }
    let coverage = cover(f, corners);
    if f.stopped() {
        return;
    }
    paint(f, &back, domain, coverage);
    f.colors.row_end();
}

/// The exact chain to the raster of the geometry: the CTM `ctm` (its exact values) × the device
/// matrix `device`, in `f64`. `device` is the page device matrix where the CTM starts at the
/// default user space and the identity where it already ends on a cell raster (the caller in
/// `shading/mod.rs`).
pub(crate) fn chain(ctm: &[f64; 6], device: &[f64; 6]) -> [f64; 6] {
    ifpdf_content::Matrix::new(*ctm)
        .then(&ifpdf_content::Matrix::new(*device))
        .exact
}

/// The parts of the drawing rectangle outside the frame of the shading group, in the rows in which
/// the region is known: above it, below it, left and right of it.
pub(super) fn strips(canvas: &Canvas<'_>) -> impl Iterator<Item = PixelRect> + use<> {
    let r = canvas.r;
    let shift = canvas.shift;
    let raster = |p: PixelRect| PixelRect {
        x0: p.x0.saturating_sub(shift.0),
        y0: p.y0.saturating_sub(shift.1),
        x1: p.x1.saturating_sub(shift.0),
        y1: p.y1.saturating_sub(shift.1),
    };
    let f = canvas.frame.map_or(r, raster);
    let (top, bottom) = match canvas.region {
        Area::Cut { held, .. } => {
            let held = raster(*held);
            (r.y0.max(held.y0), r.y1.min(held.y1))
        }
        _ => (r.y0, r.y1),
    };
    let strip = |x0: i32, y0: i32, x1: i32, y1: i32| PixelRect {
        x0: x0.max(r.x0),
        y0: y0.max(top),
        x1: x1.min(r.x1),
        y1: y1.min(bottom),
    };
    [
        strip(r.x0, r.y0, r.x1, f.y0),
        strip(r.x0, f.y1, r.x1, r.y1),
        strip(r.x0, f.y0, f.x0, f.y1),
        strip(f.x1, f.y0, r.x1, f.y1),
    ]
    .into_iter()
    .filter(|p| !p.is_empty())
}

/// The culling rectangle of the drawing rectangle `r` in `fixed`: `r` widened by a pixel, since a
/// row of crossed edges paints one pixel past its edge (`row_end` in `fill.rs`), within the layout
/// rectangle.
pub(super) fn near([x0, y0, x1, y1]: [i64; 4], r: PixelRect) -> [i64; 4] {
    [
        x0.max((i64::from(r.x0) - 1) * 256),
        y0.max((i64::from(r.y0) - 1) * 256),
        x1.min((i64::from(r.x1) + 1) * 256),
        y1.min((i64::from(r.y1) + 1) * 256),
    ]
}

/// The coverage pass (D3): the patch with a constant colour without a function, the writers in
/// coverage mode; the covered pixels, in device coordinates.
///
/// Only the pieces near the drawing rectangle are walked ([`near`]). The layout rectangle itself
/// stays, so a piece that is walked covers the pixels it covers on the page.
fn cover(f: &mut Filler<'_, '_, '_>, corners: [P; 4]) -> Coverage {
    let r = f.canvas.r;
    if r.is_empty() {
        return Coverage::new(0, 0);
    }
    let cull = std::mem::replace(&mut f.cull, near(f.r, r));
    let uncut = std::mem::replace(&mut f.canvas.uncut, r);
    let shift = f.canvas.shift.1;
    f.canvas.coverage = Some(Coverage::new(
        r.y0.saturating_add(shift),
        r.y1.saturating_add(shift),
    ));
    let args = f.colors.args;
    f.colors.args = Args::None;
    f.colors.coverage = true;
    let col = Col::direct(vec![0.0; f.colors.n]);
    f.patch(&straight(
        corners,
        [col.clone(), col.clone(), col.clone(), col],
    ));
    f.colors.args = args;
    f.colors.coverage = false;
    f.canvas.uncut = uncut;
    f.cull = cull;
    f.canvas
        .coverage
        .take()
        .unwrap_or_else(|| Coverage::new(0, 0))
}

/// The paint pass (D1, D2, D5, D6): row by row, each covered pixel once, per segment first the
/// count of its pixels; per pixel one function call, the clamp, the conversion. A pixel whose
/// function or tint transform faults stays unpainted and the drawing goes on, so a pixel does not
/// depend on the others; the first fault and the first refusal are left in
/// [`Colors`](super::color::Colors) for the notes of the draw. An error and a space that is not
/// ready stop.
fn paint(f: &mut Filler<'_, '_, '_>, back: &[f64; 6], domain: [f64; 4], coverage: Coverage) {
    let [d0, d1, d2, d3] = domain;
    let clamp = |v: f64, lo: f64, hi: f64| {
        if v.is_nan() || v < lo {
            lo
        } else if v > hi {
            hi
        } else {
            v
        }
    };
    let planes = f.canvas.drawn.len();
    let shift = f.canvas.shift;
    let mut out = vec![0u16; planes];
    let mut values: Vec<u16> = Vec::new();
    f.colors.memo_off();
    // Lever (b): the device values by the exact bits of the clamped components, a direct map
    // overwritten on a collision (as the image colour cache); a hit skips the conversion as a hit
    // of the device cache of `Colors::device` does.
    let n = f.colors.n;
    let mut keys = vec![0u32; SLOTS * n];
    let mut kept = vec![0u16; SLOTS * planes];
    let mut full = vec![false; SLOTS];
    let mut fault = None;
    let mut refused = None;
    'rows: for (y, spans) in coverage.rows() {
        // The raster row of the device row, its centre.
        let j = f64::from(y) - f64::from(shift.1) + 0.5;
        for (x0, x1) in spans {
            if !f.canvas.count_computed(u64::try_from(x1 - x0).unwrap_or(0)) {
                break 'rows;
            }
            // The run of painted pixels `[start, x)`, its values in `values`.
            values.clear();
            let mut start = x0;
            for x in x0..x1 {
                let i = f64::from(x) - f64::from(shift.0) + 0.5;
                let [a, b, c, d, e, g] = *back;
                let (u, v) = (a * i + c * j + e, b * i + d * j + g);
                let (u, v) = (clamp(u, d0, d1) as f32, clamp(v, d2, d3) as f32);
                let col = f.colors.at2(u, v);
                if f.colors.stopped() {
                    f.canvas.pixel_row(y, start, x, &values);
                    if !skipped(f, &mut fault, &mut refused) {
                        break 'rows;
                    }
                    values.clear();
                    start = x + 1;
                    continue;
                }
                let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
                for v in col.c.iter() {
                    hash = (hash ^ u64::from(v.to_bits())).wrapping_mul(0x0100_0000_01b3);
                }
                let k = (hash ^ (hash >> 29)) as usize % SLOTS;
                let key = keys.get_mut(k * n..(k + 1) * n).unwrap_or_default();
                let at = k * planes..(k + 1) * planes;
                let hit = full.get(k).copied().unwrap_or(false)
                    && key.iter().zip(col.c.iter()).all(|(a, b)| *a == b.to_bits());
                if !hit {
                    f.colors.convert(&col.c, &mut out);
                    if f.colors.stopped() {
                        f.canvas.pixel_row(y, start, x, &values);
                        if !skipped(f, &mut fault, &mut refused) {
                            break 'rows;
                        }
                        values.clear();
                        start = x + 1;
                        continue;
                    }
                    for (slot, v) in key.iter_mut().zip(col.c.iter()) {
                        *slot = v.to_bits();
                    }
                    if let Some(slot) = kept.get_mut(at.clone()) {
                        slot.copy_from_slice(&out);
                    }
                    if let Some(slot) = full.get_mut(k) {
                        *slot = true;
                    }
                }
                values.extend_from_slice(kept.get(at).unwrap_or_default());
            }
            f.canvas.pixel_row(y, start, x1, &values);
            if f.stopped() {
                break 'rows;
            }
        }
    }
    f.colors.fault = f.colors.fault.or(fault);
    f.colors.painted = f.colors.painted.or(refused);
}

/// The pixel at which the colours stopped is skipped: its fault or refusal is kept in `fault` or
/// `refused` if it is the first and taken off the colours. `false`: the drawing stops, an error or
/// a space that is not ready.
pub(super) fn skipped(
    f: &mut Filler<'_, '_, '_>,
    fault: &mut Option<&'static str>,
    refused: &mut Option<Painted>,
) -> bool {
    if f.colors.error.is_some() || matches!(f.colors.painted, Some(Painted::Unready)) {
        return false;
    }
    *fault = fault.or(f.colors.fault.take());
    *refused = refused.or(f.colors.painted.take());
    true
}

/// The slots of the device values of the paint pass (lever (b)).
const SLOTS: usize = 4096;

/// A point in `fixed` (§1.1); outside `fixed` — saturated and marked 'outside the gs reference'
/// (R13).
fn point(f: &mut Filler<'_, '_, '_>, m: &[f32; 6], x: f64, y: f64) -> P {
    match num::to_fixed(m, x, y) {
        Some(p) => p,
        None => {
            f.far = true;
            num::to_fixed_saturated(m, x, y)
        }
    }
}
