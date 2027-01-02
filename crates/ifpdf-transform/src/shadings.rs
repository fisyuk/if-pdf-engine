//! Shadings in translatable spaces: they stay shadings.
//!
//! - Separation, DeviceN and Indexed shadings: only the space object changes; a
//!   translatable space whose result is the model's Device space: only the name.
//! - Translated shadings with `/Function` (types 2, 3 and meshes with a parametric
//!   `/Function`): the function becomes a type-0 piece per stitching interval (1 input,
//!   1 024 samples, 16 bits, the model's outputs) over the former `/Domain` and `/Bounds`;
//!   a `/Function` array, one piece per interval of the union of the components' `/Bounds`
//!   with all of the model's outputs. One piece over `[0 1]` is written by reference, other
//!   cases as a type-3 stitching dictionary. `/Background` is converted; `/ColorSpace` is the
//!   model's Device name; other keys byte for byte.
//! - Type 1: one 2-input type-0 function, [`GRID`] nodes per input over the former
//!   `/Domain` (step 2.2).
//! - Meshes without `/Function` (types 4–7): vertex colours converted in the stream, cells
//!   split by T8 (`mesh`); new data Flate.
//!
//! Piece numbers are given after the image masks (`Shadings::number`), so new objects are
//! added in number order.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_color::Reading;
use ifpdf_color::function::{Function, Node};
use ifpdf_content::ColorSpace;
use ifpdf_model::filter::Work;
use ifpdf_model::{Bytes, Dict, Document, Name, ObjId, Object, Value};

use crate::attributes::resolved;
use crate::error::{Error, code};
use crate::images::ImageEdit;
use crate::mesh;
use crate::numbers;
use crate::pass::{
    Collected, Colors, EntryDict, FunctionRead, Kind, ShadingAt, ShadingEntry, Way, contains_ref,
};
use crate::plan::Model;
use crate::spaces::{Rewrite, Sampled, weight_of};

/// Samples of a 1-input piece (decision 2, as T4).
pub(crate) const PIECE: u32 = 1024;

/// Nodes per input of the type 1 grid (decision 2): the smallest power of 2 meeting T13 on
/// the step 0.3 shadings. Step 0.3 probes gave 256; the render check of step 2.2 gives
/// p99 2.010 at 256 on the sharp diagonal synthetic, so 512.
pub(crate) const GRID: u32 = 512;

/// Shadings of the run.
#[derive(Default)]
pub(crate) struct Shadings {
    /// Dictionary shadings, or patterns holding one directly: new value in place.
    pub objects: Vec<(ObjId, Object)>,
    /// Direct resource entries ([`ShadingAt::Entry`]): `/Pattern` (`true`) or `/Shading`
    /// entry and its new value.
    pub entries: Vec<(bool, ShadingEntry, Object)>,
    /// Stream shadings (types 4–7): new dictionary, data kept.
    pub streams: Vec<ImageEdit>,
    /// New type-0 pieces: number, dictionary, Flate data (after [`Shadings::number`]).
    pub functions: Vec<(ObjId, Dict, Bytes)>,
    /// Shadings whose colour was converted.
    pub converted: usize,
    /// Shadings whose space alone changed.
    pub spaces: usize,
    /// Mesh cells split into four (T8).
    pub splits: usize,
    pub removed_refs: usize,
    /// New sample bytes and the dictionaries copied for an edit (in `Limits::memory`).
    pub bytes: usize,
    pending: Vec<Pending>,
}

/// Converted shading waiting for piece numbers.
struct Pending {
    at: ShadingAt,
    /// The pattern dictionary holding the shading directly (`/Shading` replaced).
    pattern: Option<Dict>,
    stream: bool,
    dict: Dict,
    function: NewFunction,
}

/// New function: former domain and stitching bounds, one piece per interval.
struct NewFunction {
    domain: [f64; 2],
    /// Type 1: one 2-input piece, written by reference.
    grid: bool,
    bounds: Vec<f64>,
    pieces: Vec<Sampled>,
}

/// Refusal: code and kind.
type Refusal = (&'static str, String);

/// Shadings of `out.shadings`: refusals into `out`, edits and pending pieces into the
/// result. Space objects go through `rewrite` (before the image masks are numbered).
/// `(memory, rounds)`: `Limits::memory` and `Limits::mesh_rounds`.
pub(crate) fn decide(
    doc: &Document,
    colors: &mut Colors<'_>,
    out: &mut Collected,
    rewrite: &mut Rewrite<'_>,
    limits: (usize, u32, u64),
) -> Result<Shadings, Error> {
    decide_on(doc, colors, out, rewrite, limits, &mut 0)
}

/// [`decide`] where the shadings come one by one: `sampled`, the units of [`Function::cost`] that
/// the nodes of all sampled shadings took, goes on from call to call.
pub(crate) fn decide_on(
    doc: &Document,
    colors: &mut Colors<'_>,
    out: &mut Collected,
    rewrite: &mut Rewrite<'_>,
    (memory, rounds, work): (usize, u32, u64),
    sampled: &mut u64,
) -> Result<Shadings, Error> {
    let used = std::mem::take(&mut out.shadings);
    let mut shadings = Shadings::default();
    let model = colors.target.model;
    let device = Object::Name(Name::new(model.device()));
    // An entry of an indirect subdictionary painted both as a pattern and as a shading
    // (the object named `/Pattern` by one resource dictionary and `/Shading` by another):
    // two edits of one place.
    let mut named: BTreeMap<(ObjId, &Name), bool> = BTreeMap::new();
    let mut clash: BTreeSet<(ObjId, &Name)> = BTreeSet::new();
    for at in used.keys() {
        if let ShadingAt::Entry {
            dict: EntryDict::Sub(id),
            pattern,
            name,
        } = at
            && named
                .insert((*id, name), *pattern)
                .is_some_and(|other| other != *pattern)
        {
            clash.insert((*id, name));
        }
    }
    for (at, shading_use) in &used {
        // A kept shading is left as written, as a shading of a mask.
        if out.unconverted.has(&crate::pass::shading_unit(at)) {
            out.mask_shadings.insert(at.clone());
            continue;
        }
        let refuse = |out: &mut Collected, code: &'static str, kind: &str| {
            for place in &shading_use.places {
                out.refuse(code, kind, place.clone(), crate::pass::shading_unit(at));
            }
        };
        if let ShadingAt::Entry {
            dict: EntryDict::Sub(id),
            name,
            ..
        } = at
            && clash.contains(&(*id, name))
        {
            refuse(out, code::CONTEXT, "shading in different contexts");
            continue;
        }
        let Some((way, kind, space)) = shading_use.contexts.first() else {
            continue;
        };
        let translate = shading_use
            .contexts
            .iter()
            .any(|(_, k, _)| *k == Kind::Translate);
        let kinds_differ = shading_use.contexts.iter().any(|(_, k, _)| k != kind);
        if (translate && shading_use.contexts.len() > 1) || kinds_differ {
            refuse(out, code::CONTEXT, "shading in different contexts");
            continue;
        }
        let holder = match at {
            ShadingAt::Object(id) | ShadingAt::Pattern(id) => doc.value(*id).ok().flatten(),
            ShadingAt::Entry { .. } => shading_use.entry.clone(),
        };
        let Some(holder) = holder else {
            refuse(out, code::NOT_READY, "shading unreadable");
            continue;
        };
        let in_pattern = matches!(
            at,
            ShadingAt::Pattern(_) | ShadingAt::Entry { pattern: true, .. }
        );
        let (shading, pattern) = if in_pattern {
            match (holder.key(b"Shading"), holder.dict()) {
                (Some(shading), Some(dict)) => (shading, Some(dict)),
                _ => {
                    refuse(out, code::NOT_READY, "shading unreadable");
                    continue;
                }
            }
        } else {
            (holder.clone(), None)
        };
        let stream = shading.stream().is_some();
        let Some(from) = shading.dict() else {
            refuse(out, code::NOT_READY, "shading unreadable");
            continue;
        };
        // What an edit copies, counted before it is copied: a shading that stays as it is, or is
        // refused, adds nothing.
        let copied = |shadings: &Shadings| {
            let weight = weight_of(from).saturating_add(pattern.map_or(0, weight_of));
            match shadings.bytes.saturating_add(weight) > memory {
                true => Err(Error::new(code::LIMIT, "memory limit exceeded")),
                false => Ok(weight),
            }
        };
        let old = from.get(b"ColorSpace").unwrap_or(&Object::Null);
        let key = |k: &[u8]| Name::new(k);
        let edit = match kind {
            // `gray: KOnly` (decision 2): `/ColorSpace /DeviceGray`; functions, mesh data and
            // `/Background` as they are.
            Kind::GrayDevice => {
                shadings.spaces += 1;
                let gray = Object::Name(Name::new(&b"DeviceGray"[..]));
                (*old != gray).then(|| {
                    shadings.removed_refs += usize::from(contains_ref(old));
                    gray
                })
            }
            Kind::Object => {
                shadings.spaces += 1;
                match rewrite.value(colors, old, space) {
                    Ok(_) if matches!(old, Object::Ref(_)) => None,
                    Ok(new) => Some(new),
                    Err(why) => {
                        refuse(out, code::NOT_READY, &why);
                        continue;
                    }
                }
            }
            Kind::Identity => {
                shadings.spaces += 1;
                (*old != device).then(|| {
                    shadings.removed_refs += usize::from(contains_ref(old));
                    device.clone()
                })
            }
            Kind::Translate => {
                let has_function = from.get(b"Function").is_some();
                let kind = shading_use.shading_type;
                if !(1..=7).contains(&kind) {
                    refuse(out, code::NOT_READY, "shading");
                    continue;
                }
                let left = memory.saturating_sub(shadings.bytes);
                if (4..=7).contains(&kind) && !has_function {
                    let (ShadingAt::Object(id), Some(stream), None) =
                        (at, shading.stream(), &pattern)
                    else {
                        refuse(out, code::NOT_READY, "shading unreadable");
                        continue;
                    };
                    let mut data = Vec::new();
                    let mut work = Work::new(left);
                    if doc
                        .decode(stream, left, &mut work, |chunk| {
                            data.extend_from_slice(chunk)
                        })
                        .is_err()
                    {
                        refuse(out, code::NOT_READY, "mesh data unreadable");
                        continue;
                    }
                    let weight = copied(&shadings)?;
                    let bounds = mesh::Bounds {
                        rounds,
                        memory: left,
                    };
                    let converted =
                        match mesh::convert(colors, from, &data, kind, (space, *way), &bounds)? {
                            Ok(converted) => converted,
                            Err((code, why)) => {
                                refuse(out, code, &why);
                                continue;
                            }
                        };
                    let mut dict = converted.dict;
                    if let Some(background) = dict.get(b"Background").cloned() {
                        match convert_background(colors, &background, space, *way) {
                            Ok(new) => {
                                dict.insert(key(b"Background"), new);
                            }
                            Err(why) => {
                                refuse(out, code::NOT_READY, &why);
                                continue;
                            }
                        }
                    }
                    if contains_ref(old) {
                        shadings.removed_refs += 1;
                    }
                    dict.insert(key(b"ColorSpace"), device.clone());
                    let packed = flate(&converted.data).map_err(|e| {
                        Error::new(code::NOT_READY, format!("mesh compression failed: {e}"))
                    })?;
                    shadings.bytes = shadings
                        .bytes
                        .saturating_add(packed.len())
                        .saturating_add(weight);
                    shadings.splits = shadings.splits.saturating_add(converted.splits);
                    shadings.converted += 1;
                    shadings.streams.push(ImageEdit {
                        id: *id,
                        dict,
                        data: Some(Bytes::from(packed)),
                    });
                    continue;
                }
                let inputs = if shading_use.shading_type == 1 { 2 } else { 1 };
                // `/Background` first: a refusal of it costs no sampling.
                let background = match from.get(b"Background") {
                    Some(background) => match convert_background(colors, background, space, *way) {
                        Ok(new) => Some(new),
                        Err(why) => {
                            refuse(out, code::NOT_READY, &why);
                            continue;
                        }
                    },
                    None => None,
                };
                // The sampling is charged to the page work before it runs, also when the
                // shading is refused later.
                let mut budget = (left, &mut out.work, work, &mut *sampled);
                let function =
                    match convert_function(colors, &shading, space, *way, inputs, &mut budget)? {
                        Ok(function) => function,
                        Err((code, why)) => {
                            refuse(out, code, &why);
                            continue;
                        }
                    };
                let weight = copied(&shadings)?;
                let mut dict = from.clone();
                if let Some(new) = background {
                    dict.insert(key(b"Background"), new);
                }
                if contains_ref(old) {
                    shadings.removed_refs += 1;
                }
                dict.insert(key(b"ColorSpace"), device.clone());
                shadings.bytes = shadings
                    .bytes
                    .saturating_add(weight)
                    .saturating_add(function.pieces.iter().map(|p| p.data.len()).sum());
                shadings.converted += 1;
                shadings.pending.push(Pending {
                    at: at.clone(),
                    pattern: pattern.cloned(),
                    stream,
                    dict,
                    function,
                });
                continue;
            }
            Kind::No | Kind::Later(_) => None,
        };
        if let Some(space) = edit {
            let weight = copied(&shadings)?;
            shadings.bytes = shadings.bytes.saturating_add(weight);
            let mut dict = from.clone();
            dict.insert(key(b"ColorSpace"), space);
            shadings.place(at, pattern.cloned(), stream, dict);
        }
    }
    Ok(shadings)
}

/// The shading at `at` with the space `space` and nothing else changed: a chosen shading in
/// an Indexed space, whose array others may use. `None`: it cannot be read.
pub(crate) fn respaced(
    doc: &Document,
    at: &ShadingAt,
    entry: Option<&Value>,
    space: Object,
    memory: usize,
) -> Result<Option<Shadings>, Error> {
    let holder = match at {
        ShadingAt::Object(id) | ShadingAt::Pattern(id) => doc.value(*id).ok().flatten(),
        ShadingAt::Entry { .. } => entry.cloned(),
    };
    let inside = matches!(at, ShadingAt::Pattern(_));
    let Some(holder) = holder else {
        return Ok(None);
    };
    let (shading, pattern) = match inside {
        true => (holder.key(b"Shading"), holder.dict()),
        false => (Some(holder.clone()), None),
    };
    let Some((shading, from)) = shading.as_ref().and_then(|s| Some((s, s.dict()?))) else {
        return Ok(None);
    };
    let bytes = weight_of(from)
        .saturating_add(pattern.map_or(0, weight_of))
        .saturating_add(crate::spaces::weight(&space));
    if bytes > memory {
        return Err(Error::new(code::LIMIT, "memory limit exceeded"));
    }
    let mut made = Shadings {
        spaces: 1,
        bytes,
        removed_refs: usize::from(from.get(b"ColorSpace").is_some_and(contains_ref)),
        ..Shadings::default()
    };
    let mut dict = from.clone();
    dict.insert(Name::new(&b"ColorSpace"[..]), space);
    made.place(at, pattern.cloned(), shading.stream().is_some(), dict);
    Ok(Some(made))
}

impl Shadings {
    /// Nothing is written.
    pub(crate) fn is_empty(&self) -> bool {
        self.objects.is_empty()
            && self.entries.is_empty()
            && self.streams.is_empty()
            && self.pending.is_empty()
    }

    /// Edit at `at` with shading dictionary `dict`; `pattern`: the pattern dictionary
    /// holding it directly (`/Shading` replaced).
    fn place(&mut self, at: &ShadingAt, pattern: Option<Dict>, stream: bool, dict: Dict) {
        if let (ShadingAt::Object(id), None, true) = (at, &pattern, stream) {
            self.streams.push(ImageEdit {
                id: *id,
                dict,
                data: None,
            });
            return;
        }
        let value = match pattern {
            Some(mut pattern) => {
                pattern.insert(Name::new(&b"Shading"[..]), Object::Dict(dict));
                Object::Dict(pattern)
            }
            None => Object::Dict(dict),
        };
        match at {
            ShadingAt::Object(id) | ShadingAt::Pattern(id) => self.objects.push((*id, value)),
            ShadingAt::Entry {
                dict,
                pattern,
                name,
            } => self.entries.push((*pattern, (*dict, name.clone()), value)),
        }
    }

    /// Numbers of the new pieces from `next` (after the tint functions and image masks),
    /// equal pieces one object (principle 3); the shadings get their new `/Function`.
    pub(crate) fn number(&mut self, next: &mut u32) -> Result<(), Error> {
        self.number_on(next, &mut BTreeMap::new())
    }

    /// [`Shadings::number`] for one of several: `numbers` has the pieces of those before.
    pub(crate) fn number_on(
        &mut self,
        next: &mut u32,
        numbers: &mut BTreeMap<Sampled, ObjId>,
    ) -> Result<(), Error> {
        for pending in std::mem::take(&mut self.pending) {
            let mut refs = Vec::with_capacity(pending.function.pieces.len());
            for piece in &pending.function.pieces {
                let id = match numbers.get(piece) {
                    Some(id) => *id,
                    None => {
                        let id = ObjId::new(*next, 0);
                        *next += 1;
                        let (dict, data) = piece.stream().map_err(|e| {
                            Error::new(
                                code::NOT_READY,
                                format!("shading function compression failed: {e}"),
                            )
                        })?;
                        self.functions.push((id, dict, Bytes::from(data)));
                        numbers.insert(piece.clone(), id);
                        id
                    }
                };
                refs.push(Object::Ref(id));
            }
            let function = pending.function.object(refs);
            let mut dict = pending.dict;
            dict.insert(Name::new(&b"Function"[..]), function);
            self.place(&pending.at, pending.pattern, pending.stream, dict);
        }
        Ok(())
    }
}

impl NewFunction {
    /// `/Function` value: one piece over `[0 1]` by reference, else a type-3 stitching
    /// dictionary (§7.10.4) with the former `/Domain` and `/Bounds`, `/Encode [0 1 …]`.
    fn object(&self, refs: Vec<Object>) -> Object {
        if refs.len() == 1 && (self.grid || self.domain == [0.0, 1.0]) {
            return refs.into_iter().next().unwrap_or(Object::Null);
        }
        let mut dict = Dict::default();
        let key = |k: &[u8]| Name::new(k);
        dict.insert(key(b"FunctionType"), Object::Int(3));
        dict.insert(
            key(b"Domain"),
            Object::Array(vec![number(self.domain[0]), number(self.domain[1])]),
        );
        dict.insert(
            key(b"Bounds"),
            Object::Array(self.bounds.iter().map(|b| number(*b)).collect()),
        );
        dict.insert(
            key(b"Encode"),
            Object::Array(
                (0..refs.len())
                    .flat_map(|_| [Object::Int(0), Object::Int(1)])
                    .collect(),
            ),
        );
        dict.insert(key(b"Functions"), Object::Array(refs));
        Object::Dict(dict)
    }
}

/// Flate (zlib) of `data`.
fn flate(data: &[u8]) -> std::io::Result<Vec<u8>> {
    use std::io::Write as _;
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(6));
    encoder.write_all(data)?;
    encoder.finish()
}

/// Number object: an integer when whole.
fn number(v: f64) -> Object {
    if v.fract() == 0.0 {
        return Object::Int(v as i64);
    }
    ifpdf_model::Real::new(v)
        .map(Object::Real)
        .unwrap_or(Object::Int(v.round() as i64))
}

/// Numbers of a number array.
fn numbers_of(object: Option<&Object>) -> Option<Vec<f64>> {
    let Some(Object::Array(items)) = object else {
        return None;
    };
    items.iter().map(object_number).collect()
}

fn object_number(object: &Object) -> Option<f64> {
    match object {
        Object::Int(v) => Some(*v as f64),
        Object::Real(v) => Some(v.value()),
        _ => None,
    }
}

/// The numbers of an array, its items resolved, as the function itself is read.
fn numbers_in(doc: &Document, value: Value) -> Option<Vec<f64>> {
    let array = resolved(doc, value)?;
    let Some(Object::Array(items)) = array.object() else {
        return None;
    };
    numbers_of(array.object()).or_else(|| {
        (0..items.len())
            .map(|i| object_number(resolved(doc, array.item(i)?)?.object()?))
            .collect()
    })
}

/// A bound of a stitching function, in the input of the shading's own.
#[derive(Clone, Copy)]
struct Stop {
    at: f64,
    /// The shading's own function has this number.
    own: bool,
    /// A nested function has it: rounding, or an `/Encode` that runs backwards, can put the bound
    /// itself on either side.
    carried: bool,
}

/// The bounds of the functions gone through, by their `f32`, in which functions are evaluated.
struct Stops<'a> {
    doc: &'a Document,
    found: BTreeMap<u32, Stop>,
    /// The domain of the shading's own function: a bound carried over onto an end is none.
    ends: [f32; 2],
    /// The pieces that the memory holds.
    most: usize,
    work: &'a mut u64,
    work_limit: u64,
}

impl Stops<'_> {
    /// The bounds of `function`, whose input y stands at `from` + y · `scale`, inside (`lo`, `hi`).
    /// An interval [a, b] that `/Encode` [e0, e1] gives to a function holds its bound y at
    /// a + (y − e0) · (b − a) / (e1 − e0) (ISO 32000-2, 7.10.4). The depth is that of the reading.
    /// No function is gone through for an empty interval, and the numbers of one that is count in
    /// `work` at each visit, before they are read.
    fn collect(
        &mut self,
        function: &Value,
        (from, scale): (f64, f64),
        (lo, hi): (f64, f64),
        own: bool,
    ) -> Result<(), Error> {
        if !(lo < hi && from.is_finite() && scale.is_finite()) {
            return Ok(());
        }
        let doc = self.doc;
        let Some(function) = resolved(doc, function.clone()) else {
            return Ok(());
        };
        let length = |key: &[u8]| {
            let array = function.key(key).and_then(|v| resolved(doc, v));
            match array.as_ref().and_then(Value::object) {
                Some(Object::Array(items)) => items.len() as u64,
                _ => 0,
            }
        };
        let items = length(b"Domain") + length(b"Bounds") + length(b"Encode");
        *self.work = self.work.saturating_add(1 + items);
        if *self.work > self.work_limit {
            return Err(Error::new(code::LIMIT, "work limit exceeded"));
        }
        let numbers = |key: &[u8]| numbers_in(doc, function.key(key)?);
        let kind = function.key(b"FunctionType").and_then(|v| resolved(doc, v));
        if kind.and_then(|v| v.object()?.as_int()) != Some(3) {
            return Ok(());
        }
        let parts = function.key(b"Functions").and_then(|v| resolved(doc, v));
        let (Some(domain), Some(bounds), Some(encode), Some(parts)) = (
            numbers(b"Domain"),
            numbers(b"Bounds"),
            numbers(b"Encode"),
            parts,
        ) else {
            return Ok(());
        };
        for y in &bounds {
            let at = from + y * scale;
            if !(at > lo && at < hi) || (!own && self.ends.contains(&(at as f32))) {
                continue;
            }
            let stop = Stop {
                at,
                own,
                carried: !own,
            };
            // `-0.0` and `0.0` are one number.
            let known = self
                .found
                .entry((at as f32 + 0.0).to_bits())
                .or_insert(stop);
            if (own, known.at) > (known.own, at) {
                known.at = at;
            }
            known.own |= own;
            known.carried |= !own;
            if self.found.len() >= self.most {
                return Err(Error::new(code::LIMIT, "memory limit exceeded"));
            }
        }
        let (first, last) = (domain.first().copied(), domain.get(1).copied());
        let starts = first.into_iter().chain(bounds.iter().copied());
        let ends = bounds.iter().copied().chain(last);
        for (i, ((a, b), e)) in starts.zip(ends).zip(encode.as_chunks::<2>().0).enumerate() {
            let &[e0, e1] = e;
            let edges = [from + a * scale, from + b * scale];
            let within = (
                lo.max(edges[0].min(edges[1])),
                hi.min(edges[0].max(edges[1])),
            );
            let step = (b - a) / (e1 - e0);
            if a < b
                && e0 != e1
                && let Some(part) = parts.item(i)
            {
                let to = (from + (a - e0 * step) * scale, step * scale);
                self.collect(&part, to, within, false)?;
            }
        }
        Ok(())
    }
}

/// The shading's `/Function` in space `space` at `way` as a [`NewFunction`]: f by
/// `ifpdf_color::function` (as the renderer), each node converted by `Colors::plates`
/// and written as the model's 16-bit sample. `inputs` 1: a piece per interval; a piece's
/// last node of an inner interval is taken just inside it (§7.10.4: an interval holds its
/// lower bound), so a hard stop stays hard; the bounds of nested functions are among them
/// ([`Stops`]). `inputs` 2 (type 1): one [`GRID`]² grid over
/// the function's `/Domain`, the first input fastest. `memory`: bytes left for samples;
/// `sampled`: the units of the nodes so far, against `function_ops` of the colour limits.
fn convert_function(
    colors: &mut Colors<'_>,
    shading: &Value,
    space: &Arc<ColorSpace>,
    way: Way,
    inputs: usize,
    (memory, work, work_limit, sampled): &mut (usize, &mut u64, u64, &mut u64),
) -> Result<Result<NewFunction, Refusal>, Error> {
    let memory = *memory;
    let not_ready = |why: &str| Ok(Err((code::NOT_READY, why.to_string())));
    let Some(value) = shading.key(b"Function") else {
        return not_ready("shading without /Function");
    };
    let n = space.components();
    let length = match value.object() {
        Some(Object::Array(items)) => Some(items.len()),
        _ => None,
    };
    let array = length.is_some();
    // Before an item is read: the array can name many functions.
    if length.is_some_and(|length| length != n) {
        return not_ready("shading function array length");
    }
    let parts: Vec<Value> = match length {
        Some(len) => (0..len).filter_map(|i| value.item(i)).collect(),
        None => vec![value],
    };
    let limits = colors.color_limits;
    let mut functions = Vec::with_capacity(parts.len());
    for part in &parts {
        let read = colors.function(Node::Value(part.clone()));
        **work = work.saturating_add(colors.take_scanned());
        let function = match read {
            FunctionRead::Function(function) => function,
            FunctionRead::Broken => return not_ready("shading function not readable"),
            FunctionRead::Limit(text) => {
                return Err(Error::new(code::LIMIT, format!("shading function: {text}")));
            }
        };
        let outputs = if array { 1 } else { n };
        if function.inputs() != inputs || function.outputs() != outputs {
            return not_ready("shading function inputs or outputs");
        }
        functions.push(function);
    }
    if array && functions.len() != n {
        return not_ready("shading function array length");
    }
    let domain_of = |f: &Arc<Function>| -> Vec<f64> {
        f.domain()
            .iter()
            .take(2 * inputs)
            .map(|v| f64::from(*v))
            .collect()
    };
    let Some(domain) = functions.first().map(domain_of) else {
        return not_ready("shading function domain");
    };
    if domain.len() != 2 * inputs
        || domain.chunks(2).any(|d| d.first() >= d.get(1))
        || functions.iter().any(|f| domain_of(f) != domain)
    {
        return not_ready("shading function domains differ");
    }
    let model = colors.target.model;
    let outputs = model.components();
    let mut components = vec![0f64; n];
    let mut one = [0f32; 1];
    let mut all = vec![0f32; n];
    // One node: f at `input`, converted, appended to `data` as samples of the model.
    let mut node = |colors: &mut Colors<'_>, input: &[f32], data: &mut Vec<u8>| -> bool {
        if array {
            for (c, f) in components.iter_mut().zip(&functions) {
                if f.eval(input, &mut one, Reading::Gs).is_err() {
                    return false;
                }
                *c = one.first().map_or(0.0, |v| f64::from(*v));
            }
        } else {
            if functions
                .first()
                .is_none_or(|f| f.eval(input, &mut all, Reading::Gs).is_err())
            {
                return false;
            }
            for (c, v) in components.iter_mut().zip(&all) {
                *c = f64::from(*v);
            }
        }
        let Ok(plates) = colors.plates(space, &components, way) else {
            return false;
        };
        for p in plates.iter().take(outputs) {
            let sample = match model {
                Model::Cmyk => numbers::sample(*p),
                _ => numbers::unit_sample(*p),
            };
            data.extend_from_slice(&sample.to_be_bytes());
        }
        true
    };
    // Nodes × (the conversion and one evaluation of every function), saturating; past the
    // work left: `pdf.limit` before the first node. In whole conversions against the work of the
    // run, and in units against `function_ops`: the first alone would let the nodes take 2^38 units,
    // minutes. The first evaluation checks the nodes of an `/Order 3` table, once: it is charged and
    // done here, so that [`Function::cost`] after it is that of every node.
    //
    let costs = || {
        functions
            .iter()
            .fold(0u64, |sum, f| sum.saturating_add(f.cost()))
    };
    **sampled = sampled.saturating_add(costs());
    if **sampled > limits.function_ops {
        return Err(Error::new(code::LIMIT, "work limit exceeded"));
    }
    let mut values = vec![0f32; n];
    for f in &functions {
        let outputs = values.get_mut(..f.outputs()).unwrap_or_default();
        let _ = f.eval(&vec![0f32; inputs], outputs, Reading::Gs);
    }
    let evaluations = costs();
    let per_node = 1 + evaluations / crate::spaces::UNITS_PER_COLOUR;
    let piece_bytes = PIECE as usize * outputs * 2;
    let mut stops = Stops {
        doc: colors.doc,
        found: BTreeMap::new(),
        ends: domain[..]
            .first_chunk()
            .map_or([0.0; 2], |ends: &[f64; 2]| ends.map(|end| end as f32)),
        most: memory / piece_bytes,
        work,
        work_limit: *work_limit,
    };
    if let [d0, d1] = domain[..] {
        for part in &parts {
            stops.collect(part, (0.0, 1.0), (d0, d1), true)?;
        }
    }
    let mut stops: Vec<Stop> = stops.found.into_values().collect();
    stops.sort_by(|a, b| a.at.total_cmp(&b.at));
    let mut charge = |nodes: u64| -> Result<(), Error> {
        **work = work.saturating_add(nodes.saturating_mul(per_node));
        let units = evaluations.saturating_add(crate::spaces::UNITS_PER_COLOUR);
        **sampled = sampled.saturating_add(nodes.saturating_mul(units));
        match **work > *work_limit || **sampled > limits.function_ops {
            true => Err(Error::new(code::LIMIT, "work limit exceeded")),
            false => Ok(()),
        }
    };
    let fault = "shading function evaluation or color conversion fault";
    if let [x0, x1, y0, y1] = domain[..] {
        let m = GRID as usize;
        let bytes = m * m * outputs * 2;
        if bytes > memory {
            return Err(Error::new(code::LIMIT, "memory limit exceeded"));
        }
        charge((m * m) as u64)?;
        let mut data = Vec::with_capacity(bytes);
        let step = |a: f64, b: f64, k: usize| a + (b - a) * k as f64 / (m - 1) as f64;
        for j in 0..m {
            for i in 0..m {
                let input = [step(x0, x1, i) as f32, step(y0, y1, j) as f32];
                if !node(colors, &input, &mut data) {
                    return not_ready(fault);
                }
            }
        }
        return Ok(Ok(NewFunction {
            domain: [x0, x1],
            bounds: Vec::new(),
            grid: true,
            pieces: vec![Sampled {
                size: vec![GRID; 2],
                outputs,
                domain: domain.clone(),
                data: data.into(),
                ceiling: false,
            }],
        }));
    }
    let [d0, d1] = [domain.first().copied(), domain.get(1).copied()].map(|v| v.unwrap_or(0.0));
    if piece_bytes.saturating_mul(stops.len() + 1) > memory {
        return Err(Error::new(code::LIMIT, "memory limit exceeded"));
    }
    let end = |at: f64| Stop {
        at,
        own: true,
        carried: false,
    };
    let edges: Vec<Stop> = std::iter::once(end(d0))
        .chain(stops.iter().copied())
        .chain(std::iter::once(end(d1)))
        .collect();
    charge(u64::from(PIECE).saturating_mul(edges.len() as u64 - 1))?;
    let mut pieces = Vec::with_capacity(edges.len() - 1);
    for (i, pair) in edges.windows(2).enumerate() {
        let &[Stop { at: a, carried, .. }, Stop { at: b, .. }] = pair else {
            continue;
        };
        let inner = i + 2 < edges.len();
        let mut data = Vec::with_capacity(piece_bytes);
        for j in 0..PIECE {
            let mut t = a + (b - a) * f64::from(j) / f64::from(PIECE - 1);
            if j == PIECE - 1 && inner {
                t = b - (b - a) * 1e-5;
            }
            if j == 0 && carried {
                t = a + (b - a) * 1e-5;
            }
            if !node(colors, &[t as f32], &mut data) {
                return not_ready(fault);
            }
        }
        pieces.push(Sampled {
            size: vec![PIECE],
            outputs,
            domain: Vec::new(),
            data: data.into(),
            ceiling: false,
        });
    }
    Ok(Ok(NewFunction {
        domain: [d0, d1],
        bounds: stops.iter().map(|stop| stop.at).collect(),
        grid: false,
        pieces,
    }))
}

/// `/Background` in the model: the source components converted as a constant colour of
/// the vector path (`numbers::values`).
fn convert_background(
    colors: &mut Colors<'_>,
    background: &Object,
    space: &Arc<ColorSpace>,
    way: Way,
) -> Result<Object, String> {
    let components = numbers_of(Some(background))
        .filter(|c| c.len() == space.components())
        .ok_or_else(|| "shading /Background".to_string())?;
    let plates = colors.plates(space, &components, way)?;
    let text = numbers::values(colors.target.model, &plates);
    Ok(Object::Array(
        text.split_ascii_whitespace()
            .filter_map(|v| v.parse::<f64>().ok())
            .map(number)
            .collect(),
    ))
}
