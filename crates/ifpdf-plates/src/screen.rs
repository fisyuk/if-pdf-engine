//! The default screen of the screened 1-bit devices `pbmraw`, `pngmono` and `tiffsep1`.
//!
//!
//! ISO 32000-2 §10.5 and §10.6 leave the default halftone and the default transfer function to
//! the output device; these are gs 10.08.0's, from measurements:
//!
//!
//! - the choice by `r = min(rx, ry)` (R35 §1.1): below 150 ppi a 16 × 16 dispersed dither for
//!   every component; from 150 ppi a dot screen at 45° (gray, black, spot), 75° (cyan), 15°
//!   (magenta), 90° (yellow), one 45° screen for every plate from 800 ppi; the transfer
//!   `x^0.8` from 150 to 799 ppi, the identity otherwise;
//! - the cell from frequency and angle (§1.2), the pixel order with its single-precision steps
//!   (§1.3), the spot functions (§1.4), the level arithmetic (§1.5); phase 0 from the raster
//!   origin.
//!
//! A screen is a function of (rx, ry, component): build it once per run and share it. Its
//! input is an 8-bit sample ([`Screen::row`]) or a 16-bit component value `w`
//! ([`Screen::row16`]): on a gray device the stored sample (255 = white, additive), on a plate
//! the ink amount (0 = no ink, subtractive); the 8-bit sample `s` is the component value
//! `s/255`, so `w = 257·s`. Its output is a packed row, 1 = ink (on a gray device 1 = black),
//! as the 1-bit writers take it.
//!
//! On a plate the 16-bit input also carries the codes of 8-bit plate bytes
//! ([`Screen::byte_code`]): a byte that gs screens by its 8-bit value, not as a fill of its level.
//!

use crate::error::Error;

/// The component a screen serves.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScreenInk {
    /// The one component of a gray device: stored samples, 255 = white.
    Gray,
    /// The cyan plate: ink amounts, 0 = no ink.
    Cyan,
    /// The magenta plate.
    Magenta,
    /// The yellow plate.
    Yellow,
    /// The black plate.
    Black,
    /// A spot plate.
    Spot,
}

/// Largest number of levels of a cell (the strip holds that many ranks).
const MAX_LEVELS: i64 = 1 << 22;
/// The top of the level scale of R35 §1.5 (1.0).
const TOP: i64 = 32_760;

/// A default screen: the ranks of one strip (R35 §1.3) and the threshold of every 8-bit sample.
#[derive(Clone, Debug)]
pub struct Screen {
    /// Tile width `W`.
    width: u32,
    /// Tile height `H`.
    height: u32,
    /// Strip height `D`.
    strip: u32,
    /// Shift `S` of the strip from one strip row band to the next.
    shift: u32,
    /// Number of levels `C`.
    levels: u32,
    /// Ranks ρ of the strip, `W × D`, row by row.
    ranks: Vec<u32>,
    /// The default transfer table of R35 §1.5 step 2, when it is not the identity.
    transfer: Option<[i64; 256]>,
    /// Subtractive component (a plate).
    plate: bool,
    /// Per 8-bit sample: pixels of rank at least this carry ink.
    thresholds: [u32; 256],
    /// Per plate byte `b` of a code ([`Screen::byte_code`]): pixels of rank at least this carry
    /// ink.
    code_thresholds: [u32; 256],
}

/// The chosen cell of R35 §1.2.
struct Cell {
    m: i64,
    n: i64,
    m2: i64,
    n2: i64,
    r: i64,
}

impl Screen {
    /// The default screen of component `ink` at resolution `rx` × `ry` ppi (fractional values
    /// as they are). Non-finite or non-positive resolutions, a degenerate cell or one of more
    /// than 2²² levels are [`Error::Usage`].
    pub fn new(rx: f64, ry: f64, ink: ScreenInk) -> Result<Screen, Error> {
        if !(rx.is_finite() && ry.is_finite() && rx > 0.0 && ry > 0.0) {
            return Err(Error::Usage(format!("screen resolution {rx} × {ry}")));
        }
        let r = rx.min(ry);
        let dither = r < 150.0;
        let angle = if dither || r >= 800.0 {
            if dither { 0 } else { 45 }
        } else {
            match ink {
                ScreenInk::Cyan => 75,
                ScreenInk::Magenta => 15,
                ScreenInk::Yellow => 90,
                ScreenInk::Gray | ScreenInk::Black | ScreenInk::Spot => 45,
            }
        };
        let freq = if dither {
            r as f32 / 16.001
        } else {
            let f0 = match (r / 100.0).floor() as i64 {
                ..=2 => 46.0,
                3..=5 => 60.0,
                6..=9 => 106.0,
                10..=14 => 133.0,
                _ => 150.0,
            };
            f32::min(f0, r as f32 / 4.01)
        };
        let cell = cell(rx, ry, freq, angle)
            .ok_or_else(|| Error::Usage(format!("no screen cell at {rx} × {ry} ppi")))?;
        let (ma, na, m2a, n2a) = (cell.m.abs(), cell.n.abs(), cell.m2.abs(), cell.n2.abs());
        let c = ma * m2a + na * n2a;
        let d = gcd(m2a, na);
        let d2 = gcd(ma, n2a);
        if c <= 0 || d <= 0 || d2 <= 0 {
            return Err(Error::Usage(format!(
                "degenerate screen cell at {rx} × {ry} ppi"
            )));
        }
        if c > MAX_LEVELS {
            return Err(Error::Usage(format!(
                "screen cell of {c} levels at {rx} × {ry} ppi, limit {MAX_LEVELS}"
            )));
        }
        let (w, h) = (c / d, c / d2);
        let shift = shift(&cell, d, w)
            .ok_or_else(|| Error::Usage(format!("no screen shift at {rx} × {ry} ppi")))?;
        let ranks = ranks(&cell, c, w, d, dither);
        let transfer = (!dither && r < 800.0).then(transfer_table);
        let mut screen = Screen {
            width: w as u32,
            height: h as u32,
            strip: d as u32,
            shift: shift as u32,
            levels: c as u32,
            ranks,
            transfer,
            plate: ink != ScreenInk::Gray,
            thresholds: [0; 256],
            code_thresholds: [0; 256],
        };
        let mut thresholds = [0u32; 256];
        for (s, t) in thresholds.iter_mut().enumerate() {
            *t = screen_threshold(&screen, 257 * s as u32);
        }
        screen.thresholds = thresholds;
        let mut code_thresholds = [0u32; 256];
        for (b, t) in code_thresholds.iter_mut().enumerate() {
            *t = code_threshold(&screen, b as u8);
        }
        screen.code_thresholds = code_thresholds;
        Ok(screen)
    }

    /// The code of the plate byte `b` (0 = no ink) on the 16-bit input of a plate screen: the
    /// paint is screened by its 8-bit byte, as gs's 8-bit screen path does, not as a fill of its
    /// level. The code is 257·b + 1 for an even `b` and 257·b − 2 for an odd one: an odd number,
    /// so never the least value of a level (`⌊w/2⌋ − ⌊w/8192⌋` of an odd `w` equals that of `w −
    /// 1`), which every solid paint writes, and never a multiple of 257, which the other 8-bit
    /// paints write.
    pub fn byte_code(b: u8) -> u16 {
        let w = 257 * u16::from(b);
        if b.is_multiple_of(2) { w + 1 } else { w - 2 }
    }

    /// The plate byte of a code ([`Screen::byte_code`]); `None` for every other value.
    pub fn code_byte(w: u16) -> Option<u8> {
        let (q, r) = (w / 257, w % 257);
        match r {
            1 if q.is_multiple_of(2) => u8::try_from(q).ok(),
            255 if q.is_multiple_of(2) => u8::try_from(q + 1).ok(),
            _ => None,
        }
    }

    /// The tile size `W × H` in device pixels.
    pub fn tile(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// The number of levels `C` of the cell.
    pub fn levels(&self) -> u32 {
        self.levels
    }

    /// The rank of device pixel (x, y), rows from the top (R35 §1.3 step 6, §1.5 step 5).
    #[doc(hidden)]
    pub fn rank(&self, x: u32, y: u32) -> u32 {
        let yy = y % self.height;
        let (q, j) = (yy % self.strip, yy / self.strip);
        let shift = (u64::from(j) * u64::from(self.shift) % u64::from(self.width)) as u32;
        let p = ((u64::from(x % self.width) + u64::from(shift)) % u64::from(self.width)) as usize;
        let at = q as usize * self.width as usize + p;
        self.ranks.get(at).copied().unwrap_or(0)
    }

    /// The level `k` of R35 §1.5 (steps 1–3) of the 16-bit component value `w` (0 … 65535):
    /// on a gray device `k` pixels are white, on a plate `k` pixels carry ink.
    #[doc(hidden)]
    pub fn level(&self, w: u32) -> u32 {
        let w = i64::from(w.min(65_535));
        let mut n = w / 2 - w / 8192;
        if let Some(table) = &self.transfer {
            n = if self.plate {
                TOP - lookup(table, TOP - n)
            } else {
                lookup(table, n)
            };
        }
        let k = n.clamp(0, TOP) * (i64::from(self.levels) + 1) / (TOP + 1);
        k as u32
    }

    /// Whether device pixel (x, y) carries ink (on a gray device: is black) at the 16-bit
    /// component value `w`.
    #[doc(hidden)]
    pub fn ink_at(&self, x: u32, y: u32, w: u32) -> bool {
        self.rank(x, y) >= screen_threshold(self, w)
    }

    /// Screens row `y` of 8-bit samples `samples` into the packed row `out`, most significant
    /// bit first, 1 = ink (gray: 1 = black), padding 0. `out` holds ⌈len/8⌉ bytes; extra bytes
    /// are left as they are.
    pub fn row(&self, y: u32, samples: &[u8], out: &mut [u8]) {
        let yy = y % self.height;
        let (q, j) = (yy % self.strip, yy / self.strip);
        let w = self.width as usize;
        let start = q as usize * w;
        let strip = self.ranks.get(start..start + w).unwrap_or(&[]);
        if strip.len() != w {
            return;
        }
        let mut p = (u64::from(j) * u64::from(self.shift) % w as u64) as usize;
        for (byte, chunk) in out.iter_mut().zip(samples.chunks(8)) {
            let mut b = 0u8;
            for (bit, &s) in chunk.iter().enumerate() {
                let rank = strip.get(p).copied().unwrap_or(0);
                let thr = self.thresholds.get(usize::from(s)).copied().unwrap_or(0);
                if rank >= thr {
                    b |= 0x80 >> bit;
                }
                p += 1;
                if p == w {
                    p = 0;
                }
            }
            *byte = b;
        }
    }
}

impl Screen {
    /// Screens row `y` of 16-bit component values `w` (R35 §1.5 step 1; on a gray device 65535 =
    /// white) into the packed row `out`, as [`Screen::row`] screens 8-bit samples: `w = 257·s`
    /// gives the bits of sample `s` (the screen input of a solid paint keeps the level of its
    /// 16-bit colour). On a plate a code ([`Screen::byte_code`]) is screened by its byte; a gray
    /// screen reads every value as a level.
    pub fn row16(&self, y: u32, samples: &[u16], out: &mut [u8]) {
        let yy = y % self.height;
        let (q, j) = (yy % self.strip, yy / self.strip);
        let w = self.width as usize;
        let start = q as usize * w;
        let strip = self.ranks.get(start..start + w).unwrap_or(&[]);
        if strip.len() != w {
            return;
        }
        let mut p = (u64::from(j) * u64::from(self.shift) % w as u64) as usize;
        // The threshold of the last value: a page is mostly runs of one value.
        let mut last: Option<(u16, u32)> = None;
        for (byte, chunk) in out.iter_mut().zip(samples.chunks(8)) {
            let mut b = 0u8;
            for (bit, &v) in chunk.iter().enumerate() {
                let thr = match last {
                    Some((value, thr)) if value == v => thr,
                    _ => {
                        let code = Screen::code_byte(v).filter(|_| self.plate);
                        let thr = match code {
                            Some(b) => self
                                .code_thresholds
                                .get(usize::from(b))
                                .copied()
                                .unwrap_or(0),
                            None => screen_threshold(self, u32::from(v)),
                        };
                        last = Some((v, thr));
                        thr
                    }
                };
                let rank = strip.get(p).copied().unwrap_or(0);
                if rank >= thr {
                    b |= 0x80 >> bit;
                }
                p += 1;
                if p == w {
                    p = 0;
                }
            }
            *byte = b;
        }
    }
}

/// Pixels of rank at least this carry ink at the 16-bit value `w`.
fn screen_threshold(screen: &Screen, w: u32) -> u32 {
    let k = screen.level(w);
    if screen.plate {
        screen.levels - k.min(screen.levels)
    } else {
        k
    }
}

/// Pixels of rank at least this carry ink at the plate byte `b` of a code: the threshold at
/// which the gray screen turns the 8-bit sample `255 − b` black, k(T(N(257·(255 − b)))) with
/// the default transfer `T` in the gray direction. A fill of the same byte has `C − k(32760 −
/// T(32760 − N(257·b)))`.
fn code_threshold(screen: &Screen, b: u8) -> u32 {
    let w = 257 * i64::from(255 - b);
    let mut n = w / 2 - w / 8192;
    if let Some(table) = &screen.transfer {
        n = lookup(table, n);
    }
    (n.clamp(0, TOP) * (i64::from(screen.levels) + 1) / (TOP + 1)) as u32
}

fn gcd(a: i64, b: i64) -> i64 {
    let (mut a, mut b) = (a.abs(), b.abs());
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// cos and sin of `deg` degrees in single precision, exact at multiples of 90°.
fn cos_sin(deg: f64) -> (f32, f32) {
    if deg.rem_euclid(90.0) == 0.0 {
        match deg.rem_euclid(360.0) as i64 {
            0 => (1.0, 0.0),
            90 => (0.0, 1.0),
            180 => (-1.0, 0.0),
            _ => (0.0, -1.0),
        }
    } else {
        let rad = deg.to_radians();
        (rad.cos() as f32, rad.sin() as f32)
    }
}

/// The cell of R35 §1.2 for frequency `freq` and angle `angle` (degrees).
fn cell(rx: f64, ry: f64, freq: f32, angle: i64) -> Option<Cell> {
    let xx = rx as f32 / 72.0;
    let yy = -(ry as f32) / 72.0;
    let l = 72.0 / freq;
    let (cos, sin) = cos_sin(-(angle as f64));
    let u0 = f64::from(l * cos * xx);
    let v0 = f64::from(l * sin * yy);
    let sum = u0.abs() + v0.abs();
    if sum.is_nan() || sum <= 0.0 {
        return None;
    }
    let r = (1..=1024).find(|&r| sum * r as f64 >= 4.0)?;
    let rf = r as f64;
    let m0 = (u0 * rf + 0.0001).floor() as i64;
    let n0 = (v0 * rf + 0.0001).floor() as i64;
    let t = rx / ry;
    let (xx, yy) = (f64::from(xx), f64::from(yy));
    let (want_f, want_a) = (f64::from(freq), angle as f64);
    let mut best: Option<(f64, Cell)> = None;
    for (m, n) in [(m0 + 1, n0 + 1), (m0 + 1, n0), (m0, n0 + 1), (m0, n0)] {
        let (mf, nf) = (m as f64, n as f64);
        let e = (((v0 * rf - nf).powi(2) + (u0 * rf - mf).powi(2)) / (mf * mf + nf * nf)).sqrt();
        if e.is_nan() || best.as_ref().is_some_and(|(b, _)| e > *b) {
            continue;
        }
        let m2 = (mf / t + 0.5).floor() as i64;
        let n2 = (nf * t + 0.5).floor() as i64;
        best = Some((e, Cell { m, n, m2, n2, r }));
        let phi = (nf * xx).atan2(mf * yy);
        let a = (-phi.to_degrees()).rem_euclid(180.0);
        let f = if m != 0 {
            (72.0 * xx / mf * phi.cos()).abs() * rf
        } else {
            (72.0 * yy / nf * phi.sin()).abs() * rf
        };
        if (f - want_f).abs() <= 0.01 * want_f && (a - want_a).abs() <= 0.9 {
            break;
        }
    }
    best.map(|(_, c)| c)
}

/// The shift `S` of R35 §1.2 step 6.
fn shift(cell: &Cell, d: i64, w: i64) -> Option<i64> {
    if cell.m2 == 0 || cell.n == 0 {
        return Some(0);
    }
    let (mut h, mut k, mut t) = (0i64, 0i64, 0i64);
    let cap = 4 * (cell.m2.abs() + cell.n.abs()) + 16;
    for _ in 0..cap {
        if t == d {
            return Some((-(h * cell.m + k * cell.n2)).rem_euclid(w));
        }
        if t > d {
            k += cell.m2.signum();
            t -= cell.m2.abs();
        } else {
            h += cell.n.signum();
            t += cell.n.abs();
        }
    }
    None
}

/// A point mapping of R35 §1.3 step 1: the diagonal term rounded to single precision and added
/// to the offset in single precision, then the cross term, rounded to single precision, added
/// in double precision.
fn map(diag: f32, along: f64, offset: f32, cross: f32, other: f64) -> f64 {
    let a = (f64::from(diag) * along) as f32;
    f64::from(a + offset) + f64::from((f64::from(cross) * other) as f32)
}

/// Brings `v` into [−1, 1) by an even integer (R35 §1.3 step 3).
fn wrap(v: f64) -> f64 {
    let even = |a: f64| 2.0 * (a / 2.0).floor();
    if v < -1.0 {
        v + even(-v.ceil() + 1.0)
    } else if v >= 1.0 {
        v - even(v.floor() + 1.0)
    } else {
        v
    }
}

/// cos of `deg` degrees in single precision, exact at multiples of 90°.
fn cosd(deg: f32) -> f32 {
    cos_sin(f64::from(deg)).0
}

/// The spot functions of R35 §1.4.
fn spot(s: f32, t: f32, dither: bool) -> f32 {
    if dither {
        let i = ((s + 1.0) * 7.9999).floor().clamp(0.0, 15.0) as u32;
        let j = ((t + 1.0) * 7.9999).floor().clamp(0.0, 15.0) as u32;
        let (bi, bj) = ((i + 4) % 16, (j + 8) % 16);
        let b: u32 = (0..4)
            .map(|b| {
                let g = match ((bi >> b) & 1, (bj >> b) & 1) {
                    (0, 0) => 0,
                    (1, 1) => 1,
                    (0, 1) => 2,
                    _ => 3,
                };
                4u32.pow(3 - b) * g
            })
            .sum();
        b as f32 / 256.0
    } else {
        (1.08 * cosd(180.0 * (t + 1.0)) + 0.92 * cosd(180.0 * (s + 2.0))) / 2.0
    }
}

/// The ranks ρ of the strip, `W × D` (R35 §1.3 steps 1–5). Each cell coefficient is
/// `2·R·M'/C` (and so on) rounded once to single precision: with `G = 2/C` rounded first, the
/// 400, 799 and 800 ppi and 300 × 600 tiles differ from gs.
fn ranks(cell: &Cell, c: i64, w: i64, d: i64, dither: bool) -> Vec<u32> {
    let g = 2.0 / c as f64;
    let rr = cell.r;
    let alpha = (g * (rr * cell.m2) as f64) as f32;
    let beta = -((g * (rr * cell.n) as f64) as f32);
    let gamma = (g * (rr * cell.n2) as f64) as f32;
    let delta = (g * (rr * cell.m) as f64) as f32;
    let det = (f64::from(alpha) * f64::from(delta) - f64::from(beta) * f64::from(gamma)) as f32;
    let (ia, ib, ic, id) = (delta / det, -beta / det, -gamma / det, alpha / det);
    let ox = ((f64::from(delta) - f64::from(gamma)) / f64::from(det)) as f32;
    let oy = ((f64::from(alpha) - f64::from(beta)) / f64::from(det)) as f32;
    let (wu, du) = (w as usize, d as usize);
    let mut keys: Vec<(i64, usize)> = Vec::with_capacity(wu * du);
    for q in 0..du {
        for p in 0..wu {
            let (x, y) = (p as f64 + 0.501, q as f64 + 0.498);
            let s = map(alpha, x, -1.0, gamma, y);
            let t = map(delta, y, -1.0, beta, x);
            let (cs, ct) = (2.0 * (s / 2.0).ceil(), 2.0 * (t / 2.0).ceil());
            let bx = map(ia, cs, ox, ic, ct);
            let by = map(id, ct, oy, ib, cs);
            let (cx, cy) = (bx.floor() + 0.5, by.floor() + 0.5);
            let dx = p as f64 - cx + 0.501;
            let dy = q as f64 - cy + 0.498;
            let s1 = wrap(f64::from(alpha) * dx + f64::from(gamma) * dy + 1.0);
            let t1 = wrap(f64::from(beta) * dx + f64::from(delta) * dy + 1.0);
            let v = spot(s1 as f32, t1 as f32, dither);
            let key = ((f64::from(v) + 1.0) * 2_147_483_647.0).floor() as i64;
            keys.push((key, q * wu + p));
        }
    }
    keys.sort_unstable();
    let mut ranks = vec![0u32; wu * du];
    for (rank, &(_, at)) in keys.iter().enumerate() {
        if let Some(slot) = ranks.get_mut(at) {
            *slot = rank as u32;
        }
    }
    ranks
}

/// The default transfer `x^0.8` as the table of R35 §1.5 step 2.
fn transfer_table() -> [i64; 256] {
    let mut table = [0i64; 256];
    for (i, t) in table.iter_mut().enumerate() {
        let y: f32 = match i {
            0 => 0.0,
            255 => 1.0,
            _ => (i as f32 / 255.0).powf(0.8),
        };
        *t = if y >= 1.0 {
            TOP
        } else if y < 0.0 {
            0
        } else {
            ((f64::from(y) + 0.5 / TOP as f64) * TOP as f64).floor() as i64
        }
        .clamp(0, TOP);
    }
    table
}

/// The lookup of `n` (0 … 32760) in the transfer table (R35 §1.5 step 2).
fn lookup(table: &[i64; 256], n: i64) -> i64 {
    let s = n + n / 4096;
    let i = (s - s / 256) / 128;
    let b = 128 * i + i / 2 - i / 32;
    let d = n - b;
    let at = |i: i64| table.get(i.clamp(0, 255) as usize).copied().unwrap_or(0);
    if d == 0 {
        at(i)
    } else {
        at(i) + (d * (at(i + 1) - at(i))).div_euclid(128)
    }
}

#[cfg(test)]
mod tests {
    use super::{Screen, ScreenInk};

    /// Every byte's code decodes to the byte, and a gray screen reads a code as the value it is
    /// (`row16` against `ink_at`): only a plate screen decodes codes.
    #[test]
    fn codes_decode_on_plates_only() {
        for b in 0..=255u8 {
            assert_eq!(Screen::code_byte(Screen::byte_code(b)), Some(b), "byte {b}");
        }
        for res in [72.0, 300.0] {
            let screen = Screen::new(res, res, ScreenInk::Gray).expect("gray screen");
            let (w, h) = screen.tile();
            let mut out = vec![0u8; (w as usize).div_ceil(8)];
            for b in 0..=255u8 {
                let code = Screen::byte_code(b);
                let row = vec![code; w as usize];
                for y in 0..h {
                    screen.row16(y, &row, &mut out);
                    for x in 0..w {
                        let bit = out[(x / 8) as usize] & (0x80 >> (x % 8)) != 0;
                        assert_eq!(
                            bit,
                            screen.ink_at(x, y, u32::from(code)),
                            "{res} ppi, byte {b}, ({x}, {y})"
                        );
                    }
                }
            }
        }
    }
}
