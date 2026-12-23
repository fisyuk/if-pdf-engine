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

use ifpdf_model::{Body, Name, ObjId, Object};

use super::{Conv, Converter, Error, Out};

/// Output space for a table or samples: the value and the component ranges (§8.6.6.3).
#[derive(Clone, Debug)]
pub(crate) struct Base {
    pub(crate) space: Object,
    ranges: Vec<(f32, f32)>,
    /// Clamping of values before normalization (Lab — by `/Range` of the source).
    clip: Vec<(f32, f32)>,
    pub(crate) cmyk: bool,
}

impl Base {
    pub(crate) fn cmyk() -> Base {
        Base {
            space: Object::Name(Name::new("DeviceCMYK")),
            ranges: vec![(0.0, 1.0); 4],
            clip: vec![(0.0, 1.0); 4],
            cmyk: true,
        }
    }

    pub(crate) fn n(&self) -> usize {
        self.ranges.len()
    }

    /// Output component ranges (for Lab — `/Range` of the source).
    pub(crate) fn clip_ranges(&self) -> &[(f32, f32)] {
        &self.clip
    }

    /// Component bytes: clamping, normalization to the range, round(255 · …).
    pub(crate) fn quantize(&self, values: &[f32], out: &mut Vec<u8>) {
        for (k, (lo, hi)) in self.ranges.iter().enumerate() {
            let (clo, chi) = self.clip.get(k).copied().unwrap_or((*lo, *hi));
            let v = values.get(k).copied().unwrap_or(0.0);
            let v = if v.is_finite() {
                v.clamp(clo, chi)
            } else {
                clo
            };
            let unit = if hi > lo { (v - lo) / (hi - lo) } else { 0.0 };
            out.push((unit.clamp(0.0, 1.0) * 255.0).round() as u8);
        }
    }
}

/// Conversion of an image before the overprint decision.
pub(crate) struct Translated {
    pub(crate) base: Base,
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

impl Converter<'_> {
    /// The base of a table or samples by the alternate (R13): Device* and ICCBased — the alternate
    /// itself, Lab — a new Lab array with `/Range [-128 127 -128 127]`.
    pub(super) fn base(&mut self, out: &Out) -> Result<Base, Error> {
        let unit = |n: usize, space: Object| Base {
            space,
            ranges: vec![(0.0, 1.0); n],
            clip: vec![(0.0, 1.0); n],
            cmyk: false,
        };
        let resolved = self.deref(&out.space)?;
        match &resolved {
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
                        let dict = match items.get(1) {
                            Some(o) => self.deref(o)?.as_dict().cloned().unwrap_or_default(),
                            None => Default::default(),
                        };
                        let range = match dict.get(b"Range").map(|o| self.deref(o)).transpose()? {
                            Some(Object::Array(r)) => match r.as_slice() {
                                [a0, a1, b0, b1] => [a0, a1, b0, b1].map(super::number),
                                _ => [-100.0, 100.0, -100.0, 100.0],
                            },
                            _ => [-100.0, 100.0, -100.0, 100.0],
                        };
                        let [a0, a1, b0, b1] = range;
                        let mut new = dict.clone();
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
                            space: Object::Array(vec![
                                Object::Name(Name::new("Lab")),
                                Object::Dict(new),
                            ]),
                            ranges: vec![(0.0, 100.0), (-128.0, 127.0), (-128.0, 127.0)],
                            clip: vec![(0.0, 100.0), (a0, a1), (b0, b1)],
                            cmyk: false,
                        })
                    }
                    b"CalRGB" => Ok(unit(3, out.space.clone())),
                    b"CalGray" => Ok(unit(1, out.space.clone())),
                    b"ICCBased" => {
                        let dict = match items.get(1) {
                            Some(Object::Ref(id)) => {
                                self.doc.value(*id)?.and_then(|v| v.dict().cloned())
                            }
                            _ => None,
                        }
                        .unwrap_or_default();
                        let n = match dict.get(b"N") {
                            Some(Object::Int(n)) if (1..=4).contains(n) => *n as usize,
                            _ => return Err(unsupported("ICCBased without /N")),
                        };
                        let mut ranges = vec![(0.0, 1.0); n];
                        if let Some(Object::Array(r)) = dict.get(b"Range")
                            && r.len() == 2 * n
                        {
                            for (slot, pair) in ranges.iter_mut().zip(r.chunks(2)) {
                                if let [lo, hi] = pair {
                                    *slot = (super::number(lo), super::number(hi));
                                }
                            }
                        }
                        Ok(Base {
                            space: out.space.clone(),
                            clip: ranges.clone(),
                            ranges,
                            cmyk: false,
                        })
                    }
                    _ => Err(unsupported("alternate colour space")),
                }
            }
            _ => Err(unsupported("alternate colour space")),
        }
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
        let Some(cs) = dict.get(b"ColorSpace") else {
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
            Conv::Indexed(_) => match self.deref(cs)? {
                Object::Array(items) => match items.get(1) {
                    Some(base) => self
                        .space(base, 1)?
                        .and_then(|(base, _)| self.traces.get(&base.key()).map(|t| t.1)),
                    None => None,
                },
                _ => None,
            },
            _ => self.traces.get(&conv.key()).map(|t| t.1),
        };
        let refuse = |why: &str| unsupported(&format!("image {}: {why}", id.num)).at(id);
        let int = |key: &[u8]| -> Result<Option<i64>, Error> {
            Ok(match dict.get(key).map(|o| self.deref(o)).transpose()? {
                Some(Object::Int(v)) => Some(v),
                _ => None,
            })
        };
        let bpc = int(b"BitsPerComponent")?.unwrap_or(8);
        let width = int(b"Width")?.unwrap_or(0);
        let height = int(b"Height")?.unwrap_or(0);
        let filters: Vec<Vec<u8>> = match dict.get(b"Filter").map(|o| self.deref(o)).transpose()? {
            Some(Object::Name(n)) => vec![n.as_bytes().to_vec()],
            Some(Object::Array(list)) => list
                .iter()
                .filter_map(|o| o.as_name().map(<[u8]>::to_vec))
                .collect(),
            _ => Vec::new(),
        };
        if filters.iter().any(|f| f == b"JPXDecode") {
            return Err(refuse("JPX"));
        }
        if !matches!(bpc, 1 | 2 | 4 | 8) {
            return Err(refuse("depth is not 1, 2, 4, 8"));
        }
        // The colour key `/Mask` is compared with the samples before `/Decode` (ISO 32000-1
        // §8.9.6.4): for Separation → Indexed and Indexed over X the data is as before — the key is
        // correct; for DeviceN the samples are rewritten — a refusal.
        let color_key = matches!(
            dict.get(b"Mask").map(|o| self.deref(o)).transpose()?,
            Some(Object::Array(_))
        );
        let decode: Vec<f32> = match dict.get(b"Decode").map(|o| self.deref(o)).transpose()? {
            Some(Object::Array(list)) => list.iter().map(super::number).collect(),
            _ => Vec::new(),
        };
        let matte = match dict.get(b"SMask") {
            Some(Object::Ref(mask)) => match self.doc.value(*mask)?.and_then(|v| v.dict().cloned())
            {
                Some(mask_dict) => mask_dict
                    .get(b"Matte")
                    .map(|o| self.deref(o))
                    .transpose()?
                    .map(|m| (*mask, m)),
                None => None,
            },
            _ => None,
        };
        match &*conv {
            Conv::Indexed(process) => {
                // The record `[/Indexed base hival table]` is already converted by `indexed`.
                let Object::Array(items) = object else {
                    return Ok(None);
                };
                let base_space = items.get(1).cloned().unwrap_or(Object::Null);
                let cmyk = matches!(&base_space, Object::Name(n) if n.as_bytes() == b"DeviceCMYK");
                let hival = match items.get(2) {
                    Some(Object::Int(h)) => *h,
                    _ => return Ok(None),
                };
                let table = match items.get(3) {
                    Some(Object::Str(t)) => t.clone(),
                    _ => Vec::new(),
                };
                let mut base = Base::cmyk();
                base.space = base_space;
                // The base is the DeviceN of the trace: the table is already in the mask channels,
                // it is not masked again.
                base.cmyk = cmyk && process.is_none();
                Ok(Some(Translated {
                    base,
                    hival: Some(hival),
                    values: table,
                    keys: Vec::new(),
                    dct: None,
                    trace,
                    process: *process,
                }))
            }
            Conv::Pattern(_) => Ok(None),
            _ if conv.inputs() == 1 => {
                let out = self.out_of(&conv);
                let base = self.base(&out)?;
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
                if matte.is_some() {
                    // gs(output) with `/Matte′` by index is not equal to gs(the twin in the
                    // alternate), a wrong output is not allowed.
                    return Err(refuse("/Matte of a Separation image"));
                }
                Ok(Some(Translated {
                    base,
                    hival: Some(hival),
                    values: table,
                    keys: vec![(Name::new("Decode"), None)],
                    dct: None,
                    trace,
                    process: None,
                }))
            }
            _ => {
                if color_key {
                    return Err(refuse("colour key /Mask of a DeviceN image"));
                }
                if matte.is_some() {
                    return Err(refuse("/Matte of a DeviceN image"));
                }
                // DCT is the last link, before it — only filters without a codec.
                let chain: &[Vec<u8>] = match filters.split_last() {
                    Some((last, rest)) if matches!(last.as_slice(), b"DCTDecode" | b"DCT") => rest,
                    _ => &filters,
                };
                let dct = chain.len() < filters.len();
                if let Some(other) = chain
                    .iter()
                    .find(|f| !STREAM_FILTERS.contains(&f.as_slice()))
                {
                    return Err(refuse(&format!(
                        "filter {} of a DeviceN image",
                        String::from_utf8_lossy(other)
                    )));
                }
                if dct && bpc != 8 {
                    return Err(refuse("DCT is not 8 bit"));
                }
                let out = self.out_of(&conv);
                let base = self.base(&out)?;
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
                let keys = vec![
                    (Name::new("Filter"), None),
                    (Name::new("DecodeParms"), None),
                    (Name::new("Decode"), None),
                    (Name::new("BitsPerComponent"), Some(Object::Int(8))),
                ];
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
                data.resize(need_in as usize, 0);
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
                        let values = conv.translate(&inputs, &self.values.ops)?;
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
        data.resize(need, 0);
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
                space: Object::Name(Name::new("DeviceCMYK")),
                device: true,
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

/// An access to the sample cache is a unit of edit work from the `function_ops` budget (as a
/// function evaluation): the worst case of the cache is bounded by `pdf.limit` too.
fn charge(ops: &Cell<u64>) -> Result<(), Error> {
    let left = ops.get();
    if left == 0 {
        return Err(Error::new(
            "pdf.limit",
            "spot ink replacement: sample conversion work exceeds the function_ops limit",
        ));
    }
    ops.set(left - 1);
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
