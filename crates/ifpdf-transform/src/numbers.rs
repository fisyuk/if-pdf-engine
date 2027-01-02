//! Write numbers (T15): a 16-bit plate → a DeviceCMYK component that `ifpdf_color::quant::cmyk`
//! reads into the same plate; for gray and RGB — a 16-bit target group value → the component that
//! `ifpdf_color::quant::unit` reads into the same value; an Indexed table byte and a sample of an
//! alternate's DeviceCMYK — the nearest by the renderer's reading through path C; at gray and RGB —
//! by the reading of the target group.
use std::sync::OnceLock;

use ifpdf_color::quant::{path_c, path_k};

use crate::plan::Model;

/// The K path input for the plate `cv`: the middle of the preimage by `path_k` (non-decreasing); no
/// preimage — the nearest input.
fn input(cv: u16) -> u16 {
    // The first u with path_k(u) ≥ cv.
    let (mut lo, mut hi) = (0u32, 65536u32);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if u32::from(path_k(mid as u16)) >= u32::from(cv) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    let first = lo.min(65535) as u16;
    if path_k(first) != cv {
        // No preimage: the nearest of the neighbours.
        let below = first.saturating_sub(1);
        let up = path_k(first).abs_diff(cv);
        let down = path_k(below).abs_diff(cv);
        return if down < up { below } else { first };
    }
    let mut last = first;
    while last < 65535 && path_k(last + 1) == cv {
        last += 1;
    }
    ((u32::from(first) + u32::from(last)) / 2) as u16
}

/// The plate write: 0 — `0`, 65535 — `1`, otherwise (u + ½)/65535 with 5 digits after the point
/// without trailing zeros.
pub(crate) fn plate(cv: u16) -> String {
    match cv {
        0 => "0".to_string(),
        65535 => "1".to_string(),
        _ => {
            let u = f64::from(input(cv));
            let text = format!("{:.5}", (u + 0.5) / 65535.0);
            let text = text.trim_end_matches('0').trim_end_matches('.');
            text.to_string()
        }
    }
}

/// The write of the target group value v: 0 — `0`, 65535 — `1`, otherwise (v + ½)/65535 with 5
/// digits after the point without trailing zeros: the error is ≤ 0.33 of a step, `quant::unit`
/// gives v.
pub(crate) fn unit(v: u16) -> String {
    match v {
        0 => "0".to_string(),
        65535 => "1".to_string(),
        _ => {
            let text = format!("{:.5}", (f64::from(v) + 0.5) / 65535.0);
            let text = text.trim_end_matches('0').trim_end_matches('.');
            text.to_string()
        }
    }
}

/// The write of the components of the model `model` separated by blanks: CMYK — plates, gray and
/// RGB — the values of the target group.
pub(crate) fn values(model: Model, values: &[u16; 4]) -> String {
    match model {
        Model::Cmyk => cmyk(values),
        Model::Gray | Model::Rgb => values
            .iter()
            .take(model.components())
            .map(|v| unit(*v))
            .collect::<Vec<_>>()
            .join(" "),
    }
}

/// The renderer's reading of the value `x` of `0..=max` of the DeviceCMYK component of an Indexed
/// base or alternate (path C): c = f32(x/max), u = ⌊c·65535⌋, the plate `path_c(u)`.
fn read_c(x: u32, max: u32) -> u16 {
    path_c(ifpdf_color::quant::unit(
        (f64::from(x) / f64::from(max)) as f32,
    ))
}

/// Reading by the renderer of value `x` of `0..=max` of a Gray or RGB target-model image
/// component (P2): c = f32(x/max), v = ⌊c·65535⌋ (`quant::unit`, as the vector value of
/// [`unit`] is read).
fn read_unit(x: u32, max: u32) -> u16 {
    ifpdf_color::quant::unit((f64::from(x) / f64::from(max)) as f32)
}

/// For each of the 65,536 values the smallest x of `0..=max` whose reading `read` is nearest to it.
/// `read` does not decrease in x, so one ascending pass is enough: the nearest are the first x with
/// a reading ≥ the value and the start of the plateau below it; on a tie the smaller.
fn nearest_table(max: u32, read: fn(u32, u32) -> u16) -> Vec<u16> {
    let mut table = Vec::with_capacity(65536);
    // `up`: the first x with a reading ≥ the value, `above` its reading; `below`: the plateau under
    // it, its reading and its first x.
    let mut up = 0u32;
    let mut above = read(0, max);
    let mut below: Option<(u16, u32)> = None;
    for value in 0..=65535u16 {
        while up <= max && above < value {
            if below.is_none_or(|(reading, _)| reading != above) {
                below = Some((above, up));
            }
            up += 1;
            if up <= max {
                above = read(up, max);
            }
        }
        table.push(match below {
            Some((reading, start)) if up > max || value - reading <= above - value => start as u16,
            _ => up as u16,
        });
    }
    table
}

/// The entry `value` of the table `cell`, filled at the first use by [`nearest_table`].
fn nearest(cell: &OnceLock<Vec<u16>>, value: u16, max: u32, read: fn(u32, u32) -> u16) -> u16 {
    cell.get_or_init(|| nearest_table(max, read))
        .get(usize::from(value))
        .copied()
        .unwrap_or(0)
}

/// The Indexed table byte with a DeviceCMYK base for the plate `cv`.
pub(crate) fn table_byte(cv: u16) -> u8 {
    static TABLE: OnceLock<Vec<u16>> = OnceLock::new();
    nearest(&TABLE, cv, 255, read_c) as u8
}

/// A 16-bit sample of a sampled function with a DeviceCMYK alternate for the plate `cv`.
///
pub(crate) fn sample(cv: u16) -> u16 {
    static TABLE: OnceLock<Vec<u16>> = OnceLock::new();
    nearest(&TABLE, cv, 65535, read_c)
}

/// 8-bit image sample or Indexed table byte of a Gray or RGB target for group value `v` (P2): the
/// smallest of the nearest by the renderer's reading.
pub(crate) fn unit_byte(v: u16) -> u8 {
    static TABLE: OnceLock<Vec<u16>> = OnceLock::new();
    nearest(&TABLE, v, 255, read_unit) as u8
}

/// 16-bit sample of an image or a sampled function of a Gray or RGB target for group value `v` (P2).
pub(crate) fn unit_sample(v: u16) -> u16 {
    static TABLE: OnceLock<Vec<u16>> = OnceLock::new();
    nearest(&TABLE, v, 65535, read_unit)
}

/// The renderer's reading of the DeviceCMYK component `c` of an alternate from [0, 1] (path C,
/// f32).
pub(crate) fn read_plate(c: f32) -> u16 {
    path_c(ifpdf_color::quant::unit(c))
}

/// The write of `c m y k` separated by blanks.
pub(crate) fn cmyk(plates: &[u16; 4]) -> String {
    plates
        .iter()
        .map(|cv| plate(*cv))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The write of an entry of an Indexed table of the model `model` as the operands of its Device
/// space: what the renderer reads from both is the same.
pub(crate) fn entry(model: Model, entry: &[u8]) -> String {
    let write = |byte: &u8| match model {
        Model::Cmyk => plate(read_c(u32::from(*byte), 255)),
        Model::Gray | Model::Rgb => unit(read_unit(u32::from(*byte), 255)),
    };
    entry.iter().map(write).collect::<Vec<_>>().join(" ")
}

/// The write of an operand number as is (the identity of T3): an integer — without a point,
/// otherwise the shortest `f64` write.
pub(crate) fn operand(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ifpdf_color::quant;

    /// T15: on all 65,536 inputs u the plate write path_k(u) is read into the same plate,
    /// all numbers are in [0, 1], the plates 0 and 65535 — `0` and `1`.
    #[test]
    fn every_plate_reads_back() {
        for u in 0..=65535u16 {
            let cv = path_k(u);
            let text = plate(cv);
            let value: f32 = text.parse().unwrap();
            assert!((0.0..=1.0).contains(&value), "{text}");
            assert_eq!(quant::cmyk(value), cv, "u {u} cv {cv} text {text}");
        }
        assert_eq!(plate(0), "0");
        assert_eq!(plate(65535), "1");
    }

    /// On all 65,536 v the value write is read by `quant::unit` into the same v, all numbers
    /// are in [0, 1], v = 0 and 65535 — `0` and `1`.
    #[test]
    fn every_unit_reads_back() {
        for v in 0..=65535u16 {
            let text = unit(v);
            let value: f32 = text.parse().unwrap();
            assert!((0.0..=1.0).contains(&value), "{text}");
            assert_eq!(quant::unit(value), v, "v {v} text {text}");
        }
        assert_eq!(unit(0), "0");
        assert_eq!(unit(65535), "1");
    }

    /// The renderer's reading through path C (`ifpdf-color`, an Indexed base: c = f32(b/255), §4.7,
    /// L2) — as a separate write, not through `read_c`.
    fn render_reads(x: u32, max: u32) -> u16 {
        quant::path_c(quant::unit((f64::from(x) * (1.0 / f64::from(max))) as f32))
    }

    /// On all 65,536 plates the table byte is the smallest of the nearest by the renderer's
    /// reading (a scan of all 256 bytes).
    #[test]
    fn table_byte_is_nearest_by_path_c() {
        let reads: Vec<u16> = (0..=255).map(|b| render_reads(b, 255)).collect();
        for cv in 0..=65535u16 {
            let mut best = 0usize;
            for (b, read) in reads.iter().enumerate() {
                if read.abs_diff(cv) < reads[best].abs_diff(cv) {
                    best = b;
                }
            }
            assert_eq!(usize::from(table_byte(cv)), best, "cv {cv}");
        }
    }

    /// On all 65,536 plates the sample is the smallest of the nearest by the renderer's reading;
    /// the answer is a pass over the sorted readings of all samples (a different path from the
    /// table of `sample`).
    #[test]
    fn sample_is_nearest_by_path_c() {
        let reads: Vec<u16> = (0..=65535).map(|s| render_reads(s, 65535)).collect();
        assert!(
            reads.windows(2).all(|w| w[0] <= w[1]),
            "the reading does not decrease"
        );
        let mut at = 0usize;
        for cv in 0..=65535u16 {
            // `at` — the smallest sample with a reading ≥ cv (or the last).
            while at + 1 < reads.len() && reads[at] < cv {
                at += 1;
            }
            let mut best = at;
            if reads[at] >= cv && at > 0 {
                let below = reads[at - 1];
                if below.abs_diff(cv) <= reads[at].abs_diff(cv) {
                    best = reads.iter().position(|r| *r == below).unwrap();
                }
            }
            assert_eq!(usize::from(sample(cv)), best, "cv {cv}");
        }
    }

    /// The first x of `0..=max` with a reading ≥ `cv`; `max + 1` if there is none.
    fn first_at_least(cv: u16, max: u32, read: fn(u32, u32) -> u16) -> u32 {
        let (mut lo, mut hi) = (0u32, max + 1);
        while lo < hi {
            let mid = (lo + hi) / 2;
            if read(mid, max) >= cv {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        lo
    }

    /// The smallest of the nearest by bisection for one value: the reference of the tables.
    fn searched(cv: u16, max: u32, read: fn(u32, u32) -> u16) -> u32 {
        let up = first_at_least(cv, max, read);
        if up == 0 {
            return 0;
        }
        let below = read(up - 1, max);
        let down = first_at_least(below, max, read);
        if up > max || cv.abs_diff(below) <= read(up, max).abs_diff(cv) {
            down
        } else {
            up
        }
    }

    /// On all 65,536 values the tables of `unit_byte` and `unit_sample` give what a search for each
    /// value gives.
    #[test]
    fn rounding_tables_equal_the_search() {
        for v in 0..=65535u16 {
            assert_eq!(u32::from(unit_byte(v)), searched(v, 255, read_unit), "{v}");
            assert_eq!(
                u32::from(unit_sample(v)),
                searched(v, 65535, read_unit),
                "{v}"
            );
        }
    }
}
