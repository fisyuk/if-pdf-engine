//! JPX (measurement M4): the space, the bit depth and the component choice by an own parse of
//! the boxes, decompression by `ifpdf-jpx` in strict mode.

use ifpdf_jpx::{Colr, Header, View};

use crate::key::Hidden;
use crate::{ColorKey, Error, JpxColor, LabRange, Limits, Notes, not_ready, repair};

/// The decompression plan: what is given to the image.
#[derive(Clone, Debug, Default)]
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
    /// decoder ([`sycc_to_srgb`]); the space is then [`JpxColor::SYcc`], drawn as sRGB.
    pub sycc: bool,
    /// `colr` 14: L* of the lowest and the highest sample of component 0 when they are not 0 and
    /// 100; the decoder recodes it to 0…100 ([`Plan::code`]).
    pub lightness: Option<(f64, f64)>,
    /// The sizes of the output by the header.
    pub size: Size,
    /// OpenJPEG's working memory W by the header ([`ifpdf_jpx::working_memory`]).
    pub working: u64,
    /// The bytes of the component samples by the header ([`ifpdf_jpx::planes_memory`]).
    pub planes: u64,
    /// The codestream component decoded alone, whose plane is then the only one of the output; an
    /// opacity channel ([`opacity`]).
    pub alone: Option<usize>,
    /// The opacity channel beside the colour: its place in the output, precision and whether it is
    /// subsampled ([`Plan::divide`]).
    pub opacity: Option<(usize, u8, bool)>,
    /// The colour samples are multiplied by the opacity: undone in the decoder ([`undo`]).
    pub divided: bool,
    /// The colour key compared with the coded values ([`Plan::set_key`]).
    pub key: Option<ColorKey>,
    /// Kinds found by the header: G, but the image is drawn (M4).
    pub notes: Notes,
}

impl Plan {
    /// The value `v` of the kept component `c`, of precision `p`, as a sample of [`Plan::bits`]
    /// bits. CIELab takes the full scale at 12 bits too: its range belongs to 0…2^p − 1.
    fn code(&self, c: usize, v: u32, p: u8) -> u32 {
        if let (0, Some((low, high))) = (c, self.lightness) {
            let l = low + (high - low) * f64::from(v) / full(p);
            return (l.clamp(0.0, 100.0) / 100.0 * 65_535.0).round() as u32;
        }
        match self.color {
            Some(JpxColor::Lab(_)) if self.bits == 16 && p != 16 => full_scale(v, p),
            _ => sample(v, p, self.bits, self.raw_palette),
        }
    }

    /// The samples given out no longer tell the coded values apart, which a colour key is compared
    /// with (ISO 32000-1 §8.9.6.4): sYCC converted, L* recoded, more than 16 bits scaled down.
    pub fn loses_codes(&self) -> bool {
        !self.raw_palette
            && (self.sycc || self.lightness.is_some() || self.precisions.iter().any(|&p| p > 16))
    }

    /// The key of the `/Mask` `numbers` for a plan that [`Plan::loses_codes`], its mask of hidden
    /// pixels under the limits of the output.
    pub fn set_key(&mut self, numbers: &[f64], limits: &Limits) -> Result<(), Error> {
        // The samples of OpenJPEG are `i32`.
        if self.precisions.iter().any(|&p| p > 31) {
            return Err(not_ready("JPX: colour key with a precision above 31 bits"));
        }
        self.key = ColorKey::coded(numbers, &self.precisions, self.bits)?;
        if self.key.is_some() {
            self.size = self.size.keyed();
            self.size.check(self.planes, self.working, limits)?;
        }
        Ok(())
    }

    /// The decode's budget where `room` sets it: W, held with the output, and the room left are less
    /// than the budget of its own ([`Size::budget`]).
    pub fn bound_by(&self, room: crate::data::Room, limits: &Limits) -> Option<u64> {
        let budget = self.working.saturating_add(room.left());
        (budget < self.size.budget(self.working, limits)).then_some(budget)
    }

    /// What the decode holds past an output of `need` bytes, the size of the dictionary.
    pub fn held(&self, need: u64) -> u64 {
        self.working
            .saturating_add(self.size.rows)
            .saturating_add(self.size.mask)
            .saturating_add(self.size.output.saturating_sub(need))
    }

    /// The `/Decode` pair of component `c` for the samples given out: an index kept as it is in
    /// more bits than its precision p has reaches 2^p − 1, not the maximum of [`Plan::bits`].
    pub fn index_range(&self, c: usize, (low, high): (f64, f64)) -> (f64, f64) {
        match self.precisions.get(c) {
            Some(&p) if self.raw_palette && p != self.bits => {
                (low, low + (high - low) * full(self.bits) / full(p))
            }
            _ => (low, high),
        }
    }

    /// The decode divides the colour samples by the opacity channel, if the image has one: a
    /// subsampled one takes a row more.
    pub fn divide(&mut self) {
        if let Some((_, _, coarse)) = self.opacity.filter(|_| !self.raw_palette && !self.divided) {
            self.divided = true;
            if coarse {
                self.size = self.size.with_row();
            }
        }
    }
}

/// The highest value of precision `p`, 2^p − 1.
fn full(p: u8) -> f64 {
    ((1u64 << p.min(38)) - 1) as f64
}

/// What the reading of a header may take under a smaller `codec_memory`.
pub(crate) const HEADER: u64 = 256 << 10;

/// What OpenJPEG may hold beside the planes under a smaller `codec_memory`: the tables of the
/// header and the 256 KiB that W counts for any image.
const BESIDE: u64 = HEADER + (256 << 10);

/// What [`decode`] allocates and walks past OpenJPEG, by a header. The output has the size of the
/// codestream image, not of the dictionary, and a subsampled component (`dx`, `dy` to 255, T.800
/// A.5.1) is repeated over it: neither the dictionary's W·H nor the component planes bound it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Size {
    /// Bytes of the output, ⌈W·n·bits/8⌉ · H; the maximum of the type when it does not fit.
    pub output: u64,
    /// Bytes of the current row of each subsampled kept component ([`Plane::row`]).
    pub rows: u64,
    /// Samples of the output, W·H·n: the pixel loop.
    pub samples: u64,
    /// Bytes of the pixels a coded colour key hides, ⌈W/8⌉ · H ([`Hidden`]); 0 without one.
    pub mask: u64,
    /// W and H of the codestream.
    area: (u32, u32),
}

impl Size {
    /// `steps`: `dx`, `dy` of each kept channel. They are the channels after `pclr` and `cdef`: a
    /// palette makes several of one component of the codestream.
    fn of(area: (u32, u32), steps: &[(u32, u32)], bits: u8) -> Self {
        let fit = |v: u128| u64::try_from(v).unwrap_or(u64::MAX);
        let (w, h) = (u128::from(area.0), u128::from(area.1));
        // 32 bits of W, at most 2^16 channels (`cmap`) of 16 bits: no overflow.
        let line = w * steps.len() as u128;
        let coarse = steps.iter().filter(|&&step| step != (1, 1)).count();
        Size {
            mask: 0,
            area,
            output: fit((line * u128::from(bits)).div_ceil(8) * h),
            rows: fit(w * coarse as u128 * size_of::<i32>() as u128),
            samples: fit(line * h),
        }
    }

    /// With the mask of a coded colour key.
    fn keyed(mut self) -> Self {
        self.mask = u64::from(self.area.0.div_ceil(8)).saturating_mul(u64::from(self.area.1));
        self
    }

    /// With the row of one subsampled channel more.
    fn with_row(mut self) -> Self {
        let row = u64::from(self.area.0).saturating_mul(size_of::<i32>() as u64);
        self.rows = self.rows.saturating_add(row);
        self
    }

    /// The limits of the facade. First `codec_memory` (a header bomb names the decoder's need): an
    /// image is refused only when both hold. One: `planes`, the bytes of the samples, or what
    /// OpenJPEG holds beside them, when it is above [`BESIDE`], pass it with the rows and the mask;
    /// the second grows with components that are not decoded, however small the planes are. Two:
    /// all the decode holds, `working` (W) and the output too, passes `codec_memory` and
    /// `image_bytes` together, what the caller allows one image. The need is the least
    /// `codec_memory` that lets the image pass. Then the output and the mask of a coded key against
    /// `image_bytes`, as the size in the dictionary.
    pub fn check(&self, planes: u64, working: u64, limits: &Limits) -> Result<(), Error> {
        let beside = self.rows.saturating_add(self.mask);
        let tables = Some(working.saturating_sub(planes)).filter(|&bytes| bytes > BESIDE);
        let held = planes.max(tables.unwrap_or(0)).saturating_add(beside);
        let all = working.saturating_add(beside).saturating_add(self.output);
        if held > limits.codec_memory
            && all > limits.codec_memory.saturating_add(limits.image_bytes)
        {
            let need = held.min(all.saturating_sub(limits.image_bytes));
            return Err(crate::limit("codec_memory", need, limits.codec_memory));
        }
        let given = self.output.saturating_add(self.mask);
        if given > limits.image_bytes {
            return Err(crate::limit("image_bytes", given, limits.image_bytes));
        }
        Ok(())
    }

    /// OpenJPEG's budget: what [`Size::check`] leaves of both limits beside the output, no less than
    /// `codec_memory` and W, which that check let in: past both limits together W is at most
    /// `codec_memory` for the planes and as much, or [`BESIDE`], beside them.
    fn budget(&self, working: u64, limits: &Limits) -> u64 {
        let both = limits.codec_memory.saturating_add(limits.image_bytes);
        let beside = self.output.saturating_add(self.rows);
        both.saturating_sub(beside.saturating_add(self.mask))
            .max(limits.codec_memory)
            .max(working)
    }

    /// The work of the pixel loop for `image_work`: the bytes given out, and no fewer than the
    /// samples (below 8 bits a byte holds several). A coded key is compared in the same loop.
    pub fn work(&self) -> u64 {
        self.output.max(self.samples)
    }
}

/// Bytes with the signature of a profile file (ICC.1, 7.2.9). Of other bytes in a `colr` box gs
/// draws nothing (the case `icc_colr` of `ifpdf-render`, `tests/images.tsv`).
fn is_icc(profile: &[u8]) -> bool {
    profile.get(36..40) == Some(&b"acsp"[..])
}

/// The component count of an ICC profile space by the header's space field (ICC.1, 7.2.6).
fn icc_components(profile: &[u8]) -> Option<usize> {
    match profile.get(16..20)? {
        b"GRAY" => Some(1),
        b"RGB " | b"Lab " => Some(3),
        b"CMYK" => Some(4),
        _ => None,
    }
}

/// A JPX sample `v` of precision `p` → an image sample of `bits` bits ([`Plan::bits`]). An Indexed
/// index (`raw`) — as is (ISO 32000-1 §8.6.6.3: 'treat each sample value as an index'); at `bits` =
/// p — as is. To 16 bits: p = 12 — v << 4, as in gs (K10); other p — the full scale round(v·65
/// 535/(2^p − 1)): gs does not draw such ('recoverable image error'), §7.4.9 leaves the mapping to
/// the reader — by the sense of §8.9.5.2 NOTE 4.
///
pub(crate) fn sample(v: u32, p: u8, bits: u8, raw: bool) -> u32 {
    if raw || bits != 16 || p == 16 {
        return v;
    }
    if p == 12 {
        return v << 4;
    }
    full_scale(v, p)
}

/// round(v·65 535/(2^p − 1)).
fn full_scale(v: u32, p: u8) -> u32 {
    let max = (1u128 << p.min(38)) - 1;
    ((u128::from(v) * 65_535 + max / 2) / max).min(65_535) as u32
}

/// The JPX colour key (ISO 32000-1 §8.9.6.4: the numbers are in sample units before `/Decode`).
/// Each component's pair is prepared as for a native key of the same bit depth p
/// ([`crate::key::pair_of`]: the 1-bit rule, `& (2^p − 1)`, for Indexed too), then converted by the
/// same mapping as the samples ([`sample`]): for p ≤ 16 it is strictly increasing, and 'a sample in
/// [min, max]' is preserved. gs does not draw these precisions — the reference of a broken key is
/// the native path of the same bit depth. `None` — the key is cancelled; the length, the sign and
/// NaN are checked by [`ColorKey::new`] (the numbers as is). A plan that [`Plan::loses_codes`] has a
/// coded key instead.
pub(crate) fn key_numbers(numbers: &[f64], plan: &Plan) -> Option<Vec<f64>> {
    if numbers.len() != 2 * plan.precisions.len() || numbers.iter().any(|v| v.is_nan() || *v < 0.0)
    {
        return Some(numbers.to_vec());
    }
    let mut out = Vec::with_capacity(numbers.len());
    for (c, (pair, &p)) in numbers.chunks(2).zip(&plan.precisions).enumerate() {
        let identity = plan.raw_palette || plan.bits != 16 || p == 16;
        let (Some(&lo), Some(&hi)) = (pair.first(), pair.get(1)) else {
            return Some(numbers.to_vec());
        };
        let (lo, hi) = crate::key::pair_of(lo, hi, p.min(16), plan.raw_palette)?;
        for v in [lo, hi] {
            out.push(if identity {
                v as f64
            } else {
                f64::from(plan.code(c, v as u32, p))
            });
        }
    }
    Some(out)
}

/// The components after `cdef` in OpenJPEG 2.5.4's output order (`opj_jp2_apply_cdef`,
/// `vendor/openjpeg-2.5.4/src/lib/openjp2/jp2.c`:1329–1385): rows in order; a colour channel (type
/// 0) with an association other than 0 and 65 535 swaps places with the channel 'association − 1'
/// (the numbers of the following rows follow). The second list is the channels that `cdef` names
/// opacity (types 1, 2), by number, with their places in the output: by the standard (ISO 32000-1
/// §7.4.9, an opacity channel is not colour; decision 2026-11-29 'the standard beats gs'), not by
/// OpenJPEG's flags — with a `cdef` with alpha first OpenJPEG's flag erases it, and gs sees an extra
/// component ('Ignoring extra components', measurement of step 7, M4).
fn after_cdef(mut comps: Vec<Comp>, cdef: &[ifpdf_jpx::ChannelDef]) -> (Vec<Comp>, Vec<Channel>) {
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
    let mut alpha: Vec<Channel> = origin
        .iter()
        .enumerate()
        .filter_map(|(place, &number)| {
            let row = (cdef.iter())
                .find(|d| usize::from(d.index) == number && (d.kind == 1 || d.kind == 2))?;
            Some(Channel {
                place,
                number,
                premultiplied: row.kind == 2,
                assoc: row.assoc,
            })
        })
        .collect();
    alpha.sort_by_key(|channel| channel.number);
    (comps, alpha)
}

/// An opacity channel by `cdef` (T.800, I.5.3.6).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Channel {
    /// Its place in OpenJPEG's output.
    place: usize,
    /// Its channel number in `cdef` and `cmap`.
    number: usize,
    /// Type 2, premultiplied.
    premultiplied: bool,
    /// Association: 0 the whole image, 65 535 nothing, else the number of a colour.
    assoc: u16,
}

/// An OpenJPEG output component: precision, sign, dx, dy.
type Comp = (u8, bool, u32, u32);

/// OpenJPEG's output: its components, and the opacity channels among them ([`after_cdef`]).
fn output(header: &Header) -> (Vec<Comp>, Vec<Channel>) {
    let own = |c: &ifpdf_jpx::Component| (c.precision, c.signed, c.dx, c.dy);
    let comps: Vec<Comp> = match &header.boxes.pclr {
        Some(palette) if !palette.cmap.is_empty() => palette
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
                    base.map_or((0, false, dx, dy), own)
                }
            })
            .collect(),
        _ => header.components.iter().map(own).collect(),
    };
    after_cdef(comps, &header.boxes.cdef)
}

/// The codestream component that channel `number` is as it stands: itself without a `cmap`; `None`
/// for a palette column.
fn direct(header: &Header, number: usize) -> Option<usize> {
    match &header.boxes.pclr {
        Some(palette) if !palette.cmap.is_empty() => match palette.cmap.get(number)? {
            (component, 0, _) => Some(usize::from(*component)),
            _ => None,
        },
        _ => Some(number),
    }
}

/// The output without `pclr`, `cmap`, `cdef` (Indexed in the dictionary): the components as they
/// stand, and the places of those that are opacity and nothing else.
fn raw_output(header: &Header, channels: usize, alpha: &[Channel]) -> (Vec<Comp>, Vec<usize>) {
    let source = |number: usize| match &header.boxes.pclr {
        Some(palette) if !palette.cmap.is_empty() => {
            (palette.cmap.get(number)).map(|row| usize::from(row.0))
        }
        _ => Some(number),
    };
    let colour: Vec<usize> = (0..channels)
        .filter(|number| alpha.iter().all(|channel| channel.number != *number))
        .filter_map(source)
        .collect();
    let comps = header.components.iter();
    (
        comps.map(|c| (c.precision, c.signed, c.dx, c.dy)).collect(),
        alpha
            .iter()
            .filter_map(|channel| direct(header, channel.number))
            .filter(|component| !colour.contains(component))
            .collect(),
    )
}

/// The note of an image whose non-zero `/SMaskInData` finds no opacity channel: opaque, as gs draws
/// it.
pub(crate) const NO_OPACITY: &str = "JPX: /SMaskInData without an opacity channel in the JPEG 2000 data (ISO 32000-2 7.4.9): drawn opaque";

/// The opacity channel of the image: `None` without one. ISO 32000-2 7.4.9 allows one, of the whole
/// image. gs takes the last of two such, and the one of a single colour as the image's; any other
/// arrangement is not measured.
fn opacity_channel(alpha: &[Channel]) -> Result<Option<Channel>, Error> {
    match alpha {
        [] => Ok(None),
        [one] if one.assoc != u16::MAX => Ok(Some(*one)),
        [Channel { assoc: 0, .. }, last @ Channel { assoc: 0, .. }] => Ok(Some(*last)),
        _ => Err(not_ready(
            "SMaskInData of JPX: this arrangement of opacity channels in cdef",
        )),
    }
}

/// The plan of the opacity channel as a gray image, `/SMaskInData` being `value`, not 0.
/// [`NO_OPACITY`] as [`Error::Drawn`] without a channel.
pub(crate) fn opacity(header: &Header, value: i64) -> Result<Plan, Error> {
    same_size(header)?;
    let (comps, alpha) = output(header);
    let Some(channel) = opacity_channel(&alpha)? else {
        return Err(crate::drawn(NO_OPACITY, repair(NO_OPACITY), true));
    };
    let mut notes = Notes::default();
    if !matches!(value, 1 | 2) {
        notes.drawn(format!(
            "JPX: /SMaskInData {value} (ISO 32000-2 Table 87: 0, 1 or 2): read as 1"
        ));
    } else if channel.premultiplied != (value == 2) {
        notes.drawn(format!(
            "JPX: /SMaskInData {value} against the opacity type of cdef (ISO 32000-2 Table 87): by /SMaskInData"
        ));
    }
    if alpha.len() > 1 {
        notes.drawn(
            "JPX: two opacity channels (ISO 32000-2 7.4.9: one): the last one is the opacity",
        );
    }
    if channel.assoc != 0 {
        notes.drawn(
            "JPX: the opacity channel of one colour only (ISO 32000-2 7.4.9: of all colours): the opacity of the image",
        );
    }
    let colour = |number: usize| alpha.iter().all(|channel| channel.number != number);
    if (channel.number + 1..comps.len()).any(colour) {
        notes.by_standard(
            "JPX: an opacity channel before the colour channels, read by cdef (ISO 32000-2 7.4.9)",
        );
    }
    let alone = direct(header, channel.number).filter(|&c| ifpdf_jpx::stands_alone(header, c));
    let mut plan = Plan {
        color: Some(JpxColor::Gray),
        keep: vec![channel.place],
        alone,
        notes,
        ..Plan::default()
    };
    plan.samples(header, &comps)?;
    if alone.is_some() {
        plan.keep = vec![0];
    }
    Ok(plan)
}

/// `ihdr` (I.5.3.1) agrees with the codestream.
fn same_size(header: &Header) -> Result<(), Error> {
    match &header.boxes.ihdr {
        Some(ihdr) if (ihdr.width, ihdr.height) != (header.width, header.height) => {
            Err(repair("JPX: ihdr size is not equal to the codestream"))
        }
        _ => Ok(()),
    }
}

/// The plan by the header. `space` — the component count of the dictionary's `/ColorSpace`, if
/// there is one; `masked` — its `/SMaskInData` is not 0.
pub(crate) fn plan(
    header: &Header,
    space: Option<usize>,
    indexed: bool,
    masked: bool,
) -> Result<Plan, Error> {
    let mut notes = Notes::default();
    if header.codestream_only && space.is_some() {
        // gs draws what it draws of the same codestream in a JP2.
        notes.drawn("JPX: raw J2K codestream without the JP2 boxes, read by /ColorSpace");
    }
    same_size(header)?;
    let raw_palette = indexed && space.is_some();
    let (comps, alpha) = output(header);
    let opacity = opacity_channel(&alpha).ok().flatten().and_then(|channel| {
        let &(p, signed, dx, dy) = comps.get(channel.place)?;
        (!signed && (1..=31).contains(&p)).then_some((channel.place, p, (dx, dy) != (1, 1)))
    });
    let (comps, alpha) = if raw_palette {
        raw_output(header, comps.len(), &alpha)
    } else {
        (comps, alpha.iter().map(|channel| channel.place).collect())
    };
    // An opacity channel is not colour, with `/ColorSpace` or not (ISO 32000-1 §7.4.9; for 4
    // components with `colr` 16 and DeviceCMYK gs gives garbage and a 'recoverable image error', M4:
    // a known divergence).
    let mut keep: Vec<usize> = (0..comps.len()).filter(|i| !alpha.contains(i)).collect();
    let mut chosen = Chosen::default();
    let need = match space {
        // The file's `colr` has no effect.
        Some(n) => n,
        None => {
            let precisions: Vec<u8> = (keep.iter().filter_map(|&i| comps.get(i)))
                .map(|c| c.0)
                .collect();
            chosen = choose(header, &precisions, &mut notes)?;
            if keep.len() < chosen.need {
                return Err(repair(
                    "JPX: fewer components than the colr space, not drawn",
                ));
            }
            chosen.need
        }
    };
    if keep.len() > need {
        // With `/SMaskInData` gs draws the image.
        if masked {
            notes.drawn("JPX: extra components without cdef: the first ones are taken");
        } else if space.is_none() {
            notes.repair("JPX: extra components without cdef: the first ones are taken");
        }
        if masked || space.is_none() {
            keep.truncate(need);
        }
    }
    // Whatever `/SMaskInData` says: gs draws Y, Cb and Cr as R, G and B without the key and with 1 and
    // 2.
    if chosen.sycc && !alpha.is_empty() {
        notes.by_standard(
            "JPX colr 18 (sYCC) beside an opacity channel: converted into sRGB (ISO 32000-2 7.4.9)",
        );
    }
    let mut plan = Plan {
        color: chosen.color,
        keep,
        raw_palette,
        sycc: chosen.sycc,
        opacity,
        notes,
        ..Plan::default()
    };
    if let Some([l, a, b]) = chosen.lab {
        plan.lightness = (l != (0.0, 100.0)).then_some(l);
        let range = [a.0, a.1, b.0, b.1].map(|v| v as f32);
        plan.color = Some(JpxColor::Lab(LabRange::new(range)));
        if plan.lightness.is_some() || range != [-128.0, 127.0, -128.0, 127.0] {
            plan.notes.by_standard(LAB_BY_BOX);
        }
    }
    plan.samples(header, &comps)?;
    // A precision that gs does not draw — by the standard (ISO 32000-1 §7.4.9: 1…38, different per
    // component), a known divergence (decision 2026-11-29): 12 bits with `/ColorSpace` (K11), one
    // other than 1, 2, 4, 8, 12, 16, and a differing one — 'recoverable image error' (p = 3, 5 and
    // (1, 8, 8, 8)).
    let precisions = &plan.precisions;
    let gs_draws = match precisions.first() {
        Some(p) if precisions.iter().any(|q| q != p) => false,
        Some(1 | 2 | 4 | 8 | 16) => true,
        Some(12) => space.is_none(),
        _ => false,
    };
    if !gs_draws {
        let note = format!("JPX: precision {precisions:?} is by the standard (ISO 32000-1 §7.4.9)");
        plan.notes.by_standard(note);
    }
    Ok(plan)
}

/// The space of an image without `/ColorSpace` ([`choose`]).
#[derive(Default)]
struct Chosen {
    color: Option<JpxColor>,
    /// Its component count.
    need: usize,
    sycc: bool,
    /// The ranges of a `colr` 14 box ([`lab_ranges`]).
    lab: Option<[(f64, f64); 3]>,
}

/// The first `colr` box, in the order of 7.4.9 ([`ifpdf_jpx::Boxes::colr`]), that names a space
/// drawn here. Every other one gives way to the next, with a `pdf.by_standard` note: gs draws
/// nothing then. Without any the device space of the count of colour channels, whose `precisions`
/// these are ([`fallback`]). But an EnumCS 20 or 24 box, which 7.4.9 has a reader support, and a
/// CIELab box not drawn here refuse the image by name when no other box is supported: the file says
/// what the colour is, the count would guess.
fn choose(header: &Header, precisions: &[u8], notes: &mut Notes) -> Result<Chosen, Error> {
    let boxes = &header.boxes;
    let mut passed: Vec<String> = Vec::new();
    let mut named = None;
    for (at, colr) in boxes.colr.iter().enumerate() {
        let drawn = |color, need| {
            Ok(Chosen {
                color: Some(color),
                need,
                ..Chosen::default()
            })
        };
        let found: Result<Chosen, (String, Option<Error>)> = match colr {
            Colr::Enumerated(12) => drawn(JpxColor::Cmyk, 4),
            Colr::Enumerated(16) => drawn(JpxColor::SRgb, 3),
            Colr::Enumerated(17) => drawn(JpxColor::SGray, 1),
            // sYCC (ISO 32000-2 §7.4.9 allows it; IEC 61966-2-1/Amd 1:2003, Annex F (normative)):
            // Y, Cb, Cr into sR′G′B′ in the decoder, then the `colr` 16 path.
            //
            Colr::Enumerated(18) => drawn(JpxColor::SYcc, 3).map(|chosen| Chosen {
                sycc: true,
                ..chosen
            }),
            Colr::Enumerated(21) => drawn(JpxColor::RommRgb, 3),
            Colr::Enumerated(19) => Err(("colr 19 CIEJab".into(), None)),
            Colr::Enumerated(e @ (20 | 24)) => {
                let text = format!("JPX colr {e}");
                Err((format!("colr {e}"), Some(not_ready(text))))
            }
            Colr::Enumerated(e) => Err((format!("colr {e}"), None)),
            // Too few channels are refused by the count.
            Colr::CieLab(parameters) => {
                match precisions.get(..3).map(|p| lab_ranges(parameters, p)) {
                    Some(Err(error)) => Err(("colr 14 CIELab, not drawn".into(), Some(error))),
                    lab => drawn(JpxColor::Lab(LabRange::new([0.0; 4])), 3).map(|chosen| Chosen {
                        lab: lab.and_then(Result::ok),
                        ..chosen
                    }),
                }
            }
            Colr::Icc(profile) if !is_icc(profile) => Err(("bytes of no ICC profile".into(), None)),
            Colr::Icc(profile) => match icc_components(profile) {
                Some(n) => drawn(JpxColor::Icc(profile.clone()), n),
                None => Err(("ICC profile of a space not for ICCBased".into(), None)),
            },
            Colr::Other { method } => Err((format!("colr method {method}"), None)),
        };
        match found {
            Ok(chosen) => {
                if !passed.is_empty() {
                    notes.by_standard(format!(
                        "JPX colour space ({}) is not one PDF supports: the next colr box is read (ISO 32000-2 7.4.9)",
                        passed.join(", ")
                    ));
                }
                if at < boxes.colr_first {
                    notes.by_standard(
                        "JPX: the colr box of the highest precedence is read, not the first one (ISO 32000-2 7.4.9)",
                    );
                }
                return Ok(chosen);
            }
            Err((kind, refusal)) => {
                if !passed.contains(&kind) {
                    passed.push(kind);
                }
                named = named.or(refusal);
            }
        }
    }
    if let Some(error) = named {
        return Err(error);
    }
    let (color, need) = fallback(notes, &passed, precisions.len())?;
    Ok(Chosen {
        color: Some(color),
        need,
        ..Chosen::default()
    })
}

impl Plan {
    /// The precisions, bits and sizes of the kept ones of `comps`, OpenJPEG's output.
    fn samples(&mut self, header: &Header, comps: &[Comp]) -> Result<(), Error> {
        if self.keep.is_empty() {
            return Err(repair("JPX: every channel is opacity by cdef, not drawn"));
        }
        let mut precisions = Vec::with_capacity(self.keep.len());
        let mut steps = Vec::with_capacity(self.keep.len());
        for &i in &self.keep {
            let Some(&(p, signed, dx, dy)) = comps.get(i) else {
                return Err(repair("JPX: component outside the header, not drawn"));
            };
            steps.push((dx, dy));
            if signed {
                return Err(repair("JPX: signed components, not drawn"));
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
        self.bits = match uniform {
            // A recoded L* needs the finer steps.
            _ if self.lightness.is_some() => 16,
            Some(p @ (1 | 2 | 4 | 8 | 16)) => p,
            Some(p) if self.raw_palette && p < 8 => 8,
            _ => 16,
        };
        self.size = Size::of((header.width, header.height), &steps, self.bits);
        self.precisions = precisions;
        // OpenJPEG's working memory W: held with the output.
        let options = self.options();
        (self.planes, self.working) = match self.alone {
            Some(component) => (
                ifpdf_jpx::component_planes(header, component),
                ifpdf_jpx::component_memory(header, component),
            ),
            None => (
                ifpdf_jpx::planes_memory(header, &options),
                ifpdf_jpx::working_memory(header, &options),
            ),
        };
        Ok(())
    }

    fn options(&self) -> ifpdf_jpx::Options {
        ifpdf_jpx::Options {
            raw_palette: self.raw_palette,
            strict: true,
        }
    }
}

/// `pdf.by_standard` of a `colr` 14 image that gs reads in another range (L* 0…100, a*, b*
/// −128…127, whatever the box says).
const LAB_BY_BOX: &str =
    "JPX colr 14 (CIELab): L*, a*, b* in the range of the colr box (ISO 32000-2 §7.4.9)";

/// The lowest and the highest L*, a*, b* of a `colr` 14 image by the `parameters` of its box, seven
/// numbers (RL, OL, RA, OA, RB, OB, IL) or none, and the precisions: the value v of precision n is
/// R·(v − O)/(2^n − 1) (ITU-T T.801, Annex M). An illuminant IL other than D50 is not drawn.
fn lab_ranges(parameters: &[u8], precisions: &[u8]) -> Result<[(f64, f64); 3], Error> {
    let &[nl, na, nb] = precisions else {
        return Err(repair("JPX: colr 14 without three components, not drawn"));
    };
    let numbers: Vec<u32> = parameters
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| u32::from_be_bytes(*b))
        .collect();
    let pairs = match (parameters.len(), numbers.as_slice()) {
        // The offsets by default: 0, half the scale, three eighths of it (of one bit none).
        (0, _) => {
            let half = |n: u8| (1u64 << n.saturating_sub(1).min(38)) as f64;
            let b = if nb < 2 { 0.0 } else { 0.75 * half(nb) };
            [(100.0, 0.0), (170.0, half(na)), (200.0, b)]
        }
        (28, &[rl, ol, ra, oa, rb, ob, il]) => {
            if il.to_be_bytes() != *b"\0D50" {
                return Err(not_ready("JPX colr 14 with an illuminant other than D50"));
            }
            [(rl, ol), (ra, oa), (rb, ob)].map(|(r, o)| (f64::from(r), f64::from(o)))
        }
        _ => {
            return Err(repair(
                "JPX: colr 14 parameters are not seven numbers, not drawn",
            ));
        }
    };
    if pairs.iter().any(|(range, _)| *range == 0.0) {
        return Err(repair("JPX: colr 14 with a range of 0, not drawn"));
    }
    let [l, a, b] = pairs;
    Ok([(l, nl), (a, na), (b, nb)].map(|((range, offset), n)| {
        let low = -range * offset / full(n);
        (low, low + range)
    }))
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

/// No supported `colr` box, `passed` naming those that are there: DeviceGray, DeviceRGB or
/// DeviceCMYK by the count of colour `channels`, 1, 3 or 4 (ISO 32000-2 §7.4.9), with the
/// `pdf.by_standard` note: gs draws nothing (measurements `s1172_main`, `jpx_*`), but for a profile
/// whose colour space an ICCBased space does not allow (ISO 32000-2 §8.6.5.5, Table 65), which it
/// applies. The standard has no space for another count.
///
fn fallback(
    notes: &mut Notes,
    passed: &[String],
    channels: usize,
) -> Result<(JpxColor, usize), Error> {
    let (color, device) = match channels {
        1 => (JpxColor::Gray, "/DeviceGray"),
        3 => (JpxColor::Rgb, "/DeviceRGB"),
        4 => (JpxColor::Cmyk, "/DeviceCMYK"),
        n => {
            return Err(repair(format!(
                "JPX: no supported colr box and {n} colour channels, not drawn"
            )));
        }
    };
    let what = match passed {
        [] => "JPX without a colr box".to_string(),
        passed => format!(
            "JPX colour space ({}) is not one PDF supports",
            passed.join(", ")
        ),
    };
    notes.by_standard(format!(
        "{what}: read as {device} by its channel count (ISO 32000-2 7.4.9)"
    ));
    Ok((color, channels))
}

/// A decoded component seen on the image grid. A subsampled one repeats each sample over its
/// `dx × dy` cell (T.800, B.2), one row at a time.
struct Plane<'a> {
    samples: &'a [i32],
    /// Columns and rows of the component.
    size: (usize, usize),
    /// Width of the image.
    width: usize,
    step: (usize, usize),
    /// The start of the image area on the reference grid, and of the component on its own.
    area: (usize, usize),
    first: (usize, usize),
    /// The current image row of a subsampled component; empty for a full one.
    row: Vec<i32>,
}

impl<'a> Plane<'a> {
    fn new(samples: &'a [i32], header: &Header, index: usize) -> Result<Self, Error> {
        let broken = || repair("JPX: a component does not match its size in the header, not drawn");
        let c = header.components.get(index).ok_or_else(broken)?;
        let size = (c.width as usize, c.height as usize);
        let (width, height) = (header.width as usize, header.height as usize);
        let full = (c.dx, c.dy) == (1, 1);
        if samples.is_empty()
            || size.0.checked_mul(size.1) != Some(samples.len())
            || c.dx == 0
            || c.dy == 0
            || (full && size != (width, height))
        {
            return Err(broken());
        }
        Ok(Plane {
            samples,
            size,
            width,
            step: (c.dx as usize, c.dy as usize),
            area: (header.x0 as usize, header.y0 as usize),
            first: (c.x0 as usize, c.y0 as usize),
            row: if full { Vec::new() } else { vec![0; width] },
        })
    }

    /// Fills [`Plane::row`] with image row `y`.
    fn start_row(&mut self, y: usize) {
        if self.row.is_empty() {
            return;
        }
        // The cell a position of the reference grid falls into; the first cell can start outside
        // the image area, without a sample of its own.
        let cell = |at: usize, step: usize, first: usize, count: usize| {
            (at / step).saturating_sub(first).min(count - 1)
        };
        let line = cell(self.area.1 + y, self.step.1, self.first.1, self.size.1) * self.size.0;
        for (x, v) in self.row.iter_mut().enumerate() {
            let column = cell(self.area.0 + x, self.step.0, self.first.0, self.size.0);
            *v = self.samples.get(line + column).copied().unwrap_or(0);
        }
    }

    /// The sample of the image pixel (`x`, `y`); `y` is the row of the last [`Plane::start_row`].
    fn at(&self, x: usize, y: usize) -> i32 {
        let v = if self.row.is_empty() {
            self.samples.get(y * self.width + x)
        } else {
            self.row.get(x)
        };
        v.copied().unwrap_or(0)
    }
}

/// The colour sample `v` of precision `p`, stored multiplied by the opacity `alpha` of `full`
/// (T.800, Table I.16, (I-5): v = S · α / αmax), as it was before: 0 where the opacity is 0.
fn undo(v: u32, p: u8, alpha: u32, full: u32) -> u32 {
    let (v, alpha) = (u64::from(v), u64::from(alpha));
    let Some(c) = (v * u64::from(full) + alpha / 2).checked_div(alpha) else {
        return 0;
    };
    c.min((1u64 << p.min(32)) - 1) as u32
}

/// Decompression by the plan: codestream rows of ⌈W·n·bits/8⌉ bytes as one stream.
///
/// `room`: the room of the decode; OpenJPEG's budget is then at most W, its working memory held with
/// the output ([`ifpdf_jpx::working_memory`]), and the room left, a stop by the room `memory`.
///
pub(crate) fn decode(
    data: &[u8],
    plan: &Plan,
    limits: &Limits,
    room: Option<crate::data::Room>,
    notes: &mut Notes,
) -> Result<Vec<u8>, Error> {
    let own = plan.size.budget(plan.working, limits);
    let by_room = room.and_then(|room| plan.bound_by(room, limits));
    let jpx_limits = ifpdf_jpx::Limits {
        max_output_bytes: limits.codec_memory.saturating_add(limits.image_bytes),
        max_memory: by_room.unwrap_or(own).max(1),
        max_components: 32,
    };
    let given = |view: View<'_>| pixels(&view, plan, limits, notes);
    let decoded = match plan.alone {
        Some(component) => ifpdf_jpx::decode_component(data, &jpx_limits, component, given),
        None => ifpdf_jpx::decode_view(data, &jpx_limits, &plan.options(), given),
    };
    decoded.map_err(|error| match error.kind {
        ifpdf_jpx::ErrorKind::Limit
            if by_room.is_some() && error.message.contains("codec_memory") =>
        {
            let limit = room.map_or(u64::MAX, |room| room.limit);
            crate::limit("memory", limit.saturating_add(1), limit)
        }
        ifpdf_jpx::ErrorKind::Limit => {
            let (what, limit) = if error.message.contains("codec_memory") {
                ("codec_memory", limits.codec_memory)
            } else {
                ("image_bytes", limits.image_bytes)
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
    })?
}

/// A value larger than the component's precision (a `pclr` entry, T.800 I.5.3.4) — a broken input; gs
/// complains about such a file: G.
fn fits(v: u32, p: u8) -> Result<(), Error> {
    if p < 32 && v >> p != 0 {
        return Err(repair(format!(
            "JPX: value {v} is greater than the precision of {p} bits, not drawn"
        )));
    }
    Ok(())
}

/// The rows of [`decode`] from OpenJPEG's planes.
fn pixels(
    decoded: &View<'_>,
    plan: &Plan,
    limits: &Limits,
    notes: &mut Notes,
) -> Result<Vec<u8>, Error> {
    // OpenJPEG warnings are class 2: gs is silent about them (TPsot==TNsot, 'misplaced 'cmap'
    // box'). G for JPX — only the M4 kinds from `plan`.
    for text in &decoded.warnings {
        notes.warn(format!("JPX: JPEG 2000 decoder warning: {text}"));
    }
    let more = (decoded.warning_count).saturating_sub(decoded.warnings.len() as u64);
    if more > 0 {
        notes.warn(format!("JPX: JPEG 2000 decoder warning: {more} more"));
    }
    // The decoder's header, not the one of the opening: checked again before the allocations.
    // Its components are the planes, after `pclr` and `cdef`, as `keep` counts them.
    let mismatch = || repair("JPX: output does not match the header, not drawn");
    let steps = plan
        .keep
        .iter()
        .map(|&i| decoded.header.components.get(i).map(|c| (c.dx, c.dy)))
        .collect::<Option<Vec<_>>>()
        .ok_or_else(mismatch)?;
    let area = (decoded.header.width, decoded.header.height);
    let mut size = Size::of(area, &steps, plan.bits);
    if plan.key.is_some() {
        size = size.keyed();
    }
    let opacity = plan.opacity.filter(|_| plan.divided);
    if opacity.is_some_and(|(_, _, coarse)| coarse) {
        size = size.with_row();
    }
    let samples: u64 = decoded.planes.iter().map(|plane| plane.len() as u64).sum();
    let samples = samples.saturating_mul(size_of::<i32>() as u64);
    // W counts the planes of the header, a palette's own component among them.
    size.check(samples.max(plan.planes), plan.working, limits)?;
    let output = usize::try_from(size.output)
        .map_err(|_| crate::limit("image_bytes", size.output, limits.image_bytes))?;
    let (w, h) = (
        decoded.header.width as usize,
        decoded.header.height as usize,
    );
    let plane = |i: usize| {
        let samples = decoded.planes.get(i).ok_or_else(mismatch)?;
        Plane::new(samples, &decoded.header, i)
    };
    let mut planes = (plan.keep.iter())
        .map(|&i| plane(i))
        .collect::<Result<Vec<Plane>, Error>>()?;
    let mut opacity = opacity
        .map(|(i, p, _)| Ok::<_, Error>((plane(i)?, p)))
        .transpose()?;
    let n = planes.len();
    // sYCC is converted per pixel before the samples are coded (`Plan::sycc`).
    let sycc = plan.sycc && n == 3;
    let mut pixel = [0u32; 3];
    let bits = usize::from(plan.bits);
    // `n` is the length of `keep`: `h` rows of `row_bytes` are the output checked above.
    let row_bytes = output.checked_div(h).unwrap_or(0);
    let mut out = vec![0u8; output];
    let mut keyed = plan.key.as_ref().map(|key| {
        let hidden = Hidden::new(w, h, row_bytes as u64 * 8, (n * bits) as u64);
        (key, hidden)
    });
    for y in 0..h {
        let row = out
            .get_mut(y * row_bytes..(y + 1) * row_bytes)
            .unwrap_or_default();
        for plane in &mut planes {
            plane.start_row(y);
        }
        if let Some((plane, _)) = &mut opacity {
            plane.start_row(y);
        }
        for x in 0..w {
            let alpha = match &opacity {
                Some((plane, p)) => {
                    let v = plane.at(x, y).max(0) as u32;
                    fits(v, *p)?;
                    Some((v, (1u32 << p.min(&31)) - 1))
                }
                None => None,
            };
            // Before any conversion: T.800 multiplies the stored samples.
            let stored = |v: u32, p: u8| match alpha {
                Some((alpha, full)) => undo(v, p, alpha, full),
                None => v,
            };
            if let Some((key, hidden)) = &mut keyed
                && key.covers(planes.iter().map(|plane| plane.at(x, y).max(0) as u32))
            {
                hidden.hide(x, y);
            }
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
                    *p = plan.precisions.get(c).copied().unwrap_or(plan.bits);
                    *v = stored(plane.at(x, y).max(0) as u32, *p);
                }
                pixel = sycc_to_srgb(coded, precision);
            }
            for (c, plane) in planes.iter().enumerate() {
                let v = plane.at(x, y).max(0) as u32;
                let p = plan.precisions.get(c).copied().unwrap_or(plan.bits);
                fits(v, p)?;
                let v = match (sycc, pixel.get(c)) {
                    (true, Some(&converted)) => converted,
                    _ => stored(v, p),
                };
                let v = plan.code(c, v, p);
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
    if let Some((key, hidden)) = keyed {
        key.set_hidden(hidden);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::{ColorKey, Error, Limits, Notes, Plan, after_cdef, key_numbers, sample};
    use ifpdf_jpx::ChannelDef;

    fn plan(precisions: Vec<u8>, bits: u8, raw_palette: bool) -> Plan {
        Plan {
            keep: (0..precisions.len()).collect(),
            bits,
            precisions,
            raw_palette,
            ..Plan::default()
        }
    }

    /// The decode checks the output by the decoder's own header, whatever the plan of the opening
    /// holds (here nothing): `image_bytes` before the output is allocated.
    #[test]
    fn output_is_checked_after_the_decode() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/prec5_cmyk.jp2");
        let jp2 = std::fs::read(path).unwrap();
        // The codestream alone: its SIZ of 8 × 1 samples at `XRsiz` = `YRsiz` = 255 (T.800,
        // A.5.1) has no `ihdr` to agree with.
        let start = jp2.windows(4).position(|w| w == b"\xff\x4f\xff\x51");
        let mut data = jp2[start.unwrap()..].to_vec();
        let siz = 4;
        for at in [4, 20] {
            data[siz + at..siz + at + 4].copy_from_slice(&(8 * 255u32).to_be_bytes());
            data[siz + at + 4..siz + at + 8].copy_from_slice(&255u32.to_be_bytes());
        }
        for c in 0..4 {
            data[siz + 38 + 3 * c + 1..siz + 38 + 3 * c + 3].fill(255);
        }
        let output = 8 * 255 * 255 * 4 * 2;
        let mut plan = plan(vec![5; 4], 16, false);
        // The mask of a coded colour key adds a bit per pixel to the output.
        for (key, need) in [(false, output), (true, output + 255 * 255)] {
            if key {
                plan.key = ColorKey::coded(&[0.0; 8], &plan.precisions, 16).unwrap();
            }
            let decode = |image_bytes| {
                let limits = Limits {
                    image_bytes,
                    ..Limits::default()
                };
                super::decode(&data, &plan, &limits, None, &mut Notes::default())
            };
            assert_eq!(decode(need).unwrap().len() as u64, output);
            match decode(need - 1) {
                Err(Error::Limit {
                    what: "image_bytes",
                    need: refused,
                    ..
                }) => assert_eq!(refused, need),
                other => panic!("{:?}", other.map(|out| out.len())),
            }
        }
    }

    /// A sheet of A3 at 600 ppi, CMYK, whose planes alone pass `codec_memory`, passes the
    /// default limits with an opacity channel and without; a 40,000 × 40,000 one is refused,
    /// the need being what lets it pass beside `image_bytes`.
    #[test]
    fn a_large_sheet_by_the_default_limits() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../ifpdf-jpx/tests/fixtures/cmyk8_97.jp2"
        );
        let data = std::fs::read(path).unwrap();
        let limits = Limits::default();
        let sheet = |width: u32, height: u32, opacity: bool| {
            let mut header = ifpdf_jpx::read_header(&data, &ifpdf_jpx::Limits::default()).unwrap();
            (header.width, header.height) = (width, height);
            header.tile = (width, height);
            header.boxes.ihdr = None;
            if opacity {
                header.components.push(header.components[0]);
                header.boxes.cdef = vec![def(4, 1, 0)];
            }
            for c in &mut header.components {
                (c.width, c.height) = (width, height);
            }
            let plan = super::plan(&header, Some(4), false, opacity).unwrap();
            assert_eq!(plan.keep, [0, 1, 2, 3]);
            assert!(plan.planes > limits.codec_memory);
            (plan.size.check(plan.planes, plan.working, &limits), plan)
        };
        assert_eq!(sheet(7016, 9921, false).0, Ok(()));
        assert_eq!(sheet(7016, 9921, true).0, Ok(()));
        let (refused, plan) = sheet(40_000, 40_000, false);
        let all = plan.working + 40_000 * 40_000 * 4;
        let need = plan.planes.min(all - limits.image_bytes);
        assert!(plan.planes > u64::from(u32::MAX) && need > u64::from(u32::MAX));
        assert_eq!(
            refused,
            Err(crate::limit("codec_memory", need, limits.codec_memory))
        );
    }

    /// The row memory is counted by the channels given out: three palette columns of one
    /// subsampled component are three rows of `i32`.
    #[test]
    fn rows_are_counted_after_the_palette() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/pclr_rgb12v.jp2"
        );
        let data = std::fs::read(path).unwrap();
        let mut header = ifpdf_jpx::read_header(&data, &ifpdf_jpx::Limits::default()).unwrap();
        assert_eq!(header.components.len(), 1);
        let rows = |header: &ifpdf_jpx::Header| {
            super::plan(header, Some(3), false, false)
                .unwrap()
                .size
                .rows
        };
        assert_eq!(rows(&header), 0);
        header.components[0].dx = 2;
        assert_eq!(rows(&header), u64::from(header.width) * 3 * 4);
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
            let key = key_numbers(&[f64::from(a), f64::from(b)], &five).unwrap();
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
        let same = |numbers: &[f64], plan: &Plan| key_numbers(numbers, plan).unwrap();
        assert_eq!(same(&[3.0, 9.0], &plan(vec![5], 8, true)), [3.0, 9.0]);
        assert_eq!(same(&[3.0, 9.0], &plan(vec![8], 8, false)), [3.0, 9.0]);
    }

    /// A broken JPX key — as a native key of the same bit depth p: the JPX key is cancelled ⇔ the
    /// native one is cancelled; otherwise the pairs match (after conversion — for JPX).
    ///
    #[test]
    fn broken_key_as_native_of_same_precision() {
        // A 1-bit component of mixed precision (1, 8): [2 3] and [300 400] are different out of
        // range, the key is cancelled (M19); [3 3] — [1 1] (M20).
        let mixed = plan(vec![1, 8], 16, false);
        for pair in [[2.0, 3.0], [300.0, 400.0], [3.0, 3.0], [0.0, 1.0]] {
            let native = ColorKey::new(&pair, 1, 1, false, false).unwrap();
            let jpx = key_numbers(&[pair[0], pair[1], 0.0, 255.0], &mixed);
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
        let jpx = key_numbers(&[5.0, 200.0], &indexed).unwrap();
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
        let opacity = |comps, cdef: &[ChannelDef]| {
            let (order, alpha) = after_cdef(comps, cdef);
            let places: Vec<usize> = alpha.iter().map(|channel| channel.place).collect();
            (order, places)
        };
        let comps = vec![(8u8, false, 1u32, 1u32), (7, false, 1, 1)];
        let (order, alpha) = opacity(comps.clone(), &[def(0, 0, 1), def(1, 1, 0)]);
        assert_eq!((order, alpha), (comps.clone(), vec![1]));
        // Alpha first: OpenJPEG swaps 0 and 1 — the colour (precision 7) is in place 0.
        let (order, alpha) = opacity(comps.clone(), &[def(0, 1, 0), def(1, 0, 1)]);
        assert_eq!(order, vec![comps[1], comps[0]]);
        assert_eq!(alpha, vec![1]);
        // Opacity 'premultiplied' (type 2) — not colour either.
        let (_, alpha) = opacity(comps.clone(), &[def(0, 0, 1), def(1, 2, 0)]);
        assert_eq!(alpha, vec![1]);
        // Without opacity — empty.
        let (_, alpha) = opacity(comps, &[def(0, 0, 1), def(1, 0, 2)]);
        assert!(alpha.is_empty());
    }
}
