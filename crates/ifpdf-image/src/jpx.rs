//! JPX (`research/24` §6.2; brief S1-17, R11; measurement M4): the space, the bit depth and the
//! component choice by an own parse of the boxes, decompression by `ifpdf-jpx` in strict mode.

use ifpdf_jpx::{Colr, Header};

use crate::{Error, JpxColor, Limits, Notes, not_ready, repair};

/// The decompression plan: what is given to the image.
#[derive(Clone, Debug)]
pub(crate) struct Plan {
    /// The space without `/ColorSpace`.
    pub color: Option<JpxColor>,
    /// The OpenJPEG output component numbers, in order.
    pub keep: Vec<usize>,
    /// Bits per sample in the stream: 1, 2, 4, 8, 16.
    pub bits: u8,
    /// The precision of each of `keep`; a sample to `bits` — [`sample`].
    pub precisions: Vec<u8>,
    /// Without `pclr`, `cmap`, `cdef` (`Indexed` in the dictionary).
    pub raw_palette: bool,
    /// `colr` 18 (sYCC): the three kept components are Y, Cb, Cr, converted into sR′G′B′ in the
    /// decoder ([`sycc_to_srgb`]); the space is then [`JpxColor::SRgb`].
    pub sycc: bool,
    /// Kinds found by the header: G, but the image is drawn (M4).
    pub notes: Notes,
}

/// The component count of an ICC profile space by the header's space field (ICC.1, 7.2.6).
fn icc_components(profile: &[u8]) -> Option<usize> {
    match profile.get(16..20)? {
        b"GRAY" => Some(1),
        b"RGB " => Some(3),
        b"CMYK" => Some(4),
        _ => None,
    }
}

/// A JPX sample `v` of precision `p` → an image sample of `bits` bits ([`Plan::bits`]). An Indexed
/// index (`raw`) — as is (ISO 32000-1 §8.6.6.3: 'treat each sample value as an index'); at `bits` =
/// p — as is. To 16 bits: p = 12 — v << 4, as in gs (K10); other p — the full scale round(v·65
/// 535/(2^p − 1)): gs does not draw such ('recoverable image error', `method/m_jpx_prec.py`),
/// §7.4.9 leaves the mapping to the reader — by the sense of §8.9.5.2 NOTE 4 (coordinator decision
/// at the re-review, item 2).
pub(crate) fn sample(v: u32, p: u8, bits: u8, raw: bool) -> u32 {
    if raw || bits != 16 || p == 16 {
        return v;
    }
    if p == 12 {
        return v << 4;
    }
    let max = (1u128 << p.min(38)) - 1;
    ((u128::from(v) * 65_535 + max / 2) / max).min(65_535) as u32
}

/// The JPX colour key (ISO 32000-1 §8.9.6.4: the numbers are in sample units before `/Decode`).
/// Each component's pair is prepared as for a native key of the same bit depth p
/// ([`crate::key::pair_of`]: the 1-bit rule, `& (2^p − 1)`, for Indexed too), then converted by the
/// same mapping as the samples ([`sample`]): for p ≤ 16 it is strictly increasing, and 'a sample in
/// [min, max]' is preserved. gs does not draw these precisions — the reference of a broken key is
/// the native path of the same bit depth. `Ok(None)` — the key is cancelled; the length, the sign
/// and NaN are checked by [`crate::ColorKey::new`] (the numbers as is). p > 16 outside Indexed —
/// R7+.
pub(crate) fn key_numbers(numbers: &[f64], plan: &Plan) -> Result<Option<Vec<f64>>, Error> {
    if numbers.len() != 2 * plan.precisions.len() || numbers.iter().any(|v| v.is_nan() || *v < 0.0)
    {
        return Ok(Some(numbers.to_vec()));
    }
    let mut out = Vec::with_capacity(numbers.len());
    for (pair, &p) in numbers.chunks(2).zip(&plan.precisions) {
        let identity = plan.raw_palette || plan.bits != 16 || p == 16;
        if !identity && p > 16 {
            return Err(not_ready("JPX: colour key with a precision above 16 bits"));
        }
        let (Some(&lo), Some(&hi)) = (pair.first(), pair.get(1)) else {
            return Ok(Some(numbers.to_vec()));
        };
        let Some((lo, hi)) = crate::key::pair_of(lo, hi, p.min(16), plan.raw_palette) else {
            return Ok(None);
        };
        for v in [lo, hi] {
            out.push(if identity {
                v as f64
            } else {
                f64::from(sample(v as u32, p, plan.bits, false))
            });
        }
    }
    Ok(Some(out))
}

/// The components after `cdef` in OpenJPEG 2.5.4's output order (`opj_jp2_apply_cdef`,
/// `vendor/openjpeg-2.5.4/src/lib/openjp2/jp2.c`:1329–1385): rows in order; a colour channel (type
/// 0) with an association other than 0 and 65 535 swaps places with the channel 'association − 1'
/// (the numbers of the following rows follow). The alpha numbers are the places of the channels
/// that `cdef` names opacity (types 1, 2): by the standard (ISO 32000-1 §7.4.9, an opacity channel
/// is not colour; decision 2026-11-29 'the standard beats gs'), not by OpenJPEG's flags — with a
/// `cdef` with alpha first OpenJPEG's flag erases it, and gs sees an extra component ('Ignoring
/// extra components', measurement of step 7, M4).
fn after_cdef(mut comps: Vec<Comp>, cdef: &[ifpdf_jpx::ChannelDef]) -> (Vec<Comp>, Vec<usize>) {
    let n = comps.len();
    let mut origin: Vec<usize> = (0..n).collect();
    let mut rows: Vec<(usize, u16, u16)> = cdef
        .iter()
        .map(|d| (usize::from(d.index), d.kind, d.assoc))
        .collect();
    for i in 0..rows.len() {
        let Some(&(cn, typ, asoc)) = rows.get(i) else {
            break;
        };
        if cn >= n {
            continue;
        }
        if asoc != 0 && asoc != u16::MAX {
            let acn = usize::from(asoc - 1);
            if acn >= n {
                continue;
            }
            if cn != acn && typ == 0 {
                comps.swap(cn, acn);
                origin.swap(cn, acn);
                for row in rows.iter_mut().skip(i + 1) {
                    if row.0 == cn {
                        row.0 = acn;
                    } else if row.0 == acn {
                        row.0 = cn;
                    }
                }
            }
        }
    }
    let opacity = |channel: usize| {
        cdef.iter()
            .any(|d| usize::from(d.index) == channel && (d.kind == 1 || d.kind == 2))
    };
    let alpha = origin
        .iter()
        .enumerate()
        .filter(|(_, o)| opacity(**o))
        .map(|(i, _)| i)
        .collect();
    (comps, alpha)
}

/// An OpenJPEG output component: precision, sign, dx, dy.
type Comp = (u8, bool, u32, u32);

/// The plan by the header. `space` — the component count of the dictionary's `/ColorSpace`, if
/// there is one.
pub(crate) fn plan(header: &Header, space: Option<usize>, indexed: bool) -> Result<Plan, Error> {
    let mut notes = Notes::default();
    if header.codestream_only {
        // Without /ColorSpace gs does not draw ('error in image colour'). With /ColorSpace —
        // differently (M4, step 7): 8 × 4 — K FF everywhere and 'invalid JPX header',
        // `gray8_raw.j2k` 37 × 23 — like the same stream in JP2, only 'unspec CS'; no rule found.
        return Err(match space {
            None => repair("JPX: raw J2K codestream, not drawn"),
            Some(_) => not_ready("JPX: raw J2K codestream with /ColorSpace"),
        });
    }
    if let Some(ihdr) = header.boxes.ihdr
        && (ihdr.width != header.width || ihdr.height != header.height)
    {
        return Err(repair("JPX: ihdr size is not equal to the codestream"));
    }
    let raw_palette = indexed && space.is_some();
    // OpenJPEG output components: (precision, sign, dx, dy).
    let comps: Vec<Comp> = match &header.boxes.pclr {
        Some(palette) if !raw_palette && !palette.cmap.is_empty() => palette
            .cmap
            .iter()
            .map(|&(component, kind, column)| {
                let base = header.components.get(usize::from(component));
                let (dx, dy) = base.map_or((1, 1), |c| (c.dx, c.dy));
                if kind == 1 {
                    let (bits, signed) = palette
                        .columns
                        .get(usize::from(column))
                        .copied()
                        .unwrap_or((0, false));
                    (bits, signed, dx, dy)
                } else {
                    base.map_or((0, false, dx, dy), |c| (c.precision, c.signed, dx, dy))
                }
            })
            .collect(),
        _ => header
            .components
            .iter()
            .map(|c| (c.precision, c.signed, c.dx, c.dy))
            .collect(),
    };
    let (comps, alpha) = if raw_palette {
        (comps, Vec::new())
    } else {
        after_cdef(comps, &header.boxes.cdef)
    };
    let mut sycc = false;
    let (color, keep) = match space {
        // With `/ColorSpace` the file's `colr` has no effect, opacity channels are not colour (ISO
        // 32000-1 §7.4.9; for 4 components with `colr` 16 and DeviceCMYK gs gives garbage and a
        // 'recoverable image error', M4: a known divergence).
        Some(_) => (
            None,
            (0..comps.len())
                .filter(|i| !alpha.contains(i))
                .collect::<Vec<_>>(),
        ),
        None => {
            let channels: Vec<usize> = (0..comps.len()).filter(|i| !alpha.contains(i)).collect();
            // ISO 32000-2 §7.4.9 excludes EnumCS 19 (CIEJab), and a vendor space (method 4) is
            // none a PDF processor supports: such boxes are passed over in file order, the first
            // other one decides (brief S1-172, D2).
            let passed: Vec<&Colr> = header
                .boxes
                .colr
                .iter()
                .take_while(|colr| unsupported(colr))
                .collect();
            let (color, need) = match header.boxes.colr.get(passed.len()) {
                None if passed.is_empty() => {
                    return Err(repair("JPX without colr, not drawn"));
                }
                None => fallback(&mut notes, &passed, channels.len())?,
                Some(Colr::Enumerated(12)) => (JpxColor::Cmyk, 4),
                Some(Colr::Enumerated(16)) => (JpxColor::SRgb, 3),
                Some(Colr::Enumerated(17)) => (JpxColor::SGray, 1),
                // sYCC (ISO 32000-2 §7.4.9 allows it; IEC 61966-2-1/Amd 1:2003, Annex F
                // (normative)): Y, Cb, Cr into sR′G′B′ in the decoder, then the `colr` 16 path
                // (brief S1-280 S6; gs converts so: S1-17 `method/m_std_jpx.py`, S1-280
                // `measurements.md`).
                Some(Colr::Enumerated(18)) => {
                    sycc = true;
                    (JpxColor::SRgb, 3)
                }
                Some(Colr::Enumerated(e @ (14 | 20 | 21 | 24))) => {
                    return Err(not_ready(format!("JPX colr {e}")));
                }
                Some(Colr::Enumerated(e)) => {
                    return Err(repair(format!("JPX: enumerated colr {e}, not drawn")));
                }
                Some(Colr::Icc(profile)) => match icc_components(profile) {
                    Some(n) => (JpxColor::Icc(profile.clone()), n),
                    None => return Err(not_ready("JPX: ICC with another colour space")),
                },
                Some(Colr::Other { method }) => {
                    return Err(not_ready(format!("JPX colr method {method}")));
                }
            };
            if channels.len() < need {
                return Err(repair(
                    "JPX: fewer components than the colr space, not drawn",
                ));
            }
            if channels.len() > need {
                notes.repair("JPX: extra components without cdef: the first ones are taken");
            }
            (Some(color), channels.into_iter().take(need).collect())
        }
    };
    let mut precisions = Vec::with_capacity(keep.len());
    for &i in &keep {
        let Some(&(p, signed, dx, dy)) = comps.get(i) else {
            return Err(not_ready("JPX: component outside the header"));
        };
        if signed {
            return Err(repair("JPX: signed components, not drawn"));
        }
        if dx != 1 || dy != 1 {
            return Err(not_ready("JPX: component subsampling"));
        }
        if !(1..=38).contains(&p) {
            return Err(repair(format!(
                "JPX: precision {p} outside 1…38 (ISO 32000-1 §7.4.9), not drawn"
            )));
        }
        precisions.push(p);
    }
    let uniform = precisions
        .first()
        .copied()
        .filter(|&p| precisions.iter().all(|&q| q == p));
    // An Indexed index — as is (§8.6.6.3): in 8 bits, if it fits.
    let bits = match uniform {
        Some(p @ (1 | 2 | 4 | 8 | 16)) => p,
        Some(p) if raw_palette && p < 8 => 8,
        _ => 16,
    };
    // A precision that gs does not draw — by the standard (ISO 32000-1 §7.4.9: 1…38, different per
    // component), a known divergence (decision 2026-11-29): 12 bits with `/ColorSpace` (K11), one
    // other than 1, 2, 4, 8, 12, 16, and a differing one — 'recoverable image error' (M4,
    // `method/m_jpx_prec.py`: p = 3, 5 and (1, 8, 8, 8)).
    let gs_draws = match uniform {
        Some(1 | 2 | 4 | 8 | 16) => true,
        Some(12) => space.is_none(),
        _ => false,
    };
    if !gs_draws {
        notes.by_standard(format!(
            "JPX: precision {precisions:?} is by the standard (ISO 32000-1 §7.4.9)"
        ));
    }
    Ok(Plan {
        color,
        keep,
        bits,
        precisions,
        raw_palette,
        sycc,
        notes,
    })
}

/// sYCC → sR′G′B′ by IEC 61966-2-1/Amd 1:2003, Annex F: the coded values `v` of precisions `p`
/// normalised by (F.2) and (F.2′) (Y′ = Y/(2^N − 1), Cb′ = (Cb − 2^(N−1))/(2^N − 1), Cr′ alike),
/// the matrix (F.3) for 8 bits and less, its 6-digit form (F.3′) above 8 bits (the annex
/// recommends it there), each result clamped to [0, 1] and coded back at the precision of its
/// component.
fn sycc_to_srgb(v: [u32; 3], p: [u8; 3]) -> [u32; 3] {
    const F3: [[f64; 3]; 3] = [
        [1.0, 0.0, 1.402],
        [1.0, -0.3441, -0.7141],
        [1.0, 1.772, 0.0],
    ];
    const F3_WIDE: [[f64; 3]; 3] = [
        [1.0, 0.000_037, 1.401_988],
        [1.0, -0.344_113, -0.714_104],
        [1.0, 1.771_978, 0.000_135],
    ];
    let max = |p: u8| ((1u64 << p.min(38)) - 1) as f64;
    let half = |p: u8| (1u64 << (p.clamp(1, 38) - 1)) as f64;
    let ycc = [
        f64::from(v[0]) / max(p[0]),
        (f64::from(v[1]) - half(p[1])) / max(p[1]),
        (f64::from(v[2]) - half(p[2])) / max(p[2]),
    ];
    let matrix = if p.iter().all(|&p| p <= 8) {
        &F3
    } else {
        &F3_WIDE
    };
    let mut out = [0u32; 3];
    for ((slot, row), &p) in out.iter_mut().zip(matrix).zip(&p) {
        let value: f64 = row.iter().zip(&ycc).map(|(m, c)| m * c).sum();
        *slot = (value.clamp(0.0, 1.0) * max(p)).round() as u32;
    }
    out
}

/// EnumCS 19 (CIEJab, excluded by ISO 32000-2 §7.4.9) or a vendor space (`colr` method 4): a `colr`
/// box no PDF processor supports.
fn unsupported(colr: &Colr) -> bool {
    matches!(colr, Colr::Enumerated(19) | Colr::Other { method: 4 })
}

/// No supported `colr` box (all of `passed` are [`unsupported`]): DeviceGray, DeviceRGB or
/// DeviceCMYK by the count of colour `channels`, 1, 3 or 4 (ISO 32000-2 §7.4.9), with the
/// `pdf.by_standard` note: gs draws nothing (measurement `s1172_main`, `jpx_*`).
fn fallback(
    notes: &mut Notes,
    passed: &[&Colr],
    channels: usize,
) -> Result<(JpxColor, usize), Error> {
    let (color, device) = match channels {
        1 => (JpxColor::Gray, "/DeviceGray"),
        3 => (JpxColor::Rgb, "/DeviceRGB"),
        4 => (JpxColor::Cmyk, "/DeviceCMYK"),
        n => {
            return Err(not_ready(format!(
                "JPX colr 19 or method 4 with {n} colour channels"
            )));
        }
    };
    let mut kinds: Vec<&str> = Vec::new();
    for colr in passed {
        let kind = match colr {
            Colr::Enumerated(_) => "colr 19 CIEJab",
            _ => "colr method 4",
        };
        if !kinds.contains(&kind) {
            kinds.push(kind);
        }
    }
    notes.by_standard(format!(
        "JPX colour space ({}) is not one PDF supports: read as {device} by its channel count (ISO 32000-2 7.4.9)",
        kinds.join(", ")
    ));
    Ok((color, channels))
}

/// Decompression by the plan: codestream rows of ⌈W·n·bits/8⌉ bytes as one stream.
///
/// `room`: the room of the decode and W, OpenJPEG's working memory held with the output
/// ([`crate::Layout::codec_memory`]); OpenJPEG's budget is then min(`codec_memory`, W + the room
/// left), a stop by the room `memory` (S1-226, decision 4).
pub(crate) fn decode(
    data: &[u8],
    plan: &Plan,
    limits: &Limits,
    room: Option<(crate::data::Room, u64)>,
    notes: &mut Notes,
) -> Result<Vec<u8>, Error> {
    let budget = room.map(|(room, w)| w.saturating_add(room.left()));
    let by_room = budget.filter(|&budget| budget < limits.codec_memory);
    let jpx_limits = ifpdf_jpx::Limits {
        max_output_bytes: limits.image_bytes,
        max_memory: by_room.unwrap_or(limits.codec_memory).max(1),
        max_components: 32,
    };
    let options = ifpdf_jpx::Options {
        raw_palette: plan.raw_palette,
        strict: true,
    };
    let decoded =
        ifpdf_jpx::decode(data, &jpx_limits, &options).map_err(|error| match error.kind {
            ifpdf_jpx::ErrorKind::Limit
                if by_room.is_some() && error.message.contains("codec_memory") =>
            {
                let limit = room.map_or(u64::MAX, |(room, _)| room.limit);
                crate::limit("memory", limit.saturating_add(1), limit)
            }
            ifpdf_jpx::ErrorKind::Limit => {
                let what = if error.message.contains("codec_memory") {
                    "codec_memory"
                } else {
                    "image_bytes"
                };
                let limit = if what == "codec_memory" {
                    limits.codec_memory
                } else {
                    limits.image_bytes
                };
                crate::limit(what, limit.saturating_add(1), limit)
            }
            ifpdf_jpx::ErrorKind::Malformed => repair(format!(
                "JPX: stream did not decompress, not drawn: {}",
                error.message
            )),
            ifpdf_jpx::ErrorKind::Unsupported | ifpdf_jpx::ErrorKind::Usage => {
                not_ready(format!("JPX: {}", error.message))
            }
        })?;
    // OpenJPEG warnings are class 2: gs is silent about them (TPsot==TNsot, 'misplaced 'cmap' box';
    // diff review of part 1, item 2). G for JPX — only the M4 kinds from `plan`.
    if decoded.warning_count > 0 {
        let first = decoded.warnings.first().cloned().unwrap_or_default();
        notes.warn(format!("JPX: JPEG 2000 decoder warning: {first}"));
    }
    let (w, h) = (
        decoded.header.width as usize,
        decoded.header.height as usize,
    );
    let planes: Vec<&Vec<i32>> = plan
        .keep
        .iter()
        .map(|&i| decoded.planes.get(i))
        .collect::<Option<_>>()
        .ok_or_else(|| not_ready("JPX: output does not match the header"))?;
    if planes.iter().any(|p| p.len() != w * h) {
        return Err(not_ready("JPX: plane is not W·H"));
    }
    let n = planes.len();
    // sYCC is converted per pixel before the samples are coded (`Plan::sycc`).
    let sycc = plan.sycc && n == 3;
    let mut pixel = [0u32; 3];
    let bits = usize::from(plan.bits);
    let row_bytes = (w * n * bits).div_ceil(8);
    let mut out = vec![0u8; row_bytes * h];
    for y in 0..h {
        let row = out
            .get_mut(y * row_bytes..(y + 1) * row_bytes)
            .unwrap_or_default();
        for x in 0..w {
            // A coded value above its precision is refused in the loop below, before it is used.
            if sycc {
                let mut coded = [0u32; 3];
                let mut precision = [0u8; 3];
                for (c, ((plane, v), p)) in planes
                    .iter()
                    .zip(coded.iter_mut())
                    .zip(precision.iter_mut())
                    .enumerate()
                {
                    *v = plane.get(y * w + x).copied().unwrap_or(0).max(0) as u32;
                    *p = plan.precisions.get(c).copied().unwrap_or(plan.bits);
                }
                pixel = sycc_to_srgb(coded, precision);
            }
            for (c, plane) in planes.iter().enumerate() {
                let v = plane.get(y * w + x).copied().unwrap_or(0).max(0) as u32;
                let p = plan.precisions.get(c).copied().unwrap_or(plan.bits);
                // A value larger than the component's precision (a `pclr` entry, T.800 I.5.3.4) — a
                // broken input; gs complains about such a file (measurement `m_std_jpx.py`): G.
                if p < 32 && v >> p != 0 {
                    return Err(repair(format!(
                        "JPX: value {v} is greater than the precision of {p} bits, not drawn"
                    )));
                }
                let v = match (sycc, pixel.get(c)) {
                    (true, Some(&converted)) => converted,
                    _ => v,
                };
                let v = sample(v, p, plan.bits, plan.raw_palette);
                let s = x * n + c;
                match bits {
                    16 => {
                        let [hi, lo] = (v.min(65535) as u16).to_be_bytes();
                        if let Some(b) = row.get_mut(2 * s) {
                            *b = hi;
                        }
                        if let Some(b) = row.get_mut(2 * s + 1) {
                            *b = lo;
                        }
                    }
                    8 => {
                        if let Some(b) = row.get_mut(s) {
                            *b = v.min(255) as u8;
                        }
                    }
                    _ => {
                        let bit = s * bits;
                        let shift = 8 - bits - bit % 8;
                        if let Some(b) = row.get_mut(bit / 8) {
                            *b |= ((v & ((1 << bits) - 1)) << shift) as u8;
                        }
                    }
                }
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::{Notes, Plan, after_cdef, key_numbers, sample};
    use ifpdf_jpx::ChannelDef;

    fn plan(precisions: Vec<u8>, bits: u8, raw_palette: bool) -> Plan {
        Plan {
            color: None,
            keep: (0..precisions.len()).collect(),
            bits,
            precisions,
            raw_palette,
            sycc: false,
            notes: Notes::default(),
        }
    }

    /// An Indexed index (§8.6.6.3) — the sample itself at any precision: p = 3 and 12 give the same
    /// numbers, not shifted ones (otherwise all non-zero ones — the last colour).
    #[test]
    fn indexed_sample_is_the_index() {
        for (p, bits) in [(3u8, 8u8), (12, 16)] {
            for v in [0u32, 1, 2, 5, (1 << p) - 1] {
                assert_eq!(sample(v, p, bits, true), v, "p = {p}");
            }
        }
    }

    /// The scale: p = 12 — v << 4 (K10); others — the full scale, the edges 0 and 2^p − 1 → 0 and
    /// 65 535, strictly increasing.
    #[test]
    fn precision_scale() {
        assert_eq!(sample(4095, 12, 16, false), 65_520);
        // An inner point: round(4·65 535/7) = 37 449 (floor would give 37 448).
        assert_eq!(sample(4, 3, 16, false), 37_449);
        for p in [1u8, 3, 5, 10, 17] {
            let max = (1u32 << p) - 1;
            assert_eq!(
                (sample(0, p, 16, false), sample(max, p, 16, false)),
                (0, 65_535)
            );
            let values: Vec<u32> = (0..=max.min(4096))
                .map(|v| sample(v, p, 16, false))
                .collect();
            assert!(values.windows(2).all(|w| w[0] < w[1]) || p > 16, "p = {p}");
        }
        assert_eq!(sample(7, 3, 8, false), 7);
    }

    /// The key at p = 5 (§8.9.6.4): a sample v in [a, b] ⇔ the mapped sample in the mapped [a, b].
    #[test]
    fn key_at_five_bits_is_in_sample_units() {
        let five = plan(vec![5], 16, false);
        for (a, b) in [(0u32, 0u32), (3, 9), (17, 31), (31, 31)] {
            let key = key_numbers(&[f64::from(a), f64::from(b)], &five)
                .unwrap()
                .unwrap();
            for v in 0..32u32 {
                let u = f64::from(sample(v, 5, 16, false));
                assert_eq!(
                    (a..=b).contains(&v),
                    key[0] <= u && u <= key[1],
                    "[{a} {b}] v = {v}"
                );
            }
        }
        // An Indexed index and 8 bits — the numbers as is.
        let same = |numbers: &[f64], plan: &Plan| key_numbers(numbers, plan).unwrap().unwrap();
        assert_eq!(same(&[3.0, 9.0], &plan(vec![5], 8, true)), [3.0, 9.0]);
        assert_eq!(same(&[3.0, 9.0], &plan(vec![8], 8, false)), [3.0, 9.0]);
    }

    /// A broken JPX key — as a native key of the same bit depth p (short review, item 2): the JPX
    /// key is cancelled ⇔ the native one is cancelled; otherwise the pairs match (after conversion
    /// — for JPX).
    #[test]
    fn broken_key_as_native_of_same_precision() {
        use crate::ColorKey;
        // A 1-bit component of mixed precision (1, 8): [2 3] and [300 400] are different out of
        // range, the key is cancelled (M19); [3 3] — [1 1] (M20).
        let mixed = plan(vec![1, 8], 16, false);
        for pair in [[2.0, 3.0], [300.0, 400.0], [3.0, 3.0], [0.0, 1.0]] {
            let native = ColorKey::new(&pair, 1, 1, false, false).unwrap();
            let jpx = key_numbers(&[pair[0], pair[1], 0.0, 255.0], &mixed).unwrap();
            assert_eq!(native.is_none(), jpx.is_none(), "{pair:?}");
            if let Some(jpx) = jpx {
                let native = crate::key::pair_of(pair[0], pair[1], 1, false).unwrap();
                let back = |v: u64| f64::from(sample(v as u32, 1, 16, false));
                assert_eq!(jpx[..2], [back(native.0), back(native.1)], "{pair:?}");
            }
        }
        // Indexed p = 3: [5 200] → 200 & 7 = 0, min > max — no key, as with a native 3 bits
        // (before, & 255 hid the indices 5…200).
        let indexed = plan(vec![3], 8, true);
        let jpx = key_numbers(&[5.0, 200.0], &indexed).unwrap().unwrap();
        assert_eq!(
            ColorKey::new(&jpx, 8, 1, true, false).unwrap(),
            None,
            "{jpx:?}"
        );
        assert_eq!(
            ColorKey::new(&[5.0, 200.0], 3, 1, true, false).unwrap(),
            None
        );
    }

    fn def(index: u16, kind: u16, assoc: u16) -> ChannelDef {
        ChannelDef { index, kind, assoc }
    }

    /// The component order is as in OpenJPEG (a swap of the colour channel with 'association − 1'),
    /// the opacity numbers — by the `cdef` channel type (T.800 I.5.3.6), wherever it stands: gray +
    /// alpha and alpha + gray give one colour and one opacity.
    #[test]
    fn opacity_by_channel_type() {
        let comps = vec![(8u8, false, 1u32, 1u32), (7, false, 1, 1)];
        let (order, alpha) = after_cdef(comps.clone(), &[def(0, 0, 1), def(1, 1, 0)]);
        assert_eq!((order, alpha), (comps.clone(), vec![1]));
        // Alpha first: OpenJPEG swaps 0 and 1 — the colour (precision 7) is in place 0.
        let (order, alpha) = after_cdef(comps.clone(), &[def(0, 1, 0), def(1, 0, 1)]);
        assert_eq!(order, vec![comps[1], comps[0]]);
        assert_eq!(alpha, vec![1]);
        // Opacity 'premultiplied' (type 2) — not colour either.
        let (_, alpha) = after_cdef(comps.clone(), &[def(0, 0, 1), def(1, 2, 0)]);
        assert_eq!(alpha, vec![1]);
        // Without opacity — empty.
        let (_, alpha) = after_cdef(comps, &[def(0, 0, 1), def(1, 0, 2)]);
        assert!(alpha.is_empty());
    }
}
