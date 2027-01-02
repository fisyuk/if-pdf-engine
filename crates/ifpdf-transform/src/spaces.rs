//! Objects of composite spaces — Indexed, `[/Pattern base]`, Separation, DeviceN: the rules as
//! separate functions. The colour goes by the same path as the render: an Indexed entry is
//! converted by `Converter` through the Indexed space itself (the base leaf in Indexed base mode:
//! the entry byte into the range of the base, path C), not through the base as a colour of a space
//! — otherwise a Lab base would read the byte/255 as L in [0, 1].
//!
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_color::Reading;
use ifpdf_color::function::{Function, Node};
use ifpdf_content::{ColorSpace, Span, Src};
use ifpdf_model::{Dict, Document, Name, ObjId, Object, Value};

use crate::numbers;
use crate::pass::{
    Collected, Colors, Compared, FunctionRead, FunctionUse, Kind, ResDict, ResEntry, SetKey,
    SpaceEntry, TableUse, UseIndex, Uses, Way, contains_ref, name_token,
};
use crate::plan::Model;
use crate::tint::{At, Colours};

/// The Indexed table `space` (the base is converted) over the Device space of the target model at
/// the way `way`: entry i — the render's plates (at gray and RGB the target group's values) of the
/// source for index i, the byte — the one nearest by the render's reading ([`numbers::table_byte`]
/// through path C, [`numbers::unit_byte`] at gray and RGB); the result — (hival + 1)·components
/// bytes. `Ok(Err(kind))` — the refusal `transform.not_ready` with this kind (a short table; an
/// ICC gray base under `override_embedded` at CMYK).
pub(crate) fn converted_table(
    colors: &mut Colors<'_>,
    space: &Arc<ColorSpace>,
    way: Way,
) -> Result<Result<Vec<u8>, &'static str>, String> {
    let ColorSpace::Indexed {
        base,
        hival,
        lookup,
    } = space.as_ref()
    else {
        return Ok(Err("not an Indexed space"));
    };
    let source = colors
        .converter
        .indexed_table(base, *hival, lookup, false)
        .map_err(|e| format!("{e:?}"))?;
    let Some(source) = source else {
        return Ok(Err("short Indexed table"));
    };
    let model = colors.target.model;
    let components = model.components();
    let mut table = Vec::with_capacity((usize::from(*hival) + 1) * components);
    // `override_embedded` at gray and RGB — an entry goes the way of an operand of the base,
    // through the link of the `sources` profile where the base has the target's N; the component
    // is b/255, as the render reads an ICCBased base.
    if colors.target.override_embedded
        && model != Model::Cmyk
        && matches!(base.as_ref(), ColorSpace::IccBased { .. })
    {
        let base = Arc::new(base.as_ref().clone());
        for entry in source.chunks_exact(base.components().max(1)) {
            let entry: Vec<f64> = entry.iter().map(|b| f64::from(*b) / 255.0).collect();
            let values = colors.plates(&base, &entry, way)?;
            table.extend(
                values
                    .iter()
                    .take(components)
                    .map(|v| numbers::unit_byte(*v)),
            );
        }
        return Ok(Ok(table));
    }
    let space = match overridden(colors, base, *hival, lookup) {
        Ok(Some(replaced)) => replaced,
        Ok(None) => space.clone(),
        Err(kind) => return Ok(Err(kind)),
    };
    colors.set_bpc(way);
    for index in 0..=*hival {
        let mut plates = [0u16; 4];
        colors
            .converter
            .convert(&space, &[f32::from(index)], way.intent, &mut plates)
            .map_err(|e| format!("{e:?}"))?;
        table.extend(plates.iter().take(components).map(|plate| match model {
            Model::Cmyk => numbers::table_byte(*plate),
            Model::Gray | Model::Rgb => numbers::unit_byte(*plate),
        }));
    }
    Ok(Ok(table))
}

/// An Indexed `space` in the target's numbers, for an object that gets it as an array of its
/// own: the Device name of the base and the table. `Err`: why not.
pub(crate) fn indexed_device(
    colors: &mut Colors<'_>,
    space: &Arc<ColorSpace>,
    way: Way,
) -> Result<(&'static [u8], Vec<u8>), String> {
    let ColorSpace::Indexed {
        base,
        hival,
        lookup,
    } = space.as_ref()
    else {
        return Err("not an Indexed space".into());
    };
    let kind = colors.kind(base);
    let name = kind.device_name(colors.target.model.device());
    if !kind.as_is() {
        return Ok((name, converted_table(colors, space, way)??));
    }
    let table = (colors.converter)
        .indexed_table(base, *hival, lookup, false)
        .map_err(|e| format!("{e:?}"))?;
    Ok((name, table.ok_or("short Indexed table")?))
}

/// A new sample of an alternate in the target's Device space (§7.10.2): samples of 16 bits
/// big-endian, the model's components each, the first input varies fastest.
#[derive(Clone, Debug)]
pub(crate) struct Sampled {
    /// `/Size`: the nodes of each input.
    pub size: Vec<u32>,
    /// Outputs: the model's components.
    pub outputs: usize,
    /// `/Domain` (2 numbers per input); empty: `[0 1]` per input.
    pub domain: Vec<f64>,
    /// Samples — in a shared `Arc`: the result from the pass cache is not copied at every painting.
    pub data: Arc<[u8]>,
    /// The bound is not met at the node ceiling, or was not checked: `transform.sampled`.
    pub ceiling: bool,
}

/// The samples count when they are made.
impl crate::pass::Held for Sampled {
    fn held(&self) -> usize {
        self.size.capacity() * size_of::<u32>() + self.domain.capacity() * size_of::<f64>()
    }
}

/// The order is by fields (sizes, outputs, domain, samples, flag); a shared `Arc` of samples equals itself
/// without comparing bytes (a result from the pass cache is the same `Arc`).
impl Ord for Sampled {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.size
            .cmp(&other.size)
            .then(self.outputs.cmp(&other.outputs))
            .then_with(|| {
                self.domain.len().cmp(&other.domain.len()).then_with(|| {
                    self.domain
                        .iter()
                        .zip(&other.domain)
                        .map(|(a, b)| a.total_cmp(b))
                        .find(|o| o.is_ne())
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
            })
            .then_with(|| {
                if Arc::ptr_eq(&self.data, &other.data) {
                    std::cmp::Ordering::Equal
                } else {
                    self.data.cmp(&other.data)
                }
            })
            .then(self.ceiling.cmp(&other.ceiling))
    }
}

impl PartialOrd for Sampled {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Sampled {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == std::cmp::Ordering::Equal
    }
}

impl Eq for Sampled {}

impl Sampled {
    /// The work of one comparison of the samples: a unit for each 64 bytes.
    pub(crate) fn compared(&self) -> u64 {
        self.data.len().div_ceil(64) as u64
    }

    /// The dictionary of a type 0 function stream.
    pub(crate) fn dict(&self) -> Dict {
        let int = |v: i64| Object::Int(v);
        let unit =
            |count: usize| Object::Array((0..count).flat_map(|_| [int(0), int(1)]).collect());
        let mut dict = Dict::default();
        dict.insert(Name::new(&b"FunctionType"[..]), int(0));
        let domain = if self.domain.is_empty() {
            unit(self.size.len())
        } else {
            Object::Array(
                self.domain
                    .iter()
                    .map(|v| match ifpdf_model::Real::new(*v) {
                        _ if v.fract() == 0.0 => int(*v as i64),
                        Ok(real) => Object::Real(real),
                        Err(_) => int(0),
                    })
                    .collect(),
            )
        };
        dict.insert(Name::new(&b"Domain"[..]), domain);
        dict.insert(Name::new(&b"Range"[..]), unit(self.outputs));
        dict.insert(
            Name::new(&b"Size"[..]),
            Object::Array(self.size.iter().map(|m| int(i64::from(*m))).collect()),
        );
        dict.insert(Name::new(&b"BitsPerSample"[..]), int(16));
        dict.insert(Name::new(&b"Order"[..]), int(1));
        dict
    }

    /// The function stream for writing: a dictionary with `/Filter /FlateDecode` (§7.4.4) and
    /// compressed samples — Flate by a new compressor per stream, level 6, like the other new
    /// streams of the engine. With [`PREDICTOR`] — PNG rows (§7.4.4.4) of the samples of the first
    /// input (of more leading inputs in a large table, [`ROWS`]), `outputs` outputs of 16 bits. In
    /// `/DecodeParms` — for 4 outputs `/Colors 8 /BitsPerComponent 8`: the same 8 bytes per sample and
    /// the same row bytes as `/Colors 4 /BitsPerComponent 16`, but 16 bits of the predictor — since PDF
    /// 1.5, and `Colors` over 4 — since PDF 1.3 (ISO 32000-2, Table 8); transform does not change the
    /// header.
    ///
    pub(crate) fn stream(&self) -> std::io::Result<(Dict, Vec<u8>)> {
        use std::io::Write as _;
        let mut dict = self.dict();
        let sample = 2 * self.outputs;
        // A row is as many leading inputs as keep the rows in [`ROWS`].
        let mut columns = 1usize;
        for (input, size) in self.size.iter().enumerate() {
            if input > 0 && self.data.len() <= (columns * sample).saturating_mul(ROWS) {
                break;
            }
            columns = columns.saturating_mul(*size as usize);
        }
        let row = columns * sample;
        let filtered;
        let data: &[u8] = match PREDICTOR {
            Some(kind) if row > 0 && self.data.len().is_multiple_of(row) => {
                filtered = png_rows(&self.data, row, kind, 2 * self.outputs);
                let int = |v: i64| Object::Int(v);
                let mut parms = Dict::default();
                parms.insert(Name::new(&b"Predictor"[..]), int(10 + i64::from(kind)));
                parms.insert(Name::new(&b"Colors"[..]), int(2 * self.outputs as i64));
                parms.insert(Name::new(&b"BitsPerComponent"[..]), int(8));
                parms.insert(Name::new(&b"Columns"[..]), int(columns as i64));
                dict.insert(Name::new(&b"DecodeParms"[..]), Object::Dict(parms));
                &filtered
            }
            _ => &self.data,
        };
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(6));
        encoder.write_all(data)?;
        let packed = encoder.finish()?;
        dict.insert(
            Name::new(&b"Filter"[..]),
            Object::Name(Name::new(&b"FlateDecode"[..])),
        );
        Ok((dict, packed))
    }
}

/// The PNG predictor of the new functions (§7.4.4.4, PNG row filter type: 1 Sub, 2 Up, 4 Paeth;
/// `None` — no predictor): Paeth — on 78 corpus pages the bytes of the new functions are smaller by
/// 57.5 % (Sub — the same, Up — no gain), on synthetic n = 2…4 — smaller than all.
///
const PREDICTOR: Option<u8> = Some(4);

/// The most PNG rows of a new function. A row begins with one byte of the filter type (§7.4.4.4):
/// a reader that allows 64 KiB over the samples, as ours did, still reads the table.
const ROWS: usize = 1 << 16;

/// PNG rows of the filter `kind` (1 Sub, 2 Up, 4 Paeth) of `row` bytes, `bpp` bytes per sample
/// (2 per model output).
fn png_rows(data: &[u8], row: usize, kind: u8, bpp: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + data.len() / row);
    let zero = vec![0u8; row];
    let mut above: &[u8] = &zero;
    for line in data.chunks(row) {
        out.push(kind);
        // Bytes: x, a (left by a sample), b (above), c (above and left); outside the row — 0.
        let left = std::iter::repeat_n(0u8, bpp).chain(line.iter().copied());
        let up_left = std::iter::repeat_n(0u8, bpp).chain(above.iter().copied());
        for (((x, a), b), c) in line.iter().zip(left).zip(above.iter()).zip(up_left) {
            let predicted = match kind {
                1 => a,
                2 => *b,
                _ => paeth(a, *b, c),
            };
            out.push(x.wrapping_sub(predicted));
        }
        above = line;
    }
    out
}

/// The Paeth predictor (PNG, ISO/IEC 15948 §9.4).
fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = i16::from(a) + i16::from(b) - i16::from(c);
    let (pa, pb, pc) = (
        (p - i16::from(a)).abs(),
        (p - i16::from(b)).abs(),
        (p - i16::from(c)).abs(),
    );
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

/// A sample refusal: `transform.not_ready` with a kind, or the work limit.
#[derive(Debug)]
pub(crate) enum Refused {
    NotReady(String),
    Limit,
}

impl From<&str> for Refused {
    fn from(kind: &str) -> Refused {
        Refused::NotReady(kind.to_string())
    }
}

/// The work left for a sample and the work it took, also when it is refused.
pub(crate) struct Meter {
    pub left: u64,
    pub spent: u64,
}

impl Meter {
    pub(crate) fn new(left: u64) -> Meter {
        Meter { left, spent: 0 }
    }
}

/// The nodes of a function of one input.
const ONE_INPUT: usize = 1024;

/// Colours of one piece of work of a thread.
const PIECE: usize = 4096;

/// The price of a conversion of a colour in the units of [`Function::cost`]: 37 to 77 ns, a unit
/// being about one.
pub(crate) const UNITS_PER_COLOUR: u64 = 64;

/// The direct colours of a tint function: the old function (`ifpdf_color::function`, as the
/// render) → the alternate → the written components.
struct Direct<'a, 'd> {
    colors: &'a mut Colors<'d>,
    function: &'a Function,
    alternate: Arc<ColorSpace>,
    way: Way,
    fork: Option<ifpdf_color::ImageFork>,
    lab: Option<crate::mesh::Lab>,
    /// What a colour is counted as: the work of long functions too.
    weight: u64,
    work: &'a mut Meter,
}

/// The written components of the values `plates`: DeviceCMYK plates, at gray and RGB the target
/// group's values.
fn written(model: Model, plates: [u16; 4]) -> [u16; 4] {
    let mut out = match model {
        Model::Cmyk => plates.map(numbers::sample),
        _ => plates.map(numbers::unit_sample),
    };
    for slot in out.iter_mut().skip(model.components()) {
        *slot = 0;
    }
    out
}

impl Direct<'_, '_> {
    /// The colours of `count` places. The workers convert by a fork of the converter; what a fork
    /// cannot say with a value, a failed function and everything without a fork go to the
    /// converter itself, in the order of the places.
    fn colours(&mut self, count: usize, at: At<'_>) -> Result<Vec<[u16; 4]>, Refused> {
        self.charge((count as u64).saturating_mul(self.weight))?;
        let model = self.colors.target.model;
        let (function, inputs) = (self.function, self.function.inputs());
        let forked: Vec<Vec<Option<[u16; 4]>>> = match &self.fork {
            None => Vec::new(),
            Some(fork) => crate::workers::pieces(
                self.colors.threads,
                count,
                PIECE,
                || {
                    let values = vec![0f32; function.outputs()];
                    (fork.clone(), values, ifpdf_color::Ink::default())
                },
                |(fork, values, ink), range| {
                    let mut input = vec![0f32; inputs];
                    range
                        .map(|index| {
                            at(index, &mut input);
                            function.eval(&input, values, Reading::Gs).ok()?;
                            fork.image(values, ink).ok()?;
                            let mut plates = [0u16; 4];
                            for (slot, value) in plates.iter_mut().zip(&ink.values) {
                                *slot = *value;
                            }
                            Some(written(model, plates))
                        })
                        .collect()
                },
            ),
        };
        let mut forked = forked.into_iter().flatten();
        let mut input = vec![0f32; inputs];
        let mut values = vec![0f32; function.outputs()];
        let mut out = Vec::with_capacity(count);
        for index in 0..count {
            if let Some(Some(colour)) = forked.next() {
                out.push(colour);
                continue;
            }
            at(index, &mut input);
            if function.eval(&input, &mut values, Reading::Gs).is_err() {
                return Err("tint function evaluation fault".into());
            }
            let components: Vec<f64> = values.iter().map(|v| f64::from(*v)).collect();
            let plates = self
                .colors
                .plates(&self.alternate, &components, self.way)
                .map_err(Refused::NotReady)?;
            out.push(written(model, plates));
        }
        Ok(out)
    }
}

impl Colours for Direct<'_, '_> {
    fn colours(&mut self, count: usize, at: At<'_>) -> Result<Vec<[u16; 4]>, Refused> {
        Direct::colours(self, count, at)
    }

    fn lab(&mut self, colour: [f64; 4]) -> Result<[f64; 3], Refused> {
        let target = self.colors.target;
        let plates = colour.map(|v| {
            let c = (v / 65535.0) as f32;
            match target.model {
                Model::Cmyk => numbers::read_plate(c),
                // A gray or RGB component is read as the target group's value.
                _ => ifpdf_color::quant::unit(c),
            }
        });
        let lab = match &mut self.lab {
            Some(lab) => lab,
            empty => empty.insert(crate::mesh::Lab::new(target).map_err(Refused::NotReady)?),
        };
        lab.of(plates).map_err(Refused::NotReady)
    }

    fn charge(&mut self, colours: u64) -> Result<(), Refused> {
        self.work.spent = self.work.spent.saturating_add(colours);
        match self.work.spent > self.work.left {
            true => Err(Refused::Limit),
            false => Ok(()),
        }
    }

    fn threads(&self) -> usize {
        self.colors.threads
    }
}

/// A sample of a Separation or DeviceN `space` over a convertible alternate at the way
/// `way`: [`ONE_INPUT`] nodes for one input, otherwise the sizes of [`crate::tint::choose`].
/// `work` — the work left, and the work spent, also of a refusal.
pub(crate) fn sampled(
    colors: &mut Colors<'_>,
    space: &ColorSpace,
    way: Way,
    work: &mut Meter,
) -> Result<Sampled, Refused> {
    let (alternate, tint, n) = match space {
        ColorSpace::Separation {
            alternate, tint, ..
        } => (alternate, tint, 1),
        ColorSpace::DeviceN {
            alternate,
            tint,
            names,
            ..
        } => (alternate, tint, names.len()),
        _ => return Err("not a Separation or DeviceN space".into()),
    };
    sampled_parts(colors, alternate, tint, n, way, work)
}

/// [`sampled`] by the parts of a definition: the alternate, the tint function and the number
/// of its inputs (a definition the pass did not parse: `crate::inks`, an entry it does not
/// reach).
pub(crate) fn sampled_parts(
    colors: &mut Colors<'_>,
    alternate: &ColorSpace,
    tint: &Src,
    n: usize,
    way: Way,
    work: &mut Meter,
) -> Result<Sampled, Refused> {
    if n > 20 {
        return Err("DeviceN with more than 20 components".into());
    }
    if is_lab_icc(colors, alternate) {
        return Err("alternate ICCBased with Lab profile".into());
    }
    let node = match tint {
        Src::Value(value) => Node::Value(value.clone()),
        Src::Inline(object) => Node::Object(object.clone()),
    };
    let function = match colors.function(node) {
        FunctionRead::Function(function) => function,
        FunctionRead::Broken => return Err("tint function not readable".into()),
        FunctionRead::Limit(text) => return Err(Refused::NotReady(text)),
    };
    let outputs = alternate.components();
    if function.inputs() != n || function.outputs() != outputs {
        return Err("tint function inputs or outputs".into());
    }
    let alternate = Arc::new(alternate.clone());
    // The first evaluation of a function takes work of its own: [`Function::cost`] after it.
    let mut values = vec![0f32; outputs];
    let _ = function.eval(&vec![0f32; n], &mut values, Reading::Gs);
    let weight = 1 + function.cost() / UNITS_PER_COLOUR;
    let fork = colors.fork(&alternate, way, false);
    let written = colors.target.model.components();
    let mut direct = Direct {
        colors,
        function: &function,
        alternate,
        way,
        fork,
        lab: None,
        weight,
        work,
    };
    let table = if n == 1 {
        let data = direct.colours(ONE_INPUT, &|index, out| {
            for slot in out {
                *slot = (index as f64 / (ONE_INPUT - 1) as f64) as f32;
            }
        })?;
        crate::tint::Table {
            size: vec![ONE_INPUT as u32],
            data,
            ceiling: false,
        }
    } else {
        let lattice = crate::tint::lattice(outputs);
        crate::tint::choose(&mut direct, n, lattice, crate::tint::CEILING)?
    };
    let mut data = Vec::with_capacity(table.data.len() * written * 2);
    for colour in &table.data {
        for sample in colour.iter().take(written) {
            data.extend_from_slice(&sample.to_be_bytes());
        }
    }
    Ok(Sampled {
        size: table.size,
        outputs: written,
        domain: Vec::new(),
        data: data.into(),
        ceiling: table.ceiling,
    })
}

/// An ICCBased alternate with a Lab profile space (the render has it not ready).
fn is_lab_icc(colors: &mut Colors<'_>, alternate: &ColorSpace) -> bool {
    let ColorSpace::IccBased { profile, .. } = alternate else {
        return false;
    };
    let id = match profile {
        Src::Value(value) => value.id(),
        Src::Inline(object) => object.as_ref_id(),
    };
    id.is_some_and(|id| colors.is_lab_profile(id))
}

/// `override_embedded` with a CMYK target (as `Colors::plates`; another model —
/// [`converted_table`]): an ICCBased base N = 3, 4 — DeviceRGB, DeviceCMYK (the `sources` profiles); N =
/// 1 — a refusal (the link `sources.gray` into four colourants for an Indexed base is not ready).
/// `Ok(None)` — the base does not change.
fn overridden(
    colors: &Colors<'_>,
    base: &ColorSpace,
    hival: u8,
    lookup: &Src,
) -> Result<Option<Arc<ColorSpace>>, &'static str> {
    if !colors.target.override_embedded {
        return Ok(None);
    }
    let ColorSpace::IccBased { n, .. } = base else {
        return Ok(None);
    };
    let device = match n {
        1 => return Err("Indexed over ICC gray with override_embedded"),
        3 => ColorSpace::DeviceRGB,
        _ => ColorSpace::DeviceCMYK,
    };
    Ok(Some(Arc::new(ColorSpace::Indexed {
        base: Box::new(device),
        hival,
        lookup: lookup.clone(),
    })))
}

/// New values of the objects of composite spaces: Indexed — the base is the target's Device space
/// and the written table as a string (an ICC base = P — the table is the old one, T3; a base
/// Separation or DeviceN — by item 4, the table is the same); `[/Pattern base]` — the base by the
/// same rule; Separation and DeviceN — alternate the target's Device space, the function — a
/// reference to the new sample (an ICC alternate = P — the function is the old one). An indirect
/// array is edited in place under the same number (`objects`), a direct one — by a new value of the
/// entry. New functions — numbers from `next` in the order of the walk, an identical sample — one function (principle 3).
pub(crate) struct Rewrite<'a> {
    pub doc: &'a Document,
    pub tables: &'a [TableUse],
    pub functions: &'a [FunctionUse],
    /// The numbers in `tables` and in `functions`.
    index: [&'a UseIndex; 2],
    /// Indirect objects of spaces → the new value.
    pub objects: BTreeMap<ObjId, Object>,
    /// The number of the next new function.
    pub next: u32,
    /// New functions by number.
    pub added: Vec<(ObjId, Sampled)>,
    shared: BTreeMap<Sampled, ObjId>,
    /// The same by the address of the samples: those of a use are found without their bytes.
    known: BTreeMap<*const u8, ObjId>,
    /// The work of the comparisons not yet in the count of the run ([`Rewrite::count`]), and what
    /// is left for them.
    compared: u64,
    left: u64,
    /// Removed references: the old table streams, functions, bases and alternates.
    pub removed_refs: usize,
    pub indexed: usize,
    pub patterns: usize,
    pub separations: usize,
    pub device_n: usize,
    /// `/Colorants` entries rewritten as Separation.
    pub colorants: usize,
    /// The attributes, `/Colorants` and `/Process` objects gone through without a change of their
    /// own: what one more walk adds to `colorants`.
    unchanged: BTreeMap<(ObjId, Within), usize>,
    /// What the walks so far would add to `colorants` if they were gone through again.
    again: usize,
    /// The place of the space object being rewritten.
    pub at: Option<String>,
    /// `pdf.gs_reading` lines with their places: a tint read as an ink ([`Rewrite::read_as_inks`]).
    pub notes: BTreeMap<String, BTreeSet<String>>,
}

/// A dictionary inside a DeviceN space, by what is rewritten in it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Within {
    Attributes,
    Colorants,
    Process,
}

impl<'a> Rewrite<'a> {
    pub(crate) fn new(
        doc: &'a Document,
        tables: &'a [TableUse],
        functions: &'a [FunctionUse],
        index: [&'a UseIndex; 2],
        next: u32,
        left: u64,
    ) -> Rewrite<'a> {
        Rewrite {
            doc,
            tables,
            functions,
            index,
            objects: BTreeMap::new(),
            next,
            added: Vec::new(),
            shared: BTreeMap::new(),
            known: BTreeMap::new(),
            compared: 0,
            left,
            removed_refs: 0,
            indexed: 0,
            patterns: 0,
            separations: 0,
            device_n: 0,
            colorants: 0,
            unchanged: BTreeMap::new(),
            again: 0,
            at: None,
            notes: BTreeMap::new(),
        }
    }
}

impl Rewrite<'_> {
    /// The value `object` (direct or a reference) of the space `space`: a reference — an edit in
    /// place, the value is the same; a direct one — new. `Err` — the kind of the refusal
    /// `transform.not_ready`.
    pub(crate) fn value(
        &mut self,
        colors: &mut Colors<'_>,
        object: &Object,
        space: &ColorSpace,
    ) -> Result<Object, String> {
        let Object::Ref(id) = object else {
            return self.node(colors, object, space);
        };
        if !self.objects.contains_key(id) {
            let resolved = ifpdf_content::edit::resolve(self.doc, object)
                .map_err(|e| format!("{e:?}"))?
                .ok_or("color space object not found")?;
            let at = self.at.replace(format!("obj {} {}", id.num, id.r#gen));
            let new = self.node(colors, &resolved, space);
            self.at = at;
            self.objects.insert(*id, new?);
        }
        Ok(object.clone())
    }

    fn node(
        &mut self,
        colors: &mut Colors<'_>,
        object: &Object,
        space: &ColorSpace,
    ) -> Result<Object, String> {
        // The Device name of a base or alternate of the kind `kind`: `/DeviceGray` for a
        // grey replaced under `gray: KOnly`, else the target's.
        let model = colors.target.model;
        let device = |kind: Kind| Object::Name(Name::new(kind.device_name(model.device())));
        let Object::Array(items) = object else {
            return Err("color space object not an array".into());
        };
        let mut new = items.clone();
        let mismatch = || "color space object does not match its space".to_string();
        match (space, new.as_mut_slice()) {
            (ColorSpace::Indexed { base, lookup, .. }, [_, base_slot, _, table_slot]) => {
                match colors.kind(base) {
                    Kind::Object => {
                        let old = base_slot.clone();
                        *base_slot = self.value(colors, &old, base)?;
                    }
                    kind => {
                        if !kind.as_is() {
                            let table = self.table(lookup)?;
                            self.replace(table_slot, Object::Str(table));
                        }
                        self.replace(base_slot, device(kind));
                    }
                }
                self.indexed += 1;
            }
            (ColorSpace::Pattern { base: Some(base) }, [_, base_slot]) => {
                if matches!(
                    base.as_ref(),
                    ColorSpace::Indexed { .. }
                        | ColorSpace::Separation { .. }
                        | ColorSpace::DeviceN { .. }
                ) {
                    let old = base_slot.clone();
                    *base_slot = self.value(colors, &old, base)?;
                } else {
                    let kind = colors.kind(base);
                    self.replace(base_slot, device(kind));
                }
                self.patterns += 1;
            }
            (
                ColorSpace::Separation {
                    alternate, tint, ..
                },
                [_, _, alternate_slot, tint_slot],
            ) => {
                self.alternate(colors, alternate, tint, alternate_slot, tint_slot)?;
                self.separations += 1;
            }
            (
                ColorSpace::DeviceN {
                    names,
                    alternate,
                    tint,
                    attributes,
                    ..
                },
                [_, _, alternate_slot, tint_slot, rest @ ..],
            ) => {
                if converts(colors, alternate) {
                    self.alternate(colors, alternate, tint, alternate_slot, tint_slot)?;
                }
                if let (Some(Src::Value(value)), Some(slot)) = (attributes, rest.first_mut()) {
                    self.read_as_inks(colors, names, value);
                    self.in_place(colors, value, slot, Within::Attributes)?;
                }
                self.device_n += 1;
            }
            _ => return Err(mismatch()),
        }
        Ok(Object::Array(new))
    }

    /// Alternate → the target's Device space, function → a reference to the new sample (an ICC alternate = P —
    /// the function is the old one, T3).
    fn alternate(
        &mut self,
        colors: &mut Colors<'_>,
        alternate: &ColorSpace,
        tint: &Src,
        alternate_slot: &mut Object,
        tint_slot: &mut Object,
    ) -> Result<(), String> {
        let used = self.slot(tint).and_then(|slot| self.functions.get(slot));
        let result = used.map(|used| used.written().cloned().flatten());
        let kind = colors.kind(alternate);
        if result.is_none() && !kind.as_is() {
            return Err("tint function without a converted use".into());
        }
        // `Some(None)` — an ICC alternate = P (T3): the function is the old one.
        if let Some(Some(sampled)) = result {
            let id = self.function(sampled);
            self.replace(tint_slot, Object::Ref(id));
        }
        self.replace(
            alternate_slot,
            Object::Name(Name::new(kind.device_name(colors.target.model.device()))),
        );
        Ok(())
    }

    /// Adds the comparisons to the count `work` of the run; over `limit` the run ends, and what was
    /// written past it is not used.
    pub(crate) fn count(&mut self, work: &mut u64, limit: u64) -> Result<(), crate::Error> {
        *work = work.saturating_add(std::mem::take(&mut self.compared));
        self.left = limit.saturating_sub(*work);
        match *work > limit {
            true => Err(over("work")),
            false => Ok(()),
        }
    }

    /// Whether no new function has these samples; past the limit: `false`.
    fn is_new(&mut self, sampled: &Sampled) -> bool {
        let at = sampled.data.as_ptr();
        if self.known.contains_key(&at) {
            return false;
        }
        if !self.shared.is_empty() {
            self.compared = self.compared.saturating_add(sampled.compared());
            if self.compared > self.left {
                return false;
            }
        }
        let found = self.shared.get(sampled).copied();
        self.known.extend(found.map(|id| (at, id)));
        found.is_none()
    }

    /// The use of the function `tint`.
    fn slot(&mut self, tint: &Src) -> Option<usize> {
        let [_, index] = self.index;
        self.found(index, self.functions, tint)
    }

    /// The number of `src` in `uses`; what is compared counts. Past the limit: `None`.
    fn found<T>(&mut self, index: &UseIndex, uses: &[Uses<T>], src: &Src) -> Option<usize> {
        let mut compared = Compared::new(self.compared, self.left);
        let found = index.find(src, |i| uses.get(i).map(|used| &used.src), &mut compared);
        self.compared = compared.work;
        found
    }

    /// The tint functions of `space` that a version can change. The entries read count in the work
    /// of the comparisons.
    fn parts(&mut self, colors: &mut Colors<'_>, space: &ColorSpace) -> Vec<Part> {
        let (alternate, tint, attributes) = match space {
            ColorSpace::Separation {
                alternate, tint, ..
            } => (alternate, tint, None),
            ColorSpace::DeviceN {
                alternate,
                tint,
                attributes,
                ..
            } => (alternate, tint, attributes.as_ref()),
            _ => return Vec::new(),
        };
        let mut found = Vec::new();
        if converts(colors, alternate) {
            found.extend(self.slot(tint).map(|slot| (None, slot)));
        }
        let Some(Src::Value(attributes)) = attributes else {
            return found;
        };
        let read = |value: &Value, key: &[u8]| {
            let value = value.key(key)?;
            crate::attributes::resolved(self.doc, value)
        };
        let Some(colorants) = read(attributes, b"Colorants") else {
            return found;
        };
        let entries = colorants.dict().map_or(0, Dict::len) as u64;
        self.compared = self.compared.saturating_add(entries);
        for (name, _) in colorants.dict().into_iter().flat_map(Dict::iter) {
            crate::rows::steps(1);
            let entry = read(&colorants, name.as_bytes());
            let entry = entry.and_then(|entry| {
                crate::attributes::separation(self.doc, &entry, name.clone()).ok()
            });
            if let Some(ColorSpace::Separation {
                alternate, tint, ..
            }) = entry.as_ref().map(|entry| entry.space.as_ref())
                && converts(colors, alternate)
            {
                found.extend(self.slot(tint).map(|slot| (Some(name.clone()), slot)));
            }
        }
        found
    }

    /// The object behind `object`, as this run writes it.
    fn now(&self, object: &Object) -> Option<Object> {
        match object {
            Object::Ref(id) if self.objects.contains_key(id) => self.objects.get(id).cloned(),
            _ => read(self.doc, object),
        }
    }

    /// The attributes of the DeviceN array `items` for a version of their own; `old` is the array
    /// of the file.
    fn own_colorants(&self, items: &[Object], old: &[Object]) -> Option<OwnColorants> {
        let dict = |object: Option<Object>| match object? {
            Object::Dict(dict) => Some(dict),
            _ => None,
        };
        let attributes = dict(self.now(items.get(4)?))?;
        let colorants = dict(self.now(attributes.get(b"Colorants")?))?;
        let source = dict(read(self.doc, old.get(4)?))?;
        let source = dict(read(self.doc, source.get(b"Colorants")?))?;
        Some(OwnColorants {
            attributes,
            colorants,
            source,
        })
    }

    /// The number of the new function `sampled`: one per identical sample (principle 3). Samples
    /// not found by their address are compared, which counts ([`Rewrite::count`]); past the limit
    /// they are not, and the number names nothing.
    fn function(&mut self, sampled: Sampled) -> ObjId {
        let id = ObjId::new(self.next, 0);
        if !self.is_new(&sampled) {
            return (self.known.get(&sampled.data.as_ptr()).copied()).unwrap_or(id);
        }
        self.known.insert(sampled.data.as_ptr(), id);
        self.next += 1;
        self.shared.insert(sampled.clone(), id);
        self.added.push((id, sampled));
        id
    }

    /// Editing the value `value` in `slot` as `within`: a reference — the object in place under the
    /// same number (once), a direct one — in `slot`. The result — `slot` changed.
    fn in_place(
        &mut self,
        colors: &mut Colors<'_>,
        value: &Value,
        slot: &mut Object,
        within: Within,
    ) -> Result<bool, String> {
        let edit = match within {
            Within::Attributes => Self::attributes,
            Within::Colorants => Self::colorants,
            Within::Process => Self::process,
        };
        let Some(target) = crate::attributes::resolved(self.doc, value.clone()) else {
            return Ok(false);
        };
        let Object::Ref(id) = slot else {
            return edit(self, colors, &target, slot);
        };
        if self.objects.contains_key(id) {
            return Ok(false);
        }
        if let Some(more) = self.unchanged.get(&(*id, within)) {
            self.colorants += more;
            self.again += more;
            return Ok(false);
        }
        let Some(mut object) = target.object().cloned() else {
            return Ok(false);
        };
        let before = self.again;
        if edit(self, colors, &target, &mut object)? {
            self.again = before;
            self.objects.insert(*id, object);
        } else {
            self.unchanged.insert((*id, within), self.again - before);
        }
        Ok(false)
    }

    /// The space of the `/Process` of DeviceN attributes.
    fn process_space(&self, value: &Value) -> Option<ColorSpace> {
        let read = |value: &Value, key: &[u8]| {
            let value = value.key(key)?;
            crate::attributes::resolved(self.doc, value)
        };
        let space = read(&read(value, b"Process")?, b"ColorSpace")?;
        Some(crate::attributes::simple(self.doc, &space).ok()?.0)
    }

    /// An NChannel space with a CMYK `/Process` of another profile, removed, that names a component
    /// of the space: by the standard its tint is a value of that profile, as an ink of a DeviceN it
    /// goes to the plate as it is.
    fn read_as_inks(&mut self, colors: &mut Colors<'_>, names: &[Name], value: &Value) {
        let of = |value: &Value, key: &[u8]| {
            let value = value.key(key)?;
            crate::attributes::resolved(self.doc, value)
        };
        let is =
            |object: Option<&Object>, name: &[u8]| object.and_then(Object::as_name) == Some(name);
        let nchannel = of(value, b"Subtype").is_some_and(|kind| is(kind.object(), b"NChannel"));
        let space = self.process_space(value).filter(|_| nchannel);
        if colors.target.model != Model::Cmyk
            || !space.is_some_and(|space| space.components() == 4 && colors.drops_process(&space))
        {
            return;
        }
        let components = of(value, b"Process").and_then(|process| of(&process, b"Components"));
        let Some(components) = components else {
            return;
        };
        let process: BTreeSet<Name> = (0..4)
            .filter_map(|at| crate::attributes::resolved(self.doc, components.item(at)?))
            .filter_map(|name| {
                Some(ifpdf_content::ink_name(&Name::new(
                    name.object()?.as_name()?,
                )))
            })
            .collect();
        let tokens = |names: &mut dyn Iterator<Item = &Name>| {
            names
                .map(|name| name_token(name.as_bytes()))
                .collect::<Vec<_>>()
                .join(" ")
        };
        let read = tokens(&mut names.iter().filter(|name| process.contains(name)));
        if read.is_empty() {
            return;
        }
        let text = format!(
            "NChannel space [{}] with a CMYK /Process of another profile: the tint of {read} is a \
             value of that profile (ISO 32000-2, 8.6.6.5); written as an ink of a DeviceN space",
            tokens(&mut names.iter())
        );
        self.notes.entry(text).or_default().extend(self.at.clone());
    }

    /// DeviceN attributes: `/Colorants` and `/Process`; a `/Process` of another space is removed
    /// and the space is written as a DeviceN (`/Process` and `/Subtype` are optional, ISO 32000-2
    /// Table 70).
    fn attributes(
        &mut self,
        colors: &mut Colors<'_>,
        value: &Value,
        object: &mut Object,
    ) -> Result<bool, String> {
        let Object::Dict(dict) = object else {
            return Ok(false);
        };
        let mut changed = false;
        let process = self.process_space(value);
        if process.is_some_and(|space| colors.drops_process(&space)) {
            if dict.get(b"Process").is_some_and(contains_ref) {
                self.removed_refs += 1;
            }
            dict.remove(b"Process");
            if let Some(mut subtype) = dict.get(b"Subtype").cloned() {
                self.replace(&mut subtype, Object::Name(Name::new(&b"DeviceN"[..])));
                dict.insert(Name::new(&b"Subtype"[..]), subtype);
            }
            changed = true;
        }
        for (key, within) in [
            (&b"Colorants"[..], Within::Colorants),
            (&b"Process"[..], Within::Process),
        ] {
            let (Some(inner), Some(mut slot)) = (value.key(key), dict.get(key).cloned()) else {
                continue;
            };
            if self.in_place(colors, &inner, &mut slot, within)? {
                dict.insert(Name::new(key), slot);
                changed = true;
            }
        }
        Ok(changed)
    }

    /// `/Colorants`: an entry whose function the pass converted (`FunctionUse` by the `Src` of the
    /// function) — as Separation (a reference — in place); the others are not touched.
    fn colorants(
        &mut self,
        colors: &mut Colors<'_>,
        value: &Value,
        object: &mut Object,
    ) -> Result<bool, String> {
        let Object::Dict(dict) = object else {
            return Ok(false);
        };
        let names: Vec<Name> = dict.iter().map(|(name, _)| name.clone()).collect();
        let mut changed = false;
        for name in names {
            crate::rows::steps(1);
            let Some(entry) = value
                .key(name.as_bytes())
                .and_then(|v| crate::attributes::resolved(self.doc, v))
            else {
                continue;
            };
            let Ok(colorant) = crate::attributes::separation(self.doc, &entry, name.clone()) else {
                continue;
            };
            let ColorSpace::Separation {
                tint, alternate, ..
            } = colorant.space.as_ref()
            else {
                continue;
            };
            // The alternate of an entry that is not converted (the target's, special) — the entry as
            // is (T4), even if the pass saw its function at another space.
            if !converts(colors, alternate) || self.slot(tint).is_none() {
                continue;
            }
            let Some(slot) = dict.get(name.as_bytes()).cloned() else {
                continue;
            };
            let separations = self.separations;
            let new = self.value(colors, &slot, &colorant.space)?;
            self.separations = separations;
            self.colorants += 1;
            match slot {
                Object::Ref(_) => self.again += 1,
                _ => {
                    dict.insert(name, new);
                    changed = true;
                }
            }
        }
        Ok(changed)
    }

    /// `/Process` that stays ([`Colors::drops_process`]): `/ColorSpace` ICC = P → the target's
    /// Device space (T3); the target's Device space — as is.
    fn process(
        &mut self,
        colors: &mut Colors<'_>,
        value: &Value,
        object: &mut Object,
    ) -> Result<bool, String> {
        let Object::Dict(dict) = object else {
            return Ok(false);
        };
        let Some(space) = value
            .key(b"ColorSpace")
            .and_then(|v| crate::attributes::resolved(self.doc, v))
        else {
            return Ok(false);
        };
        let Ok((space, _)) = crate::attributes::simple(self.doc, &space) else {
            return Ok(false);
        };
        if colors.kind(&space) != Kind::Identity {
            return Ok(false);
        }
        let Some(mut slot) = dict.get(b"ColorSpace").cloned() else {
            return Ok(false);
        };
        self.replace(
            &mut slot,
            Object::Name(Name::new(colors.target.model.device())),
        );
        dict.insert(Name::new(&b"ColorSpace"[..]), slot);
        Ok(true)
    }

    /// The written table of an Indexed object (the `Src` of the table, T9): one result — its bytes.
    fn table(&mut self, lookup: &Src) -> Result<Vec<u8>, String> {
        let [index, _] = self.index;
        self.found(index, self.tables, lookup)
            .and_then(|slot| self.tables.get(slot))
            .and_then(|used| used.results().iter().next().cloned().flatten())
            .ok_or_else(|| "Indexed table without a converted use".into())
    }

    fn replace(&mut self, slot: &mut Object, new: Object) {
        if contains_ref(slot) {
            self.removed_refs += 1;
        }
        *slot = new;
    }
}

/// Whether the `alternate` of a Separation or DeviceN is written anew, with its tint function.
fn converts(colors: &mut Colors<'_>, alternate: &ColorSpace) -> bool {
    matches!(
        colors.kind(alternate),
        Kind::Translate | Kind::Identity | Kind::GrayDevice
    )
}

/// The kind of the refusal of one space painted with several results that no version separates.
pub(crate) const FUNCTIONS_DIFFER: &str = "different tint functions across calls";

/// What [`wanted`] found.
#[derive(Default)]
pub(crate) struct Wanted {
    /// The `cs`/`CS` settings whose space needs another tint function than the one written in
    /// place, its own or one of its `/Colorants`: the number of the result by the use, for
    /// every use that the setting painted.
    pub settings: BTreeMap<SetKey, BTreeMap<usize, usize>>,
    /// The results by number (`None`: the source function).
    results: Vec<Option<Sampled>>,
    /// Per use of a tint function: the number written in place, the numbers of all its results.
    uses: Vec<(Option<usize>, BTreeSet<usize>)>,
}

type Numbered = (Vec<Option<Sampled>>, Vec<Vec<usize>>);

/// The distinct results of `functions` in their order, and per function the number of each result
/// of its cache: a place in that order, so sets and names by number sort as by the samples and
/// compare no bytes. Each sample is compared here once, and its length counts against `limit`.
fn numbered(
    functions: &[FunctionUse],
    work: &mut u64,
    limit: u64,
) -> Result<Numbered, crate::Error> {
    let mut found: BTreeMap<&Option<Sampled>, usize> = BTreeMap::new();
    let mut numbers = Vec::new();
    for used in functions {
        let mut of = Vec::new();
        for (_, _, result) in &used.cache {
            let length = result.as_ref().map_or(0, |sampled| sampled.data.len());
            *work = work.saturating_add(length as u64);
            if *work > limit {
                return Err(over("work"));
            }
            let next = found.len();
            of.push(*found.entry(result).or_insert(next));
        }
        numbers.push(of);
    }
    let order: BTreeMap<usize, usize> = found.values().copied().zip(0..).collect();
    for number in numbers.iter_mut().flatten() {
        *number = order.get(number).copied().unwrap_or_default();
    }
    Ok((found.into_keys().cloned().collect(), numbers))
}

pub(crate) fn over(what: &str) -> crate::Error {
    crate::Error::new(crate::code::LIMIT, format!("{what} limit exceeded"))
}

/// For each tint function with several results the one written in place ([`Uses::base`]) and the
/// settings that need a version. Refused (`transform.context`): a setting that needs one and has
/// two results of one function, and two results among the uses without a setting.
///
/// [`Uses::base`]: crate::pass::Uses::base
pub(crate) fn wanted(
    colors: &mut Colors<'_>,
    out: &mut Collected,
    limit: u64,
) -> Result<Wanted, crate::Error> {
    if out.functions.iter().all(|used| used.results().len() < 2) {
        return Ok(Wanted::default());
    }
    let mut functions = std::mem::take(&mut out.functions);
    let (results, numbers) = numbered(&functions, &mut out.work, limit)?;
    let mut wanted = Wanted {
        results,
        ..Wanted::default()
    };
    let mut needed: BTreeSet<SetKey> = BTreeSet::new();
    let device = colors.target.model.device();
    for (used, numbers) in functions.iter_mut().zip(&numbers) {
        let of = |results: &BTreeMap<usize, BTreeSet<String>>| -> BTreeSet<usize> {
            let found = results.keys().filter_map(|index| numbers.get(*index));
            found.copied().collect()
        };
        // Without a painting the results are those of the selections, the whole cache.
        let all: BTreeSet<usize> = if used.painters.is_empty() {
            numbers.iter().copied().collect()
        } else {
            used.painters.values().flat_map(of).collect()
        };
        let first = all.first().copied();
        if all.len() < 2 {
            wanted.uses.push((first, all));
            continue;
        }
        // One array holds one alternate: a grey written `/DeviceGray` under `gray: KOnly` beside
        // one converted to the target's space cannot share a function.
        let names: BTreeSet<&[u8]> = used
            .cache
            .iter()
            .filter_map(|(_, space, _)| match space.as_ref() {
                ColorSpace::Separation { alternate, .. }
                | ColorSpace::DeviceN { alternate, .. } => {
                    Some(colors.kind(alternate).device_name(device))
                }
                _ => None,
            })
            .collect();
        let others = used.painters.get(&None);
        let other = others.map(of).unwrap_or_default();
        if names.len() > 1 || other.len() > 1 {
            let places: BTreeSet<String> = match others {
                Some(results) if names.len() < 2 => results.values().flatten().cloned().collect(),
                _ => used.places.clone(),
            };
            out.refuse_all(
                crate::code::CONTEXT,
                FUNCTIONS_DIFFER,
                places,
                used.units.clone(),
            );
            wanted.uses.push((first, all));
            continue;
        }
        let settings: Vec<(SetKey, BTreeSet<usize>)> = used
            .painters
            .iter()
            .filter_map(|(key, results)| Some(((*key)?, of(results))))
            .collect();
        let base = other.into_iter().next().or_else(|| {
            let mut counts: BTreeMap<usize, usize> = BTreeMap::new();
            for result in settings.iter().flat_map(|(_, results)| results) {
                *counts.entry(*result).or_default() += 1;
            }
            // The most settings; a tie: the first by the order of the results.
            let count = |result: &usize| counts.get(result).copied().unwrap_or(0);
            let best = all.iter().map(count).max()?;
            all.iter().find(|result| count(result) == best).copied()
        });
        for (key, results) in settings {
            if results.iter().any(|result| Some(*result) != base) {
                needed.insert(key);
            }
        }
        used.base = base.and_then(|base| wanted.results.get(base).cloned());
        wanted.uses.push((base, all));
    }
    // What such a setting found in every function it painted: the functions of a space with
    // `/Colorants`, of the spaces of its other dictionaries. Per function the places of the
    // settings with two results: its units are read once.
    let mut refused: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
    for (slot, (used, numbers)) in functions.iter().zip(&numbers).enumerate() {
        for (key, results) in &used.painters {
            let Some(key) = key.filter(|key| needed.contains(key)) else {
                continue;
            };
            let found: BTreeSet<usize> = results
                .keys()
                .filter_map(|index| numbers.get(*index).copied())
                .collect();
            if found.len() > 1 {
                let places = results.values().flatten().cloned();
                refused.entry(slot).or_default().extend(places);
            } else if let Some(number) = found.first() {
                let results = wanted.settings.entry(key).or_default();
                results.insert(slot, *number);
            }
        }
    }
    for (slot, places) in refused {
        let units = functions.get(slot).map(|used| used.units.clone());
        out.refuse_all(
            crate::code::CONTEXT,
            FUNCTIONS_DIFFER,
            places,
            units.unwrap_or_default(),
        );
    }
    out.functions = functions;
    Ok(wanted)
}

/// Versions of colour spaces: a new array, entry and operand for each `cs`/`CS` of
/// [`Wanted`].
#[derive(Default)]
pub(crate) struct Versions {
    /// The new arrays, numbered by [`Versions::number`].
    pub arrays: Vec<Object>,
    pub first: u32,
    /// The new `/ColorSpace` entries.
    entries: BTreeMap<ResEntry, Version>,
    pub settings: BTreeMap<Span, Vec<u8>>,
    /// New bytes without the functions.
    pub bytes: usize,
}

/// What a new entry names: an array of [`Versions::arrays`], or the space that the old entry
/// names, where the wanted function is written in place.
enum Version {
    New(usize),
    Same(Object),
}

/// The counted size of one new object or entry, as for the DeviceN of `OPM 1`.
pub(crate) const ENTRY: usize = 256;

/// The counted size of a value.
pub(crate) fn weight(object: &Object) -> usize {
    weight_all(vec![object])
}

/// As [`weight`], of a dictionary.
pub(crate) fn weight_of(dict: &Dict) -> usize {
    let mut values = Vec::new();
    size_of::<Dict>()
        .saturating_add(keys(dict, &mut values))
        .saturating_add(weight_all(values))
}

/// The size of the keys of `dict`; its values go to `left`.
fn keys<'o>(dict: &'o Dict, left: &mut Vec<&'o Object>) -> usize {
    let mut keys = 0usize;
    for (key, value) in dict.iter() {
        keys = keys.saturating_add(size_of::<Name>() + key.as_bytes().len());
        left.push(value);
    }
    keys
}

fn weight_all(mut left: Vec<&Object>) -> usize {
    let mut total = 0usize;
    while let Some(object) = left.pop() {
        let text = match object {
            Object::Array(items) => {
                left.extend(items);
                0
            }
            Object::Dict(dict) => keys(dict, &mut left),
            Object::Str(text) => text.len(),
            Object::Name(name) => name.as_bytes().len(),
            _ => 0,
        };
        total = total.saturating_add(size_of::<Object>().saturating_add(text));
    }
    total
}

/// The object behind `object` in the file.
fn read(doc: &Document, object: &Object) -> Option<Object> {
    let found = ifpdf_content::edit::resolve(doc, object).ok()??;
    Some(found.clone())
}

/// The attributes of one version: a dictionary of its own, with its own `/Colorants`. A reader
/// may build an ink from an entry there (ISO 32000-2, 8.6.6.5), so it has the function of the
/// way of the version.
struct OwnColorants {
    attributes: Dict,
    colorants: Dict,
    /// `/Colorants` of the file.
    source: Dict,
}

impl OwnColorants {
    /// The counted size, the entries `names` as arrays of their own.
    fn weight<'n>(&self, rewrite: &Rewrite<'_>, names: impl Iterator<Item = &'n Name>) -> usize {
        let entries = names
            .filter_map(|name| rewrite.now(self.colorants.get(name.as_bytes())?))
            .map(|entry| weight(&entry));
        [&self.attributes, &self.colorants]
            .map(|dict| weight(&Object::Dict(dict.clone())))
            .into_iter()
            .chain(entries)
            .fold(ENTRY, usize::saturating_add)
    }

    /// The entry `name` with the function `tint` (`None`: that of the file).
    fn set(&mut self, rewrite: &Rewrite<'_>, name: &Name, tint: Option<Object>) {
        let entry = self.colorants.get(name.as_bytes());
        let Some(Object::Array(mut entry)) = entry.and_then(|entry| rewrite.now(entry)) else {
            return;
        };
        let source = || match read(rewrite.doc, self.source.get(name.as_bytes())?)? {
            Object::Array(items) => items.get(3).cloned(),
            _ => None,
        };
        if let (Some(tint), Some(slot)) = (tint.or_else(source), entry.get_mut(3)) {
            *slot = tint;
        }
        self.colorants.insert(name.clone(), Object::Array(entry));
    }

    fn attributes(mut self) -> Object {
        let colorants = Object::Dict(self.colorants);
        self.attributes.insert(Name::new("Colorants"), colorants);
        Object::Dict(self.attributes)
    }
}

/// What a setting wants, as the key of a name: one number for all functions, whichever they are, or
/// the number of each.
type NameKey = Vec<(Option<usize>, usize)>;

fn name_key(wanted: &BTreeMap<usize, usize>) -> NameKey {
    let numbers: BTreeSet<usize> = wanted.values().copied().collect();
    match (numbers.first(), numbers.len()) {
        (Some(number), 1) => vec![(None, *number)],
        _ => wanted.iter().map(|(slot, n)| (Some(*slot), *n)).collect(),
    }
}

/// A tint function of a space that a version can change: that of the space itself (`None`) or of
/// the entry of `/Colorants` with this name, and its use.
type Part = (Option<Name>, usize);

impl Versions {
    /// Builds the versions after the spaces are rewritten: `spaces` — the entries of
    /// [`Collected::spaces`], `edits` — the new values of the direct ones. Names: the smallest
    /// free `/CV<n>`, one per name in the file and function, so that a `cs` that ran with several
    /// dictionaries needs one operand. Every array, entry and operator counts against
    /// `limits.memory` before it is built, every entry of a setting and every search for its
    /// function against `limits.work`.
    pub(crate) fn build(
        colors: &mut Colors<'_>,
        rewrite: &mut Rewrite<'_>,
        out: &mut Collected,
        wanted: Wanted,
        spaces: &BTreeMap<ResEntry, SpaceEntry>,
        edits: &BTreeMap<ResEntry, Option<Object>>,
        limits: &crate::Limits,
    ) -> Result<Versions, crate::Error> {
        let mut versions = Versions::default();
        if wanted.settings.is_empty() {
            return Ok(versions);
        }
        let mut taken = out.cs_names.clone();
        let mut dicts: BTreeSet<ResDict> = BTreeSet::new();
        let mut read: BTreeSet<ObjId> = BTreeSet::new();
        let mut names: BTreeMap<(Name, NameKey), Vec<u8>> = BTreeMap::new();
        for (key, results) in &wanted.settings {
            let named = name_key(results);
            for (dict, name) in out.settings.get(key).into_iter().flat_map(|s| &s.entries) {
                out.work = out.work.saturating_add(1);
                names.entry((name.clone(), named.clone())).or_default();
                if dicts.insert(*dict) {
                    let (doc, places) = (rewrite.doc, &colors.places);
                    let found =
                        crate::run::colorspace_names(doc, places, *dict, &mut read, &mut taken);
                    out.work = out.work.saturating_add(found as u64);
                }
                if out.work > limits.work {
                    return Err(over("work"));
                }
            }
        }
        let mut free = (0u32..)
            .map(|n| format!("CV{n}").into_bytes())
            .filter(|name| !taken.contains(name));
        for name in names.values_mut() {
            *name = free.next().unwrap_or_default();
        }
        // A version by its space object (a direct space: its entry) and the numbers of its functions.
        type Of = Result<ObjId, ResEntry>;
        let mut parts: BTreeMap<Of, Vec<Part>> = BTreeMap::new();
        let mut made: BTreeMap<(Of, Vec<Option<usize>>), usize> = BTreeMap::new();
        let mut written_as: BTreeMap<usize, ObjId> = BTreeMap::new();
        let mut functions: usize = rewrite.added.iter().map(|(_, s)| s.data.len()).sum();
        for (key, results) in &wanted.settings {
            let named = name_key(results);
            let Some(setting) = out.settings.get(key) else {
                continue;
            };
            let mut operator = Vec::new();
            for entry in &setting.entries {
                let (Some(name), Some((id, value))) = (
                    names.get(&(entry.1.clone(), named.clone())),
                    out.values.get(entry),
                ) else {
                    continue;
                };
                let cs = if setting.fill { "cs" } else { "CS" };
                operator = [b"/", name.as_slice(), b" ", cs.as_bytes()].concat();
                let new = (entry.0, Name::new(name.as_slice()));
                if versions.entries.contains_key(&new) {
                    continue;
                }
                versions.bytes = versions.bytes.saturating_add(ENTRY);
                out.work = out.work.saturating_add(1);
                if out.work > limits.work {
                    return Err(over("work"));
                }
                let of = id.ok_or_else(|| entry.clone());
                let parts = match parts.entry(of.clone()) {
                    std::collections::btree_map::Entry::Occupied(found) => found.into_mut(),
                    std::collections::btree_map::Entry::Vacant(slot) => {
                        let space = spaces.get(entry).map(|(_, _, space)| space.as_ref());
                        let found = space.map_or_else(Vec::new, |s| rewrite.parts(colors, s));
                        rewrite.count(&mut out.work, limits.work)?;
                        let held = found.iter().map(|(name, _)| {
                            size_of::<Part>() + name.as_ref().map_or(0, |n| n.as_bytes().len())
                        });
                        versions.bytes = versions.bytes.saturating_add(held.sum());
                        slot.insert(found)
                    }
                };
                if out.work > limits.work {
                    return Err(over("work"));
                }
                // The functions that differ from those written in place.
                let differ: Vec<Option<usize>> = parts
                    .iter()
                    .map(|(_, slot)| {
                        let number = results.get(slot)?;
                        let (written, all) = wanted.uses.get(*slot)?;
                        (*written != Some(*number) && all.contains(number)).then_some(*number)
                    })
                    .collect();
                let version = differ.iter().any(Option::is_some);
                let written = match id {
                    Some(id) => rewrite.objects.get(id),
                    None => edits.get(entry).and_then(Option::as_ref),
                };
                if !version {
                    let same = id.map(Object::Ref);
                    let same = same.as_ref().or(written).unwrap_or(value);
                    versions.bytes = versions.bytes.saturating_add(weight(same));
                    if functions.saturating_add(versions.bytes) > limits.memory {
                        return Err(over("memory"));
                    }
                    let same = Version::Same(same.clone());
                    versions.entries.insert(new, same);
                    continue;
                }
                let of = (of, differ);
                let index = match made.get(&of) {
                    Some(index) => *index,
                    None => {
                        // Not rewritten: refused already.
                        let (Some(array @ Object::Array(items)), Object::Array(old)) =
                            (written, value.as_ref())
                        else {
                            continue;
                        };
                        let mut items = items.clone();
                        versions.bytes = versions.bytes.saturating_add(ENTRY + weight(array));
                        let changed: Vec<(&Option<Name>, usize)> = parts
                            .iter()
                            .zip(&of.1)
                            .filter_map(|((name, _), number)| Some((name, (*number)?)))
                            .collect();
                        // Entries as written in place serve the version too.
                        let mut colorants = None;
                        if changed.iter().any(|(name, _)| name.is_some()) {
                            colorants = rewrite.own_colorants(&items, old);
                            let names = changed.iter().filter_map(|(name, _)| name.as_ref());
                            let held =
                                (colorants.as_ref()).map_or(0, |own| own.weight(rewrite, names));
                            versions.bytes = versions.bytes.saturating_add(held);
                        }
                        for (name, number) in changed {
                            let sampled = wanted.results.get(number).and_then(Option::as_ref);
                            let known = written_as.get(&number).copied();
                            if let (Some(sampled), None) = (sampled, known)
                                && rewrite.is_new(sampled)
                            {
                                functions = functions.saturating_add(sampled.data.len());
                            }
                            rewrite.count(&mut out.work, limits.work)?;
                            if functions.saturating_add(versions.bytes) > limits.memory {
                                return Err(over("memory"));
                            }
                            let tint = sampled.map(|sampled| {
                                let id = known.unwrap_or_else(|| rewrite.function(sampled.clone()));
                                written_as.insert(number, id);
                                Object::Ref(id)
                            });
                            rewrite.count(&mut out.work, limits.work)?;
                            match (name, colorants.as_mut()) {
                                (None, _) => {
                                    let tint = tint.or_else(|| old.get(3).cloned());
                                    if let (Some(slot), Some(tint)) = (items.get_mut(3), tint) {
                                        *slot = tint;
                                    }
                                }
                                (Some(name), Some(own)) => own.set(rewrite, name, tint),
                                (Some(_), None) => {}
                            }
                        }
                        if let (Some(slot), Some(own)) = (items.get_mut(4), colorants) {
                            *slot = own.attributes();
                        }
                        versions.arrays.push(Object::Array(items));
                        made.insert(of, versions.arrays.len() - 1);
                        versions.arrays.len() - 1
                    }
                };
                versions.entries.insert(new, Version::New(index));
            }
            versions.bytes = versions.bytes.saturating_add(operator.len());
            if functions.saturating_add(versions.bytes) > limits.memory {
                return Err(over("memory"));
            }
            versions.settings.insert(setting.span, operator);
        }
        Ok(versions)
    }

    /// Numbers the arrays from `next`, after every new function; the new entries.
    pub(crate) fn number(&mut self, next: &mut u32) -> BTreeMap<ResEntry, Option<Object>> {
        self.first = *next;
        *next = next.saturating_add(u32::try_from(self.arrays.len()).unwrap_or(u32::MAX));
        std::mem::take(&mut self.entries)
            .into_iter()
            .map(|(entry, version)| {
                let value = match version {
                    Version::New(index) => Object::Ref(ObjId::new(
                        self.first
                            .saturating_add(u32::try_from(index).unwrap_or(u32::MAX)),
                        0,
                    )),
                    Version::Same(object) => object,
                };
                (entry, Some(value))
            })
            .collect()
    }
}
