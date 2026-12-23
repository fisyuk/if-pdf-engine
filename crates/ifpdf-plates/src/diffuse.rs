//! Error diffusion of the 1-bit devices `tiffscaled`, `pngmonod` and `tiffscaled4`.
//!
//!
//! ISO 32000-2 §10.6 leaves the halftone to the device; this is gs 10.08.0's, from
//! measurements:
//!
//! - per component, `v = Σ + e_fwd + E(x)` with `Σ` the plain sum of the N × N 8-bit samples
//!   of the output pixel; output 1 when `v ≥ 128·N²`, then `v −= 255·N²`;
//! - serpentine rows (even rows left to right, from the first row of each page), integer error
//!   with truncation toward zero, weights 7, 3, 5, 1 / 16 (the last one the remainder);
//! - the row ends: the below-behind share of the first pixel is dropped, the remainder of the
//!   last pixel goes two rows down to the pixel at that same end;
//! - CMYK (`tiffscaled4`): the components of a row in the order C, M, Y, K, the forward error
//!   carried from one component's row into the next, K's leftover dropped;
//! - `-dMinFeatureSize` 2 and above (§2.3): 2 × 2 groups of the kept value (0 on gray, 1 on
//!   CMYK).
//!
//! The rows come in order; the state is one error row per component, the two-rows-later
//! remainders and the marks of §2.3. Output: packed planes, most significant bit first, padding
//! 0, 1 = ink (on gray 1 = black), as the 1-bit writers take them.

/// The component layout of a diffusion.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Diffuse {
    /// One gray component of stored samples (255 = white); output 1 of R35 §2.2 is white, so
    /// the plane bit is its inverse; the kept value of §2.3 is 0 (black).
    Gray,
    /// Four ink components C, M, Y, K side by side (255 = full ink), the forward error carried
    /// from one component's row into the next; output 1 is ink; the kept value is 1.
    Cmyk,
}

/// State of one component.
#[derive(Clone, Debug)]
struct Component {
    /// E(x): the error stored for the pixels of the current row by the row above.
    errors: Vec<i64>,
    /// The errors being built for the next row.
    next: Vec<i64>,
    /// The remainder of the last pixel of the rows y − 2 and y − 1, by row parity: (x, value).
    late: [Option<(usize, i64)>; 2],
    /// §2.3: pixels of the current row marked "forced".
    forced: Vec<bool>,
    /// §2.3: the marks for the next row.
    forced_next: Vec<bool>,
    /// §2.3: pixels of the row above that took the kept value by test.
    tested: Vec<bool>,
    /// §2.3: pixels of the current row that took the kept value by test.
    tested_next: Vec<bool>,
}

impl Component {
    fn new(width: usize) -> Component {
        Component {
            errors: vec![0; width],
            next: vec![0; width],
            late: [None, None],
            forced: vec![false; width],
            forced_next: vec![false; width],
            tested: vec![false; width],
            tested_next: vec![false; width],
        }
    }
}

/// An error diffusion over the output rows of one page after another.
#[derive(Clone, Debug)]
pub struct Diffusion {
    kind: Diffuse,
    width: usize,
    /// Threshold `128·N²`.
    threshold: i64,
    /// Full value `255·N²`.
    full: i64,
    /// `-dMinFeatureSize` 2 and above.
    feature: bool,
    /// Output row within the page.
    y: u64,
    comps: Vec<Component>,
}

impl Diffusion {
    /// A diffusion of `width` output pixels per row at factor `n` (0 counts as 1); `feature`
    /// turns on R35 §2.3 (`-dMinFeatureSize` 2, 3, 4).
    pub fn new(kind: Diffuse, width: u32, n: u32, feature: bool) -> Diffusion {
        let area = i64::from(n.max(1)).pow(2);
        let width = width as usize;
        let count = match kind {
            Diffuse::Gray => 1,
            Diffuse::Cmyk => 4,
        };
        Diffusion {
            kind,
            width,
            threshold: 128 * area,
            full: 255 * area,
            feature,
            y: 0,
            comps: (0..count).map(|_| Component::new(width)).collect(),
        }
    }

    /// The number of components (1 or 4).
    pub fn components(&self) -> usize {
        self.comps.len()
    }

    /// Starts a new page: the error store and the marks are zeroed, the next row is row 0.
    pub fn start_page(&mut self) {
        let width = self.width;
        for c in &mut self.comps {
            *c = Component::new(width);
        }
        self.y = 0;
    }

    /// Diffuses the next output row: `sums` holds the block sums of the row, the components of
    /// a pixel side by side (`width × components` values); `planes` receives one packed row per
    /// component (⌈width/8⌉ bytes each), 1 = ink (gray: 1 = black).
    pub fn row(&mut self, sums: &[u32], planes: &mut [&mut [u8]]) {
        let (w, count) = (self.width, self.comps.len());
        let ltr = self.y.is_multiple_of(2);
        let parity = (self.y % 2) as usize;
        let mut carry = 0i64;
        let (threshold, full, feature, kind) = (self.threshold, self.full, self.feature, self.kind);
        let kept = match kind {
            Diffuse::Gray => 0u8,
            Diffuse::Cmyk => 1u8,
        };
        for (ci, (comp, plane)) in self.comps.iter_mut().zip(planes.iter_mut()).enumerate() {
            plane.iter_mut().for_each(|b| *b = 0);
            if let Some((x, v)) = comp.late.get_mut(parity).and_then(Option::take)
                && let Some(e) = comp.errors.get_mut(x)
            {
                *e += v;
            }
            let mut e_fwd = if kind == Diffuse::Cmyk { carry } else { 0 };
            let mut force = false;
            for step in 0..w {
                let x = if ltr { step } else { w - 1 - step };
                let ahead = if ltr {
                    (x + 1 < w).then_some(x + 1)
                } else {
                    x.checked_sub(1)
                };
                let behind = if ltr {
                    x.checked_sub(1)
                } else {
                    (x + 1 < w).then_some(x + 1)
                };
                let sum = sums.get(x * count + ci).copied().map_or(0, i64::from);
                let mut v = sum + e_fwd + comp.errors.get(x).copied().unwrap_or(0);
                let out = if feature && (force || comp.forced.get(x).copied().unwrap_or(false)) {
                    force = false;
                    kept
                } else {
                    let out = u8::from(v >= threshold);
                    if feature && out == kept {
                        if let Some(t) = comp.tested_next.get_mut(x) {
                            *t = true;
                        }
                        let above = comp.tested.get(x).copied().unwrap_or(false);
                        let above_ahead =
                            ahead.is_some_and(|a| comp.tested.get(a).copied().unwrap_or(false));
                        if !(above && above_ahead) {
                            force = true;
                            for at in [Some(x), ahead].into_iter().flatten() {
                                if let Some(f) = comp.forced_next.get_mut(at) {
                                    *f = true;
                                }
                            }
                        }
                    }
                    out
                };
                if out == 1 {
                    v -= full;
                }
                let a = 7 * v / 16;
                let b = 3 * v / 16;
                let c = 5 * v / 16;
                let rest = v - a - b - c;
                e_fwd = a;
                if let Some(e) = behind.and_then(|at| comp.next.get_mut(at))
                    && step > 0
                {
                    *e += b;
                }
                if let Some(e) = comp.next.get_mut(x) {
                    *e += c;
                }
                match ahead {
                    Some(at) => {
                        if let Some(e) = comp.next.get_mut(at) {
                            *e += rest;
                        }
                    }
                    None => {
                        if let Some(slot) = comp.late.get_mut(parity) {
                            *slot = Some((x, rest));
                        }
                    }
                }
                let bit = match kind {
                    Diffuse::Gray => out ^ 1,
                    Diffuse::Cmyk => out,
                };
                if bit == 1
                    && let Some(byte) = plane.get_mut(x / 8)
                {
                    *byte |= 0x80 >> (x % 8);
                }
            }
            carry = e_fwd;
            std::mem::swap(&mut comp.errors, &mut comp.next);
            comp.next.iter_mut().for_each(|e| *e = 0);
            std::mem::swap(&mut comp.forced, &mut comp.forced_next);
            comp.forced_next.iter_mut().for_each(|f| *f = false);
            std::mem::swap(&mut comp.tested, &mut comp.tested_next);
            comp.tested_next.iter_mut().for_each(|t| *t = false);
        }
        self.y += 1;
    }
}
