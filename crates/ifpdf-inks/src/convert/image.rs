//! Images and Indexed: Separation X → Indexed over the alternate (`/Decode` folded, data byte for
//! byte); Indexed over X — the table is converted; DeviceN/NChannel — the samples are converted and
//! written anew (8 bit, no filter). Under overprint — the base is a DeviceN of process inks not
//! identically equal to zero (by the converted table or samples). Each function evaluation —
//! `Values::get` (the `function_ops` budget and the edit cache); decompression and new data —
//! within the limits checked before the allocation. DeviceN with DCT is decompressed by
//! `ifpdf-image` on the interpreter's draw event: the output of the DCTDecode filter (with
//! `/ColorTransform`, Table 13), without colour conversion.
//!
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use ifpdf_content::{ColorSpace, LAB_RANGE, Src};
use ifpdf_model::filter::Work;
use ifpdf_model::{Body, Name, ObjId, Object, Value};

use super::{Conv, Converter, Error, Out};
use crate::equivalent;

/// The header of an ICC profile up to its signature `acsp` (ICC.1:2022 7.2, bytes 36 to 39).
const HEADER: usize = 40;

/// The abbreviated keys of an image dictionary the conversion reads and the full names of them (ISO
/// 32000-2, 8.9.7, Table 91): "shall not be used in image XObjects", but the render and gs read
/// them, gs before a full name beside them.
const ABBREVIATED: [(&str, &str); 5] = [
    ("CS", "ColorSpace"),
    ("BPC", "BitsPerComponent"),
    ("W", "Width"),
    ("H", "Height"),
    ("D", "Decode"),
];

/// The budget of a decode for the header of a profile: a filter gives blocks of 8 KiB out, the last
/// only where it fits.
const HEAD: usize = 1 << 14;

/// Output space for a table or samples: the value and the component ranges (§8.6.6.3).
#[derive(Clone, Debug)]
pub(crate) struct Base {
    pub(crate) space: Rc<Object>,
    /// What the bytes 0 and 255 of a component stand for: in a table, and after [`Base::samples`]
    /// in the samples of an image.
    ranges: Vec<(f32, f32)>,
    /// Clamping of values before normalization (Lab — by `/Range` of the source), as the render
    /// clamps a tint ([`clip`]): a pair of the file can be reversed.
    clip: Vec<(f32, f32)>,
    pub(crate) cmyk: bool,
    /// An ICCBased space whose numbers can be read otherwise than as [0 1]
    /// ([`Converter::icc_reading`]): whether the render clamps an image sample by `clip` too
    /// ([`ifpdf_color::IccRanges::sample`]).
    icc: Option<bool>,
    /// `/Decode` of the samples of [`Base::samples`]; `None`: the default pairs are `ranges`.
    decode: Option<Object>,
}

/// The clamp of the render, in its order: under the first number the first, else over the second
/// the second, so with a reversed pair one of the ends (ISO 32000-2 8.6.5.5 gives no order to such
/// a file; `f32::clamp` panics on it). Not a finite number: the first.
pub(super) fn clip(value: f32, (lo, hi): (f32, f32)) -> f32 {
    if !value.is_finite() || value < lo {
        lo
    } else if value > hi {
        hi
    } else {
        value
    }
}

impl Base {
    pub(crate) fn cmyk() -> Base {
        Base {
            space: Rc::new(Object::Name(Name::new("DeviceCMYK"))),
            ranges: vec![(0.0, 1.0); 4],
            clip: vec![(0.0, 1.0); 4],
            cmyk: true,
            icc: None,
            decode: None,
        }
    }

    pub(crate) fn n(&self) -> usize {
        self.ranges.len()
    }

    /// The component ranges of the numbers whose reader clamps them by `clip` again, a function of
    /// a shading or an image sample (for Lab — `/Range` of the source): each pair in ascending
    /// order, so that a value keeps its side of a reversed one. Over a Gray, RGB or CMYK profile
    /// within [0 1], where the reader ends: a wider `/Range`, [0 255], would leave the few numbers
    /// of a sample to the part past it.
    pub(crate) fn clip_ranges(&self) -> Vec<(f32, f32)> {
        self.clip
            .iter()
            .zip(&self.ranges)
            .map(|(&(lo, hi), &range)| {
                let (lo, hi) = (lo.min(hi), hi.max(lo));
                match self.icc.is_some() && range == (0.0, 1.0) {
                    true => (lo.clamp(0.0, 1.0), hi.clamp(0.0, 1.0)),
                    false => (lo, hi),
                }
            })
            .collect()
    }

    /// The base for the samples of an image: over an ICCBased space that is not read as [0 1] for
    /// certain their `/Decode` says the pairs, [0 1] too. Without the key the render reads them by the
    /// Lab range where the header of the profile says Lab, whatever stands in for the profile, and by
    /// the `/Range` over a non-Device `/Alternate`.
    fn samples(self: Rc<Self>) -> Rc<Base> {
        let Some(again) = self.icc else {
            return self;
        };
        let mut new = Base::clone(&self);
        new.ranges = self.clip_ranges();
        if again {
            new.clip = new.ranges.clone();
        }
        let pairs = new.ranges.iter().flat_map(|&(lo, hi)| [lo, hi]);
        new.decode = Some(Object::Array(pairs.map(super::real).collect()));
        Rc::new(new)
    }

    /// Component bytes: clamping, normalization to the range, round(255 · …).
    pub(crate) fn quantize(&self, values: &[f32], out: &mut Vec<u8>) {
        for (k, (lo, hi)) in self.ranges.iter().enumerate() {
            let v = values.get(k).copied().unwrap_or(0.0);
            let v = clip(v, self.clip.get(k).copied().unwrap_or((*lo, *hi)));
            let unit = if hi != lo { (v - lo) / (hi - lo) } else { 0.0 };
            out.push((unit.clamp(0.0, 1.0) * 255.0).round() as u8);
        }
    }
}

/// Conversion of an image before the overprint decision.
pub(crate) struct Translated {
    pub(crate) base: Rc<Base>,
    /// Indexed: `hival`; `None` — `values` — the new samples of the stream.
    pub(crate) hival: Option<i64>,
    /// Table or samples: `base.n()` bytes per element.
    pub(crate) values: Vec<u8>,
    /// The other keys of the dictionary: a value or delete.
    pub(crate) keys: Vec<(Name, Option<Object>)>,
    /// DeviceN with DCT: the samples — after the interpreter run (`Converter::dct`).
    pub(crate) dct: Option<Dct>,
    /// Trace of the conversion of a space (for Indexed — of the bases) by evaluation, if the
    /// document has overprint: under overprint an image paints the whole trace, a zero too.
    ///
    pub(crate) trace: Option<u8>,
    /// Indexed over the DeviceN of the trace (item 7, decision 3): the table is already in the mask
    /// channels.
    pub(crate) process: Option<u8>,
}

/// A DeviceN image with DCT waiting for decompression: the limits are already checked.
pub(crate) struct Dct {
    conv: Rc<Conv>,
    decode: Vec<f32>,
    width: u64,
    height: u64,
}

impl Translated {
    /// Process channels not identically equal to zero (the mask C, M, Y, K — bits 0..3).
    pub(crate) fn nonzero(&self) -> u8 {
        let mut mask = 0u8;
        for chunk in self.values.chunks(4) {
            for (k, v) in chunk.iter().enumerate() {
                if *v != 0 {
                    mask |= 1 << k;
                }
            }
            if mask == 0xF {
                break;
            }
        }
        mask
    }

    /// Mask under overprint: the trace (a value outside the trace — a refusal with the object `at`;
    /// item 7, decision 4) or, without a trace, the non-zero channels.
    pub(crate) fn overprint_mask(&self, at: ObjId) -> Result<u8, Error> {
        let Some(trace) = self.trace else {
            return Ok(self.nonzero());
        };
        if self.nonzero() & !trace != 0 {
            return Err(Error::new(
                "inks.convert_unsupported",
                format!(
                    "image {}: the spot ink conversion gives an ink outside the trace found by probing the tint function",
                    at.num
                ),
            )
            .at(at));
        }
        Ok(trace)
    }

    /// There is an entry (a sample or a table entry) where the mask channel `mask` is zero: under
    /// overprint such a sample erases the channel (over the whole table).
    ///
    pub(crate) fn zero_in(&self, mask: u8) -> bool {
        self.values.chunks(4).any(|chunk| {
            chunk
                .iter()
                .enumerate()
                .any(|(k, v)| mask & (1 << k) != 0 && *v == 0)
        })
    }

    /// Only the mask channels (DeviceN of non-zero process inks).
    pub(crate) fn keep(&mut self, mask: u8) {
        let mut out = Vec::with_capacity(self.values.len());
        for chunk in self.values.chunks(4) {
            for (k, v) in chunk.iter().enumerate() {
                if mask & (1 << k) != 0 {
                    out.push(*v);
                }
            }
        }
        self.values = out;
    }
}

/// A type 4 program: mask components → C, M, Y, K (zeros in the place of the others).
pub(crate) fn process_program(mask: u8) -> Vec<u8> {
    let channels: Vec<usize> = (0..4).filter(|k| mask & (1 << k) != 0).collect();
    let n = channels.len();
    let mut program = String::from("{");
    for k in 0..4 {
        match channels.iter().position(|c| *c == k) {
            Some(j) => program.push_str(&format!(" {} index", n - 1 - j + k)),
            None => program.push_str(" 0"),
        }
    }
    program.push_str(&format!(" {} 4 roll", n + 4));
    for _ in 0..n {
        program.push_str(" pop");
    }
    program.push_str(" }");
    program.into_bytes()
}

/// Names of the process inks of the mask.
pub(crate) fn process_names(mask: u8) -> Vec<Object> {
    (0..4)
        .filter(|k| mask & (1 << k) != 0)
        .filter_map(|k| super::PROCESS.get(k))
        .map(|name| Object::Name(Name::new(*name)))
        .collect()
}

const STREAM_FILTERS: [&[u8]; 5] = [
    b"FlateDecode",
    b"LZWDecode",
    b"ASCIIHexDecode",
    b"ASCII85Decode",
    b"RunLengthDecode",
];

/// How the numbers of an ICCBased space are read ([`Converter::icc_reading`]).
pub(super) enum IccReading {
    /// The colour conversion of the render answers.
    Ask,
    /// Clamped to this `/Range`; the entries of a table are on [0 1], samples are not clamped.
    Known(Vec<(f32, f32)>),
    /// As [0 1].
    Unit,
}

impl Converter<'_> {
    /// [`Self::base`] of the conversion `conv` of a Separation or DeviceN, one for all that use it.
    pub(super) fn base_of(&mut self, conv: &Conv) -> Result<Rc<Base>, Error> {
        if let Some(known) = self.bases.get(&conv.key()) {
            return Ok(Rc::clone(known));
        }
        let out = self.out_of(conv);
        let base = Rc::new(self.base(&out)?);
        // The array of a Lab base is a copy of the alternate, kept to the end of the conversion:
        // charged here, once. A base with the space of `out` shares it by the `Rc`, no copy, and
        // costs nothing. What the callers charge is another copy, the one inside their new space.
        if !Rc::ptr_eq(&base.space, &out.space) {
            self.copies.charge(conv.key(), true, &base.space)?;
        }
        self.bases.insert(conv.key(), Rc::clone(&base));
        Ok(base)
    }

    /// The base of a table or samples by the alternate (R13): Device* and ICCBased — the alternate
    /// itself, Lab — a new Lab array with `/Range [-128 127 -128 127]`.
    pub(super) fn base(&mut self, out: &Out) -> Result<Base, Error> {
        let unit = |n: usize, space: Rc<Object>| Base {
            space,
            ranges: vec![(0.0, 1.0); n],
            clip: vec![(0.0, 1.0); n],
            cmyk: false,
            icc: None,
            decode: None,
        };
        let resolved = self.deref(&out.space)?;
        match &*resolved {
            Object::Name(name) => match name.as_bytes() {
                b"DeviceCMYK" => Ok(Base::cmyk()),
                b"DeviceRGB" => Ok(unit(3, out.space.clone())),
                b"DeviceGray" => Ok(unit(1, out.space.clone())),
                _ => Err(unsupported("alternate colour space")),
            },
            Object::Array(items) => {
                let family = items.first().and_then(Object::as_name).unwrap_or_default();
                match family {
                    b"Lab" => {
                        let dict = items.get(1).map(|o| self.deref(o)).transpose()?;
                        let dict = dict.as_deref().and_then(Object::as_dict);
                        let range = dict.and_then(|dict| dict.get(b"Range"));
                        let range = range.map(|o| self.deref(o)).transpose()?;
                        let range = self.numbers(range.as_deref());
                        let [a0, a1, b0, b1] = match range.as_deref() {
                            Some(&[a0, a1, b0, b1]) => [a0, a1, b0, b1],
                            _ => [-100.0, 100.0, -100.0, 100.0],
                        };
                        let mut new = dict.cloned().unwrap_or_default();
                        new.insert(
                            Name::new("Range"),
                            Object::Array(
                                [-128, 127, -128, 127]
                                    .into_iter()
                                    .map(Object::Int)
                                    .collect(),
                            ),
                        );
                        Ok(Base {
                            space: Rc::new(Object::Array(vec![
                                Object::Name(Name::new("Lab")),
                                Object::Dict(new),
                            ])),
                            ranges: vec![(0.0, 100.0), (-128.0, 127.0), (-128.0, 127.0)],
                            clip: vec![(0.0, 100.0), (a0, a1), (b0, b1)],
                            cmyk: false,
                            icc: None,
                            decode: None,
                        })
                    }
                    b"CalRGB" => Ok(unit(3, out.space.clone())),
                    b"CalGray" => Ok(unit(1, out.space.clone())),
                    b"ICCBased" => {
                        let id = match items.get(1) {
                            Some(Object::Ref(id)) => *id,
                            _ => return Err(unsupported("ICCBased without /N")),
                        };
                        let n = match self.profile_n(id)? {
                            Some(n) if (1..=4).contains(&n) => n as usize,
                            _ => return Err(unsupported("ICCBased without /N")),
                        };
                        let Some(read) = self.icc_ranges(id, n) else {
                            return Ok(unit(n, out.space.clone()));
                        };
                        Ok(Base {
                            space: out.space.clone(),
                            ranges: read.entry,
                            clip: read.clamp,
                            cmyk: false,
                            icc: Some(read.sample),
                            decode: None,
                        })
                    }
                    _ => Err(unsupported("alternate colour space")),
                }
            }
            _ => Err(unsupported("alternate colour space")),
        }
    }

    /// The numbers of the array `object`, with the references of its elements resolved; `None` — not
    /// an array, or an element that is not a number.
    fn numbers(&self, object: Option<&Object>) -> Option<Vec<f32>> {
        let Some(Object::Array(items)) = object else {
            return None;
        };
        let number = |item| match &*self.deref(item).ok()? {
            item @ (Object::Int(_) | Object::Real(_)) => Some(super::number(item)),
            _ => None,
        };
        items.iter().map(number).collect()
    }

    /// How the numbers of the ICCBased space of `n` components with the profile stream `id` are
    /// read, once per profile. The render's own colour conversion answers, which decodes the profile
    /// and builds its link, so it is asked only where [`Converter::icc_reading`] cannot tell, within
    /// a budget of its own: the reading takes nothing from the document's, and refuses nothing.
    /// Without an answer the profile is read as one that opens: Lab data by the Lab range of the
    /// profile, else by the `/Range`. `None` — as [0 1].
    fn icc_ranges(&mut self, id: ObjId, n: usize) -> Option<ifpdf_color::IccRanges> {
        if let Some(found) = self.icc.get(&id) {
            return found.clone();
        }
        // A sample over a profile that opens is not clamped.
        let known = |clamp| ifpdf_color::IccRanges {
            clamp,
            entry: vec![(0.0, 1.0); n],
            sample: false,
        };
        let found = match self.icc_reading(id, 0) {
            IccReading::Unit => None,
            IccReading::Known(range) => Some(known(range)),
            IccReading::Ask => self.icc_asked(id).or_else(|| {
                let profile = self.doc.value(id).ok().flatten();
                match profile.and_then(|profile| self.icc_data(&profile)) {
                    Some(data) if n == 3 && &data == b"Lab " => Some(ifpdf_color::IccRanges {
                        clamp: LAB_RANGE.to_vec(),
                        entry: LAB_RANGE.to_vec(),
                        sample: true,
                    }),
                    _ => self.icc_range(id, n).map(known),
                }
            }),
        };
        self.icc.insert(id, found.clone());
        found
    }

    /// The `/Range` of the profile stream `id`, its first `n` pairs; `None` — absent or unreadable.
    pub(super) fn icc_range(&self, id: ObjId, n: usize) -> Option<Vec<(f32, f32)>> {
        let value = self.doc.value(id).ok()??;
        let range = self.deref(value.dict()?.get(b"Range")?).ok()?;
        let numbers = self.numbers(Some(&*range))?;
        let pairs = numbers.as_chunks::<2>().0.get(..n)?;
        Some(pairs.iter().map(|&[lo, hi]| (lo, hi)).collect())
    }

    /// What the ICCBased space with the profile stream `id` says of its numbers without the colour
    /// conversion of the render. That one is asked about Lab data of three components, about a
    /// reversed pair, and about an `/Alternate` that is no Device space, which stands in where the
    /// profile does not open, whatever its header says: a `/Range` acts by it, and one of Lab, or of
    /// ICCBased spaces down to such a one, has numbers of its own.
    pub(super) fn icc_reading(&self, id: ObjId, depth: usize) -> IccReading {
        let Ok(Some(profile)) = self.doc.value(id) else {
            return IccReading::Unit;
        };
        let key = |key: &[u8]| self.deref(profile.dict()?.get(key)?).ok();
        let n = key(b"N");
        let Some(&Object::Int(n @ 1..=4)) = n.as_deref() else {
            return IccReading::Unit;
        };
        let range = self
            .icc_range(id, n as usize)
            .filter(|range| range.iter().any(|&pair| pair != (0.0, 1.0)));
        let reversed = range.iter().flatten().any(|(lo, hi)| lo > hi);
        if reversed || n == 3 && self.icc_data(&profile).as_ref() == Some(b"Lab ") {
            return IccReading::Ask;
        }
        let alternate = key(b"Alternate");
        let items = match alternate.as_deref() {
            Some(Object::Array(items)) => Some(items),
            _ => None,
        };
        let family = items.and_then(|items| self.deref(items.first()?).ok());
        let ask = match family.as_deref().and_then(Object::as_name) {
            Some(b"Lab") => n == 3,
            Some(b"CalRGB") => n == 3 && range.is_some(),
            Some(b"CalGray") => n == 1 && range.is_some(),
            Some(b"ICCBased") => {
                let next = items.and_then(|items| items.get(1)?.as_ref_id());
                range.is_some()
                    || n == 3
                        && depth < super::DEPTH
                        && next.is_some_and(|id| {
                            !matches!(self.icc_reading(id, depth + 1), IccReading::Unit)
                        })
            }
            _ => false,
        };
        match range {
            _ if ask => IccReading::Ask,
            Some(range) => IccReading::Known(range),
            None => IccReading::Unit,
        }
    }

    /// The data colour space in the header of `profile` (ICC.1:2022 7.2.6, bytes 16 to 19), from the
    /// first bytes of the stream: the decode ends with the first block over [`HEAD`]. `None` — no
    /// header there.
    fn icc_data(&self, profile: &Value) -> Option<[u8; 4]> {
        let stream = profile.stream()?;
        let filter = stream.dict.get(b"Filter").map(|filter| self.deref(filter));
        let filters = match filter.transpose().ok()?.as_deref() {
            None | Some(Object::Null) => 0,
            Some(Object::Array(filters)) => filters.len(),
            Some(_) => 1,
        };
        let mut head = Vec::new();
        let budget = match filters {
            0 if stream.dict.get(b"F").is_none() => {
                head.extend(stream.data.iter().take(HEADER));
                0
            }
            0 | 1 => HEAD,
            // The output of a filter before the last one has to fit whole: of an ASCII filter it is
            // shorter than the data.
            _ => stream.data.len().max(HEAD),
        };
        if budget > 0 {
            // The filters share the work: the last one has [`HEAD`] left whatever came before it.
            let mut work = Work::new(budget.saturating_add(HEAD));
            // An error is expected, the end of the budget: what came before it is enough.
            let _ = self.doc.decode(stream, budget, &mut work, |block| {
                let left = HEADER.saturating_sub(head.len());
                head.extend(block.iter().take(left));
            });
        }
        if head.get(36..HEADER) != Some(b"acsp".as_slice()) {
            return None;
        }
        head.get(16..20)?.try_into().ok()
    }

    /// The answer of the colour conversion of the render on the ICCBased space with the profile
    /// stream `id`; `None` — the space has none, or the budget of these answers has run out.
    fn icc_asked(&mut self, id: ObjId) -> Option<ifpdf_color::IccRanges> {
        let space = self.icc_space(id, 0).ok()??;
        if equivalent::charge(&mut self.icc_work, equivalent::LINK).is_none() {
            self.icc_unasked += 1;
            return None;
        }
        let options = equivalent::options(None, &self.icc_work);
        let planes = ifpdf_color::Planes::default();
        let mut converter = ifpdf_color::Converter::new(self.doc, &planes, &options).ok()?;
        let found = converter.icc_ranges(&space);
        let spent = usize::try_from(converter.spent().decoded).unwrap_or(usize::MAX);
        self.icc_work = Work::new(self.icc_work.left().saturating_sub(spent));
        if found.is_err() {
            self.icc_unasked += 1;
        }
        found.ok()?
    }

    /// The ICCBased space with the profile stream `id`, for the colour conversion. An `/Alternate`
    /// other than a Device, CIE-based or ICCBased space is left out.
    fn icc_space(&self, id: ObjId, depth: usize) -> Result<Option<ColorSpace>, Error> {
        let Some(profile) = self.doc.value(id)?.filter(|v| v.stream().is_some()) else {
            return Ok(None);
        };
        let key = |key: &[u8]| profile.dict().and_then(|dict| dict.get(key)).cloned();
        let n = match self.profile_n(id)? {
            Some(n) if matches!(n, 1 | 3 | 4) => n as u8,
            _ => return Ok(None),
        };
        let alternate = match key(b"Alternate") {
            Some(alternate) => self.plain_space(&alternate, depth)?,
            None => None,
        };
        Ok(Some(ColorSpace::IccBased {
            n,
            p: None,
            alternate: alternate.map(Box::new),
            alternate_dropped: false,
            profile: Src::Value(profile),
        }))
    }

    /// The Device, CIE-based or ICCBased space `object` of the file, as written: with no
    /// `/Default*`. `None`: another one.
    pub(super) fn plain_space(
        &self,
        object: &Object,
        depth: usize,
    ) -> Result<Option<ColorSpace>, Error> {
        Ok(match &*self.deref(object)? {
            Object::Name(name) => match name.as_bytes() {
                b"DeviceGray" => Some(ColorSpace::DeviceGray),
                b"DeviceRGB" => Some(ColorSpace::DeviceRGB),
                b"DeviceCMYK" => Some(ColorSpace::DeviceCMYK),
                _ => None,
            },
            Object::Array(items) => {
                let family = items.first().map(|o| self.deref(o)).transpose()?;
                let family = family
                    .as_deref()
                    .and_then(Object::as_name)
                    .unwrap_or_default();
                match (family, items.get(1)) {
                    (b"ICCBased", Some(Object::Ref(id))) if depth < super::DEPTH => {
                        self.icc_space(*id, depth + 1)?
                    }
                    (_, Some(dict)) => {
                        let dict = Src::Inline((*self.deref(dict)?).clone());
                        match family {
                            b"CalGray" => Some(ColorSpace::CalGray(dict)),
                            b"CalRGB" => Some(ColorSpace::CalRGB(dict)),
                            b"CalCMYK" => Some(ColorSpace::CalCMYK(dict)),
                            b"Lab" => Some(ColorSpace::Lab(dict)),
                            _ => None,
                        }
                    }
                    _ => None,
                }
            }
            _ => None,
        })
    }

    /// An image XObject with a converted space; `None` — not converted.
    pub(crate) fn image(&mut self, id: ObjId) -> Result<Option<Translated>, Error> {
        let Some(parsed) = self.doc.get(id)? else {
            return Ok(None);
        };
        let Body::Stream(stream) = &parsed.body else {
            return Ok(None);
        };
        let dict = &stream.dict;
        // The full name first, as the render reads.
        let key = |full: &str| {
            let short = ABBREVIATED.iter().find(|(_, name)| *name == full);
            dict.get(full.as_bytes())
                .or_else(|| dict.get(short?.0.as_bytes()))
        };
        let Some(cs) = key("ColorSpace") else {
            return Ok(None);
        };
        self.holder = Some(id);
        let found = self.space(cs, 0);
        self.holder = None;
        let Some((conv, object)) = found? else {
            return Ok(None);
        };
        // The trace — for Indexed by the base.
        let trace = match &*conv {
            Conv::Indexed { number, .. } => self.traces.get(number),
            _ => self.traces.get(&conv.key()),
        };
        let trace = trace.map(|t| t.1);
        let refuse = |why: &str| unsupported(&format!("image {}: {why}", id.num)).at(id);
        // The new dictionary has the full names only: a value under an abbreviation goes under its
        // full name, over which the keys of the kinds below stand.
        let mut keys = Vec::new();
        for (short, full) in ABBREVIATED {
            if let Some(value) = dict.get(short.as_bytes()) {
                if dict.get(full.as_bytes()).is_none() && full != "ColorSpace" {
                    keys.push((Name::new(full), Some(value.clone())));
                }
                keys.push((Name::new(short), None));
            }
        }
        let int = |name: &str| -> Result<Option<i64>, Error> {
            Ok(
                match key(name).map(|o| self.deref(o)).transpose()?.as_deref() {
                    Some(Object::Int(v)) => Some(*v),
                    _ => None,
                },
            )
        };
        let bpc = int("BitsPerComponent")?.unwrap_or(8);
        let width = int("Width")?.unwrap_or(0);
        let height = int("Height")?.unwrap_or(0);
        // A stream with more filters is not decoded.
        let filter = dict.get(b"Filter").map(|o| self.deref(o)).transpose()?;
        let filters: Vec<&[u8]> = match filter.as_deref() {
            Some(Object::Name(n)) => vec![n.as_bytes()],
            Some(Object::Array(list)) => {
                let list = super::first(list, ifpdf_cos::filter::MAX_FILTERS + 1);
                list.iter().filter_map(Object::as_name).collect()
            }
            _ => Vec::new(),
        };
        if filters.contains(&b"JPXDecode".as_slice()) {
            return Err(refuse("JPX"));
        }
        if !matches!(bpc, 1 | 2 | 4 | 8) {
            return Err(refuse("depth is not 1, 2, 4, 8"));
        }
        // The colour key `/Mask` is compared with the samples before `/Decode` (ISO 32000-1
        // §8.9.6.4): for Separation → Indexed and Indexed over X the data is as before — the key is
        // correct; for DeviceN the samples are rewritten — a refusal.
        let color_key = matches!(
            dict.get(b"Mask")
                .map(|o| self.deref(o))
                .transpose()?
                .as_deref(),
            Some(Object::Array(_))
        );
        let decode: Vec<f32> = match key("Decode").map(|o| self.deref(o)).transpose()?.as_deref() {
            Some(Object::Array(list)) => self.list(super::first(list, 2 * conv.inputs()))?,
            _ => Vec::new(),
        };
        let matte = match dict.get(b"SMask") {
            // The mask is the object at the end of the references.
            Some(Object::Ref(mask)) => match self.links.end(*mask) {
                Some(mask) => {
                    let mask = self.doc.value(mask)?;
                    let matte = mask.as_ref().and_then(|v| v.dict()?.get(b"Matte"));
                    let matte = matte.map(|o| self.deref(o)).transpose()?;
                    matte.is_some_and(|matte| *matte != Object::Null)
                }
                None => false,
            },
            _ => false,
        };
        match &*conv {
            Conv::Indexed {
                mask: process,
                number,
                base,
            } => {
                // The record `[/Indexed base hival table]` is already converted by `indexed`.
                let (Object::Array(items), Some(base)) = (&*object, base) else {
                    return Ok(None);
                };
                let hival = match items.get(2) {
                    Some(Object::Int(h)) => *h,
                    _ => return Ok(None),
                };
                let table = match items.get(3) {
                    Some(Object::Str(t)) => t.clone(),
                    _ => Vec::new(),
                };
                self.copies.charge(*number, true, &base.space)?;
                // The base is the DeviceN of the trace: the table is already in the mask channels,
                // it is not masked again.
                let base = match process {
                    Some(_) => Rc::new(Base {
                        cmyk: false,
                        ..Base::clone(base)
                    }),
                    None => Rc::clone(base),
                };
                Ok(Some(Translated {
                    base,
                    hival: Some(hival),
                    values: table,
                    keys,
                    dct: None,
                    trace,
                    process: *process,
                }))
            }
            Conv::Pattern(_) => Ok(None),
            _ if conv.inputs() == 1 => {
                let base = self.base_of(&conv)?;
                self.copies.charge(conv.key(), true, &base.space)?;
                let (d0, d1) = match decode.as_slice() {
                    [a, b, ..] => (*a, *b),
                    _ => (0.0, 1.0),
                };
                let hival = (1i64 << bpc) - 1;
                // The table is new image data (R15): in the count before the allocation.
                let need = (hival as u64 + 1).saturating_mul(base.n() as u64);
                self.new_bytes = self.new_bytes.saturating_add(need);
                if self.new_bytes > self.file_bytes {
                    return Err(Error::new(
                        "pdf.limit",
                        format!("image {}: new data exceeds the limit", id.num),
                    )
                    .at(id));
                }
                let mut table = Vec::with_capacity(usize::try_from(need).unwrap_or(0));
                for i in 0..=hival {
                    let t = d0 + i as f32 * (d1 - d0) / hival as f32;
                    let values = self.values.get(&conv, &[t])?;
                    base.quantize(&values, &mut table);
                }
                if matte {
                    // gs(output) with `/Matte′` by index is not equal to gs(the twin in the
                    // alternate), a wrong output is not allowed.
                    return Err(refuse("/Matte of a Separation image"));
                }
                keys.push((Name::new("Decode"), None));
                Ok(Some(Translated {
                    base,
                    hival: Some(hival),
                    values: table,
                    keys,
                    dct: None,
                    trace,
                    process: None,
                }))
            }
            _ => {
                if color_key {
                    return Err(refuse("colour key /Mask of a DeviceN image"));
                }
                if matte {
                    return Err(refuse("/Matte of a DeviceN image"));
                }
                // DCT is the last link, before it — only filters without a codec.
                let chain: &[&[u8]] = match filters.split_last() {
                    Some((last, rest)) if matches!(*last, b"DCTDecode" | b"DCT") => rest,
                    _ => &filters,
                };
                let dct = chain.len() < filters.len();
                if let Some(other) = chain.iter().find(|f| !STREAM_FILTERS.contains(f)) {
                    return Err(refuse(&format!(
                        "filter {} of a DeviceN image",
                        String::from_utf8_lossy(other)
                    )));
                }
                if dct && bpc != 8 {
                    return Err(refuse("DCT is not 8 bit"));
                }
                let base = self.base_of(&conv)?.samples();
                let n_in = conv.inputs();
                let (w, h) = (width.max(0) as u64, height.max(0) as u64);
                // Sizes — by saturating multiplication: a row wider than the decompression limit —
                // `pdf.limit`, with a zero height too.
                let row_in = row_bytes(w, n_in, bpc as usize);
                let need_in = row_in.saturating_mul(h);
                let need_out = w.saturating_mul(h).saturating_mul(base.n() as u64);
                self.new_bytes = self.new_bytes.saturating_add(need_out);
                let decoded = self.limits.decoded as u64;
                if row_in > decoded || need_in > decoded || self.new_bytes > self.file_bytes {
                    return Err(Error::new(
                        "pdf.limit",
                        format!(
                            "image {}: {need_in} bytes decompressed, {} bytes of new data in all, over the limit",
                            id.num, self.new_bytes
                        ),
                    )
                    .at(id));
                }
                keys.extend([
                    (Name::new("Filter"), None),
                    (Name::new("DecodeParms"), None),
                    (Name::new("DP"), None),
                    (Name::new("Decode"), base.decode.clone()),
                    (Name::new("BitsPerComponent"), Some(Object::Int(8))),
                ]);
                if dct {
                    return Ok(Some(Translated {
                        base,
                        hival: None,
                        values: Vec::new(),
                        keys,
                        dct: Some(Dct {
                            conv,
                            decode,
                            width: w,
                            height: h,
                        }),
                        trace,
                        process: None,
                    }));
                }
                let mut data = Vec::with_capacity(need_in as usize);
                self.doc
                    .decode(stream, self.limits.decoded, &mut self.work, |block| {
                        data.extend_from_slice(block)
                    })
                    .map_err(super::malformed)?;
                // Whole rows only, as many as the source has: the render leaves the rest
                // undrawn.
                data.truncate(data.len() - data.len() % row_in.max(1) as usize);
                let samples = self.samples(&conv, &base, &decode, &data, (w, h), bpc as usize)?;
                Ok(Some(Translated {
                    base,
                    hival: None,
                    values: samples,
                    keys,
                    dct: None,
                    trace,
                    process: None,
                }))
            }
        }
    }

    /// DeviceN samples (`n_in` components of depth `bpc`, rows by byte) → samples of the base, 8
    /// bit; each value — `Values::get`, repeats — from the image cache.
    fn samples(
        &mut self,
        conv: &Conv,
        base: &Base,
        decode: &[f32],
        data: &[u8],
        (w, h): (u64, u64),
        bpc: usize,
    ) -> Result<Vec<u8>, Error> {
        let n_in = conv.inputs();
        let row_in = row_bytes(w, n_in, bpc);
        let max = ((1u32 << bpc) - 1) as f32;
        let range = |k: usize| match (decode.get(2 * k), decode.get(2 * k + 1)) {
            (Some(a), Some(b)) => (*a, *b),
            _ => (0.0, 1.0),
        };
        // Cache sample → the place of the first conversion in the output: up to 8 components — the
        // sample bytes as a u64 key, longer — as bytes (a tree). The hash is `RandomState` (a
        // process key: the samples are set by the file author, picking one bucket will not work);
        // from the table only the value by key is taken, the write order is the order of the
        // samples (principle 5). The conversion — without the shared `Values` cache (its own cache
        // per image; the same `function_ops` budget).
        let packable = n_in <= 8;
        // Capacity of the table at once: no rehashing at the first growths; not more than
        // `START` — for a large image with few colours the table does not take memory for the
        // `PIXELS` limit in advance.
        let pixels = usize::try_from(w.saturating_mul(h)).unwrap_or(usize::MAX);
        let mut packed: HashMap<u64, usize> = if packable {
            HashMap::with_capacity(pixels.min(START))
        } else {
            HashMap::new()
        };
        let mut cache: BTreeMap<Vec<u8>, usize> = BTreeMap::new();
        let need = w.saturating_mul(h).saturating_mul(base.n() as u64);
        let mut samples = Vec::with_capacity(usize::try_from(need).unwrap_or(0));
        let mut raw = vec![0u8; n_in];
        let mut inputs = vec![0f32; n_in];
        // The previous pixel: the sample and the place of its conversion — a consecutive repeat
        // without a table (B-M6).
        let mut last: Option<usize> = None;
        let mut last_raw = vec![0u8; n_in];
        for row in data.chunks(row_in.max(1) as usize).take(h as usize) {
            for x in 0..w as usize {
                let mut key = 0u64;
                for (k, slot) in raw.iter_mut().enumerate() {
                    *slot = sample(row, x * n_in + k, bpc);
                    key = (key << 8) | u64::from(*slot);
                }
                charge(&self.values.ops)?;
                if let Some(at) = last
                    && raw == last_raw
                {
                    samples.extend_from_within(at..at + base.n());
                    continue;
                }
                let found = if packable {
                    packed.get(&key).copied()
                } else {
                    cache.get(&raw).copied()
                };
                let at = match found {
                    Some(at) => {
                        samples.extend_from_within(at..at + base.n());
                        at
                    }
                    None => {
                        for (k, (slot, value)) in inputs.iter_mut().zip(&raw).enumerate() {
                            let (a, b) = range(k);
                            *slot = a + f32::from(*value) * (b - a) / max;
                        }
                        let values = conv.translate(&inputs, &mut self.values)?;
                        let at = samples.len();
                        base.quantize(&values, &mut samples);
                        if packable {
                            if packed.len() < PIXELS {
                                packed.insert(key, at);
                            }
                        } else if cache.len() < super::CACHE {
                            cache.insert(raw.clone(), at);
                        }
                        at
                    }
                };
                last = Some(at);
                last_raw.copy_from_slice(&raw);
            }
        }
        Ok(samples)
    }

    /// DeviceN with DCT: decompression by `ifpdf-image` on the draw event `image` — the limits
    /// `Limits::decoded` and the decompression counter of the edit are checked before inflating
    /// (`ifpdf-image`: output × scans by the header), then the conversion of the samples; `None`
    /// at `image` — the image is never drawn: there is nothing to decompress with,
    /// `inks.convert_unsupported`.
    pub(crate) fn dct(
        &mut self,
        id: ObjId,
        found: &mut Translated,
        image: Option<&ifpdf_content::Image>,
    ) -> Result<(), Error> {
        let Some(pending) = found.dct.take() else {
            return Ok(());
        };
        let refuse = |why: &str| unsupported(&format!("image {}: {why}", id.num)).at(id);
        let Some(image) = image else {
            return Err(refuse("DCT of a DeviceN image that is not drawn"));
        };
        // The drawn kinds of the render are refused here as before.
        let failed = |error: ifpdf_image::Error| match error.undrawn() {
            ifpdf_image::Error::Limit { what, need, limit } => Error::new(
                "pdf.limit",
                format!("image {}: {what} limit: need {need}, limit {limit}", id.num),
            )
            .at(id),
            ifpdf_image::Error::NotReady(text) => refuse(&format!("DCT: {text}")),
            other => super::malformed(format!("image {}: {other}", id.num)).at(id),
        };
        let (cap, work) = (self.limits.decoded as u64, &mut self.work);
        let limits = ifpdf_image::Limits {
            image_bytes: cap,
            codec_memory: cap,
        };
        let mut opened = ifpdf_image::open(self.doc, image, None, &limits, work).map_err(failed)?;
        let layout = opened.layout();
        let n_in = pending.conv.inputs();
        if usize::from(layout.components) != n_in || layout.bits != 8 {
            return Err(refuse(
                "DCT: the components or the depth do not match the space",
            ));
        }
        let row_in = row_bytes(pending.width, n_in, 8);
        let need = row_in.saturating_mul(pending.height);
        if need > cap {
            return Err(failed(ifpdf_image::Error::Limit {
                what: "decompressed samples",
                need,
                limit: cap,
            }));
        }
        let need = need as usize;
        let mut data = Vec::with_capacity(need);
        let notes = opened
            .rows(work, |_, row| {
                data.extend_from_slice(row);
                ifpdf_content::Flow::Continue
            })
            .map_err(failed)?
            .undrawn();
        if let Some(text) = notes.not_ready.first() {
            return Err(refuse(&format!("DCT: {text}")));
        }
        if let Some(text) = notes.repairs.first() {
            return Err(super::malformed(format!("image {}: {text}", id.num)).at(id));
        }
        found.values = self.samples(
            &pending.conv,
            &found.base,
            &pending.decode,
            &data,
            (pending.width, pending.height),
            8,
        )?;
        Ok(())
    }

    /// The alternate of the conversion (for NChannel — DeviceCMYK).
    pub(super) fn out_of(&self, conv: &Conv) -> Out {
        match conv {
            Conv::Tint { out, .. } => out.clone(),
            _ => Out {
                space: Rc::new(Object::Name(Name::new("DeviceCMYK"))),
                device: true,
                clamp: None,
                step: None,
            },
        }
    }
}

/// Sample `index` of a row of depth `bpc` (the high bits first, §8.9.5.2) — 8 bits.
/// The limit of the image sample cache: for DeviceN photographs there are millions of distinct
/// samples, a repeated conversion costs more than a record.
const PIXELS: usize = 1 << 22;

/// Initial capacity of the image sample table (B-M6): 2^16 entries — about 1 MiB.
const START: usize = 1 << 16;

/// The units of the `function_ops` budget an access to the sample cache takes.
const ACCESS: u64 = 4;

/// An access to the sample cache is edit work from the `function_ops` budget (as a function
/// evaluation): the worst case of the cache is bounded by `pdf.limit` too.
fn charge(ops: &Cell<u64>) -> Result<(), Error> {
    let left = ops.get();
    if left < ACCESS {
        return Err(Error::new(
            "pdf.limit",
            "spot ink replacement: sample conversion work exceeds the function_ops limit",
        ));
    }
    ops.set(left - ACCESS);
    Ok(())
}

/// Bytes of a row: ⌈w · n · bpc / 8⌉, saturating (B-Zh3).
fn row_bytes(w: u64, n: usize, bpc: usize) -> u64 {
    w.saturating_mul(n as u64)
        .saturating_mul(bpc as u64)
        .div_ceil(8)
}

fn sample(row: &[u8], index: usize, bpc: usize) -> u8 {
    if bpc == 8 {
        return row.get(index).copied().unwrap_or(0);
    }
    let bit = index * bpc;
    let byte = row.get(bit / 8).copied().unwrap_or(0);
    let shift = 8 - bpc - bit % 8;
    (byte >> shift) & ((1u8 << bpc) - 1)
}

fn unsupported(why: &str) -> Error {
    Error::new("inks.convert_unsupported", why.to_string())
}
