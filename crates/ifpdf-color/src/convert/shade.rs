//! Shadings: the shading function with the same parsing and work count as in the colour conversion,
//! and the linearity of the space on a segment and in a triangle (§6.9).
//!

use std::sync::Arc;

use ifpdf_content::ColorSpace;
use ifpdf_model::Value;

use super::{
    Converter, GrayWay, Input, Leaf, Prepared, Way, device_direct, entry_ranges, leaf_from,
    leaf_ranges, mask_model, mask_rgb_unlinked, same_space,
};
use crate::Error;
use crate::Target;
use crate::function::{Broken, Fault, Function, Quirks};
use crate::quant::{self, Intent};

/// The §6.9 ICC check: the midpoint in 16 bits, its ends, the kind (0 — a segment, 1 — a triangle
/// point).
type Check = ([u16; 4], Vec<[u16; 4]>, u8);

/// How to check the linearity of a shading space.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Linearity {
    /// 'Always linear': the ICC link is the identity, or colourants directly, without an alternate.
    Always,
    /// Through the same link (or the gray curve) as the vertex colour, in 16 bits (including Lab
    /// and ICC with `Range` outside [0, 1], §22.2 item 2).
    Icc,
    /// Separation and DeviceN through the alternate: in plate levels 0…255.
    Alternate,
}

/// The prepared shading space for the §6.9 checks.
pub struct ShadeSpace {
    prepared: Prepared,
    linearity: Linearity,
}

impl ShadeSpace {
    pub fn linearity(&self) -> Linearity {
        self.linearity
    }

    /// The numbers go into the leaf itself (a link or a formula); else they are tints or an index,
    /// which the converter clamps on its way to a leaf.
    pub fn is_leaf(&self) -> bool {
        matches!(self.prepared, Prepared::Leaf(_))
    }

    /// The numbers are L*, a*, b*.
    pub fn is_lab(&self) -> bool {
        matches!(&self.prepared, Prepared::Leaf(leaf)
            if matches!(leaf.input, Input::Lab(..) | Input::LabProfile(_)))
    }

    /// The clamp of the `n` numbers of a colour, that of a fill, by the prepared space and not by
    /// the `/Range` in the dictionary. As [`super::IccRanges::clamp`]: a reversed pair turns each
    /// value into one of its ends. A pair can pass the encoding of the space, [0, 1] or [−128,
    /// 127] for a* and b*: that bound is a second stage, of the caller or the converter.
    pub fn clamp(&self, n: usize) -> Vec<(f32, f32)> {
        let first = match &self.prepared {
            Prepared::Leaf(leaf) => return pairs(&leaf_ranges(leaf), n),
            Prepared::Indexed(indexed) => &indexed.first[..],
            Prepared::Direct(direct) => &direct.first,
            Prepared::Alternate(alternate) => &alternate.first,
            _ => &[],
        };
        // A Separation, DeviceN or Indexed `/Alternate` of a profile that is not used: its `/Range`
        // as it is, so that the caller sees and notes what [0, 1] cuts off; a reversed pair does
        // not clamp ([`super::clamped_first`]).
        (pairs(first, n).into_iter())
            .map(|(lo, hi)| if lo <= hi { (lo, hi) } else { UNIT })
            .collect()
    }

    /// What the bytes 0 and 255 of an Indexed table over the space stand for, as
    /// [`super::IccRanges::entry`], for `n` numbers.
    pub fn entry(&self, n: usize) -> Vec<(f32, f32)> {
        match &self.prepared {
            Prepared::Leaf(leaf) => pairs(&entry_ranges(leaf), n),
            _ => vec![UNIT; n],
        }
    }
}

const UNIT: (f32, f32) = (0.0, 1.0);

/// `n` pairs: those of `ranges`, then [0, 1].
fn pairs(ranges: &[(f32, f32)], n: usize) -> Vec<(f32, f32)> {
    let rest = std::iter::repeat(UNIT);
    ranges.iter().copied().chain(rest).take(n).collect()
}

/// X = T(f32(v·65535)): the product in f32, truncation toward zero into a signed 32-bit
/// integer, beyond ±2³¹ — saturation (NaN — 0). The link input is lo(X).
fn wide(v: f32) -> i32 {
    (v * 65535.0) as i32
}

/// lo(n) — the low 16 bits (n mod 65536 in two's complement, §22.2 item 2).
fn lo(x: i32) -> u16 {
    x as u16
}

/// The midpoint of two X (§22.2 item 2): the sum of the 32-bit X modulo 2³², an unsigned shift.
fn half(a: i32, b: i32) -> i32 {
    ((a as u32).wrapping_add(b as u32) >> 1) as i32
}

/// The threshold M = T(max(1, f32(65535·S′))) (§22.2 item 2): comparison without dropping the high
/// bits, for S′ > 1 greater than 65535.
fn threshold(tolerance: f64) -> i64 {
    i64::from(((65535.0 * tolerance) as f32).max(1.0) as i32)
}

/// The §6.9 checks by the X of the vertices (§22.2 item 2): for a segment — the midpoint; for a
/// triangle — the three midpoints of the sides and the point lo(half(X0, half(X1, X2))).
fn checks(xs: &[[i32; 4]]) -> Vec<Check> {
    let src = |x: &[i32; 4]| x.map(lo);
    let mid = |a: &[i32; 4], b: &[i32; 4]| -> [i32; 4] {
        let mut out = [0i32; 4];
        for ((slot, x), y) in out.iter_mut().zip(a).zip(b) {
            *slot = half(*x, *y);
        }
        out
    };
    match xs {
        [x0, x1] => vec![(src(&mid(x0, x1)), vec![src(x0), src(x1)], 0)],
        [x0, x1, x2] => {
            let x12 = mid(x1, x2);
            vec![
                (src(&mid(x0, x1)), vec![src(x0), src(x1)], 0),
                (src(&mid(x0, x2)), vec![src(x0), src(x2)], 0),
                (src(&x12), vec![src(x1), src(x2)], 0),
                (src(&mid(x0, &x12)), vec![src(x0), src(x1), src(x2)], 1),
            ]
        }
        _ => Vec::new(),
    }
}

fn leaf_linearity(leaf: &Leaf) -> Linearity {
    match &leaf.way {
        Way::Identity { .. } => Linearity::Always,
        _ => Linearity::Icc,
    }
}

fn prepared_linearity(prepared: &Prepared) -> Linearity {
    match prepared {
        Prepared::Leaf(leaf) => leaf_linearity(leaf),
        Prepared::Alternate(_) => Linearity::Alternate,
        // NChannel with a colourant that is not on the device: mixing by components is
        // nonlinear — the check is in plate levels, as for the alternate.
        Prepared::Direct(direct) if direct.mix.is_some() => Linearity::Alternate,
        Prepared::Indexed(indexed) => prepared_linearity(&indexed.base),
        Prepared::Nothing
        | Prepared::All
        | Prepared::Dropped
        | Prepared::Direct(_)
        | Prepared::Refused { .. }
        | Prepared::Unready(_)
        | Prepared::Broken(_) => Linearity::Always,
    }
}

/// Linearity under a group with its own space: identity — only when the source profile equals the
/// group profile (DeviceCMYK and DeviceGray in an RGB group, DeviceCMYK in a Gray group are
/// checked by the link); otherwise — the check, as for ICC.
fn group_linearity(
    prepared: &Prepared,
    group: &crate::GroupSpace,
    profiles: &crate::Profiles,
) -> Linearity {
    match prepared {
        Prepared::Leaf(leaf) => {
            if leaf.replaced.is_none()
                && (same_space(&leaf_from(leaf), group) || device_direct(leaf, group, profiles))
            {
                return Linearity::Always;
            }
            // Lab and ICC with a `Range` outside [0, 1] — the same check by the 32-bit X.
            //
            Linearity::Icc
        }
        Prepared::Indexed(indexed) => group_linearity(&indexed.base, group, profiles),
        _ => prepared_linearity(prepared),
    }
}

/// Linearity in a soft mask: the target is the service gray of the mask, the source is the service
/// profile by the leaf model (ICCBased — by the number of components). Gray — identity ('always
/// linear'); RGB and CMYK — a check by the link into the mask gray, one channel at a time; Lab and
/// ICC with a `Range` outside [0, 1] — the same check by the link by the 32-bit X (§22.2 item 2).
/// Separation and DeviceN in a mask — always through the alternate (`prepare`), the check — in the
/// levels of the mask gray.
fn mask_linearity(prepared: &Prepared) -> Linearity {
    match prepared {
        // A default space goes by its own profile, a gray one too.
        Prepared::Leaf(leaf) if leaf.replaced.is_some() => Linearity::Icc,
        Prepared::Leaf(leaf) => match mask_model(&leaf_from(leaf)) {
            crate::link::Model::Gray => Linearity::Always,
            _ => Linearity::Icc,
        },
        Prepared::Indexed(indexed) => mask_linearity(&indexed.base),
        _ => prepared_linearity(prepared),
    }
}

impl Converter<'_> {
    /// A shading function (`/Function` of the dictionary or an element of the array): the same
    /// parse and cache as for the colour conversion functions (quirks go to warnings).
    pub fn shading_function(
        &mut self,
        value: &Value,
    ) -> Result<Result<Arc<Function>, Broken>, Error> {
        self.function(&ifpdf_content::Src::Value(value.clone()))
    }

    /// The reading the shading functions are evaluated by ([`Function::eval`]), for a caller that
    /// charges its calls by [`Converter::shading_sum`].
    pub fn reading(&self) -> crate::Reading {
        self.reading
    }

    /// Evaluation of a shading function with the `function_ops` count (the limit is an error) and
    /// warnings about quirks; an evaluation error is `Ok(Err)`. The quirks of the call are returned
    /// for [`Converter::shading_replay`].
    pub fn shading_eval(
        &mut self,
        function: &Function,
        input: &[f32],
        output: &mut [f32],
    ) -> Result<Result<Quirks, Fault>, Error> {
        self.eval_function(function, input, output)
    }

    /// A call of a shading function whose value the caller kept from an earlier
    /// [`Converter::shading_eval`] of the same arguments: the same `function_ops` charge and
    /// limit, then the warnings of the `quirks` that call returned, without evaluating.
    ///
    pub fn shading_replay(&mut self, function: &Function, quirks: Quirks) -> Result<(), Error> {
        self.charge_function(function)?;
        self.quirks(quirks);
        Ok(())
    }

    /// The `function_ops` charge of the shading function calls of a whole draw at once, `ops` the
    /// sum of their costs ([`Function::cost`]): beyond the limit the error of the one call that
    /// would pass it, and nothing is charged.
    pub fn shading_sum(&mut self, ops: u64) -> Result<(), Error> {
        if ops > self.ops_left {
            return Err(Error::Limit {
                what: "function_ops",
                need: self.spent.function_ops.saturating_add(ops),
                limit: self.limits.function_ops,
            });
        }
        self.ops_left -= ops;
        self.spent.function_ops += ops;
        Ok(())
    }

    /// The warnings of `times` shading function calls that met `quirks`, without the calls: past
    /// the limit of notes each repeat counts ([`crate::Notes::dropped`]), so each is given.
    ///
    pub fn shading_quirks(&mut self, quirks: Quirks, times: u32) {
        for _ in 0..times {
            self.quirks(quirks);
        }
    }

    /// The shading space for the §6.9 checks; under a group with its own space, by the group
    /// profile.
    pub fn shade_space(&mut self, space: &ColorSpace) -> Result<ShadeSpace, Error> {
        let before = self.enter();
        let result = self.shade_space_set(space);
        self.leave(before);
        result
    }

    fn shade_space_set(&mut self, space: &ColorSpace) -> Result<ShadeSpace, Error> {
        let prepared = self.prepare(space)?;
        let linearity = match &self.target {
            Target::Process(group) if !group.is_plates() => {
                group_linearity(&prepared, group, &self.profiles)
            }
            Target::MaskGray => mask_linearity(&prepared),
            _ => prepared_linearity(&prepared),
        };
        Ok(ShadeSpace {
            prepared,
            linearity,
        })
    }

    /// The output of the ICC leaf link for the input `u` (16 bits, without plate quantisation).
    fn shade_device(
        &mut self,
        leaf: &mut Leaf,
        u: &[u16; 4],
        intent: Intent,
    ) -> Result<Option<[u16; 4]>, Error> {
        // Under a group with its own space the shading colours go by the link into the group space
        // — the check is by the same link: 'the same link as for the colour': for any source,
        // identity — only for equal profiles; gray in a CMYK group — the curve K, as for the
        // colour. In a soft mask — the link of the service profile of the source into the service
        // gray of the mask, by the same path as the colour: one channel, 16 bits.
        //
        let mask = match &self.target {
            Target::MaskGray => Some(crate::link::Model::Gray),
            Target::Process(group) if group.is_mask() => Some(group.model()),
            _ => None,
        };
        // The colour of a default space goes by its own profile.
        if let Some(model) = mask
            && let Some(link) = self.replaced_link(leaf, model, intent)?
        {
            let mut out = [0u16; 4];
            let (Some(input), Some(output)) = (
                u.get(..leaf.channels().min(4)),
                out.get_mut(..model.channels()),
            ) else {
                return Ok(None);
            };
            return Ok(link.apply(input, output).is_ok().then_some(out));
        }
        if matches!(self.target, Target::MaskGray) {
            let model = mask_model(&leaf_from(leaf));
            if model == crate::link::Model::Gray {
                return Ok(Some(*u));
            }
            let Ok(profiles) = crate::mask::profiles() else {
                return Ok(None);
            };
            let Ok(link) = profiles.device(model, intent) else {
                return Ok(None);
            };
            let channels = leaf.channels().min(4);
            let mut v = [0u16; 1];
            let Some(input) = u.get(..channels) else {
                return Ok(None);
            };
            if link.apply(input, &mut v).is_err() {
                return Ok(None);
            }
            return Ok(Some([v[0], 0, 0, 0]));
        }
        if let Target::Process(group) = &self.target
            && !group.is_plates()
        {
            let group = group.clone();
            // A Device space of the RGB or gray device does not get here: its linearity is
            // 'always' (`group_linearity`).
            let gray = matches!(leaf.way, Way::Gray | Way::GrayProfile | Way::Curve)
                || (group.is_mask() && mask_model(&leaf_from(leaf)) == crate::link::Model::Gray);
            if gray && group.model() == crate::link::Model::Cmyk {
                if matches!(leaf.way, Way::Gray) && !self.gray_curve && !group.is_mask() {
                    return Ok(Some(gray_standard_u(u[0])));
                }
                return Ok(Some([0, 0, 0, quant::gray_v(u[0], intent)]));
            }
            let from = leaf_from(leaf);
            // Lab in a nested mask group of the service RGB, by the values of the colour.
            //
            if group.is_mask()
                && group.model() == crate::link::Model::Rgb
                && let Some(values) = mask_rgb_unlinked(
                    mask_model(&from),
                    u.get(..leaf.channels().min(4)).unwrap_or(&u[..]),
                    intent,
                )
            {
                return Ok(values.ok());
            }
            if same_space(&from, &group) {
                return Ok(Some(*u));
            }
            let link = match self.target_link(&from, &group, intent, self.keep)? {
                Ok(link) => link,
                Err(_) => return Ok(None),
            };
            let channels = leaf.channels().min(4);
            let mut out = [0u16; 4];
            let n = group.channels().min(4);
            let (Some(input), Some(output)) = (u.get(..channels), out.get_mut(..n)) else {
                return Ok(None);
            };
            if link.apply(input, output).is_err() {
                return Ok(None);
            }
            return Ok(Some(out));
        }
        match leaf.way {
            Way::Gray if !self.gray_curve => Ok(Some(gray_standard_u(u[0]))),
            Way::Gray | Way::GrayProfile | Way::Curve => {
                let way = match leaf.way {
                    Way::Gray => self.gray_way(intent, GrayWay::Curve),
                    Way::GrayProfile => self.gray_way(intent, GrayWay::Link),
                    _ => GrayWay::Curve,
                };
                Ok(match way {
                    GrayWay::Curve => Some([0, 0, 0, quant::gray_v(u[0], intent)]),
                    GrayWay::Link => self.gray_link(u[0], intent).ok(),
                })
            }
            Way::Identity { .. } => Ok(Some(*u)),
            Way::Link { .. } => Ok(self.link_apply(leaf, u, intent)?.ok()),
        }
    }

    /// Monotonicity of a shading function on the segment `a` → `b`: [`Function::monotonic_within`]
    /// under the marking limit shared by the page: the marking bytes of all table functions of the
    /// page together with the occupied cache are not more than `Limits::cache`; if it does not fit,
    /// 'unknown'. The marking is counted by [`Converter::spent`] in `memory`.
    ///
    pub fn monotonic(
        &mut self,
        function: &Function,
        a: &[f32],
        b: &[f32],
    ) -> Result<crate::function::Monotonic, Fault> {
        self.monotonic_marked(function, a, b, &mut false)
    }

    /// [`Converter::monotonic`]; `decided` is set where the question settled a table's marking
    /// ([`Function::monotonic_marked`]): a caller that answers a draw from its record asks these
    /// questions again.
    pub fn monotonic_marked(
        &mut self,
        function: &Function,
        a: &[f32],
        b: &[f32],
        decided: &mut bool,
    ) -> Result<crate::function::Monotonic, Fault> {
        let left = self
            .limits
            .cache
            .saturating_sub(self.cache.total())
            .saturating_sub(self.marks);
        let mut budget = left;
        let result = function.monotonic_marked(a, b, &mut budget, decided);
        self.marks = self.marks.saturating_add(left - budget);
        result
    }

    /// The work count of the monotonicity question of a two-input grid before the scan: into
    /// `function_ops`, beyond the limit a `Limit` error.
    pub fn monotonic_ops(
        &mut self,
        function: &Function,
        a: &[f32],
        b: &[f32],
    ) -> Result<(), Error> {
        let work = function.monotonic_work(a, b);
        if work > self.ops_left {
            return Err(Error::Limit {
                what: "function_ops",
                need: self.spent.function_ops.saturating_add(work),
                limit: self.limits.function_ops,
            });
        }
        self.ops_left -= work;
        self.spent.function_ops += work;
        Ok(())
    }

    /// Linearity of the space (§6.9) on a segment (two colours) or in a triangle (three) with the
    /// tolerance `tolerance` (S′ = S − s): 'always linear' is yes; ICC is the midpoints in 16 bits
    /// through the same link, the threshold M = max(1, ⌊65535·S′⌋); an alternate is the points 0.3
    /// and 0.7 (for a triangle, the midpoints and the point ⅔ toward the third vertex) in device
    /// plate levels 0…`max_level` (255 for 8 bits, 65535 for 16), the threshold max(1,
    /// max_level·S′). The ICC link input is the low 16 bits X = T(f32(v·65535)), the midpoints are
    /// by the 32-bit X (§22.2 item 2; for Lab and ICC with `Range` outside [0, 1] they are
    /// 'garbage' codes, as in gs).
    pub fn shade_linear(
        &mut self,
        shade: &mut ShadeSpace,
        space: &Arc<ColorSpace>,
        colors: &[&[f32]],
        tolerance: f64,
        intent: Intent,
        max_level: f64,
    ) -> Result<bool, Error> {
        let intent = self.object_intent(intent);
        let before = self.enter();
        let result = self.shade_linear_set(shade, space, colors, tolerance, intent, max_level);
        self.leave(before);
        result
    }

    fn shade_linear_set(
        &mut self,
        shade: &mut ShadeSpace,
        space: &Arc<ColorSpace>,
        colors: &[&[f32]],
        tolerance: f64,
        intent: Intent,
        max_level: f64,
    ) -> Result<bool, Error> {
        match shade.linearity {
            Linearity::Always => Ok(true),
            Linearity::Icc => {
                let Prepared::Leaf(leaf) = &mut shade.prepared else {
                    return Ok(true);
                };
                let mut leaf = leaf.clone();
                let xs: Vec<[i32; 4]> = colors
                    .iter()
                    .map(|c| {
                        let mut x = [0i32; 4];
                        for (slot, v) in x.iter_mut().zip(c.iter()) {
                            *slot = wide(*v);
                        }
                        x
                    })
                    .collect();
                let pairs = checks(&xs);
                if pairs.is_empty() {
                    return Ok(true);
                }
                self.check_icc(&mut leaf, &pairs, threshold(tolerance), intent)
            }
            Linearity::Alternate => {
                let threshold = (max_level * tolerance).max(1.0);
                let count = self.planes.count();
                let n = colors.first().map_or(0, |c| c.len());
                let convert = |this: &mut Self, c: &[f32]| -> Result<Option<Vec<f64>>, Error> {
                    let mut out = vec![0u16; count];
                    match this.convert(space, c, intent, &mut out)? {
                        crate::Painted::Ink => Ok(Some(
                            out.iter()
                                .map(|&v| f64::from(v) * max_level / 65535.0)
                                .collect(),
                        )),
                        _ => Ok(None),
                    }
                };
                let mix = |a: &[f32], b: &[f32], q: f64| -> Vec<f32> {
                    (0..n)
                        .map(|k| {
                            (f64::from(a.get(k).copied().unwrap_or(0.0)) * q
                                + f64::from(b.get(k).copied().unwrap_or(0.0)) * (1.0 - q))
                                as f32
                        })
                        .collect()
                };
                let near = |b: &[f64], a: &[f64], c: &[f64], q: f64| -> bool {
                    b.iter()
                        .zip(a.iter().zip(c))
                        .all(|(&v, (&x, &y))| (v - (x * q + y * (1.0 - q))).abs() <= threshold)
                };
                match colors {
                    [c0, c1] => {
                        let (Some(b0), Some(b1)) = (convert(self, c0)?, convert(self, c1)?) else {
                            return Ok(true);
                        };
                        for q in [0.3, 0.7] {
                            let Some(b) = convert(self, &mix(c0, c1, q))? else {
                                return Ok(true);
                            };
                            if !near(&b, &b0, &b1, q) {
                                return Ok(false);
                            }
                        }
                        Ok(true)
                    }
                    [c0, c1, c2] => {
                        let (Some(b0), Some(b1), Some(b2)) =
                            (convert(self, c0)?, convert(self, c1)?, convert(self, c2)?)
                        else {
                            return Ok(true);
                        };
                        let c01 = mix(c0, c1, 0.5);
                        let Some(b01) = convert(self, &c01)? else {
                            return Ok(true);
                        };
                        if !near(&b01, &b0, &b1, 0.5) {
                            return Ok(false);
                        }
                        let Some(b) = convert(self, &mix(c2, &c01, 2.0 / 3.0))? else {
                            return Ok(true);
                        };
                        if !near(&b, &b2, &b01, 2.0 / 3.0) {
                            return Ok(false);
                        }
                        for (a, c, ba, bc) in [(c1, c2, &b1, &b2), (c2, c0, &b2, &b0)] {
                            let Some(b) = convert(self, &mix(a, c, 0.5))? else {
                                return Ok(true);
                            };
                            if !near(&b, ba, bc, 0.5) {
                                return Ok(false);
                            }
                        }
                        Ok(true)
                    }
                    _ => Ok(true),
                }
            }
        }
    }

    /// The §6.9 ICC checks: each is a midpoint and its ends (for a triangle point, a triple: d012
    /// against (d0 + ((d1 + d2) >> 1)) >> 1).
    fn check_icc(
        &mut self,
        leaf: &mut Leaf,
        checks: &[Check],
        m: i64,
        intent: Intent,
    ) -> Result<bool, Error> {
        for (middle, ends, kind) in checks {
            let Some(dm) = self.shade_device(leaf, middle, intent)? else {
                return Ok(true);
            };
            let mut device = Vec::with_capacity(ends.len());
            for end in ends {
                let Some(d) = self.shade_device(leaf, end, intent)? else {
                    return Ok(true);
                };
                device.push(d);
            }
            for (k, &got) in dm.iter().enumerate() {
                let at = |d: &[u16; 4]| i64::from(d.get(k).copied().unwrap_or(0));
                let want = match (kind, device.as_slice()) {
                    (0, [a, b]) => (at(a) + at(b)) >> 1,
                    (_, [a, b, c]) => (at(a) + ((at(b) + at(c)) >> 1)) >> 1,
                    _ => continue,
                };
                if (want - i64::from(got)).abs() > m {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
}

/// DeviceGray by the standard for the linearity check: u′ from f32(1 − u/65535), C = M = Y = 0.
///
fn gray_standard_u(u: u16) -> [u16; 4] {
    [0, 0, 0, quant::unit(1.0 - f32::from(u) / 65535.0)]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The X of the vertices, their low 16 bits and the midpoint by the 32-bit sum; for a and b
    /// crossing 0 it is 0, not 32 768 ('16 bits first'); with one sign the rules coincide.
    ///
    #[test]
    fn wide_codes_case_132() {
        let x0 = [90.0f32, -60.0, 40.0].map(wide);
        let x1 = [30.0f32, 60.0, -40.0].map(wide);
        assert_eq!(x0, [5_898_150, -3_932_100, 2_621_400]);
        assert_eq!(x1, [1_966_050, 3_932_100, -2_621_400]);
        assert_eq!(x0.map(lo), [65_446, 60, 65_496]);
        assert_eq!(x1.map(lo), [65_506, 65_476, 40]);
        let pad = |[l, a, b]: [i32; 3]| [l, a, b, 0];
        let pairs = checks(&[pad(x0), pad(x1)]);
        let [(middle, ends, 0)] = pairs.as_slice() else {
            panic!("{pairs:?}");
        };
        assert_eq!(*middle, [65_476, 0, 0, 0]);
        assert_eq!(
            ends,
            &vec![[65_446, 60, 65_496, 0], [65_506, 65_476, 40, 0]]
        );
        // One sign: a from 10 to 60 — 65 526 and 65 476 → 65 501 by both rules.
        let (a, b) = (wide(10.0), wide(60.0));
        assert_eq!((lo(a), lo(b), lo(half(a, b))), (65_526, 65_476, 65_501));
        assert_eq!((u32::from(lo(a)) + u32::from(lo(b))) >> 1, 65_501);
    }

    /// §22.2 item 2: T is truncation toward zero (c = −0.5 → −32 767, low 16 bits — 32 769), beyond
    /// ±2³¹ — saturation; the inner midpoint of a triangle is also 32-bit; the threshold M at S′ >
    /// 1 is greater than 65 535.
    #[test]
    fn wide_codes_rules() {
        assert_eq!((wide(-0.5), lo(wide(-0.5))), (-32_767, 32_769));
        assert_eq!(wide(1.0e6), i32::MAX);
        assert_eq!(wide(-1.0e6), i32::MIN);
        assert_eq!(wide(f32::NAN), 0);
        let x = |v: i32| [v, 0, 0, 0];
        let pairs = checks(&[x(-3_932_100), x(3_932_100), x(3_932_100)]);
        let Some((middle, _, 1)) = pairs.last() else {
            panic!("{pairs:?}");
        };
        // X0 + half(X1, X2) = 0 → 0; by the 16-bit midpoint s12 it would be (60 + 65 476) >> 1.
        assert_eq!(*middle, [0; 4]);
        assert_eq!(threshold(0.0), 1);
        assert_eq!(threshold(2.0), 131_070);
        assert_eq!(threshold(0.02), 1_310);
    }
}
