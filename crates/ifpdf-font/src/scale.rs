//! The size and matrix for FreeType, the 'bitmap/outline' threshold, the cache decision. The
//! transcendental functions come from the crate `libm` (not std: the output must be the same
//! on every system).

/// The result of the decomposition of §4.3: `FT_Set_Char_Size(size, size, xr, yr)` and
/// `FT_Set_Transform(matrix)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Scaled {
    /// The character size 26.6 (width = height).
    pub size: i64,
    pub xr: u32,
    pub yr: u32,
    /// The residual 16.16 matrix: xx, xy, yx, yy.
    pub matrix: [i64; 4],
}

/// A degenerate matrix of §4.2 → `[1, 0, 0, 1]` (16.16 FreeType: xx, xy, yx, yy).
pub fn nondegenerate(m: [i64; 4]) -> [i64; 4] {
    let [xx, xy, yx, yy] = m.map(|v| v as f64);
    if libm::hypot(xx, xy) == 0.0 || libm::hypot(yx, yy) == 0.0 {
        [1, 0, 0, 1]
    } else {
        m
    }
}

/// The device resolution per axis (rx, ry) in ppi, fractional. An integer `ppi` is the same number
/// on both axes. The cache keys and the pair count are by the axis bits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Resolution(pub [f64; 2]);

impl From<u32> for Resolution {
    fn from(ppi: u32) -> Resolution {
        Resolution([f64::from(ppi); 2])
    }
}

impl From<[f64; 2]> for Resolution {
    fn from(pair: [f64; 2]) -> Resolution {
        Resolution(pair)
    }
}

impl Resolution {
    /// The axis bits: the key of the caches and of the count of pairs.
    pub(crate) fn bits(self) -> [u64; 2] {
        self.0.map(f64::to_bits)
    }

    /// The integer resolution for FreeType hx, hy (§4.2): trunc(r·65 536) >> 16, that is trunc(r)
    /// for r ≥ 0 (with `-r100.5` FreeType gets 100). Not a number and less than zero is 0, beyond
    /// `u32` is `u32::MAX`.
    pub fn whole(self) -> [u32; 2] {
        self.0.map(|r| {
            if r.is_nan() || r < 0.0 {
                0
            } else {
                r.trunc().min(f64::from(u32::MAX)) as u32
            }
        })
    }
}

/// The decomposition of the character matrix into the size, the resolution and the residual matrix
/// for FreeType. `m` is the 16.16 matrix of §4.2 (xx, xy, yx, yy), `res` is the device resolution
/// per axis (FreeType gets their integer parts hx, hy, §4.2), `upem` is the units per em of the
/// FreeType face. A degenerate `m` is first replaced by §4.2 ([`nondegenerate`]). The resolutions
/// are counted as integers without a limit; a result that does not fit `u32` is 0 (FreeType then
/// takes the resolution of the other axis).
///
/// The size is chosen so that FreeType stays within its limits: not less than 1 pt, not less than
/// 35.4375 px per em by width, not more than 72·U by height; hinting and the FreeType roundings
/// depend on the size and the resolution. The numbers and the order of the limits are from §4.3:
/// each limit takes the result of the previous one, the resolution limit by multiplication.
pub fn decompose(m: [i64; 4], res: impl Into<Resolution>, upem: u16) -> Scaled {
    let [hx, hy] = res.into().whole().map(f64::from);
    let rows = |m: &[i64; 4]| {
        let [xx, xy, yx, yy] = m.map(|v| v as f64);
        (libm::hypot(xx, xy), libm::hypot(yx, yy))
    };
    let em_cap = 72.0 * f64::from(upem.max(512));

    // Small scale: rows shorter than 64 are stretched, the resolution is as many times smaller. The
    // multiplier of row x goes to the first column, that of row y to the second.
    let mut m = nondegenerate(m);
    let (mut row_x, mut row_y) = rows(&m);
    let (grow_x, grow_y) = if row_x < 64.0 || row_y < 64.0 {
        let grow = (64.0 / row_x, 64.0 / row_y);
        let [xx, xy, yx, yy] = m.map(|v| v as f64);
        m = [
            (xx * grow.0) as i64,
            (xy * grow.1) as i64,
            (yx * grow.0) as i64,
            (yy * grow.1) as i64,
        ];
        (row_x, row_y) = rows(&m);
        grow
    } else {
        (1.0, 1.0)
    };
    // Resolutions (§4.3): at hx ≠ hy FreeType gets the larger b on both axes, and the rows of m get
    // the multipliers ax = trunc(hx/b·65 536), ay = trunc(hy/b·65 536) through `FT_MulFix`; the row
    // lengths are not recomputed after that.
    let res = |h: f64, grow: f64| (h / grow) as i64;
    let (mut xr, mut yr) = if hx == hy {
        (res(hx, grow_x), res(hy, grow_y))
    } else {
        let b = hx.max(hy);
        let ax = (hx / b * 65536.0) as i64;
        let ay = (hy / b * 65536.0) as i64;
        let [xx, xy, yx, yy] = m;
        m = [
            mul_fix(ax, xx),
            mul_fix(ax, xy),
            mul_fix(ay, yx),
            mul_fix(ay, yy),
        ];
        (res(b, grow_x), res(b, grow_y))
    };

    // FreeType's size limits in points.
    let mut size = (row_x / 65536.0).min(row_y / 65536.0);
    if size < 1.0 {
        size *= 1.016 / size;
    }
    if size * (xr as f64) < 2268.0 / 64.0 {
        size *= (2400.0 / 64.0) / (xr as f64 * size);
    }
    let mut k = 1.0;
    while size * yr as f64 > em_cap && xr > 0 && yr > 0 && size > 0.0 {
        if size < yr as f64 {
            xr /= 2;
            yr /= 2;
            k *= 2.0;
        } else {
            size /= 1.25;
        }
    }

    // The remainder: the matrix divided by the size, with a correction for the reduced resolution.
    let unit = (65536.0 / size * k) as i64;
    Scaled {
        size: (size * 64.0) as i64,
        xr: u32::try_from(xr).unwrap_or(0),
        yr: u32::try_from(yr).unwrap_or(0),
        matrix: m.map(|v| mul_fix(v, unit)),
    }
}

/// FreeType's `FT_MulFix` with a 64-bit `FT_Long` (`FT_MulFix_64`,
/// `include/freetype/internal/ftcalc.h` 2.15.0): a·b with wraparound (`MUL_INT64`), plus 0x8000 and
/// −1 for a negative one (`ADD_INT64`), an arithmetic shift by 16. In Rust on any platform: on
/// LLP64 `FT_Long` is 32-bit, and FreeType would truncate the inputs and the result. On Linux and
/// macOS it is the same as `FT_MulFix`, on any inputs.
pub(crate) fn mul_fix(a: i64, b: i64) -> i64 {
    let ab = a.wrapping_mul(b);
    ab.wrapping_add(0x8000 + (ab >> 63)) >> 16
}

/// `FT_Matrix_Multiply(a, b)` (`src/base/ftcalc.c` 2.15.0): b := a × b, the order xx, xy, yx, yy,
/// each a sum of two [`mul_fix`] with wraparound (`ADD_LONG`); in Rust, not through FreeType. The
/// decomposition at one resolution on both axes does not need the product (§4.3); the function
/// remains a check against FreeType in tests.
#[cfg(test)]
pub(crate) fn multiply(a: [i64; 4], b: [i64; 4]) -> [i64; 4] {
    let [axx, axy, ayx, ayy] = a;
    let [bxx, bxy, byx, byy] = b;
    let sum = |p: i64, q: i64| p.wrapping_add(q);
    [
        sum(mul_fix(axx, bxx), mul_fix(axy, byx)),
        sum(mul_fix(axx, bxy), mul_fix(axy, byy)),
        sum(mul_fix(ayx, bxx), mul_fix(ayy, byx)),
        sum(mul_fix(ayx, bxy), mul_fix(ayy, byy)),
    ]
}

/// LLP64 (`FT_Long` is 32 bits, Windows): FreeType will give a different answer than with 64
/// bits if the size request, the scale `FT_DivFix((size·res + 36)/72, upem)`
/// (`FT_Request_Metrics`) or an element of the 16.16 matrix does not fit in 32 bits. It does not
/// depend on the glyph. A size request beyond 2³¹ is rejected by the facade itself, as FreeType
/// does with 64 bits.
pub fn llp64_size_overflow(scaled: &Scaled, upem: u16) -> bool {
    llp64_scale(scaled, upem).is_none()
}

/// FreeType scale (16.16) at the `scaled` size; `None` — the request, the scale or a matrix element
/// is beyond 2³¹.
fn llp64_scale(scaled: &Scaled, upem: u16) -> Option<i128> {
    let limit = i128::from(i32::MAX);
    let upem = i128::from(upem.max(1));
    let res = i128::from(scaled.xr.max(scaled.yr).max(1));
    let request = i128::from(scaled.size.max(64)) * res + 36;
    let scale = (request / 72 * 65536 + upem / 2) / upem;
    let matrix = scaled.matrix.iter().all(|&v| i128::from(v).abs() <= limit);
    (request <= limit && scale <= limit && matrix).then_some(scale)
}

/// [`llp64_size_overflow`] or a glyph coordinate after the scale and the matrix beyond 2³¹.
/// `extent` is the largest modulus of the box, shift and metrics of the glyph in program units
/// (the `FontBBox` of a face may be zero). An estimate from above: 2·extent·scale/65 536 + 64
/// (26.6), after the matrix × the largest sum of the moduli of a row / 65 536; the limit is 2³¹.
///
///
/// The factor 2 also holds the midpoints (a + b)/2 in `FT_Outline_Decompose` (`src/base/ftoutln.c`
/// 2.15.0, lines 126, 200, 257): on LLP64 the sum of two points beyond 2³¹ would wrap, so an
/// outline point is not farther than 2³⁰. For TrueType hinting at the limit half of 64 remains, ≈
/// 0.5 px before the matrix: (2·extent·scale/65 536 + 64)/2 = extent·scale/65 536 + 32. A point
/// that the byte code moved farther is not held by the estimate.
///
pub fn llp64_overflow(scaled: &Scaled, upem: u16, extent: i64) -> bool {
    let Some(scale) = llp64_scale(scaled, upem) else {
        return true;
    };
    let coord = 2 * i128::from(extent).abs().max(1) * scale / 65536 + 64;
    let [xx, xy, yx, yy] = scaled.matrix.map(|v| i128::from(v).abs());
    coord * (xx + xy).max(yx + yy) / 65536 > i128::from(i32::MAX)
}

/// The upper limit of the character cache of §6.2 at the resolution `res`:
/// max(4·⌊(trunc(18·rx/72) + 31)/32⌋·trunc(18·ry/72), 10 000).
pub fn upper(res: impl Into<Resolution>) -> u64 {
    let [w, h] = res.into().0.map(|r| {
        let v = (18.0 * r / 72.0).trunc();
        if v.is_nan() || v < 0.0 { 0 } else { v as u64 }
    });
    4u64.saturating_mul(w.div_ceil(32))
        .saturating_mul(h)
        .max(10_000)
}

/// The glyph bitmap size threshold in bytes (§6.2): below it a bitmap, otherwise an outline.
pub fn bitmap_cap(res: impl Into<Resolution>) -> u64 {
    let u = upper(res);
    (u + u / 2).min(80_000)
}

/// The gs raster row: ⌈w/64⌉·8 bytes on all platforms (§6.2).
pub fn raster(width: u64) -> u64 {
    width.div_ceil(64) * 8
}

/// The raster size in pixels by the 26.6 box (§6.2 item 1).
pub fn cbox_pixels(cbox: [i64; 4]) -> (u64, u64) {
    let [x0, y0, x1, y1] = cbox;
    let w = (((x1 + 63) & !63) - (x0 & !63)) >> 6;
    let h = (((y1 + 63) & !63) - (y0 & !63)) >> 6;
    (w.max(0) as u64, h.max(0) as u64)
}

/// A bitmap if `raster(w)·h < bitmap_cap` (strictly, §6.2 item 3).
pub fn is_bitmap(cbox: [i64; 4], res: impl Into<Resolution>) -> bool {
    let (w, h) = cbox_pixels(cbox);
    raster(w).saturating_mul(h) < bitmap_cap(res)
}

/// Whether the glyph goes into the gs character cache (§9): `cdim` is the box in pixels, iwidth =
/// trunc + 3, iheight = trunc + 3; there is no cache if iheight > ⌊upper / raster(iwidth)⌋. A pure
/// function; it does not depend on the capacity of our caches.
pub fn would_cache(cdim: [f64; 2], res: impl Into<Resolution>) -> bool {
    let dim = |v: f64| {
        if v.is_finite() && v >= 0.0 {
            (v.trunc() as u64).saturating_add(3)
        } else {
            u64::MAX
        }
    };
    let (iw, ih) = (dim(cdim[0]), dim(cdim[1]));
    let row = raster(iw);
    row != 0 && ih <= upper(res) / row
}
