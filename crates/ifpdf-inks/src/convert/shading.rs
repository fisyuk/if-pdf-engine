//! Shadings: `/ColorSpace` → the alternate, `/Function` → a composition of f and g by one type 4
//! program or a sampled function (g or f of type 0, brace depth over 10) — by the pieces of the
//! junction of f, a type 0 function with 1 024 samples of 16 bits, assembled by the junction with
//! the former `/Bounds`; `/Background` — converted. Under overprint — a DeviceN of process inks not
//! identically equal to zero (by the kind of functions; for a sampled one — by the output table). A
//! mesh without `/Function` in Separation — `/Function` = g. Each function evaluation — the
//! `function_ops` budget and the edit cache ([`super::Values`]).
//!
use std::rc::Rc;

use ifpdf_color::function::Function;
use ifpdf_model::{Body, Dict, Name, ObjId, Object};

use super::{Conv, Converter, Error, Found, ImageSpace, OverprintZero, Part};
use crate::function::{self, FSpec, Fail, GSpec, MixPart, Shape};
use crate::walk::Step;

/// A shading for interpreter events: an object or a direct dictionary record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ShadingKey {
    Id(ObjId),
    /// The number of the record ([`super::Tally`]).
    Direct(u32),
}

/// A shading with a converted space before the overprint decision.
pub(crate) struct ShadingTr {
    pub(crate) key: ShadingKey,
    holder: ObjId,
    path: Vec<Step>,
    /// The output is DeviceCMYK (overprint is decided by the interpreter).
    pub(crate) cmyk: bool,
    indexed: bool,
    space: Rc<Object>,
    ranges: Vec<(f32, f32)>,
    /// The clamp of the conversion ([`super::Out::clamp`]): the `/Range` of a composed program.
    clamp: Option<Vec<(f32, f32)>>,
    /// The values go through the colour step ([`super::Out::step`]), which no program holds.
    step: bool,
    domain: [f32; 2],
    conv: Rc<Conv>,
    /// The `/Function` record of a shading (a reference or a direct value): the composition key.
    f_key: Vec<u8>,
    f: FSpec,
    fns: Vec<Rc<Function>>,
    g: Option<Rc<GSpec>>,
    /// A mesh without `/Function` (Separation): the record g.
    mesh_g: Option<Object>,
    background: Option<Vec<f32>>,
    /// Indexed over the DeviceN of the trace (item 7, decision 3): the mask of the base.
    wrap: Option<u8>,
}

/// A new shading function. `slot` — the number of the new function: shadings with shared f, g,
/// domain and mask share one object (principle 3).
#[derive(Clone, Debug)]
pub(crate) enum NewFunction {
    Keep,
    Object(Object),
    Calc {
        slot: usize,
        domain: [f32; 2],
        range: Vec<(f32, f32)>,
        program: Rc<Vec<u8>>,
    },
    Sampled {
        slot: usize,
        domain: [f32; 2],
        range: Vec<(f32, f32)>,
        bounds: Vec<f32>,
        pieces: Rc<Vec<Piece>>,
    },
}

/// Composition key: the record of f, the conversion of g ([`Conv::key`]), the domain.
pub(crate) type ComposeKey = (Vec<u8>, u64, [u32; 2]);

/// Composition of f and g of one key: a program or a sampled function, the process inks not
/// identically equal to zero (by the kind of functions or by the samples), and whether there is an
/// 'unknown'.
pub(crate) struct Composed {
    result: Result<function::Writer, (Vec<f32>, Vec<Piece>)>,
}

impl NewFunction {
    /// Number of the new function.
    pub(crate) fn slot(&self) -> Option<usize> {
        match self {
            NewFunction::Calc { slot, .. } | NewFunction::Sampled { slot, .. } => Some(*slot),
            _ => None,
        }
    }
}

/// A piece of a sampled function: a table of 1 024 samples on [lo, hi] or a constant (an empty
/// piece).
#[derive(Clone, Debug)]
pub(crate) struct Piece {
    lo: f32,
    hi: f32,
    /// Samples by components, 16 bit; for a constant — one point.
    values: Vec<u16>,
    constant: bool,
}

/// Shading edit: holder, path to the dictionary, new `/ColorSpace`, `/Function`, `/Background`.
#[derive(Clone, Debug)]
pub(crate) struct ShadingEdit {
    pub(crate) holder: ObjId,
    pub(crate) path: Vec<Step>,
    pub(crate) space: ImageSpace,
    pub(crate) function: NewFunction,
    pub(crate) background: Option<Object>,
}

const SAMPLES: usize = 1024;

fn pairs(ranges: &[(f32, f32)]) -> Object {
    Object::Array(
        ranges
            .iter()
            .flat_map(|(lo, hi)| [super::real(*lo), super::real(*hi)])
            .collect(),
    )
}

fn reals(values: impl IntoIterator<Item = f32>) -> Object {
    Object::Array(values.into_iter().map(super::real).collect())
}

impl NewFunction {
    /// Record: new streams — through `add`; the `/Function` value or `None` (the former one).
    pub(crate) fn write<E>(
        &self,
        add: &mut dyn FnMut(Dict, Vec<u8>) -> Result<ObjId, E>,
    ) -> Result<Option<Object>, E> {
        let dict = |ty: i64, domain: [f32; 2], range: &[(f32, f32)]| {
            let mut dict = Dict::default();
            dict.insert(Name::new("FunctionType"), Object::Int(ty));
            dict.insert(Name::new("Domain"), reals(domain));
            dict.insert(Name::new("Range"), pairs(range));
            dict
        };
        match self {
            NewFunction::Keep => Ok(None),
            NewFunction::Object(object) => Ok(Some(object.clone())),
            NewFunction::Calc {
                domain,
                range,
                program,
                ..
            } => {
                let id = add(dict(4, *domain, range), program.to_vec())?;
                Ok(Some(Object::Ref(id)))
            }
            NewFunction::Sampled {
                domain,
                range,
                bounds,
                pieces,
                ..
            } => {
                let mut functions = Vec::new();
                let mut encode = Vec::new();
                for piece in pieces.iter() {
                    if piece.constant {
                        let values: Vec<f32> = piece
                            .values
                            .iter()
                            .zip(range)
                            .map(|(q, (lo, hi))| lo + f32::from(*q) * (hi - lo) / 65535.0)
                            .collect();
                        let mut d = dict(2, [0.0, 1.0], range);
                        d.insert(Name::new("C0"), reals(values.iter().copied()));
                        d.insert(Name::new("C1"), reals(values));
                        d.insert(Name::new("N"), Object::Int(1));
                        functions.push(Object::Dict(d));
                        encode.extend([0.0, 0.0]);
                        continue;
                    }
                    let mut d = dict(0, [piece.lo, piece.hi], range);
                    d.insert(
                        Name::new("Size"),
                        Object::Array(vec![Object::Int(SAMPLES as i64)]),
                    );
                    d.insert(Name::new("BitsPerSample"), Object::Int(16));
                    d.insert(
                        Name::new("Encode"),
                        Object::Array(vec![Object::Int(0), Object::Int(SAMPLES as i64 - 1)]),
                    );
                    d.insert(Name::new("Decode"), pairs(range));
                    let mut data = Vec::with_capacity(piece.values.len() * 2);
                    for value in &piece.values {
                        data.extend_from_slice(&value.to_be_bytes());
                    }
                    functions.push(Object::Ref(add(d, data)?));
                    encode.extend([piece.lo, piece.hi]);
                }
                if let ([only], false) = (functions.as_slice(), pieces.len() > 1) {
                    return Ok(Some(only.clone()));
                }
                let mut d = Dict::default();
                d.insert(Name::new("FunctionType"), Object::Int(3));
                d.insert(Name::new("Domain"), reals(*domain));
                d.insert(Name::new("Functions"), Object::Array(functions));
                d.insert(Name::new("Bounds"), reals(bounds.iter().copied()));
                d.insert(Name::new("Encode"), reals(encode));
                Ok(Some(Object::Dict(d)))
            }
        }
    }
}

fn unsupported(holder: ObjId, why: &str) -> Error {
    Error::new(
        "inks.convert_unsupported",
        format!("shading {}: {why}", holder.num),
    )
    .at(holder)
}

fn limit(holder: ObjId, why: &str) -> Error {
    Error::new("pdf.limit", format!("shading {}: {why}", holder.num)).at(holder)
}

/// Normalized 16-bit component sample; `lo` ≤ `hi` ([`super::image::Base::clip_ranges`]).
fn quantize(value: f32, (lo, hi): (f32, f32)) -> u16 {
    let v = if value.is_finite() {
        value.clamp(lo, hi)
    } else {
        lo
    };
    let unit = if hi > lo { (v - lo) / (hi - lo) } else { 0.0 };
    (unit.clamp(0.0, 1.0) * 65535.0).round() as u16
}

impl Converter<'_> {
    /// Kind of a function by the file record (memo by object; nodes — up to 2^20, nesting — by
    /// `function_depth`).
    pub(super) fn shape(&mut self, object: &Object, depth: usize) -> Result<Rc<Shape>, Error> {
        self.shape_of(object, None, depth)
    }

    /// [`Self::shape`] of a tint function; `g`: the caller's composed function its
    /// definition is mapped to (decision 5).
    fn shape_of(
        &mut self,
        object: &Object,
        g: Option<ObjId>,
        depth: usize,
    ) -> Result<Rc<Shape>, Error> {
        // A mapped tint function is g from the caller's document (decision 5).
        match g.filter(|_| self.compose.alternates.is_some()) {
            Some(g) => self.shape_in(&Object::Ref(g), true, depth),
            None => self.shape_in(object, false, depth),
        }
    }

    /// [`Self::shape`] of a function of the file, or, `mapped`, of the caller's document: there its
    /// references lead too.
    fn shape_in(
        &mut self,
        object: &Object,
        mapped: bool,
        depth: usize,
    ) -> Result<Rc<Shape>, Error> {
        if depth > self.limits.function_depth {
            return Err(Error::new("pdf.limit", "nesting of shading functions"));
        }
        self.shape_nodes += 1;
        if self.shape_nodes > 1 << 20 {
            return Err(Error::new("pdf.limit", "more than 2^20 shading functions"));
        }
        let id = match object {
            Object::Ref(id) => Some(*id),
            _ => None,
        };
        if let Some(id) = id
            && !mapped
            && let Some(found) = self.shapes.get(&id)
        {
            return Ok(Rc::clone(found));
        }
        let malformed = |why: &str| Error::new("inks.malformed", format!("function: {why}"));
        let mut program = None;
        let doc = match self.compose.alternates {
            Some(alternates) if mapped => &alternates.functions,
            _ => self.doc,
        };
        let kind = |steps: &mut super::Steps, dict: &Dict| {
            let found = dict.get(b"FunctionType");
            found.map(|o| steps.scalar(doc, mapped, o)).transpose()
        };
        let dict = match id {
            Some(id) => match doc.get(id)? {
                Some(parsed) => match &parsed.body {
                    Body::Object(Object::Dict(dict)) => dict.clone(),
                    Body::Stream(stream) => {
                        if matches!(kind(&mut self.steps, &stream.dict)?, Some(Found::Int(4))) {
                            let mut data = Vec::new();
                            doc.decode(
                                stream,
                                self.limits.function_bytes,
                                &mut self.work,
                                |block| data.extend_from_slice(block),
                            )
                            .map_err(super::malformed)?;
                            program = Some(data);
                        }
                        stream.dict.clone()
                    }
                    _ => return Err(malformed("not a dictionary")),
                },
                None => return Err(malformed("no object")),
            },
            None => match object {
                Object::Dict(dict) => dict.clone(),
                _ => return Err(malformed("not a dictionary")),
            },
        };
        let steps = &mut self.steps;
        let domain = steps.list(doc, mapped, dict.get(b"Domain"))?;
        let domain = domain.unwrap_or_else(|| [0.0, 1.0].into());
        let range = steps.list(doc, mapped, dict.get(b"Range"))?;
        let pair = [
            domain.first().copied().unwrap_or(0.0),
            domain.get(1).copied().unwrap_or(1.0),
        ];
        // `/Range` — 2 × outputs (Table 38), outputs not more than `OUTPUTS`: the length of the
        // unfolding path is bounded by the number of outputs.
        let check_range = |range: Option<&Rc<[f32]>>, outputs: Option<usize>| match range {
            Some(range) if range.is_empty() || range.len() % 2 != 0 => {
                Err(malformed("invalid /Range"))
            }
            Some(range) if range.len() / 2 > function::OUTPUTS => Err(Error::new(
                "pdf.limit",
                "shading function: more than 64 outputs",
            )),
            Some(range) if outputs.is_some_and(|n| range.len() != 2 * n) => Err(malformed(
                "length of /Range does not match the number of outputs",
            )),
            _ => Ok(()),
        };
        let kind = kind(steps, &dict)?;
        let mut nums = |key: &[u8]| steps.list(doc, mapped, dict.get(key));
        let shape = match kind {
            Some(Found::Int(0)) => Shape::Sampled { domain: pair },
            Some(Found::Int(2)) => {
                let c0 = nums(b"C0")?.unwrap_or_else(|| [0.0].into());
                if c0.len() > function::OUTPUTS {
                    return Err(Error::new(
                        "pdf.limit",
                        "shading function: more than 64 outputs",
                    ));
                }
                check_range(range.as_ref(), Some(c0.len()))?;
                let c1 = nums(b"C1")?.map_or_else(|| vec![1.0], |c1| c1.to_vec());
                let n = dict.get(b"N").map(|n| steps.scalar(doc, mapped, n));
                Shape::Exp {
                    domain: pair,
                    range: range.map(|range| range.to_vec()),
                    c0: c0.to_vec(),
                    c1,
                    n: n.transpose()?.map_or(1.0, Found::number),
                }
            }
            Some(Found::Int(3)) => {
                let bounds = nums(b"Bounds")?.map_or_else(Vec::new, |bounds| bounds.to_vec());
                let encode = nums(b"Encode")?.map_or_else(Vec::new, |encode| encode.to_vec());
                let list = dict.get(b"Functions").map(|o| super::deref(doc, o));
                let list = list.transpose()?;
                let list = match list.as_deref() {
                    Some(Object::Array(list)) => list,
                    _ => return Err(malformed("type 3 without /Functions")),
                };
                if list.is_empty() {
                    return Err(malformed("type 3 with an empty /Functions"));
                }
                let mut parts = Vec::with_capacity(list.len());
                for item in list {
                    parts.push(self.shape_in(item, mapped, depth + 1)?);
                }
                check_range(range.as_ref(), parts.first().and_then(|p| p.outputs()))?;
                let range = range.map(|range| range.to_vec());
                Shape::stitch(pair, range, parts, bounds, encode)
            }
            Some(Found::Int(4)) => {
                let tokens = function::tokens(&program.unwrap_or_default());
                let body = match tokens.as_slice() {
                    [first, body @ .., last] if first == b"{" && last == b"}" => body.to_vec(),
                    _ => return Err(malformed("type 4 program without braces")),
                };
                check_range(range.as_ref(), None)?;
                Shape::Calc {
                    domain: domain.to_vec(),
                    range: range.map_or_else(Vec::new, |range| range.to_vec()),
                    body,
                }
            }
            _ => return Err(malformed("function type")),
        };
        let shape = Rc::new(shape);
        // Cached by the file's number; g's number is in the caller's document.
        if let (Some(id), false) = (id, mapped) {
            self.shapes.insert(id, Rc::clone(&shape));
        }
        Ok(shape)
    }

    /// The record of the tint transform of `conv`, one for a conversion.
    pub(super) fn g_spec(&mut self, conv: &Conv) -> Result<Rc<GSpec>, Error> {
        if let Some(known) = self.specs.get(&conv.key()) {
            return Ok(Rc::clone(known));
        }
        let spec = match conv {
            Conv::Tint { tint, g, .. } => GSpec::Tint(self.shape_of(tint, *g, 0)?),
            Conv::Mix { parts, .. } => {
                let mut out = Vec::with_capacity(parts.len());
                for part in parts {
                    out.push(match part {
                        Part::Process(k) => MixPart::Process(*k),
                        Part::Spot(_, tint, _) => {
                            let g = self.mapped_colorant(tint)?;
                            MixPart::Spot(self.shape_of(tint, g, 0)?)
                        }
                        Part::Skip => MixPart::Skip,
                    });
                }
                GSpec::Mix(out)
            }
            // They have no number of their own.
            _ => return Ok(Rc::new(GSpec::Mix(Vec::new()))),
        };
        let spec = Rc::new(spec);
        self.specs.insert(conv.key(), Rc::clone(&spec));
        Ok(spec)
    }

    /// A shading by the place `(holder, path)` with the dictionary `dict`; `None` — not converted.
    pub(crate) fn shading(
        &mut self,
        holder: ObjId,
        path: Vec<Step>,
        key: ShadingKey,
        dict: &Dict,
    ) -> Result<Option<ShadingTr>, Error> {
        let Some(cs) = dict.get(b"ColorSpace") else {
            return Ok(None);
        };
        self.holder = Some(holder);
        let found = self.space(cs, 0);
        self.holder = None;
        let Some((conv, object)) = found? else {
            return Ok(None);
        };
        let kind = match dict
            .get(b"ShadingType")
            .map(|o| self.deref(o))
            .transpose()?
            .as_deref()
        {
            Some(Object::Int(kind)) if (1..=7).contains(kind) => *kind,
            _ => return Err(unsupported(holder, "shading type")),
        };
        if kind == 1 {
            return Err(unsupported(holder, "type 1 (a function of two inputs)"));
        }
        let function = dict.get(b"Function");
        let mut tr = ShadingTr {
            key,
            holder,
            path,
            cmyk: false,
            indexed: false,
            space: Rc::clone(&object),
            ranges: Vec::new(),
            clamp: None,
            step: false,
            domain: [0.0, 1.0],
            conv: Rc::clone(&conv),
            f_key: Vec::new(),
            f: FSpec::Identity,
            fns: Vec::new(),
            g: None,
            mesh_g: None,
            background: None,
            wrap: None,
        };
        match &*conv {
            Conv::Pattern(_) => return Err(unsupported(holder, "Pattern space")),
            Conv::Indexed { mask: wrap, .. } => {
                if function.is_some() || kind < 4 {
                    return Err(unsupported(holder, "Indexed with /Function"));
                }
                tr.indexed = true;
                tr.wrap = *wrap;
                tr.cmyk = matches!(
                    &*object,
                    Object::Array(items) if matches!(items.get(1), Some(Object::Name(n)) if n.as_bytes() == b"DeviceCMYK")
                );
                return Ok(Some(tr));
            }
            _ => {}
        }
        let out = self.out_of(&conv);
        let base = self.base_of(&conv)?;
        tr.ranges = base.clip_ranges();
        tr.cmyk = base.cmyk;
        tr.space = out.space.clone();
        tr.clamp = out.clamp;
        // A clamp in a mix is before its sum, where a program has no place for it either.
        let outs = conv.outs();
        tr.step = outs.iter().any(|out| out.step.is_some())
            || matches!(&*conv, super::Conv::Mix { .. }) && !outs.is_empty();
        tr.g = Some(self.g_spec(&conv)?);
        match function {
            Some(object) => {
                let resolved = self.deref(object)?;
                let list = match &*resolved {
                    Object::Array(list) => list.as_slice(),
                    _ => std::slice::from_ref(object),
                };
                if list.len() > conv.inputs() {
                    return Err(Error::new(
                        "inks.malformed",
                        format!(
                            "{} functions of a shading over {} colour components (ISO 32000-2, Tables 79 to 83)",
                            list.len(),
                            conv.inputs()
                        ),
                    )
                    .at(holder));
                }
                ifpdf_cos::write::object(&mut tr.f_key, object)
                    .map_err(|e| Error::new("inks.malformed", e.message))?;
                let mut shapes = Vec::with_capacity(list.len());
                for item in list {
                    tr.fns.push(self.function(item, None)?);
                    shapes.push(self.shape(item, 0)?);
                }
                // The domain of the new function is the t of the shading: `/Domain` for types
                // 2–3, the range of t from `/Decode` for meshes; each f clamps t to its own
                // domain itself (a program leaf, a sampled function).
                let pair = |list: &[f32]| match list {
                    [a, b, ..] if a.is_finite() && b.is_finite() => Some([*a, *b]),
                    _ => None,
                };
                let own = match kind {
                    2 | 3 => match dict
                        .get(b"Domain")
                        .map(|o| self.deref(o))
                        .transpose()?
                        .as_deref()
                    {
                        Some(Object::Array(list)) => {
                            pair(&self.list(super::first(list, 2))?).or(Some([0.0, 1.0]))
                        }
                        _ => Some([0.0, 1.0]),
                    },
                    _ => match dict
                        .get(b"Decode")
                        .map(|o| self.deref(o))
                        .transpose()?
                        .as_deref()
                    {
                        Some(Object::Array(list)) => pair(
                            self.list(super::first(list, 6))?
                                .get(4..)
                                .unwrap_or_default(),
                        ),
                        _ => None,
                    },
                };
                // The domain of each f covers the shading `/Domain` (ISO 32000-1 §8.7.4.5.3, Tables
                // 80–81: 'Each function's domain shall be a superset of that of the shading
                // dictionary'); otherwise the input is broken — neither our render nor gs draws it,
                // and the conversion does not 'repair' it. The comparison is as in the render
                // (`Function::covers`).
                if let (2 | 3, Some([t0, t1])) = (kind, own)
                    && shapes.iter().any(|s| {
                        let [d0, d1] = s.domain();
                        !(d0 <= t0 && d1 >= t1)
                    })
                {
                    return Err(Error::new(
                        "inks.malformed",
                        "the domain of the shading function does not cover its /Domain (ISO 32000-1 §8.7.4.5.3)",
                    )
                    .at(holder));
                }
                // Meshes: the render clamps the vertex t into the domain of the first f (ISO
                // 32000-1 Table 84 requires it to cover the t interval of `/Decode`); where it does
                // not cover (a broken input), the new function takes the interval clamped into the
                // same domain — the conversion is drawn as the render. For a valid input — the
                // interval itself.
                let own = match (kind, own, shapes.first().map(|s| s.domain())) {
                    (4.., Some([t0, t1]), Some([d0, d1]))
                        if !(d0 <= t0.min(t1) && d1 >= t0.max(t1)) =>
                    {
                        let clip = |t: f32| t.max(d0).min(d1);
                        Some([clip(t0.min(t1)), clip(t0.max(t1))])
                    }
                    _ => own,
                };
                tr.domain = own
                    .or_else(|| shapes.first().map(|s| s.domain()))
                    .unwrap_or([0.0, 1.0]);
                tr.f = match (&*resolved, shapes.len()) {
                    (Object::Array(_), _) => FSpec::Array(shapes),
                    (_, 1) => FSpec::Single(shapes.remove(0)),
                    _ => return Err(unsupported(holder, "/Function")),
                };
            }
            None if kind >= 4 && conv.inputs() == 1 => {
                let Conv::Tint { tint, .. } = &*conv else {
                    return Err(unsupported(holder, "NChannel mesh without /Function"));
                };
                // Under a clamp or a colour step the tint function as it stands is not enough.
                let whole = tr.clamp.is_none() && !tr.step;
                tr.mesh_g = whole.then(|| tint.clone());
                tr.domain = match tr.g.as_deref() {
                    Some(GSpec::Tint(g)) => g.domain(),
                    _ => [0.0, 1.0],
                };
            }
            None if kind >= 4 => {
                return Err(unsupported(holder, "DeviceN without /Function"));
            }
            None => {
                return Err(Error::new("inks.malformed", "shading without /Function").at(holder));
            }
        }
        if let Some(Object::Array(list)) = dict
            .get(b"Background")
            .map(|o| self.deref(o))
            .transpose()?
            .as_deref()
        {
            let inputs = self.list(super::first(list, conv.inputs()))?;
            tr.background = Some(self.values.get(&conv, &inputs)?);
        }
        Ok(Some(tr))
    }

    /// f(t) and g(f(t)) — from the budget and the cache of the edit.
    fn gf(&mut self, tr: &ShadingTr, t: f32) -> Result<Vec<f32>, Error> {
        let inputs = match &tr.f {
            FSpec::Identity => vec![t],
            _ => {
                let mut out = Vec::new();
                for function in &tr.fns {
                    out.extend(self.values.eval(function, &[t])?);
                }
                out
            }
        };
        self.values.get(&tr.conv, &inputs)
    }

    /// Sampling by the pieces of the junction of f (R14): 1 024 samples of 16 bits per piece.
    fn sample(&mut self, tr: &ShadingTr) -> Result<(Vec<f32>, Vec<Piece>), Error> {
        let [d0, d1] = tr.domain;
        let bounds: Vec<f32> = match &tr.f {
            FSpec::Single(shape) => match &**shape {
                Shape::Stitch { bounds, parts, .. } => bounds
                    .iter()
                    .copied()
                    .take(parts.len().saturating_sub(1))
                    .collect(),
                _ => Vec::new(),
            },
            _ => Vec::new(),
        };
        // The bounds of f — in the shading domain, ascending (the domain of t may be narrower or
        // wider than the domain of f, B-S3).
        let (low, high) = (d0.min(d1), d0.max(d1));
        let mut floor = low;
        let bounds: Vec<f32> = bounds
            .into_iter()
            .map(|b| {
                floor = b.clamp(low, high).max(floor);
                floor
            })
            .collect();
        let m = tr.ranges.len();
        let count = bounds.len() + 1;
        let need = (count as u64)
            .saturating_mul(SAMPLES as u64)
            .saturating_mul(m as u64)
            .saturating_mul(2);
        self.new_bytes = self.new_bytes.saturating_add(need);
        if self.new_bytes > self.file_bytes {
            return Err(limit(
                tr.holder,
                "new sampling data exceeds the file_bytes of the document",
            ));
        }
        let mut pieces = Vec::with_capacity(count);
        for i in 0..count {
            let lo = if i == 0 {
                d0
            } else {
                bounds.get(i - 1).copied().unwrap_or(d0)
            };
            let hi = if i + 1 == count {
                d1
            } else {
                bounds.get(i).copied().unwrap_or(d1)
            };
            let mut values = Vec::new();
            if lo == hi {
                let v = self.gf(tr, lo)?;
                values.extend(
                    tr.ranges
                        .iter()
                        .enumerate()
                        .map(|(k, r)| quantize(v.get(k).copied().unwrap_or(0.0), *r)),
                );
                pieces.push(Piece {
                    lo,
                    hi,
                    values,
                    constant: true,
                });
                continue;
            }
            values.reserve(SAMPLES * m);
            for s in 0..SAMPLES {
                let t = if s + 1 == SAMPLES {
                    // The right edge of a non-last piece is still this piece (an input on the
                    // boundary — the right piece, §7.10.4).
                    if i + 1 == count {
                        hi
                    } else {
                        hi.next_down().max(lo)
                    }
                } else {
                    lo + (hi - lo) * s as f32 / (SAMPLES - 1) as f32
                };
                let v = self.gf(tr, t)?;
                values.extend(
                    tr.ranges
                        .iter()
                        .enumerate()
                        .map(|(k, r)| quantize(v.get(k).copied().unwrap_or(0.0), *r)),
                );
            }
            pieces.push(Piece {
                lo,
                hi,
                values,
                constant: false,
            });
        }
        Ok((bounds, pieces))
    }

    /// Shading edit after the overprint decision; `None` — under overprint it paints nothing
    /// (remove the `sh` place).
    pub(crate) fn finish_shading(
        &mut self,
        tr: &ShadingTr,
        under_op: usize,
    ) -> Result<Option<ShadingEdit>, Error> {
        let want = under_op > 0 && tr.cmyk;
        let edit =
            |space: ImageSpace, function: NewFunction, background: Option<Object>| ShadingEdit {
                holder: tr.holder,
                path: tr.path.clone(),
                space,
                function,
                background,
            };
        if tr.indexed {
            // Indexed over the DeviceN of the trace paints the whole trace under overprint too
            // (item 7, decision 3); over DeviceCMYK under overprint — a refusal, as before.
            if want && tr.wrap.is_none() {
                return Err(unsupported(tr.holder, "Indexed under overprint"));
            }
            let space = match tr.wrap {
                Some(mask) => ImageSpace::Wrapped(mask, tr.space.clone()),
                None => ImageSpace::Object(tr.space.clone()),
            };
            return Ok(Some(edit(space, NewFunction::Keep, None)));
        }
        let background = |mask: Option<u8>| {
            tr.background.as_ref().map(|values| {
                reals(
                    values
                        .iter()
                        .enumerate()
                        .filter(|(k, _)| mask.is_none_or(|m| m & (1 << k) != 0))
                        .map(|(_, v)| *v),
                )
            })
        };
        if let (Some(g), false) = (&tr.mesh_g, want) {
            return Ok(Some(edit(
                ImageSpace::Object(tr.space.clone()),
                NewFunction::Object(g.clone()),
                background(None),
            )));
        }
        let Some(g) = &tr.g else {
            return Ok(None);
        };
        // A composition is one per (f, g, domain): shared functions are parsed, folded and sampled
        // once.
        let key: ComposeKey = (
            tr.f_key.clone(),
            tr.conv.key(),
            [tr.domain[0].to_bits(), tr.domain[1].to_bits()],
        );
        let composed = match self.composed.get(&key) {
            Some(found) => Rc::clone(found),
            None => {
                // A reversed pair of the clamp cannot be a `/Range`: the samples have it in them.
                let mut clamp = tr.clamp.iter().flatten();
                let composed = match tr.step || clamp.any(|(lo, hi)| lo > hi) {
                    true => Err(Fail::Sample),
                    false => function::compose(&tr.f, g, tr.domain, &mut self.kept.budget),
                };
                let result = match composed {
                    Ok(body) => Ok(body),
                    Err(Fail::Sample) => Err(self.sample(tr)?),
                    Err(Fail::Limit(why)) => return Err(limit(tr.holder, why)),
                    Err(Fail::Budget(error)) => return Err(error),
                };
                let made = Rc::new(Composed { result });
                self.composed.insert(key.clone(), Rc::clone(&made));
                made
            }
        };
        let mut mask = 0xFu8;
        if want {
            // A trace exists for every conversion with the alternate DeviceCMYK when the document
            // has overprint (`decide`): the former alternate path 'by parsing f and g' is
            // unreachable and removed. No trace — a refusal, not a guess.
            //
            let Some(trace) = self.traces.get(&tr.conv.key()).map(|t| t.1) else {
                return Err(unsupported(
                    tr.holder,
                    "shading under overprint without a conversion trace",
                ));
            };
            // Under overprint with `erase` — the whole trace of the conversion, a zero too (item
            // 8, decision 2), with `keep` and `erase_vector` — the channels that are not zero in
            // at least one point of the domain grid, a piece or the background (parsing the kind
            // of type 4 does not prove a zero of an empty ink). A computed value outside the trace
            // — a refusal at any value (item 7, decision 4).
            //
            {
                let mut seen = 0u8;
                if let Some(values) = &tr.background {
                    seen |= nonzero(values.iter().copied());
                }
                match &composed.result {
                    Err((_, pieces)) => {
                        for piece in pieces {
                            for chunk in piece.values.chunks(4) {
                                seen |= nonzero(chunk.iter().map(|v| f32::from(*v)));
                            }
                        }
                    }
                    Ok(_) => {
                        let [lo, hi] = tr.domain;
                        for probe in super::probe_grid(1) {
                            let t = probe.first().map_or(lo, |u| lo + (hi - lo) * u);
                            seen |= nonzero(self.gf(tr, t)?.into_iter());
                            if seen & !trace != 0 {
                                break;
                            }
                        }
                    }
                }
                if seen & !trace != 0 {
                    return Err(unsupported(
                        tr.holder,
                        "the spot ink conversion gives an ink outside the trace found by probing the tint function",
                    ));
                }
                if trace & !seen != 0 {
                    self.zero_paints(super::SHADING, under_op, tr.holder);
                }
                mask = match self.mode {
                    OverprintZero::Erase => trace,
                    OverprintZero::Keep | OverprintZero::EraseVector => seen,
                };
            }
            if mask == 0 {
                return Ok(None);
            }
        }
        let process = want && mask != 0xF;
        let mut ranges = tr.ranges.clone();
        if let (Some(clamp), Ok(_)) = (&tr.clamp, &composed.result) {
            // Of samples the scale stays: their values are clamped already.
            let unit = |v: f32| v.clamp(0.0, 1.0);
            ranges = clamp.iter().map(|&(lo, hi)| (unit(lo), unit(hi))).collect();
        }
        if process {
            let mut k = 0..;
            ranges.retain(|_| k.next().is_some_and(|k| mask & (1 << k) != 0));
        }
        let made_key = (key, process.then_some(mask));
        let function = match self.made.get(&made_key) {
            Some(found) => found.clone(),
            None => {
                let slot = self.made.len();
                let function = match &composed.result {
                    Ok(body) => {
                        let program =
                            function::finish(body, process.then_some(mask)).map_err(|fail| {
                                let why = match fail {
                                    Fail::Limit(why) => why,
                                    Fail::Sample => "the type 4 composition program is not written",
                                    Fail::Budget(error) => return error,
                                };
                                limit(tr.holder, why)
                            })?;
                        // New streams in total — not more than `file_bytes` (R15), programs too
                        // (B-S1): checked on the plan.
                        self.new_bytes = self.new_bytes.saturating_add(program.len() as u64);
                        if self.new_bytes > self.file_bytes {
                            return Err(limit(
                                tr.holder,
                                "new composition programs exceed the file_bytes of the document",
                            ));
                        }
                        NewFunction::Calc {
                            slot,
                            domain: tr.domain,
                            range: ranges,
                            program: Rc::new(program),
                        }
                    }
                    Err((bounds, pieces)) => {
                        // The samples of the written object (after the mask, 2 bytes per value) —
                        // in the new streams before the copy, like the program above (R15). The
                        // samples of a sampled function in the composition cache — in the count
                        // `sample`.
                        let kept = if process { mask.count_ones() as u64 } else { 4 };
                        let need: u64 = pieces
                            .iter()
                            .map(|piece| match process {
                                true => {
                                    (piece.values.len() as u64).div_ceil(4).saturating_mul(kept)
                                }
                                false => piece.values.len() as u64,
                            })
                            .fold(0u64, u64::saturating_add)
                            .saturating_mul(2);
                        self.new_bytes = self.new_bytes.saturating_add(need);
                        if self.new_bytes > self.file_bytes {
                            return Err(limit(
                                tr.holder,
                                "new samples of the sampling exceed the file_bytes of the document",
                            ));
                        }
                        let mut pieces = pieces.clone();
                        if process {
                            for piece in &mut pieces {
                                piece.values = piece
                                    .values
                                    .chunks(4)
                                    .flat_map(|chunk| {
                                        chunk
                                            .iter()
                                            .enumerate()
                                            .filter(|(k, _)| mask & (1 << k) != 0)
                                            .map(|(_, v)| *v)
                                    })
                                    .collect();
                            }
                        }
                        NewFunction::Sampled {
                            slot,
                            domain: tr.domain,
                            range: ranges,
                            bounds: bounds.clone(),
                            pieces: Rc::new(pieces),
                        }
                    }
                };
                self.made.insert(made_key, function.clone());
                function
            }
        };
        if let NewFunction::Sampled { .. } = function {
            self.sampled += 1;
        }
        let space = if process {
            ImageSpace::Process(mask)
        } else {
            ImageSpace::Object(tr.space.clone())
        };
        Ok(Some(edit(
            space,
            function,
            background(process.then_some(mask)),
        )))
    }
}

/// Non-zero components (bits C, M, Y, K) of a value.
fn nonzero(values: impl Iterator<Item = f32>) -> u8 {
    values
        .take(4)
        .enumerate()
        .filter(|(_, v)| *v != 0.0)
        .fold(0, |m, (k, _)| m | (1 << k))
}
