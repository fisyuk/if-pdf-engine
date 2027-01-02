//! Samples and numbers and the `Indexed` index (§3.7).
//!
//! Each gs oddity is a named rule [`Rules`] with a rollback to the standard (R5, A2). By default
//! the rules that contradict the standard are off (decision 2026-11-29), the others — as in gs;
//! [`Rules::gs`] — all as in gs.

/// f32(1/255): the multiplier of the 'identity' and 'inversion' types (§3.2).
const INV255: f32 = (1.0f64 / 255.0) as f32;

/// The `frac` unit for 16 bits (§3.5).
const FRAC_ONE: u32 = 32760;

/// The decoding type (§3.2): one per image.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DecodeKind {
    /// Checked pairs [0 1]: the table by its own pair, the number is byte · f32(1/255).
    Identity,
    /// Checked pairs [1 0] at bps ≤ 8: the same.
    Inverse,
    /// The rest: the table is the identity, the number by the component pair (§3.3, §3.5).
    Arbitrary,
}

/// The gs rules with a rollback to the standard (R5). The default is in `impl Default`;
/// [`Rules::gs`] is all as in gs; [`Rules::standard`] is all the 'std.' rollbacks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rules {
    /// The decoding type by the pairs of components 0 and 1 (§3.2); the rollback is by all of them.
    pub kind_by_first_two: bool,
    /// The write into the integer table wraps mod 256 (§3.2); the rollback is saturation.
    pub table_wraps: bool,
    /// The error of the nibbles of 1 and 2 bits with several components (§3.4); the rollback is
    /// none.
    pub nibble_tables: bool,
    /// 16 bits through `frac` (§3.5); the rollback is direct, s / 65535.
    pub frac16: bool,
    /// The gs error for 16 bits with `/Interpolate` (§4.4 item 6; I24, I25): `/Decode [1 0]` has no
    /// effect, any other is f′ = D0 + f·255·F16, almost D0; the 'std.' rollback applies `/Decode`
    /// to the filter output, f′ = D0 + f·(D1 − D0).
    pub interp_decode16: bool,
    /// A table of 16 numbers for 1–4 bits with an 'arbitrary' `/Decode` under `/Interpolate` (§4.4
    /// item 6; I26, I27): the number is the cell ⌊β/16⌋, unfilled cells give 0; the 'std.' rollback
    /// is f′ = D0 + f·(D1 − D0).
    pub interp_table16: bool,
    /// §3.3 for 8 bits of the 'arbitrary' type: D0 + b·F with one rounding, like the fusion into an
    /// FMA in gs arm64 (the A3 case of an arbitrary `/Decode` of CMYK 8 in
    /// `crates/ifpdf-render/tests/images.tsv`, a Russian name); the rollback is the multiplication
    /// and the addition in float32 separately.
    pub decode_fma: bool,
}

/// The default is by the standard where gs contradicts it (decision 2026-11-29 'the standard
/// outranks gs'): the table wrap (ISO 32000-1 §8.9.5.2: a value outside the range is the nearest
/// allowed one), the nibbles of 1–2 bits and `/Decode` under `/Interpolate` (§8.9.5.2: the pair of
/// each component, linearly); the rules of precision and rounding (the type by components 0 and 1,
/// `frac` for 16 bits, FMA) are as in gs: the standard does not set them.
///
impl Default for Rules {
    fn default() -> Self {
        Self {
            kind_by_first_two: true,
            table_wraps: false,
            nibble_tables: false,
            frac16: true,
            interp_decode16: false,
            interp_table16: false,
            decode_fma: true,
        }
    }
}

impl Rules {
    /// All the gs 10.08.0 rules, including those that contradict the standard: for comparison with
    /// gs on equivalent cases.
    pub fn gs() -> Self {
        Self {
            kind_by_first_two: true,
            table_wraps: true,
            nibble_tables: true,
            frac16: true,
            interp_decode16: true,
            interp_table16: true,
            decode_fma: true,
        }
    }

    /// All the 'std.' rollbacks.
    pub fn standard() -> Self {
        Self {
            kind_by_first_two: false,
            table_wraps: false,
            nibble_tables: false,
            frac16: false,
            interp_decode16: false,
            interp_table16: false,
            decode_fma: false,
        }
    }
}

/// The sample numbers of the image by `/Decode` (§3.2–3.5).
///
/// [`Decode::numbers`] reads the fields at every pixel, some two at a time. Such a load over the
/// end of a memory page takes many times longer, and a value on the stack lies where the length of
/// the command line and of the environment puts it. So the alignment is not less than the size, and
/// no field pair ever lies on two pages.
#[derive(Clone, Debug)]
#[repr(align(128))]
pub struct Decode {
    bits: u8,
    pairs: Box<[(f32, f32)]>,
    kind: DecodeKind,
    rules: Rules,
    /// The byte table of each component for 2^bps inputs (bps ≤ 8).
    tables: Box<[[u8; 256]]>,
    /// F = f32(f32(D1 − D0)/255) for 8 bits of the 'arbitrary' type (§3.3).
    factor8: Box<[f32]>,
    /// The table L of 16 numbers for 1, 2, 4 bits of the 'arbitrary' type (§3.3).
    lookup: Box<[[f32; 16]]>,
    /// F16 = f32((D1 − D0)/32760) for 16 bits (§3.5).
    factor16: Box<[f32]>,
    /// The pairs as written in the file, in double: for [`Decode::exact`].
    exact: Box<[(f64, f64)]>,
}

const _: () = assert!(size_of::<Decode>() <= align_of::<Decode>());

impl Decode {
    /// `pairs` are the pairs of all components: the missing ones are already [0 1] (E11), the extra
    /// ones are dropped.
    pub fn new(pairs: &[(f32, f32)], bits: u8, rules: Rules) -> Decode {
        let n = 1u32 << bits.clamp(1, 16);
        let checked: &[(f32, f32)] = if rules.kind_by_first_two {
            pairs.get(..pairs.len().min(2)).unwrap_or_default()
        } else {
            pairs
        };
        let kind = if bits <= 8 && !checked.is_empty() && checked.iter().all(|p| *p == (0.0, 1.0)) {
            DecodeKind::Identity
        } else if bits <= 8 && !checked.is_empty() && checked.iter().all(|p| *p == (1.0, 0.0)) {
            DecodeKind::Inverse
        } else {
            DecodeKind::Arbitrary
        };
        let mut tables = Vec::new();
        if bits <= 8 {
            for &(d0, d1) in pairs {
                tables.push(match kind {
                    DecodeKind::Arbitrary => identity_table(n),
                    _ => pair_table(d0, d1, n, rules.table_wraps),
                });
            }
        }
        let factor = |(d0, d1): (f32, f32)| (f64::from(d1 - d0) / 255.0) as f32;
        let factor8 = pairs.iter().map(|p| factor(*p)).collect();
        // Cells that are multiples of 15/(n − 1) (§3.3); gs does not fill the others.
        let step = 15 / (n.clamp(2, 16) - 1) as usize;
        let lookup = pairs
            .iter()
            .map(|&(d0, d1)| {
                let f = factor((d0, d1));
                let mut table = [0f32; 16];
                for (i, entry) in table.iter_mut().enumerate() {
                    *entry = if i == 0 {
                        d0
                    } else if i == 15 {
                        d1
                    } else if i % step == 0 {
                        (f64::from(d0) + i as f64 * (255.0 / 15.0) * f64::from(f)) as f32
                    } else {
                        0.0
                    };
                }
                table
            })
            .collect();
        let factor16 = pairs
            .iter()
            .map(|&(d0, d1)| (d1 - d0) / FRAC_ONE as f32)
            .collect();
        Decode {
            bits,
            pairs: pairs.into(),
            kind,
            rules,
            tables: tables.into(),
            factor8,
            lookup,
            factor16,
            exact: pairs
                .iter()
                .map(|&(d0, d1)| (f64::from(d0), f64::from(d1)))
                .collect(),
        }
    }

    /// The pairs as written in the file (the `/Decode` numbers in double): for [`Decode::exact`];
    /// the numbers of [`Decode::numbers`] are by the float32 pairs, as in gs. Extra pairs have no
    /// effect.
    pub fn with_exact(mut self, pairs: &[(f64, f64)]) -> Decode {
        for (slot, pair) in self.exact.iter_mut().zip(pairs) {
            *slot = *pair;
        }
        self
    }

    /// The number of component `c` of pixel `x` of row `row` by ISO 32000-1 §8.9.5.2 in double:
    /// D0 + s·(D1 − D0)/(2^bpc − 1), the product before the division (for a sample midway between
    /// the indices it is exactly k + 0.5). For the `Indexed` index, by the standard (§8.6.6.3).
    pub fn exact(&self, row: &[u8], x: u32, c: usize) -> f64 {
        let comps = self.pairs.len().max(1);
        let s = sample(row, x as usize * comps + c, self.bits);
        let (d0, d1) = self.exact.get(c).copied().unwrap_or((0.0, 1.0));
        let max = f64::from((1u32 << self.bits.clamp(1, 16)) - 1);
        d0 + f64::from(s) * (d1 - d0) / max
    }

    pub fn kind(&self) -> DecodeKind {
        self.kind
    }

    /// The component.
    pub fn components(&self) -> usize {
        self.pairs.len()
    }

    /// The pair of component `c` (`None` means there is no such).
    pub fn pair(&self, c: usize) -> Option<(f32, f32)> {
        self.pairs.get(c).copied()
    }

    /// The table byte of component `c` for sample `v` (bps ≤ 8).
    pub fn byte(&self, c: usize, v: u32) -> u8 {
        self.tables
            .get(c)
            .and_then(|table| table.get(v as usize))
            .copied()
            .unwrap_or(0)
    }

    /// The numbers of pixel `x` of row `row` in float32, one per component; `out` is not shorter
    /// than the number of components.
    pub fn numbers(&self, row: &[u8], x: u32, out: &mut [f32]) {
        let comps = self.pairs.len();
        for (c, slot) in out.iter_mut().enumerate().take(comps) {
            let s = x as usize * comps + c;
            let v = sample(row, s, self.bits);
            let (d0, d1) = self.pairs.get(c).copied().unwrap_or((0.0, 1.0));
            *slot = if self.bits == 16 {
                if self.rules.frac16 {
                    let frac = (FRAC_ONE * (v + 1)) >> 16;
                    d0 + frac as f32 * self.factor16.get(c).copied().unwrap_or(0.0)
                } else {
                    d0 + v as f32 * ((d1 - d0) / 65535.0)
                }
            } else {
                // The table belongs to its component; with `nibble_tables` for 1 and 2 bits — by
                // the number of the row's nibble (§3.4).
                let b = self.byte(self.table_of(s, c), v);
                match self.kind {
                    DecodeKind::Identity | DecodeKind::Inverse => f32::from(b) * INV255,
                    DecodeKind::Arbitrary if self.bits == 8 => {
                        let factor = self.factor8.get(c).copied().unwrap_or(0.0);
                        if self.rules.decode_fma {
                            f32::from(b).mul_add(factor, d0)
                        } else {
                            d0 + f32::from(b) * factor
                        }
                    }
                    DecodeKind::Arbitrary => self
                        .lookup
                        .get(c)
                        .and_then(|l| l.get(usize::from(b >> 4)))
                        .copied()
                        .unwrap_or(0.0),
                }
            };
        }
    }
}

/// The 8-bit sample an image reads in place of its own on some devices, and the number of that
/// sample.
impl Decode {
    /// The sample of component `c` of pixel `x` of row `row` as the data holds it (0 to
    /// 2^bpc − 1).
    pub fn sample(&self, row: &[u8], x: u32, c: usize) -> u32 {
        let comps = self.pairs.len().max(1);
        sample(row, x as usize * comps + c, self.bits)
    }

    /// Every pair is [0 1] (the identity `/Decode` at any depth, 16 bits included).
    pub fn unit(&self) -> bool {
        !self.pairs.is_empty() && self.pairs.iter().all(|p| *p == (0.0, 1.0))
    }

    /// The number of the 8-bit sample `b` read with the identity `/Decode`: b·f32(1/255), the
    /// number [`Decode::numbers`] gives it (§3.2).
    pub fn byte_number(b: u8) -> f32 {
        f32::from(b) * INV255
    }

    /// Rule B: the byte of a decoded float32 number f, clamp(⌊f64(f)·255⌋, 0, 255).
    pub fn floor_byte(f: f32) -> u8 {
        (f64::from(f) * 255.0).floor().clamp(0.0, 255.0) as u8
    }

    /// Rule A: the 8-bit sample round(v/257) = ⌊v/257 + ½⌋ of a 16-bit sample v; v/257 + ½ is
    /// never an integer (257 is odd), so ⌊(v + 128)/257⌋ is the same on all 65,536 values.
    pub fn round16(v: u32) -> u8 {
        ((v.min(65535) + 128) / 257) as u8
    }
}

impl Decode {
    /// The table number for sample number `s` of the row of component `c`: its own; with
    /// [`Rules::nibble_tables`], 1 and 2 bits and several components, by the nibble number (§3.4).
    fn table_of(&self, s: usize, c: usize) -> usize {
        let comps = self.pairs.len();
        if self.rules.nibble_tables && self.bits <= 2 && comps > 1 {
            (s * self.bits as usize / 4) % comps
        } else {
            c
        }
    }

    /// The input of the `/Interpolate` filter (§4.4 item 1) for pixel `x`, by components: for 1–8
    /// bits, the write of the §3.2 table (for the 'arbitrary' type the table is the identity,
    /// `/Decode` comes after the filter); for 16 bits, `frac` of §3.5. The unpacking is the same as
    /// for the sampling (§3.4 for 1 and 2 bits; not described for the interpolation path: to be
    /// measured in A3).
    pub fn filter_input(&self, row: &[u8], x: u32, out: &mut [u16]) {
        let comps = self.pairs.len();
        for (c, slot) in out.iter_mut().enumerate().take(comps) {
            let s = x as usize * comps + c;
            let v = sample(row, s, self.bits);
            *slot = if self.bits == 16 {
                self.frac(v)
            } else {
                u16::from(self.byte(self.table_of(s, c), v))
            };
        }
    }

    /// The `frac` of a 16-bit sample (§3.5).
    fn frac(&self, v: u32) -> u16 {
        if self.rules.frac16 {
            ((FRAC_ONE * (v + 1)) >> 16) as u16
        } else {
            ((v * FRAC_ONE + 32767) / 65535) as u16
        }
    }

    /// [`Decode::filter_input`] of component `c` alone, of the pixels from number `x` on, as many
    /// as `out` holds; the bytes a short `row` misses are 0.
    pub fn filter_plane(&self, row: &[u8], x: u32, c: usize, out: &mut [u16]) {
        let comps = self.pairs.len();
        let first = x as usize * comps + c;
        if self.bits == 16 {
            for (k, slot) in out.iter_mut().enumerate() {
                *slot = self.frac(sample(row, first + k * comps, 16));
            }
            return;
        }
        // The table of a sample ([`Decode::table_of`]) repeats after four pixels at the latest.
        let tables = [0, 1, 2, 3].map(|k| self.tables.get(self.table_of(first + k * comps, c)));
        match tables {
            [Some(a), Some(b), Some(c), Some(d)] => {
                unpack(row, self.bits, (first, comps), [a, b, c, d], out);
            }
            _ => out.fill(0),
        }
    }

    /// The number of component `c` by the filter output v (`frac` 0…32 760; §4.4 item 6): f = f32(v
    /// / 32 760); 'identity' and 'inversion' give f; 'arbitrary' 8 bits gives f32(D0 + f·255·F) in
    /// double; 1–4 bits give L[⌊β/16⌋], β = ((v >> 12) + v) >> 7; 16 bits go by
    /// [`Rules::interp_decode16`]; 1–4 bits go by [`Rules::interp_table16`].
    pub fn filter_number(&self, c: usize, v: u16) -> f32 {
        let f = f32::from(v) / FRAC_ONE as f32;
        let (d0, d1) = self.pairs.get(c).copied().unwrap_or((0.0, 1.0));
        if self.bits == 16 {
            return if !self.rules.interp_decode16 {
                (f64::from(d0) + f64::from(f) * f64::from(d1 - d0)) as f32
            } else if (d0, d1) == (0.0, 1.0) || (d0, d1) == (1.0, 0.0) {
                f
            } else {
                let factor = self.factor16.get(c).copied().unwrap_or(0.0);
                (f64::from(d0) + f64::from(f) * 255.0 * f64::from(factor)) as f32
            };
        }
        match self.kind {
            DecodeKind::Identity | DecodeKind::Inverse => f,
            DecodeKind::Arbitrary if self.bits == 8 => {
                let factor = self.factor8.get(c).copied().unwrap_or(0.0);
                (f64::from(d0) + f64::from(f) * 255.0 * f64::from(factor)) as f32
            }
            DecodeKind::Arbitrary if !self.rules.interp_table16 => {
                (f64::from(d0) + f64::from(f) * f64::from(d1 - d0)) as f32
            }
            DecodeKind::Arbitrary => {
                let v = u32::from(v);
                let beta = ((v >> 12) + v) >> 7;
                self.lookup
                    .get(c)
                    .and_then(|l| l.get((beta >> 4) as usize))
                    .copied()
                    .unwrap_or(0.0)
            }
        }
    }
}

/// The identity table: v·255/(n − 1) (§3.1).
fn identity_table(n: u32) -> [u8; 256] {
    let mut table = [0u8; 256];
    let scale = 255 / (n.clamp(2, 256) - 1);
    for (i, entry) in table.iter_mut().enumerate().take(n.min(256) as usize) {
        *entry = (i as u32 * scale) as u8;
    }
    table
}

/// A table by pair (§3.2): at D1 − D0 = ±1 — in integers with wraparound mod 256, otherwise in
/// float32 with saturation.
fn pair_table(d0: f32, d1: f32, n: u32, wraps: bool) -> [u8; 256] {
    let mut table = [0u8; 256];
    let span = n.clamp(2, 256) - 1;
    let diff = d1 - d0;
    let count = n.min(256) as usize;
    if diff == 1.0 || diff == -1.0 {
        // (uint)(D0·65535): a float on arm64 is converted with saturation (a negative one — 0).
        let base = (d0 * 65535.0) as u32;
        let step = (diff * (65535 / span) as f32) as i32;
        for (i, entry) in table.iter_mut().enumerate().take(count) {
            let value = base.wrapping_add((i as i32).wrapping_mul(step) as u32) >> 8;
            *entry = if wraps {
                value as u8
            } else {
                value.min(255) as u8
            };
        }
    } else {
        for (i, entry) in table.iter_mut().enumerate().take(count) {
            let value = ((d0 + diff * i as f32 / span as f32) * 255.0) as i32;
            *entry = value.clamp(0, 255) as u8;
        }
    }
    table
}

/// Sample number `s` of a row: from the most significant bit, for 16 bits — the high byte first
/// (§3.1).
pub(crate) fn sample(row: &[u8], s: usize, bits: u8) -> u32 {
    match bits {
        8 => row.get(s).copied().map_or(0, u32::from),
        16 => {
            let hi = row.get(2 * s).copied().unwrap_or(0);
            let lo = row.get(2 * s + 1).copied().unwrap_or(0);
            u32::from(u16::from_be_bytes([hi, lo]))
        }
        _ => {
            let bits = u32::from(bits.clamp(1, 4));
            let bit = s * bits as usize;
            let byte = u32::from(row.get(bit / 8).copied().unwrap_or(0));
            let shift = 8 - bits - (bit % 8) as u32;
            (byte >> shift) & ((1 << bits) - 1)
        }
    }
}

/// The samples of `row`, of one component and `bits` 1 to 8 a sample, from number `x` on, as many as
/// `out` holds, each by its entry of `table`; the bytes a short `row` misses are 0.
pub fn table_plane(row: &[u8], bits: u8, x: u32, table: &[u8; 256], out: &mut [u16]) {
    unpack(row, bits, (x as usize, 1), [table; 4], out);
}

/// The samples `first`, `first + step` and so on of `row`, at 1 to 8 bits, by `tables` in turn.
fn unpack(
    row: &[u8],
    bits: u8,
    (first, step): (usize, usize),
    tables: [&[u8; 256]; 4],
    out: &mut [u16],
) {
    let entry = |table: &[u8; 256], v: u8| table.get(usize::from(v)).copied().map_or(0, u16::from);
    let [table, ..] = tables;
    match bits {
        1 if step == 1 => unpack_bits(row, first, [0, 1].map(|v| entry(table, v)), out),
        1..8 => {
            let bits = usize::from(bits.min(4));
            let mask = (1u8 << bits) - 1;
            let mut at = first * bits;
            for cells in out.chunks_mut(tables.len()) {
                for (cell, table) in cells.iter_mut().zip(tables) {
                    let byte = row.get(at / 8).copied().unwrap_or(0);
                    let v = byte >> (8 - bits - at % 8) & mask;
                    *cell = entry(table, v);
                    at += step * bits;
                }
            }
        }
        _ => {
            let bytes = row.get(first..).unwrap_or_default();
            let there = bytes.len().div_ceil(step.max(1)).min(out.len());
            let (cells, missing) = out.split_at_mut(there);
            for (cell, &v) in cells.iter_mut().zip(bytes.iter().step_by(step.max(1))) {
                *cell = entry(table, v);
            }
            missing.fill(entry(table, 0));
        }
    }
}

/// The one-bit samples of `row` from number `first` on, as the two values, eight of a byte at once.
fn unpack_bits(row: &[u8], first: usize, [off, on]: [u16; 2], out: &mut [u16]) {
    let differ = off ^ on;
    // Bit `k` of `byte`, from the most significant one: `differ` or nothing.
    let value =
        |byte: u8, k: usize| off ^ (differ & 0u16.wrapping_sub(u16::from(byte) >> (7 - k) & 1));
    let byte = |n: usize| row.get(n).copied().unwrap_or(0);
    let head = (first.next_multiple_of(8) - first).min(out.len());
    let (head, rest) = out.split_at_mut(head);
    for (k, cell) in (first..).zip(head.iter_mut()) {
        *cell = value(byte(k / 8), k % 8);
    }
    let from = (first + head.len()) / 8;
    let (eights, tail) = rest.as_chunks_mut::<8>();
    let last = byte(from + eights.len());
    for (n, cells) in (from..).zip(eights) {
        let byte = byte(n);
        *cells = std::array::from_fn(|k| value(byte, k));
    }
    for (k, cell) in tail.iter_mut().enumerate() {
        *cell = value(last, k);
    }
}

/// The `Indexed` index of gs (§3.7): (int)(f + 0.001) in float32; negative is 0, not less than
/// hival is hival. The index that is drawn is by the standard (ISO 32000-1 §8.6.6.3: to the nearest
/// integer, `ifpdf_color::indexed_index` of [`Decode::exact`]); this one is for the
/// `pdf.by_standard` note where gs would decide otherwise (X3, X4).
pub fn index(f: f32, hival: u8) -> u8 {
    clamp_index((f + 0.001) as i32, hival)
}

fn clamp_index(i: i32, hival: u8) -> u8 {
    if i < 0 {
        0
    } else if i >= i32::from(hival) {
        hival
    } else {
        i as u8
    }
}
