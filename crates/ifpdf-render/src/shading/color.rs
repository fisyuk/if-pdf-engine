//! The shading colour: the function by the parameter, the clamp to the space, the `ifpdf-color`
//! conversion and the division checks.

use std::collections::{BTreeMap, HashMap};
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::Arc;

use ifpdf_color::function::{Function, Quirks, Tables};
use ifpdf_color::{Converter, Intent, Linearity, Painted, ShadeSpace};
use ifpdf_content::ColorSpace;

use super::Limits;
use super::record::Log;
use crate::Error;

/// The shading function: one for all components or one per component; meshes 4–7 may have none —
/// the vertex colour is in the data (§4.1 item 1).
#[derive(Clone, Debug)]
pub(crate) enum Funcs {
    One(Arc<Function>),
    Many(Vec<Arc<Function>>),
    /// Without `/Function`: the components from the data, interpolation by components (§6.3).
    None,
}

impl Funcs {
    /// The functions in the order of the dictionary.
    pub(super) fn list(&self) -> &[Arc<Function>] {
        match self {
            Funcs::One(f) => std::slice::from_ref(f),
            Funcs::Many(list) => list,
            Funcs::None => &[],
        }
    }

    /// A cubic sampled table (after the `/Size` < 4 rule) in a shading of types 2–7, also inside a
    /// stitched function or an array. Drawn by the engine's cubic function and its own subdivision
    /// to the smoothness tolerance (ISO 32000-2 7.10.2, 8.7.4.5.1), never by gs's pole cache. Type
    /// 1 takes the function's value at every pixel (8.7.4.5.2) and never subdivides for colour, so
    /// it is not counted.
    pub(crate) fn cubic(&self, kind: u8) -> bool {
        kind != 1
            && self
                .list()
                .iter()
                .fold(Tables::default(), |acc, f| acc.join(f.tables()))
                .cubic
    }

    /// There is a function: initially 'monotonic' is cleared (§18.3: at the start of M — 'no
    /// function').
    pub(crate) fn some(&self) -> bool {
        !matches!(self, Funcs::None)
    }
}

/// How many numbers a [`Few`] keeps inline.
const FEW: usize = 8;

/// A short run of numbers (colour components, device plates): inline up to [`FEW`], on the heap
/// above it, so that a colour is made and copied without an allocation.
#[derive(Clone, Debug)]
pub(crate) enum Few<T> {
    Inline(u8, [T; FEW]),
    Heap(Vec<T>),
}

impl<T: Copy + Default> Few<T> {
    /// `n` copies of `value`.
    pub(crate) fn filled(n: usize, value: T) -> Few<T> {
        if n <= FEW {
            Few::Inline(n as u8, [value; FEW])
        } else {
            Few::Heap(vec![value; n])
        }
    }
}

impl<T: Copy + Default> FromIterator<T> for Few<T> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Few<T> {
        let mut inline = [T::default(); FEW];
        let mut n = 0;
        let mut iter = iter.into_iter();
        loop {
            let Some(value) = iter.next() else {
                return Few::Inline(n as u8, inline);
            };
            match inline.get_mut(n) {
                Some(slot) => {
                    *slot = value;
                    n += 1;
                }
                None => {
                    let mut heap = inline.to_vec();
                    heap.push(value);
                    heap.extend(iter);
                    return Few::Heap(heap);
                }
            }
        }
    }
}

impl<T: Copy + Default> From<Vec<T>> for Few<T> {
    fn from(values: Vec<T>) -> Few<T> {
        if values.len() <= FEW {
            values.into_iter().collect()
        } else {
            Few::Heap(values)
        }
    }
}

impl<T> std::ops::Deref for Few<T> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        match self {
            Few::Inline(n, values) => values.get(..usize::from(*n)).unwrap_or_default(),
            Few::Heap(values) => values,
        }
    }
}

impl<T> std::ops::DerefMut for Few<T> {
    fn deref_mut(&mut self) -> &mut [T] {
        match self {
            Few::Inline(n, values) => values.get_mut(..usize::from(*n)).unwrap_or_default(),
            Few::Heap(values) => values,
        }
    }
}

impl<T: PartialEq> PartialEq for Few<T> {
    fn eq(&self, other: &Few<T>) -> bool {
        **self == **other
    }
}

impl<'a, T> IntoIterator for &'a Few<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;

    fn into_iter(self) -> std::slice::Iter<'a, T> {
        self.iter()
    }
}

/// The colour of a patch point: the parameter `t` (for type 1 — the pair `t`, `s`, §9) and the
/// components after the clamp to the space. Without a function `t` and `s` do not apply.
#[derive(Clone, Debug)]
pub(crate) struct Col {
    pub(crate) t: f32,
    /// The second argument of a type 1 function; for others — 0.
    pub(crate) s: f32,
    pub(crate) c: Few<f32>,
}

impl Col {
    /// A colour without a parameter: the components as is (without a function, `Background`).
    pub(crate) fn direct(c: Vec<f32>) -> Col {
        Col {
            t: f32::NAN,
            s: 0.0,
            c: Few::from(c),
        }
    }
}

/// How many arguments a shading function has.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Args {
    /// One `t` (types 2–7 with a function).
    One,
    /// The pair `(t, s)` — type 1 (§9).
    Two,
    /// No function (meshes 4–7): the components.
    None,
}

/// The limit of the device colour cache records by `t` (a record — several numbers per plate).
const CACHE: usize = 1 << 14;

/// The key of one or two function arguments: their exact bits.
fn arguments(args: Args, t: f32, s: f32) -> u64 {
    match args {
        Args::Two => (u64::from(t.to_bits()) << 32) | u64::from(s.to_bits()),
        _ => u64::from(t.to_bits()),
    }
}

/// A function value kept by the memo: the components before the clamp and the quirks of each
/// function's call, in the order of the list.
#[derive(Clone, Debug)]
struct Kept {
    c: Few<f32>,
    quirks: Few<Quirks>,
}

/// The hash of the memo keys (the bits of the arguments): a multiply-xorshift of the one word.
#[derive(Default)]
struct KeyHash(u64);

impl Hasher for KeyHash {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.write_u64(self.0.rotate_left(8) ^ u64::from(byte));
        }
    }

    fn write_u64(&mut self, word: u64) {
        let x = (self.0 ^ word).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        self.0 = x ^ (x >> 29);
    }
}

/// `x` into a pair in order: below the first number (or not a number) the first, else above the
/// second the second.
pub(super) fn clamp(x: f32, (lo, hi): (f32, f32)) -> f32 {
    if x.is_nan() || x < lo {
        lo
    } else if x > hi {
        hi
    } else {
        x
    }
}

/// The clamp of the components `c` in two stages ([`Colors::restrict`]): the pair of the space as a
/// fill takes it, then the bound of the encoding; whether the second stage changed a value.
pub(super) fn adjust(c: &mut [f32], pair: &[(f32, f32)], bound: &[(f32, f32)]) -> bool {
    let mut limited = false;
    for ((v, &pair), &bound) in c.iter_mut().zip(pair).zip(bound) {
        let (x, own) = (*v, clamp(*v, pair));
        *v = clamp(own, bound);
        limited |= !x.is_nan() && *v != own;
    }
    limited
}

/// The second stage of [`adjust`] alone.
pub(super) fn confine(c: &mut [f32], bound: &[(f32, f32)]) -> bool {
    let mut limited = false;
    for (v, &bound) in c.iter_mut().zip(bound) {
        let own = *v;
        *v = clamp(own, bound);
        limited |= *v != own;
    }
    limited
}

/// The shading colour: the conversion, the checks, the device colour cache.
pub(crate) struct Colors<'a, 'd> {
    pub(crate) conv: &'a mut Converter<'d>,
    pub(crate) space: Arc<ColorSpace>,
    /// [`super::Target::default_in_mask`].
    pub(crate) default_in_mask: bool,
    pub(crate) shade: ShadeSpace,
    pub(crate) funcs: Funcs,
    pub(crate) n: usize,
    /// The two stages of the clamp and the ranges of an Indexed entry ([`Limits`]).
    pub(crate) pair: Vec<(f32, f32)>,
    pub(crate) bound: Vec<(f32, f32)>,
    pub(crate) entry: Vec<(f32, f32)>,
    /// The second stage changed a value: the `pdf.gs_limit` text.
    pub(crate) limited: Option<&'static str>,
    limit_text: &'static str,
    /// The width of the colour domain for normalization, no less than 1 (§6.2, §22.2 item 1).
    pub(crate) domain: Vec<f64>,
    /// S = max(smoothness, 1/255) (§6.2).
    pub(crate) s: f64,
    pub(crate) intent: Intent,
    /// The shift of the monotonicity mask: bit 0 — u, bit 1 — v (§6.6 item 2).
    pub(crate) mono_shift: u32,
    /// The largest level of a device plate: 255 or 65535 (§6.9, §18.4).
    pub(crate) full_level: f64,
    /// A function evaluation error (a kind for the refusal R8).
    pub(crate) fault: Option<&'static str>,
    /// The colour conversion refused (a gs complaint, a not-ready kind, 'nothing').
    pub(crate) painted: Option<Painted>,
    pub(crate) error: Option<Error>,
    /// The function arguments.
    pub(crate) args: Args,
    /// The coverage pass of a type 1 shading: no colour conversion (a device colour of zeros)
    /// and no space linearity check.
    pub(crate) coverage: bool,
    /// What the draw asks of the converter.
    pub(super) log: Option<Log>,
    /// The device colours by the bits of the arguments ([`arguments`]), and those of components
    /// without an argument by the bits of the components: at most `CACHE` together, cleared when
    /// full.
    cache: HashMap<u64, Few<i64>, BuildHasherDefault<KeyHash>>,
    direct: BTreeMap<Vec<u32>, Few<i64>>,
    /// The function values by the bits of the arguments (D5): at most `CACHE`, cleared when full;
    /// `None` — every call evaluates.
    memo: Option<HashMap<u64, Kept, BuildHasherDefault<KeyHash>>>,
    out: Vec<u16>,
}

impl<'a, 'd> Colors<'a, 'd> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        conv: &'a mut Converter<'d>,
        space: Arc<ColorSpace>,
        shade: ShadeSpace,
        funcs: Funcs,
        limits: Limits,
        s: f64,
        intent: Intent,
        planes: usize,
        mono_shift: u32,
        full_level: f64,
    ) -> Colors<'a, 'd> {
        let n = limits.pair.len();
        let args = match &funcs {
            Funcs::None => Args::None,
            Funcs::One(f) if f.inputs() == 2 => Args::Two,
            Funcs::Many(list) if list.first().is_some_and(|f| f.inputs() == 2) => Args::Two,
            _ => Args::One,
        };
        let domain = limits
            .pair
            .iter()
            .map(|&(lo, hi)| f64::from(hi - lo).max(1.0))
            .collect();
        Colors {
            conv,
            space,
            default_in_mask: false,
            shade,
            funcs,
            n,
            pair: limits.pair,
            bound: limits.bound,
            entry: limits.entry,
            limited: None,
            limit_text: limits.text,
            domain,
            s,
            intent,
            mono_shift,
            full_level,
            fault: None,
            painted: None,
            error: None,
            args,
            coverage: false,
            log: None,
            cache: HashMap::default(),
            direct: BTreeMap::new(),
            memo: Some(HashMap::default()),
            out: vec![0; planes],
        }
    }

    /// Stop: an error, a function or conversion refusal.
    pub(crate) fn stopped(&self) -> bool {
        self.error.is_some() || self.fault.is_some() || self.painted.is_some()
    }

    /// The colour by the parameter `t` (§4.1 item 1): the function in `f32`, then the clamp.
    pub(crate) fn at(&mut self, t: f32) -> Col {
        self.at2(t, 0.0)
    }

    /// The colour by the pair `(t, s)` (type 1, §9) or by `t` (`s` does not apply).
    pub(crate) fn at2(&mut self, t: f32, s: f32) -> Col {
        let mut c = Few::filled(self.n, 0f32);
        if self.stopped() {
            return Col { t, s, c };
        }
        let pair = [t, s];
        let args: &[f32] = if self.args == Args::Two {
            &pair
        } else {
            &pair[..1]
        };
        // D5: the key is the exact bits of the arguments; a kept call is charged and noted as an
        // evaluation would be, function by function, without evaluating.
        let key = arguments(self.args, t, s);
        let list = self.funcs.list();
        let many = matches!(self.funcs, Funcs::Many(_));
        let mut result = Ok(Ok(()));
        if let Some(kept) = self.memo.as_ref().and_then(|memo| memo.get(&key)) {
            for (k, f) in list.iter().enumerate() {
                let quirks = kept.quirks.get(k).copied().unwrap_or_default();
                if let Err(error) = self.conv.shading_replay(f, quirks) {
                    result = Err(error);
                    break;
                }
                if let Some(log) = &mut self.log {
                    log.call(f.cost(), quirks);
                }
                if !many {
                    for (slot, &value) in c.iter_mut().zip(&kept.c) {
                        *slot = value;
                    }
                } else if let (Some(slot), Some(&value)) = (c.get_mut(k), kept.c.get(k)) {
                    *slot = value;
                }
            }
        } else {
            let mut quirks = Few::filled(list.len(), Quirks::NONE);
            for (k, f) in list.iter().enumerate() {
                let call = if many {
                    let mut one = [0f32];
                    let call = self.conv.shading_eval(f, args, &mut one);
                    if let (Ok(Ok(_)), Some(slot)) = (&call, c.get_mut(k)) {
                        *slot = one[0];
                    }
                    call
                } else {
                    self.conv.shading_eval(f, args, &mut c)
                };
                match call {
                    Ok(Ok(met)) => {
                        if let Some(log) = &mut self.log {
                            log.call(f.cost(), met);
                        }
                        if let Some(slot) = quirks.get_mut(k) {
                            *slot = met;
                        }
                    }
                    Ok(Err(fault)) => {
                        result = Ok(Err(fault));
                        break;
                    }
                    Err(error) => {
                        result = Err(error);
                        break;
                    }
                }
            }
            if let (Some(memo), Ok(Ok(()))) = (self.memo.as_mut(), &result)
                && !list.is_empty()
            {
                if memo.len() >= CACHE {
                    memo.clear();
                }
                memo.insert(
                    key,
                    Kept {
                        c: c.clone(),
                        quirks,
                    },
                );
            }
        }
        match result {
            Ok(Ok(())) => {}
            Ok(Err(fault)) => self.fault = Some(fault.name()),
            Err(error) => self.error = Some(error.into()),
        }
        self.restrict(&mut c);
        Col { t, s, c }
    }

    /// The clamp to the space (§4.1 item 1, §22.2 item 1), as a fill's ([`Limits`]). Where the bound
    /// of the encoding changed the value — `pdf.gs_limit`.
    pub(crate) fn restrict(&mut self, c: &mut [f32]) {
        if adjust(c, &self.pair, &self.bound) {
            self.limit();
        }
    }

    /// The note of a value the bound of the encoding changed.
    pub(crate) fn limit(&mut self) {
        self.limited = self.limited.or(Some(self.limit_text));
    }

    /// The same parameter and colour (without a function — the same components).
    fn same(&self, a: &Col, b: &Col) -> bool {
        match self.args {
            Args::One => a.t.to_bits() == b.t.to_bits(),
            Args::Two => a.t.to_bits() == b.t.to_bits() && a.s.to_bits() == b.s.to_bits(),
            Args::None => {
                a.c.len() == b.c.len()
                    && a.c
                        .iter()
                        .zip(&b.c)
                        .all(|(x, y)| x.to_bits() == y.to_bits())
            }
        }
    }

    /// The colour at the middle of a segment (§6.3): t = f32(t_a·0.5 + 0.5·t_b) in `f64` (for type
    /// 1 — the second argument likewise); without a function — the components likewise in `f32`.
    pub(crate) fn mid(&mut self, a: &Col, b: &Col) -> Col {
        let half = |x: f32, y: f32| (f64::from(x) * 0.5 + 0.5 * f64::from(y)) as f32;
        match self.args {
            Args::None => {
                let c =
                    a.c.iter()
                        .zip(&b.c)
                        .map(|(&x, &y)| x * 0.5 + 0.5 * y)
                        .collect();
                Col { c, ..a.clone() }
            }
            args => {
                let t = half(a.t, b.t);
                let s = if args == Args::Two {
                    half(a.s, b.s)
                } else {
                    0.0
                };
                let mid = Col {
                    t,
                    s,
                    c: Few::Inline(0, [0.0; FEW]),
                };
                if self.same(&mid, a) {
                    return a.clone();
                }
                if self.same(&mid, b) {
                    return b.clone();
                }
                self.at2(t, s)
            }
        }
    }

    /// The colour spread (§6.2): max |a_k − b_k| / n_k.
    pub(crate) fn span(&self, a: &Col, b: &Col) -> f64 {
        a.c.iter()
            .zip(&b.c)
            .zip(&self.domain)
            .map(|((x, y), d)| f64::from((x - y).abs()) / d)
            .fold(0.0, f64::max)
    }

    /// The linearity of a function on a segment (§6.3): `Some(s)` — the largest deviation, if it is
    /// no greater than S; `None` — non-linear.
    pub(crate) fn func_linear(&mut self, a: &Col, b: &Col) -> Option<f64> {
        // Only with `Function` (§6.3).
        if self.args == Args::None || self.same(a, b) {
            return Some(0.0);
        }
        let mut worst = 0f64;
        for q in [0.3f32, 0.7f32] {
            let p = 1.0 - q;
            // §6.3 [2026-11-29]: the product with (1 − q) is fused with the addition (§18.5); for
            // type 1 the second argument likewise.
            let t = a.t.mul_add(p, b.t * q);
            let s = if self.args == Args::Two {
                a.s.mul_add(p, b.s * q)
            } else {
                0.0
            };
            let c = self.at2(t, s);
            for (((&x, &y), &z), &d) in a.c.iter().zip(&b.c).zip(&c.c).zip(&self.domain) {
                let v = x.mul_add(p, y * q);
                let s = f64::from((v - z).abs()) / d;
                if s > self.s {
                    return None;
                }
                worst = worst.max(s);
            }
        }
        Some(worst)
    }

    /// The linearity of a segment (§6.9): the function, then the space with the tolerance S − s.
    pub(crate) fn linear(&mut self, a: &Col, b: &Col) -> bool {
        let Some(s) = self.func_linear(a, b) else {
            return false;
        };
        self.space_linear(&[a, b], s)
    }

    /// The linearity of a triangle (§6.6 item 7, §6.9).
    pub(crate) fn linear3(&mut self, a: &Col, b: &Col, c: &Col) -> bool {
        let mut worst = 0f64;
        for (x, y) in [(a, b), (b, c), (c, a)] {
            match self.func_linear(x, y) {
                Some(s) => worst = worst.max(s),
                None => return false,
            }
        }
        self.space_linear(&[a, b, c], worst)
    }

    fn space_linear(&mut self, cols: &[&Col], s: f64) -> bool {
        if self.coverage || self.shade.linearity() == Linearity::Always {
            return true;
        }
        if let Some(log) = &mut self.log {
            log.lose();
        }
        let colors: Vec<&[f32]> = cols.iter().map(|c| &*c.c).collect();
        let linear = self.conv.with_default_mark(self.default_in_mask, |conv| {
            conv.shade_linear(
                &mut self.shade,
                &self.space,
                &colors,
                self.s - s,
                self.intent,
                self.full_level,
            )
        });
        match linear {
            Ok(linear) => linear,
            Err(error) => {
                self.error = Some(error.into());
                true
            }
        }
    }

    /// The non-monotonicity mask on a segment (§6.8): bit 0 — u, bit 1 — v.
    pub(crate) fn monotonic(&mut self, a: &Col, b: &Col) -> u32 {
        // Without a function the colour is always monotonic (§6.8). A degenerate segment is decided
        // by the function: type 4 is non-monotonic on it too (§21.12 item 5), the others are
        // monotonic.
        if self.args == Args::None {
            return 0;
        }
        // Type 1 (§6.8): the ends are the `(t, s)` of the corners, not ordered by inputs (the
        // function orders them itself); input x — bit 0 (by u), y — bit 1 (by v), no shift.
        let (lo, hi) = if self.args == Args::Two {
            ([a.t, a.s], [b.t, b.s])
        } else if a.t <= b.t {
            ([a.t, 0.0], [b.t, 0.0])
        } else {
            ([b.t, 0.0], [a.t, 0.0])
        };
        let width = if self.args == Args::Two { 2 } else { 1 };
        let (lo, hi) = (
            lo.get(..width).unwrap_or_default(),
            hi.get(..width).unwrap_or_default(),
        );
        // The marking of tabular functions — under the page-wide limit of the colour conversion;
        // the work of a lattice with two inputs — in `function_ops` before the enumeration. A
        // function array (§6.8): in order, the answer — at the first non-monotonic or erroneous
        // one (for functions with one input this is the same as the OR of the masks; for type 1 —
        // not).
        let conv = &mut *self.conv;
        let mut mask = 0;
        for (k, f) in self.funcs.list().iter().enumerate() {
            if let Err(error) = conv.monotonic_ops(f, lo, hi) {
                self.error = Some(error.into());
                return 3;
            }
            let mut decided = false;
            mask = conv.monotonic_marked(f, lo, hi, &mut decided).unwrap_or(3);
            if let (true, Some(log), Some(&lo), Some(&hi)) =
                (decided, &mut self.log, lo.first(), hi.first())
            {
                log.question(k, lo, hi);
            }
            if mask != 0 {
                break;
            }
        }
        if self.args == Args::Two {
            mask & 3
        } else if mask & 1 != 0 {
            1 << self.mono_shift
        } else {
            0
        }
    }

    /// The device colour: c31 = c16 << 15 by plates (§4.1 item 4).
    pub(crate) fn device(&mut self, col: &Col) -> Few<i64> {
        if self.coverage {
            return Few::filled(self.out.len(), 0);
        }
        // The cache key is what defines the colour: the parameter (a pair for type 1) or the
        // components.
        let by_arguments = self.args != Args::None && !col.t.is_nan();
        let key = arguments(self.args, col.t, col.s);
        let components: Vec<u32> = match by_arguments {
            true => Vec::new(),
            false => col.c.iter().map(|v| v.to_bits()).collect(),
        };
        let found = match by_arguments {
            true => self.cache.get(&key),
            false => self.direct.get(&components),
        };
        if let Some(found) = found {
            return found.clone();
        }
        let mut out = std::mem::take(&mut self.out);
        out.iter_mut().for_each(|v| *v = 0);
        if !self.stopped() {
            if let Some(log) = &mut self.log {
                log.color(&col.c);
            }
            let shaded = self.conv.with_default_mark(self.default_in_mask, |conv| {
                conv.convert_shade(&self.space, &col.c, self.intent, &mut out)
            });
            match shaded {
                Ok(Painted::Ink) => {}
                Ok(other) => self.painted = Some(other),
                Err(error) => self.error = Some(error.into()),
            }
        }
        let device: Few<i64> = out.iter().map(|&v| i64::from(v) << 15).collect();
        self.out = out;
        // A stopped colour is not cached: the window probe rewinds the stop and must meet the
        // refusal again at the same piece.
        if !self.stopped() {
            if self.cache.len() + self.direct.len() >= CACHE {
                self.cache.clear();
                self.direct.clear();
            }
            match by_arguments {
                true => self.cache.insert(key, device.clone()),
                false => self.direct.insert(components, device.clone()),
            };
        }
        device
    }

    /// The memo of function values is off: every [`Colors::at2`] evaluates.
    pub(crate) fn memo_off(&mut self) {
        self.memo = None;
    }

    /// The device colour of the clamped components `c`: c16 by plates into `out`, as
    /// [`Colors::device`] converts, without its cache; a refusal or an error stops. One colour of
    /// a row of the converter (lever (c)), which [`Colors::row_end`] closes.
    pub(crate) fn convert(&mut self, c: &[f32], out: &mut [u16]) {
        out.iter_mut().for_each(|v| *v = 0);
        if self.stopped() {
            return;
        }
        let shaded = self.conv.with_default_mark(self.default_in_mask, |conv| {
            conv.convert_shade_row(&self.space, c, self.intent, out)
        });
        match shaded {
            Ok(Painted::Ink) => {}
            Ok(other) => self.painted = Some(other),
            Err(error) => self.error = Some(error.into()),
        }
    }

    /// The end of the row of [`Colors::convert`]: the converter puts its record back.
    pub(crate) fn row_end(&mut self) {
        self.conv.shade_row_end();
    }

    /// A solid device colour (16 bit): c16 by plates.
    pub(crate) fn solid(&mut self, col: &Col) -> Few<u16> {
        self.device(col)
            .iter()
            .map(|&c| (c >> 15).clamp(0, 65535) as u16)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ifpdf_color::{Notes, Planes};
    use ifpdf_model::{Bytes, Document, ObjId};

    /// A one-page file whose objects 5, 6, 7 are the type 4 functions of two inputs: three outputs
    /// `x y (x+y)/2`, then one output `(x+y)/2`, then one output `x`.
    fn doc() -> Document {
        let stream = |range: &str, body: &str| {
            format!(
                "<</FunctionType 4 /Domain [0 1 0 1] /Range [{range}] /Length {}>>stream\n{body}\nendstream",
                body.len()
            )
        };
        let objects = [
            "<</Type /Catalog /Pages 2 0 R>>".to_string(),
            "<</Type /Pages /Kids [3 0 R] /Count 1>>".to_string(),
            "<</Type /Page /Parent 2 0 R /MediaBox [0 0 16 16] /Contents 4 0 R>>".to_string(),
            "<</Length 0>>stream\n\nendstream".to_string(),
            stream("0 1 0 1 0 1", "{2 copy add 0.5 mul}"),
            stream("0 1", "{add 0.5 mul}"),
            stream("0 1", "{pop}"),
        ];
        let mut pdf = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (k, body) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", k + 1).as_bytes());
        }
        let xref = pdf.len();
        pdf.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
        );
        for offset in offsets {
            pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!(
                "trailer\n<</Size {} /Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .as_bytes(),
        );
        Document::open(Bytes::from(pdf), &ifpdf_model::Limits::default()).unwrap()
    }

    /// The calls: repeats, and an input outside `/Domain` (the `DOMAIN4` quirk) twice.
    const CALLS: [(f32, f32); 7] = [
        (0.25, 0.5),
        (0.25, 0.5),
        (1.5, 0.5),
        (0.75, 0.125),
        (1.5, 0.5),
        (0.25, 0.5),
        (0.75, 0.125),
    ];

    /// The components of each call, the `function_ops` spent, the notes and the error of a type 1
    /// `Colors` over the functions `ids`, with or without the memo; `limit` — the `function_ops`
    /// limit by the costs of the functions.
    fn run(
        ids: &[u32],
        memo: bool,
        limit: impl Fn(&[u64]) -> u64,
    ) -> (Vec<Vec<u32>>, u64, Notes, Option<String>) {
        let doc = doc();
        let planes = Planes::default();
        let mut probe = Converter::new(&doc, &planes, &ifpdf_color::Options::default()).unwrap();
        let mut costs = Vec::new();
        for &num in ids {
            let value = doc.value(ObjId { num, r#gen: 0 }).unwrap().unwrap();
            costs.push(probe.shading_function(&value).unwrap().unwrap().cost());
        }
        let mut options = ifpdf_color::Options::default();
        options.limits.function_ops = limit(&costs);
        let mut conv = Converter::new(&doc, &planes, &options).unwrap();
        let mut list = Vec::new();
        for &num in ids {
            let value = doc.value(ObjId { num, r#gen: 0 }).unwrap().unwrap();
            list.push(conv.shading_function(&value).unwrap().unwrap());
        }
        let funcs = match list.as_slice() {
            [one] => Funcs::One(Arc::clone(one)),
            _ => Funcs::Many(list),
        };
        let space = Arc::new(ColorSpace::DeviceRGB);
        let shade = conv.shade_space(&space).unwrap();
        let range = vec![(0.0, 1.0); 3];
        let limits = Limits {
            pair: range.clone(),
            bound: range.clone(),
            entry: range,
            text: "",
        };
        let mut colors = Colors::new(
            &mut conv,
            space,
            shade,
            funcs,
            limits,
            0.02,
            Intent::default(),
            3,
            0,
            255.0,
        );
        assert_eq!(colors.args, Args::Two);
        if !memo {
            colors.memo = None;
        }
        let comps = CALLS
            .iter()
            .map(|&(t, s)| colors.at2(t, s).c.iter().map(|v| v.to_bits()).collect())
            .collect();
        let error = colors.error.take().map(|e| format!("{e:?}"));
        let spent = conv.spent().function_ops;
        (comps, spent, conv.finish(), error)
    }

    /// The memo and a fresh evaluation per call give the same components, `function_ops`, notes and,
    /// with a limit that trips on a kept call at the second function of the list, the same error. It
    /// guards the charge, the limit and the error of a memo hit, not the quirk replay: notes
    /// deduplicate, so a skipped replay shows only in `dropped`, past `NOTES` distinct notes, which
    /// these calls do not reach.
    #[test]
    fn memo_charges_as_evaluation() {
        for ids in [&[5][..], &[6, 7][..]] {
            let free = |_: &[u64]| u64::MAX;
            let kept = run(ids, true, free);
            assert_eq!(kept, run(ids, false, free), "functions {ids:?}");
            assert!(kept.1 > 0 && kept.3.is_none(), "{kept:?}");
        }
        // The first call spends a + b; the second (a repeat) fits a, not b.
        let tight = |c: &[u64]| 2 * c[0] + c[1];
        let kept = run(&[6, 7], true, tight);
        assert_eq!(kept, run(&[6, 7], false, tight));
        assert!(
            kept.3
                .as_deref()
                .is_some_and(|e| e.contains("function_ops")),
            "{kept:?}"
        );
    }
}
