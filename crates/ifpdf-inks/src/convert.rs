//! Replacing a spot ink with a process one, vector: the `/ColorSpace` records of resources with a
//! converted ink — in place, under the same name (DeviceCMYK or the alternate itself); in streams
//! — the initial colour after `cs`/`CS` and the operands of `sc`/`scn`/`SC`/`SCN` by tokens
//! (`ifpdf_content::edit::operators`); a space inherited from the caller — by interpreter events.
//! All is read before the transaction; stream edits — one `Rewrite` (scope `Object`).
//!
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;

use ifpdf_color::function::{Function, Node, Reader};
use ifpdf_color::{Limits as ColorLimits, Reading, blend_process};
use ifpdf_content::colorants::{At, Cmyk, Colorant, ProcessInks, at, cmyk_process, nchannel};
use ifpdf_content::edit::{OpRecord, OpTarget, each_operator};
use ifpdf_content::{ColorSpace, Operator, Pos, Sink, Span, Src, colorant_key, process};
use ifpdf_model::filter::Work;
use ifpdf_model::{Body, Category, Dict, Document, Name, ObjId, Object, ResourceCategory};

use crate::plan::{Budget, distinct, key, shared_key};
use crate::walk::{Components, Faults, Links, Source, Step, Values as Held, live};
use crate::{Error, OverprintZero, Warning};

mod image;
mod shading;
use image::{Translated, process_names, process_program};
pub(crate) use shading::ShadingEdit;
use shading::{ShadingKey, ShadingTr, direct_key};

/// Kinds of painting in the count `inks.convert_overprint_zero`: a vector with a constant colour
/// (outline, text, Indexed), an image, a shading, an uncoloured pattern.
const VECTOR: usize = 0;
const IMAGE: usize = 1;
const SHADING: usize = 2;
const PATTERN: usize = 3;

/// Process names in DeviceCMYK component order.
const PROCESS: [&[u8]; 4] = [b"Cyan", b"Magenta", b"Yellow", b"Black"];
/// Nesting of spaces (Indexed → Pattern → …), R15.
const DEPTH: usize = 8;

/// Prepared conversion: resource records (holder, path, new value), stream edits, warnings.
#[derive(Clone, Debug, Default)]
pub(crate) struct Conversion {
    /// `/ColorSpace` records: holder, path, new space (DeviceN of process inks — under overprint
    /// without `/OPM 1`, item 10).
    pub(crate) entries: Vec<(ObjId, Vec<Step>, ImageSpace)>,
    /// Stream edits (`Scope::Object`): the span and the new bytes, by place.
    pub(crate) streams: Vec<(Span, Vec<u8>)>,
    pub(crate) edits: usize,
    pub(crate) warnings: Vec<Warning>,
    /// Images and masks (R13): dictionary keys and new data.
    pub(crate) images: Vec<ImageEdit>,
    /// Holders of an NChannel whose process space is not on the output profile of the caller:
    /// `None` — a space without a holder.
    pub(crate) process_off: BTreeSet<Option<ObjId>>,
    /// Shadings (R14).
    pub(crate) shadings: Vec<ShadingEdit>,
    /// Census of item 10, if there was an overprint pass ([`Census`]).
    pub(crate) census: Option<Census>,
}

/// Census of overprint of vector painting by units ([`op_key`]): without overprint; overprint only
/// at `/OPM 1`; only at `/OPM` ≠ 1; at both; of the last two — with a pattern or Indexed over the
/// unit; colour places under overprint without `/OPM 1`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Census {
    pub none: usize,
    pub opm1: usize,
    pub other: usize,
    pub mixed: usize,
    pub wrapped: usize,
    pub sites: usize,
}

impl Conversion {
    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
            && self.edits == 0
            && self.images.is_empty()
            && self.shadings.is_empty()
    }
}

/// Image space after the conversion.
#[derive(Clone, Debug)]
pub(crate) enum ImageSpace {
    Object(Object),
    /// DeviceN of process inks of a mask (bits C, M, Y, K) over DeviceCMYK; a type 4 function — a
    /// new object, one per mask ([`process_program`]).
    Process(u8),
    /// Indexed or a pattern over the DeviceN of the trace: an array whose second element (the
    /// base) is replaced with the space `Process(mask)`.
    Wrapped(u8, Object),
}

impl ImageSpace {
    /// The DeviceN mask of process inks, if there is one.
    pub(crate) fn mask(&self) -> Option<u8> {
        match self {
            ImageSpace::Object(_) => None,
            ImageSpace::Process(mask) | ImageSpace::Wrapped(mask, _) => Some(*mask),
        }
    }

    /// Value of a space with ready mask functions; no function — `None`.
    pub(crate) fn resolve(&self, functions: &BTreeMap<u8, ObjId>) -> Option<Object> {
        match self {
            ImageSpace::Object(object) => Some(object.clone()),
            ImageSpace::Process(mask) => functions.get(mask).map(|f| process_space(*mask, *f)),
            ImageSpace::Wrapped(mask, Object::Array(items)) => {
                let base = process_space(*mask, *functions.get(mask)?);
                let mut items = items.clone();
                if let Some(slot) = items.get_mut(1) {
                    *slot = base;
                }
                Some(Object::Array(items))
            }
            ImageSpace::Wrapped(_, other) => Some(other.clone()),
        }
    }
}

/// Edit of an image or mask dictionary: `/ColorSpace` (with Indexed — `hival` and the table), the
/// other keys, new data (`StreamData::Plain`).
#[derive(Clone, Debug)]
pub(crate) struct ImageEdit {
    pub(crate) id: ObjId,
    pub(crate) space: Option<(ImageSpace, Option<Table>)>,
    pub(crate) keys: Vec<(Name, Option<Object>)>,
    pub(crate) data: Option<Vec<u8>>,
}

/// Indexed: `hival` and the table.
pub(crate) type Table = (i64, Vec<u8>);

/// A type 4 function of DeviceN of process inks of a mask: dictionary and program.
pub(crate) fn process_function(mask: u8) -> (Dict, Vec<u8>) {
    let n = mask.count_ones() as usize;
    let mut dict = Dict::default();
    dict.insert(Name::new("FunctionType"), Object::Int(4));
    let unit = |count: usize| {
        Object::Array(
            (0..count)
                .flat_map(|_| [Object::Int(0), Object::Int(1)])
                .collect(),
        )
    };
    dict.insert(Name::new("Domain"), unit(n));
    dict.insert(Name::new("Range"), unit(4));
    (dict, process_program(mask))
}

/// Space `ImageSpace::Process` with a ready reference to the function.
pub(crate) fn process_space(mask: u8, function: ObjId) -> Object {
    Object::Array(vec![
        Object::Name(Name::new("DeviceN")),
        Object::Array(process_names(mask)),
        Object::Name(Name::new("DeviceCMYK")),
        Object::Ref(function),
    ])
}

/// Process mask (bit k = plane k) of the names that sit at a place of the CMYK
/// `/Components` `cmyk`.
fn by_place(cmyk: &ProcessInks, names: &[Colorant]) -> u8 {
    names
        .iter()
        .fold(0, |mask, name| match cmyk.plane(&name.ink) {
            Some(k) => mask | (1 << k),
            None => mask,
        })
}

/// [`key`] of a colorant name.
fn colorant_ink(name: &Colorant) -> &[u8] {
    key(&name.ink, name.cut())
}

/// The key of a value of the file, one per value. Not the bytes of the PDF writer: it refuses a
/// name with byte 0, and a space beside the converted one may have it; here the byte is `#00`.
///
fn value_key(out: &mut Vec<u8>, object: &Object) -> Result<(), Error> {
    let name = |out: &mut Vec<u8>, name: &Name| {
        out.extend_from_slice(format!("/{}:", name.as_bytes().len()).as_bytes());
        for &byte in name.as_bytes() {
            match byte {
                0 | b'#' => out.extend_from_slice(format!("#{byte:02X}").as_bytes()),
                _ => out.push(byte),
            }
        }
    };
    match object {
        Object::Name(found) => name(out, found),
        Object::Array(items) => {
            out.push(b'[');
            for item in items {
                value_key(out, item)?;
            }
            out.push(b']');
        }
        Object::Dict(dict) => {
            out.push(b'<');
            for (key, value) in dict.iter() {
                name(out, key);
                value_key(out, value)?;
            }
            out.push(b'>');
        }
        other => {
            ifpdf_cos::write::object(out, other).map_err(|e| malformed(e.message))?;
            out.push(b' ');
        }
    }
    Ok(())
}

/// What the reading of colorant names and process components keeps ([`crate::walk::Source`]).
#[derive(Default)]
struct Kept {
    budget: Budget,
    faults: Faults,
    values: Held,
    inks: Components,
    /// Names arrays by reference: an ink of the conversion is there.
    wanted: BTreeMap<ObjId, bool>,
}

fn real(value: f32) -> Object {
    match ifpdf_model::Real::new(f64::from(value)) {
        Ok(real) => Object::Real(real),
        Err(_) => Object::Int(0),
    }
}

/// Where the conversion writes.
#[derive(Clone, Debug)]
struct Out {
    /// New space: `/DeviceCMYK`, `/DeviceGray`, `/DeviceRGB` or the alternate as in the file.
    space: Object,
    /// Device: values are clamped to [0, 1].
    device: bool,
    /// The `/Range` of an alternate that is the output profile, where it is not [0 1]: the values are
    /// clamped by it before `device`, as the render clamps a tint ([`image::clip`]).
    clamp: Option<Vec<(f32, f32)>>,
}

impl Out {
    /// The value `value` of component `k` as the new space takes it.
    fn value(&self, k: usize, value: f32) -> f32 {
        let value = match self.clamp.as_ref().and_then(|clamp| clamp.get(k)) {
            Some(&pair) => image::clip(value, pair),
            None if value.is_finite() => value,
            None => 0.0,
        };
        match self.device {
            true => value.clamp(0.0, 1.0),
            false => value,
        }
    }

    /// The channels the clamp paints whatever the function gives (bits C, M, Y, K).
    fn painted(&self) -> u8 {
        (0..4)
            .filter(|&k| self.clamp.is_some() && self.value(k, 0.0) != 0.0)
            .fold(0, |mask, k| mask | (1 << k))
    }

    /// The clamp in the key of a memo.
    fn clamp_bits(&self) -> Option<Vec<[u32; 2]>> {
        let pairs = self.clamp.as_ref()?.iter();
        Some(pairs.map(|(lo, hi)| [lo.to_bits(), hi.to_bits()]).collect())
    }
}

/// How the values of a space are converted.
enum Conv {
    /// Separation or DeviceN as a whole: the tint transform into the alternate; `tint` — its record
    /// in the file (the kind of function for shadings, R14).
    Tint {
        /// A stable number for the value cache: not an address.
        id: u64,
        function: Box<Function>,
        out: Out,
        tint: Object,
        /// The caller's composed function the definition is mapped to (decision 5).
        g: Option<ObjId>,
    },
    /// NChannel of converted and process inks: DeviceCMYK with the mixing of R9.
    Mix { id: u64, parts: Vec<Part> },
    /// A pattern with a converted base: the components of the base.
    Pattern(Rc<Conv>),
    /// Indexed over a converted base: the table is converted, the indices are as before; a mask —
    /// the base became DeviceN of the trace (the table — in the mask channels; item 7, decision 3).
    Indexed(Option<u8>),
}

enum Part {
    Process(usize),
    Spot(Box<Function>, Object),
    Skip,
}

impl Conv {
    /// Key of the value cache: the conversion number, for a pattern — of its base; Indexed does not
    /// change values (one identity for all).
    fn key(&self) -> u64 {
        match self {
            Conv::Tint { id, .. } | Conv::Mix { id, .. } => *id,
            Conv::Pattern(base) => base.key(),
            Conv::Indexed(_) => 0,
        }
    }

    fn inputs(&self) -> usize {
        match self {
            Conv::Tint { function, .. } => function.inputs(),
            Conv::Mix { parts, .. } => parts.len(),
            Conv::Pattern(base) => base.inputs(),
            Conv::Indexed(_) => 1,
        }
    }

    /// Values in the new space.
    /// Each function evaluation is from the `ops` budget of the edit (`Limits::function_ops`, as in
    /// the renderer): the estimate [`Function::cost`] is charged before the evaluation, if it is
    /// not enough — `pdf.limit`.
    fn translate(&self, inputs: &[f32], ops: &Cell<u64>) -> Result<Vec<f32>, Error> {
        let eval = |function: &Function, inputs: &[f32]| spend_eval(function, inputs, ops);
        match self {
            Conv::Tint { function, out, .. } => {
                let mut values = eval(function, inputs)?;
                for (k, value) in values.iter_mut().enumerate() {
                    *value = out.value(k, *value);
                }
                Ok(values)
            }
            Conv::Mix { parts, .. } => {
                let mut cmyk = [0f32; 4];
                for (part, value) in parts.iter().zip(inputs) {
                    match part {
                        Part::Process(k) => {
                            if let Some(slot) = cmyk.get_mut(*k) {
                                *slot = blend_process(*slot, *value);
                            }
                        }
                        Part::Spot(function, _) => {
                            let values = eval(function, &[*value])?;
                            for (slot, add) in cmyk.iter_mut().zip(values) {
                                *slot = blend_process(*slot, add);
                            }
                        }
                        Part::Skip => {}
                    }
                }
                Ok(cmyk.iter().map(|v| v.clamp(0.0, 1.0)).collect())
            }
            Conv::Pattern(base) => base.translate(inputs, ops),
            Conv::Indexed(_) => Ok(inputs.to_vec()),
        }
    }

    /// Initial colour after `cs` (§8.6.6.4: tint 1.0) — only for Separation and DeviceN.
    fn initial(&self, values: &mut Values) -> Result<Option<Vec<f32>>, Error> {
        match self {
            Conv::Tint { .. } | Conv::Mix { .. } => {
                Ok(Some(values.get(self, &vec![1.0; self.inputs()])?))
            }
            _ => Ok(None),
        }
    }

    /// New values of `sc`/`scn` operands and the pattern name; `None` — no edit.
    /// Operands — numbers by the count of the space's inputs, for a pattern — also the last name
    /// (ISO 32000-2 §8.6.8, Table 73); otherwise — a refusal of broken content at the place `site`
    /// (stream, offset): a conversion 'as it turns out' would change the picture.
    ///
    fn operands(
        &self,
        operands: &[Object],
        values: &mut Values,
        site: (ObjId, u64),
    ) -> Result<Option<Operands>, Error> {
        if matches!(self, Conv::Indexed(_)) {
            return Ok(None);
        }
        let pattern = matches!(self, Conv::Pattern(_));
        let (numbers, name) = match operands.split_last() {
            Some((Object::Name(name), rest)) if pattern => (rest, Some(name.clone())),
            _ => (operands, None),
        };
        if pattern && numbers.is_empty() {
            return Ok(None);
        }
        let bad = |what: &str| {
            malformed(format!(
                "stream {}, offset {}: sc/scn operands: {what} (the space expects numbers: {}{})",
                site.0.num,
                site.1,
                self.inputs(),
                if pattern { " and a pattern name" } else { "" }
            ))
        };
        if numbers.len() != self.inputs() {
            return Err(bad(&format!("{} numbers", numbers.len())));
        }
        if pattern && name.is_none() {
            return Err(bad("no pattern name"));
        }
        if numbers
            .iter()
            .any(|operand| !matches!(operand, Object::Int(_) | Object::Real(_)))
        {
            return Err(bad("not a number"));
        }
        let inputs: Vec<f32> = numbers.iter().map(number).collect();
        Ok(Some((values.get(self, &inputs)?, name)))
    }
}

/// New operand values and the pattern name.
type Operands = (Vec<f32>, Option<Name>);

/// Unit of a space ([`op_key`]) and kind ([`op_unit`]).
type Unit = (Vec<u8>, u8);

/// Operands of `sc`/`scn`: the values and the pattern name, separated by a space.
fn operand_bytes(values: &[f32], name: Option<&Name>) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    for value in values {
        write_number(&mut out, *value);
        out.push(b' ');
    }
    if let Some(name) = name {
        ifpdf_cos::write::object(&mut out, &Object::Name(name.clone()))
            .map_err(|e| Error::new("inks.malformed", e.message))?;
        out.push(b' ');
    }
    Ok(out)
}

/// Classes of executions of vector painting by side: the side's overprint is off; on at `/OPM 1`;
/// on at `/OPM` ≠ 1.
const NO_OP: u8 = 1;
const OP_OPM1: u8 = 2;
const OP_OTHER: u8 = 4;

/// Unit of the overprint decision: a record of the tint transform of Separation or DeviceN in the
/// file (a reference or a direct dictionary) — the same for the resource-record parsing and for the
/// interpreter.
fn op_key(tint: &Object) -> Result<Vec<u8>, Error> {
    let mut key = Vec::new();
    ifpdf_cos::write::object(&mut key, tint).map_err(|e| malformed(e.message))?;
    Ok(key)
}

/// Record of the tint transform of a parsed space (as in [`Converter::parsed`]).
pub(crate) fn tint_record(tint: &Src) -> Object {
    match tint {
        Src::Value(value) => value.id().map_or_else(
            || value.object().cloned().unwrap_or(Object::Null),
            Object::Ref,
        ),
        Src::Inline(object) => object.clone(),
    }
}

/// Unit of the painting space and kind: 0 — Separation or DeviceN, 1 — Indexed over it, 2 — a
/// pattern over it.
fn op_unit(space: &ColorSpace, depth: usize) -> Option<Unit> {
    if depth > DEPTH {
        return None;
    }
    match space {
        ColorSpace::Separation { tint, .. } | ColorSpace::DeviceN { tint, .. } => {
            op_key(&tint_record(tint)).ok().map(|key| (key, 0))
        }
        ColorSpace::Indexed { base, .. } => op_unit(base, depth + 1).map(|(key, _)| (key, 1)),
        ColorSpace::Pattern { base: Some(base) } => {
            op_unit(base, depth + 1).map(|(key, _)| (key, 2))
        }
        _ => None,
    }
}

/// Function evaluation from the `ops` budget of the edit (`Limits::function_ops`, as in the
/// renderer): the estimate [`Function::cost`] is charged before the evaluation, if it is not
/// enough — `pdf.limit`.
fn spend_eval(function: &Function, inputs: &[f32], ops: &Cell<u64>) -> Result<Vec<f32>, Error> {
    let cost = function.cost().max(1);
    let left = ops.get();
    if left < cost {
        return Err(Error::new(
            "pdf.limit",
            "spot ink replacement: tint function work exceeds the function_ops limit",
        ));
    }
    ops.set(left - cost);
    let mut outputs = vec![0f32; function.outputs()];
    function
        .eval(inputs, &mut outputs, Reading::Gs)
        .map_err(|fault| {
            Error::new(
                "inks.convert_unsupported",
                format!("the tint function cannot be evaluated: {}", fault.name()),
            )
        })?;
    Ok(outputs)
}

/// Evaluation budget and the cache of converted values by (space, inputs): repeats of one colour
/// are counted once (up to 2^20 entries, beyond that — without a cache; R15).
pub(crate) struct Values {
    ops: Cell<u64>,
    cache: BTreeMap<(u64, Vec<u32>), Vec<f32>>,
    /// The next conversion number (from 1; 0 — Indexed).
    next: u64,
}

const CACHE: usize = 1 << 20;

impl Values {
    fn new(ops: u64) -> Values {
        Values {
            ops: Cell::new(ops),
            cache: BTreeMap::new(),
            next: 0,
        }
    }

    fn get(&mut self, conv: &Conv, inputs: &[f32]) -> Result<Vec<f32>, Error> {
        let key = (
            conv.key(),
            inputs.iter().map(|v| v.to_bits()).collect::<Vec<u32>>(),
        );
        if let Some(found) = self.cache.get(&key) {
            return Ok(found.clone());
        }
        let found = conv.translate(inputs, &self.ops)?;
        if self.cache.len() < CACHE {
            self.cache.insert(key, found.clone());
        }
        Ok(found)
    }

    /// Number of a new conversion.
    fn id(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    /// A function outside the conversion of a space (f of a shading when sampled, R14) — the same
    /// budget.
    fn eval(&self, function: &Function, inputs: &[f32]) -> Result<Vec<f32>, Error> {
        spend_eval(function, inputs, &self.ops)
    }
}

fn number(object: &Object) -> f32 {
    match object {
        Object::Int(value) => *value as f32,
        Object::Real(real) => real.value() as f32,
        _ => 0.0,
    }
}

/// The value at the end of the reference `object` into `doc`, at most [`DEPTH`] steps away.
fn deref(doc: &Document, object: &Object) -> Result<Object, Error> {
    let mut object = object.clone();
    for _ in 0..DEPTH {
        let Object::Ref(id) = object else {
            return Ok(object);
        };
        object = match doc.value(id)? {
            Some(value) => value.object().cloned().unwrap_or(Object::Ref(id)),
            None => Object::Null,
        };
        if object == Object::Ref(id) {
            return Ok(object);
        }
    }
    Ok(object)
}

/// What an object read for a number is: the number, 0 for what is none, or a reference to follow.
#[derive(Clone, Copy)]
enum Found {
    Number(f32),
    Next(ObjId),
}

/// The objects read for a number, those of the caller's map of alternates under `true`.
type Steps = BTreeMap<(bool, ObjId), Found>;

/// The numbers of an array of `doc`, each by its own reference too (ISO 32000-2, 7.3.10); what is
/// no number at the end of one is 0. Each object is read once per conversion and kept in `steps`,
/// `mapped` for the caller's document: references in turn to a few objects that together exceed the
/// document's cache would parse a long one anew in every place of an array.
fn numbers(
    doc: &Document,
    mapped: bool,
    steps: &mut Steps,
    list: &[Object],
) -> Result<Vec<f32>, Error> {
    let mut end = |item: &Object| {
        let Object::Ref(mut id) = *item else {
            return Ok(number(item));
        };
        for _ in 0..DEPTH {
            let step = match steps.get(&(mapped, id)) {
                Some(step) => *step,
                None => {
                    let Some(value) = doc.value(id)? else {
                        break;
                    };
                    let step = match value.object() {
                        Some(Object::Ref(next)) => Found::Next(*next),
                        Some(value) => Found::Number(number(value)),
                        None => Found::Number(0.0),
                    };
                    steps.insert((mapped, id), step);
                    step
                }
            };
            match step {
                Found::Next(next) => id = next,
                Found::Number(value) => return Ok(value),
            }
        }
        Ok(0.0)
    };
    list.iter().map(&mut end).collect()
}

/// The shortest form of an f32 (the output render will read the same f32; R14 — for values of [0,
/// 1] there are never more than 16 characters).
fn write_number(out: &mut Vec<u8>, value: f32) {
    if value.fract() == 0.0 && value.abs() < 2_147_483_648.0 {
        out.extend_from_slice((value as i64).to_string().as_bytes());
    } else {
        out.extend_from_slice(format!("{value}").as_bytes());
    }
}

/// Key of the conversion of a parsed space: the record of the tint transform, the device, the clamp
/// ([`Out::clamp_bits`]) and g's number.
type ParsedKey = (Vec<u8>, bool, Option<Vec<[u32; 2]>>, Option<ObjId>);

/// Conversion: inks, document, parsed spaces.
pub(crate) struct Converter<'d> {
    doc: &'d Document,
    targets: BTreeSet<Vec<u8>>,
    links: &'d Links,
    kept: Kept,
    memo: BTreeMap<ObjId, Option<(Rc<Conv>, Object)>>,
    /// Direct definitions — by the record of the value: one per value (R16).
    direct: BTreeMap<Vec<u8>, Option<(Rc<Conv>, Object)>>,
    /// Conversions of parsed spaces ([`ParsedKey`]).
    parsed_memo: BTreeMap<ParsedKey, Rc<Conv>>,
    /// Parsed functions by reference (B-S2).
    functions: BTreeMap<ObjId, Rc<Function>>,
    /// See [`numbers`].
    steps: Steps,
    /// The profiles read without the answer of the render, whose budget has run out.
    icc_unasked: usize,
    /// The answers of [`Converter::output_profile`] by profile stream.
    output: BTreeMap<ObjId, bool>,
    /// How the render reads the numbers of an ICCBased alternate, by profile stream; `None`:
    /// as [0 1].
    icc: BTreeMap<ObjId, Option<ifpdf_color::IccRanges>>,
    /// What asking the render for them may still take.
    icc_work: Work,
    /// Compositions of shadings by (f, g, domain) and the new functions by them and the mask
    /// (B-S1).
    composed: BTreeMap<shading::ComposeKey, Rc<shading::Composed>>,
    made: BTreeMap<(shading::ComposeKey, Option<u8>), shading::NewFunction>,
    work: Work,
    limits: ColorLimits,
    values: Values,
    devicen: BTreeSet<Vec<u8>>,
    nchannel: usize,
    not_cmyk: BTreeSet<ObjId>,
    not_cmyk_direct: usize,
    /// The new image data in total — at most `file_bytes` of the document (R15).
    new_bytes: u64,
    file_bytes: u64,
    /// Images referring to a mask; `/Matte′` by mask and the count of converted ones.
    smask_users: BTreeMap<ObjId, usize>,
    mattes: BTreeMap<ObjId, (Object, usize)>,
    /// Places of `Do` and `BI … EI` of streams: (stream, start) → span of the record.
    calls: BTreeMap<(ObjId, u64), Span>,
    /// Inline images waiting for the overprint decision.
    inlines: Vec<Inline>,
    /// Inline images outside `/Contents` with the name `/CS` from the caller (A-S2): (stream, start
    /// of `BI`).
    inline_names: BTreeSet<(ObjId, u64)>,
    paints_nothing: usize,
    /// Kind of the functions of shadings by object and the count of parsed nodes (R14, R15).
    shapes: BTreeMap<ObjId, Rc<crate::function::Shape>>,
    shape_nodes: usize,
    /// Shadings by sampling and under overprint with a type 4 channel (R14 warnings).
    sampled: usize,
    /// Units ([`op_key`]) painted at least once under overprint without `/OPM 1` (item 10): the
    /// record is converted into a DeviceN of process inks not identically equal to zero.
    overprint: BTreeSet<Vec<u8>>,
    /// Masks of the process inks of the conversions of these units: conversion number → mask.
    masks: BTreeMap<u64, u8>,
    /// Places of `cs`/`sc`/`scn` whose colour is painted under overprint without `/OPM 1`.
    op_sites: BTreeSet<(ObjId, u64)>,
    /// Paintings under overprint with a zero in the trace channel by kind ([`VECTOR`], [`IMAGE`],
    /// [`SHADING`], [`PATTERN`]) and the first object (the painting stream, image, shading holder).
    op_zero: [usize; 4],
    op_zero_at: Option<ObjId>,
    /// A trace zero under overprint.
    pub(crate) mode: OverprintZero,
    /// Paintings of units under overprint at `/OPM 1`.
    opm1: BTreeMap<Vec<u8>, Opm1>,
    /// Conversions for which the decision of item 10 has been made (parsing of the record and the
    /// interpreter).
    decided: BTreeSet<u64>,
    /// Conversions with a zero of the observed component under overprint at `/OPM 1`: the record —
    /// DeviceN, and with all four (DeviceCMYK at `/OPM 1` does not paint a zero).
    full: BTreeSet<u64>,
    /// Units whose paintings at `/OPM 1` are already in the count `op_zero`.
    zero_units: BTreeSet<Vec<u8>>,
    /// Holder of the space being parsed (resources, shading, image): the object of the refusal of
    /// an NChannel with an unusable tint transform, if the space is direct.
    ///
    holder: Option<ObjId>,
    /// The document has overprint (the overprint pass ran): conversion traces are counted.
    risky: bool,
    /// Trace of a conversion (number → by parsing, by evaluation): the union of the traces of its
    /// inks over all spaces of the document and the named process ones.
    ///
    traces: BTreeMap<u64, (u8, u8)>,
    /// Ink → group of inks linked by shared DeviceN, and the traces of the groups (by parsing, by
    /// evaluation; without the named process ones).
    groups: BTreeMap<Name, usize>,
    group_traces: Vec<(u8, u8)>,
    /// Survey of the document's spaces before the decisions: the inks of a space and its own
    /// traces.
    survey: Option<Vec<Surveyed>>,
    /// Which profile the alternate ICCBased N = 4 is compared with.
    destination: crate::plan::Destination<'d>,
    /// See [`Conversion::process_off`].
    process_off: BTreeSet<Option<ObjId>>,
    /// The caller's alternate map and scope.
    compose: crate::plan::Compose<'d>,
}

/// Survey record: the inks of the space, the own traces by parsing and by evaluation. The records of
/// all spaces are held at once, so an ink shares the bytes of its name object.
///
type Surveyed = (Vec<Name>, u8, u8);

/// Limit of the number of tint transform probes in the trace search.
///
pub(crate) const PROBE_LIMIT: usize = 4096;

/// Probe grid of the trace: one input — k/1024, k = 0..=1024 (1 025 points with the ends); several
/// — the corners (at 2^n not more than a quarter of the limit, otherwise two: all 0 and all 1), the
/// diagonal (all inputs j/256), the axes (each input j/64 with the others 0, then with the others
/// 1, until the limit is exhausted) and a coarse grid with the step 1/s, where (s + 1)^n is not
/// more than the rest of the limit; in total not more than [`PROBE_LIMIT`].
///
pub(crate) fn probe_grid(n: usize) -> Vec<Vec<f32>> {
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return (0..=1024u16).map(|k| vec![f32::from(k) / 1024.0]).collect();
    }
    let mut out: Vec<Vec<f32>> = Vec::new();
    if n < 64 && (1usize << n) <= PROBE_LIMIT / 4 {
        for bits in 0..(1usize << n) {
            out.push((0..n).map(|i| ((bits >> i) & 1) as f32).collect());
        }
    } else {
        out.push(vec![0.0; n]);
        out.push(vec![1.0; n]);
    }
    for j in 1..256u16 {
        out.push(vec![f32::from(j) / 256.0; n]);
    }
    for rest in [0.0f32, 1.0] {
        for i in 0..n {
            for j in 1..64u8 {
                if out.len() >= PROBE_LIMIT {
                    return out;
                }
                let mut probe = vec![rest; n];
                if let Some(slot) = probe.get_mut(i) {
                    *slot = f32::from(j) / 64.0;
                }
                out.push(probe);
            }
        }
    }
    let room = PROBE_LIMIT.saturating_sub(out.len());
    let mut steps = 1usize;
    while (steps + 2)
        .checked_pow(u32::try_from(n).unwrap_or(u32::MAX))
        .is_some_and(|count| count <= room)
    {
        steps += 1;
    }
    if steps >= 2 {
        let total = (steps + 1).pow(u32::try_from(n).unwrap_or(0));
        for index in 0..total {
            let mut rest = index;
            let mut probe = Vec::with_capacity(n);
            for _ in 0..n {
                probe.push((rest % (steps + 1)) as f32 / steps as f32);
                rest /= steps + 1;
            }
            out.push(probe);
        }
    }
    out
}

/// Inline image with a conversion: the record, the dictionary without `/CS` and `/D`, the
/// conversion.
struct Inline {
    span: Span,
    dict: Dict,
    tail: Vec<u8>,
    translated: Translated,
}

fn malformed(error: impl std::fmt::Display) -> Error {
    Error::new("inks.malformed", error.to_string())
}

impl<'d> Converter<'d> {
    pub(crate) fn new(
        doc: &'d Document,
        links: &'d Links,
        targets: BTreeSet<Vec<u8>>,
    ) -> Converter<'d> {
        let limits = ColorLimits::default();
        Converter {
            doc,
            targets,
            links,
            kept: Kept::default(),
            memo: BTreeMap::new(),
            direct: BTreeMap::new(),
            parsed_memo: BTreeMap::new(),
            functions: BTreeMap::new(),
            steps: Steps::new(),
            icc_unasked: 0,
            output: BTreeMap::new(),
            icc: BTreeMap::new(),
            icc_work: Work::new(limits.decoded),
            composed: BTreeMap::new(),
            made: BTreeMap::new(),
            work: Work::new(limits.decoded),
            values: Values::new(limits.function_ops),
            limits,
            devicen: BTreeSet::new(),
            nchannel: 0,
            not_cmyk: BTreeSet::new(),
            not_cmyk_direct: 0,
            new_bytes: 0,
            file_bytes: doc.store().limits().file_bytes as u64,
            smask_users: BTreeMap::new(),
            mattes: BTreeMap::new(),
            calls: BTreeMap::new(),
            inlines: Vec::new(),
            inline_names: BTreeSet::new(),
            paints_nothing: 0,
            shapes: BTreeMap::new(),
            shape_nodes: 0,
            sampled: 0,
            overprint: BTreeSet::new(),
            masks: BTreeMap::new(),
            op_sites: BTreeSet::new(),
            op_zero: [0; 4],
            op_zero_at: None,
            mode: OverprintZero::default(),
            opm1: BTreeMap::new(),
            decided: BTreeSet::new(),
            full: BTreeSet::new(),
            zero_units: BTreeSet::new(),
            holder: None,
            risky: false,
            traces: BTreeMap::new(),
            groups: BTreeMap::new(),
            group_traces: Vec::new(),
            survey: None,
            destination: crate::plan::Destination::Render,
            process_off: BTreeSet::new(),
            compose: crate::plan::Compose::default(),
        }
    }

    /// The decision of item 10 for the conversion `conv` of a record with the tint transform `tint`
    /// (in the file) and the alternate DeviceCMYK; `named` — the process inks named in the source
    /// DeviceN (bits C, M, Y, K), `names` — the inks of the space. The trace of a conversion —
    /// [`Self::trace_of`].
    /// The record — the DeviceN of the trace, if the unit is painted under overprint without `/OPM
    /// 1` or under overprint at `/OPM 1` with a zero of the trace component (where DeviceCMYK does
    /// not paint a zero; decision 2 of item 6); otherwise — DeviceCMYK, as before.
    fn decide(
        &mut self,
        tint: Option<&Object>,
        conv: &Rc<Conv>,
        cmyk: bool,
        named: u8,
        names: &[Name],
    ) -> Result<(), Error> {
        if !cmyk || !self.risky {
            return Ok(());
        }
        let Some(tint) = tint else {
            return Ok(());
        };
        if !self.decided.insert(conv.key()) {
            return Ok(());
        }
        let key = op_key(tint)?;
        let (_, probed) = self.trace_of(conv, named, names, &key)?;
        if self.survey.is_some() {
            return Ok(());
        }
        let other = self.overprint.contains(&key);
        if !other && !self.opm1.contains_key(&key) {
            return Ok(());
        }
        // Components observed under `/OPM 1` (item 8, decision 2): `erase` and `erase_vector` — the
        // whole trace (the object of a converted spot ink paints all the channels of the trace, a
        // zero too; item 6, decision 2); `keep` — only the named process ones (the input paints
        // them explicitly; item 6, decision 1). The warning count includes zeros of the whole trace
        // at any value.
        let watch = match self.mode {
            OverprintZero::Keep => named,
            OverprintZero::Erase => probed,
            OverprintZero::EraseVector => probed,
        };
        let mut zeros = 0usize;
        let mut counted = 0usize;
        let mut first = None;
        if let Some(found) = self.opm1.get(&key) {
            for (vector, (count, at)) in &found.values {
                if vector.len() != conv.inputs() {
                    continue;
                }
                let inputs: Vec<f32> = vector.iter().map(|bits| f32::from_bits(*bits)).collect();
                let out = self.values.get(conv, &inputs)?;
                let zero = |mask: u8| {
                    out.iter()
                        .enumerate()
                        .any(|(k, v)| mask & (1 << k) != 0 && *v == 0.0)
                };
                if zero(probed) {
                    counted = counted.saturating_add(*count);
                    first = first.or(*at);
                }
                if zero(watch) {
                    zeros = zeros.saturating_add(*count);
                }
            }
        }
        // The mask is the trace by evaluation (the probe grid) at any `/OPM`: by parsing the kind
        // of function (type 4 — 'unknown', type 0 — 'not zero') a channel outside the trace would
        // get into DeviceCMYK and at `/OPM` ≠ 1 would knock out the background. A value outside the
        // grid is caught by [`Self::masked`] — with a refusal.
        //
        let mask = probed;
        if (other || zeros > 0) && mask != 0 {
            self.masks.insert(conv.key(), mask);
        }
        if zeros > 0 && mask != 0 {
            self.full.insert(conv.key());
        }
        if counted > 0 && self.zero_units.insert(key) {
            self.op_zero[VECTOR] = self.op_zero[VECTOR].saturating_add(counted);
            self.op_zero_at = self.op_zero_at.or(first);
        }
        Ok(())
    }

    /// The trace of the conversion `conv` (bits C, M, Y, K): by parsing — process inks not
    /// identically equal to zero (the same functions as those of shadings), by evaluation — those
    /// of them that are not zero in at least one probe (the grid [`probe_grid`] and the painting
    /// values of the unit `key` under `/OPM 1`). The trace is by ink (item 7, decision 1): the
    /// traces of the ink groups `names` over all spaces of the document (the survey before the
    /// decisions) and the named process inks `named` (the input paints them explicitly, a zero
    /// too; item 6, decision 1) are added to its own. In the survey the own trace is recorded, the
    /// group is not there yet.
    fn trace_of(
        &mut self,
        conv: &Rc<Conv>,
        named: u8,
        names: &[Name],
        key: &[u8],
    ) -> Result<(u8, u8), Error> {
        let named = match &**conv {
            Conv::Mix { parts, .. } => parts.iter().fold(named, |m, part| match part {
                Part::Process(k) if *k < 4 => m | (1 << k),
                _ => m,
            }),
            _ => named,
        };
        let g = self.g_spec(conv)?;
        let painted = match &**conv {
            Conv::Tint { out, .. } => out.painted(),
            _ => 0,
        };
        let parse = (0..4)
            .filter(|&k| g.zero(k) != crate::function::Zero::Yes)
            .fold(painted, |m, k| m | (1 << k));
        let n = conv.inputs();
        let mut probes = probe_grid(n);
        if let Some(found) = self.opm1.get(key) {
            probes.extend(
                found
                    .values
                    .keys()
                    .filter(|vector| vector.len() == n)
                    .map(|vector| vector.iter().map(|bits| f32::from_bits(*bits)).collect()),
            );
        }
        let mut seen = 0u8;
        for probe in &probes {
            let out = self.values.get(conv, probe)?;
            for (k, v) in out.iter().enumerate().take(4) {
                if *v != 0.0 {
                    seen |= 1 << k;
                }
            }
            if seen & parse == parse {
                break;
            }
        }
        let own = (parse, seen & parse);
        if let Some(survey) = self.survey.as_mut() {
            survey.push((names.to_vec(), own.0, own.1));
            return Ok((own.0 | named, own.1 | named));
        }
        let mut group = own;
        for name in names {
            if let Some((p, s)) = self
                .groups
                .get(name)
                .and_then(|g| self.group_traces.get(*g))
            {
                group.0 |= p;
                group.1 |= s;
            }
        }
        let trace = (group.0 | named, group.1 | named);
        self.traces.insert(conv.key(), trace);
        Ok(trace)
    }

    /// Conversion with the mask of item 10; all four — DeviceCMYK as before, except a zero under
    /// overprint at `/OPM 1` (then DeviceN of all four).
    fn process_mask(&self, conv: &Conv) -> Option<u8> {
        match conv {
            Conv::Tint { .. } | Conv::Mix { .. } => self
                .masks
                .get(&conv.key())
                .copied()
                .filter(|m| *m != 0xF || self.full.contains(&conv.key())),
            _ => None,
        }
    }

    /// Mask of the base of an Indexed or a pattern that became the DeviceN of the trace (item 7,
    /// decision 3).
    fn wrap_mask(&self, conv: &Conv) -> Option<u8> {
        match conv {
            Conv::Indexed(mask) => *mask,
            Conv::Pattern(base) => self.process_mask(base),
            _ => None,
        }
    }

    /// Values of the place `site` by the mask of item 10: under overprint a mask component with a
    /// zero — into the count `inks.convert_overprint_zero`; a mask not of all four — only its
    /// components.
    fn masked(
        &mut self,
        conv: &Conv,
        values: Vec<f32>,
        site: (ObjId, u64),
    ) -> Result<Vec<f32>, Error> {
        let Some(mask) = self.masks.get(&conv.key()).copied() else {
            return Ok(values);
        };
        if !matches!(
            conv,
            Conv::Tint { .. } | Conv::Mix { .. } | Conv::Pattern(_)
        ) || values.len() != 4
        {
            return Ok(values);
        }
        // The trace by evaluation (item 6) could miss a channel: a value outside the mask would be
        // lost — a refusal, not a silent corruption.
        if values
            .iter()
            .enumerate()
            .any(|(k, v)| mask & (1 << k) == 0 && *v != 0.0)
        {
            return Err(Error::new(
                "inks.convert_unsupported",
                format!(
                    "stream {}: the spot ink conversion under overprint gives an ink outside the trace found by probing the tint function",
                    site.0.num
                ),
            )
            .at(site.0));
        }
        if self.op_sites.contains(&site)
            && values
                .iter()
                .enumerate()
                .any(|(k, v)| mask & (1 << k) != 0 && *v == 0.0)
        {
            let kind = if matches!(conv, Conv::Pattern(_)) {
                PATTERN
            } else {
                VECTOR
            };
            self.zero_paints(kind, 1, site.0);
        }
        if mask == 0xF {
            return Ok(values);
        }
        Ok(values
            .into_iter()
            .enumerate()
            .filter(|(k, _)| mask & (1 << k) != 0)
            .map(|(_, v)| v)
            .collect())
    }

    /// Named process inks of the DeviceN names (bits C, M, Y, K).
    fn named_process<'a>(&self, names: impl Iterator<Item = &'a [u8]>) -> u8 {
        names.fold(0, |m, name| match PROCESS.iter().position(|p| *p == name) {
            Some(k) => m | (1 << k),
            None => m,
        })
    }

    fn source(&mut self) -> Source<'_> {
        Source {
            doc: self.doc,
            links: self.links,
            budget: &mut self.kept.budget,
            faults: &mut self.kept.faults,
            values: &mut self.kept.values,
        }
    }

    /// The process components of the attributes `attributes` (element 4 of a DeviceN); empty for a
    /// plain DeviceN.
    fn process_inks(&mut self, attributes: Option<&Object>) -> Result<ProcessInks, Error> {
        let Some(attributes) = attributes else {
            return Ok(ProcessInks::default());
        };
        let mut source = Source {
            doc: self.doc,
            links: self.links,
            budget: &mut self.kept.budget,
            faults: &mut self.kept.faults,
            values: &mut self.kept.values,
        };
        self.kept.inks.of(attributes, &mut source)
    }

    /// The names array `names` of a DeviceN. `None`: no array, or an element is no name: the parse
    /// refuses such a space, nothing is painted by it.
    fn names_of(&mut self, names: Option<&Object>) -> Result<Option<Vec<Colorant>>, Error> {
        let links = self.links;
        let found = match names {
            Some(names) => at(names, &mut self.source())?,
            None => None,
        };
        let Some(Object::Array(list)) = found.as_ref().and_then(At::object) else {
            return Ok(None);
        };
        self.kept.budget.spend(list.len())?;
        let budget = &mut self.kept.budget;
        let names = list.iter().map(|item| links.colorant(item, budget));
        names.collect()
    }

    /// The colorant name `item` of a Separation.
    fn name_of(&mut self, item: Option<&Object>) -> Result<Option<Colorant>, Error> {
        match item {
            Some(item) => self.links.colorant(item, &mut self.kept.budget),
            None => Ok(None),
        }
    }

    /// An ink of the conversion is among the names `names` of a DeviceN; by reference — once per
    /// array.
    fn wanted(&mut self, names: &Object) -> Result<bool, Error> {
        let end = names.as_ref_id().and_then(|id| self.links.end(id));
        if let Some(known) = end.and_then(|id| self.kept.wanted.get(&id)) {
            return Ok(*known);
        }
        let found = self.names_of(Some(names))?.unwrap_or_default();
        let found = found
            .iter()
            .any(|name| self.targets.contains(colorant_ink(name)));
        if let Some(end) = end {
            self.kept.wanted.insert(end, found);
        }
        Ok(found)
    }

    /// Inks of a space for the trace by ink: without process, `All`, `None`. `names`: each ink and
    /// whether byte 0 cut it.
    fn inks_of<'a>(&self, names: impl Iterator<Item = (&'a Name, bool)>) -> Vec<Name> {
        distinct(names)
            .filter(|(ink, cut)| {
                let name = key(ink, *cut);
                !process(name) && name != b"All" && !ifpdf_content::no_ink(name)
            })
            .map(|(ink, cut)| shared_key(ink, cut))
            .collect()
    }

    fn deref(&self, object: &Object) -> Result<Object, Error> {
        deref(self.doc, object)
    }

    /// [`numbers`] of the array `list` of the file.
    fn list(&mut self, list: &[Object]) -> Result<Vec<f32>, Error> {
        numbers(self.doc, false, &mut self.steps, list)
    }

    /// `/N` of the profile stream `id` of an ICCBased space.
    fn profile_n(&self, id: ObjId) -> Result<Option<i64>, Error> {
        let profile = self.doc.value(id)?;
        let n = profile.as_ref().and_then(|v| v.dict()?.get(b"N"));
        Ok(match n.map(|n| self.deref(n)).transpose()? {
            Some(Object::Int(n)) => Some(n),
            _ => None,
        })
    }

    /// The caller's alternate map entry of the definition with the file's records
    /// `alternate` and `tint` (decision 5): the map, the new alternate and g's number.
    pub(crate) fn mapped(
        &self,
        alternate: &Object,
        tint: &Object,
    ) -> Option<(&'d crate::plan::Alternates, Name, ObjId)> {
        let alternates = self.compose.alternates?;
        let key = crate::plan::definition_key(self.doc, alternate, tint)?;
        let (name, id) = alternates.map.get(&key)?;
        Some((alternates, name.clone(), *id))
    }

    /// [`Self::mapped`] of a definition parsed by the interpreter: the new alternate and g's
    /// number. The state's alternate may stand for a Device alternate of the file
    /// (`/Default*`): a definition not in the map by its parsed alternate, with another
    /// definition of its tint function in the map, is not told from that one and refused.
    fn mapped_parsed(
        &self,
        alternate: &ColorSpace,
        tint: &Object,
    ) -> Result<Option<(Name, ObjId)>, Error> {
        let Some(alternates) = self.compose.alternates else {
            return Ok(None);
        };
        let key = crate::plan::space_key(alternate, tint);
        if let Some((name, id)) = key.as_ref().and_then(|key| alternates.map.get(key)) {
            return Ok(Some((name.clone(), *id)));
        }
        let device = matches!(
            alternate,
            ColorSpace::DeviceGray | ColorSpace::DeviceRGB | ColorSpace::DeviceCMYK
        );
        let record = crate::plan::tint_key(tint);
        let shared = alternates
            .map
            .range((record.clone(), Vec::new())..)
            .next()
            .is_some_and(|((other, _), _)| *other == record);
        if shared && !device {
            return Err(Error::new(
                "inks.convert_context",
                "inherited ink color: the alternate of its definition is not known",
            ));
        }
        Ok(None)
    }

    /// The alternate as the conversion takes it, the mapped one, else the file's; and g's
    /// number of a mapped definition.
    fn alternate_of(&self, alternate: Object, tint: &Object) -> (Object, Option<ObjId>) {
        match self.mapped(&alternate, tint) {
            Some((_, name, g)) => (Object::Name(name), Some(g)),
            None => (alternate, None),
        }
    }

    /// g's number of a `/Colorants` Separation over DeviceCMYK with the tint function record
    /// `tint`, if the caller's map has this definition. The mix sums CMYK, so a definition
    /// mapped to another alternate (g of 1 or 3 outputs) is refused, not summed.
    pub(crate) fn mapped_colorant(&self, tint: &Object) -> Result<Option<ObjId>, Error> {
        let alternate = Object::Name(Name::new("DeviceCMYK"));
        match self.mapped(&alternate, tint) {
            Some((_, name, g)) if name.as_bytes() == b"DeviceCMYK" => Ok(Some(g)),
            Some(_) => Err(Error::new(
                "inks.convert_unsupported",
                "NChannel colorant mix: the mapped alternate of a colorant is not DeviceCMYK",
            )),
            None => Ok(None),
        }
    }

    /// The caller's scope admits a definition of this kind with this alternate (decision 6).
    fn admits(&self, device_n: bool, alternate: Option<&[u8]>) -> Result<bool, Error> {
        let scope = &self.compose.scope;
        let kind = if device_n {
            scope.device_n
        } else {
            scope.separation
        };
        Ok(kind
            && scope
                .alternate
                .as_ref()
                .is_none_or(|name| alternate == Some(name.as_bytes())))
    }

    /// Device name of an alternate object, after dereferencing.
    fn alternate_name(&self, alternate: Option<&Object>) -> Result<Option<Vec<u8>>, Error> {
        Ok(match alternate.map(|o| self.deref(o)).transpose()? {
            Some(Object::Name(name)) => Some(name.as_bytes().to_vec()),
            _ => None,
        })
    }

    fn function(&mut self, object: &Object, g: Option<ObjId>) -> Result<Function, Error> {
        // A mapped tint function is read as g from the caller's document (decision 5).
        let (doc, object) = match (self.compose.alternates, g) {
            (Some(alternates), Some(id)) => (&alternates.functions, Object::Ref(id)),
            _ => (self.doc, object.clone()),
        };
        let node = match &object {
            Object::Ref(id) => match doc.value(*id)? {
                Some(value) => Node::Value(value),
                None => return Err(Error::new("inks.malformed", "no tint function")),
            },
            other => Node::Object(other.clone()),
        };
        let mut reader = Reader {
            doc,
            limits: &self.limits,
            work: &mut self.work,
            reading: Reading::Gs,
        };
        match Function::parse(&mut reader, node).map_err(malformed)? {
            Ok(function) => Ok(function),
            Err(broken) => Err(Error::new(
                "inks.malformed",
                format!("tint function: {}", broken.0),
            )),
        }
    }

    /// A function by reference — one parse per object (f is shared by many shadings); a direct one
    /// — a parse per call.
    fn shared_function(&mut self, object: &Object) -> Result<Rc<Function>, Error> {
        let Object::Ref(id) = object else {
            return Ok(Rc::new(self.function(object, None)?));
        };
        if let Some(found) = self.functions.get(id) {
            return Ok(Rc::clone(found));
        }
        let function = Rc::new(self.function(object, None)?);
        self.functions.insert(*id, Rc::clone(&function));
        Ok(function)
    }

    /// The ICCBased N = 4 profile equals the output profile: by default — the output profile of the
    /// render, otherwise — by the caller's rule ([`crate::plan::Destination`]). One answer per profile
    /// stream: each decodes it from the budget of the document.
    fn output_profile(&mut self, id: ObjId) -> Result<bool, Error> {
        let same: &dyn Fn(&[u8]) -> bool = match self.destination {
            crate::plan::Destination::Render => &ifpdf_color::is_output_profile,
            crate::plan::Destination::Bytes(same) => same,
            crate::plan::Destination::Known(answer) => return Ok(answer),
        };
        if let Some(known) = self.output.get(&id) {
            return Ok(*known);
        }
        let Some(value) = self.doc.value(id)? else {
            return Ok(false);
        };
        let Some(stream) = value.stream() else {
            return Ok(false);
        };
        let mut data = Vec::new();
        self.doc
            .decode(stream, self.limits.decoded, &mut self.work, |block| {
                data.extend_from_slice(block)
            })
            .map_err(malformed)?;
        let answer = same(&data);
        self.output.insert(id, answer);
        Ok(answer)
    }

    /// The clamp of an alternate over the output profile with the profile stream `id`
    /// ([`Out::clamp`]); `None` — no `/Range`, an unreadable one or [0 1].
    fn output_clamp(&self, id: ObjId) -> Option<Vec<(f32, f32)>> {
        let range = self.icc_range(id, 4)?;
        range
            .iter()
            .any(|&pair| pair != (0.0, 1.0))
            .then_some(range)
    }

    /// The process space of an NChannel (`/Process /ColorSpace`) on the output profile: DeviceCMYK
    /// or ICCBased N = 4 by the rule [`Self::output_profile`]; no record — no.
    fn process_on_destination(&mut self, attributes: &Object) -> Result<bool, Error> {
        let mut source = self.source();
        let attributes = at(attributes, &mut source)?;
        let space = match attributes.as_ref().and_then(At::dict) {
            Some(attributes) => cmyk_process(attributes, &mut source)?,
            None => None,
        };
        match space {
            Some(Cmyk::Device) => Ok(true),
            Some(Cmyk::Profile(Some(id))) => self.output_profile(id),
            Some(Cmyk::Profile(None)) | None => Ok(false),
        }
    }

    /// Alternate colour space (R11, answer (B)): DeviceCMYK and ICCBased N = 4 equal to the output
    /// one — `/DeviceCMYK`; the others — the alternate itself.
    fn out(&mut self, alternate: &Object, holder: Option<ObjId>) -> Result<Out, Error> {
        let resolved = self.deref(alternate)?;
        let device = |name: &str, _cmyk: bool| Out {
            space: Object::Name(Name::new(name)),
            device: true,
            clamp: None,
        };
        let other = |cmyk: bool, this: &mut Self| {
            if !cmyk {
                match holder {
                    Some(id) => {
                        this.not_cmyk.insert(id);
                    }
                    None => this.not_cmyk_direct += 1,
                }
            }
            Out {
                space: alternate.clone(),
                device: false,
                clamp: None,
            }
        };
        match &resolved {
            Object::Name(name) => match name.as_bytes() {
                b"DeviceCMYK" => Ok(device("DeviceCMYK", true)),
                b"DeviceGray" => Ok({
                    let _ = other(false, self);
                    device("DeviceGray", false)
                }),
                b"DeviceRGB" => Ok({
                    let _ = other(false, self);
                    device("DeviceRGB", false)
                }),
                _ => Err(Error::new(
                    "inks.convert_unsupported",
                    "the alternate colour space of the ink is not supported",
                )),
            },
            Object::Array(items) => match items.first() {
                Some(Object::Name(family)) if family.as_bytes() == b"ICCBased" => {
                    let id = match items.get(1) {
                        Some(Object::Ref(id)) => Some(*id),
                        _ => None,
                    };
                    let n = id.map(|id| self.profile_n(id)).transpose()?;
                    let four = n == Some(Some(4));
                    if four
                        && let Some(id) = id
                        && self.output_profile(id)?
                    {
                        return Ok(Out {
                            clamp: self.output_clamp(id),
                            ..device("DeviceCMYK", true)
                        });
                    }
                    Ok(other(four, self))
                }
                Some(Object::Name(family))
                    if matches!(family.as_bytes(), b"Lab" | b"CalRGB" | b"CalGray") =>
                {
                    Ok(other(false, self))
                }
                _ => Err(Error::new(
                    "inks.convert_unsupported",
                    "the alternate colour space of the ink is not supported",
                )),
            },
            _ => Err(Error::new(
                "inks.convert_unsupported",
                "the alternate colour space of the ink is not supported",
            )),
        }
    }

    /// Space of a resource record: the conversion and the new value; not converted — `None`.
    fn space(
        &mut self,
        object: &Object,
        depth: usize,
    ) -> Result<Option<(Rc<Conv>, Object)>, Error> {
        if depth > DEPTH {
            return Err(Error::new(
                "pdf.limit",
                format!("nesting of colour spaces exceeds {DEPTH}"),
            ));
        }
        if let Object::Ref(id) = object {
            if let Some(known) = self.memo.get(id) {
                return Ok(known.clone());
            }
            let resolved = self.deref(object)?;
            let found = self.space_of(&resolved, Some(*id), depth)?;
            self.memo.insert(*id, found.clone());
            return Ok(found);
        }
        if !matches!(object, Object::Array(_)) {
            return Ok(None);
        }
        let mut key = Vec::new();
        value_key(&mut key, object)?;
        if let Some(known) = self.direct.get(&key) {
            return Ok(known.clone());
        }
        let found = self.space_of(object, None, depth)?;
        self.direct.insert(key, found.clone());
        Ok(found)
    }

    fn space_of(
        &mut self,
        object: &Object,
        id: Option<ObjId>,
        depth: usize,
    ) -> Result<Option<(Rc<Conv>, Object)>, Error> {
        let Object::Array(items) = object else {
            return Ok(None);
        };
        let links = self.links;
        let family = match items.first().and_then(|family| links.name(family)) {
            Some(name) => name.as_bytes().to_vec(),
            None => return Ok(None),
        };
        let found = self.family(&family, items, id, depth)?;
        // The decision of item 10 — by the record of the tint transform in the file.
        if matches!(family.as_slice(), b"Separation" | b"DeviceN")
            && let Some((conv, space)) = &found
        {
            let cmyk = matches!(space, Object::Name(n) if n.as_bytes() == b"DeviceCMYK");
            let device_n = family.as_slice() == b"DeviceN";
            let listed: Vec<Colorant> = match device_n {
                true => self.names_of(items.get(1))?.unwrap_or_default(),
                false => self.name_of(items.get(1))?.into_iter().collect(),
            };
            let (named, components) = if device_n {
                let components = self.process_inks(items.get(4))?;
                let named = self.named_process(listed.iter().map(|name| name.ink.as_bytes()))
                    | by_place(&components, &listed);
                (named, components)
            } else {
                (0, ProcessInks::default())
            };
            let own = listed
                .iter()
                .filter(|name| components.plane(&name.ink).is_none());
            let names = self.inks_of(own.map(|name| (&name.ink, name.cut())));
            self.decide(items.get(3), conv, cmyk, named, &names)?;
        }
        Ok(found)
    }

    /// Space of a record by family.
    fn family(
        &mut self,
        family: &[u8],
        items: &[Object],
        id: Option<ObjId>,
        depth: usize,
    ) -> Result<Option<(Rc<Conv>, Object)>, Error> {
        match family {
            b"Separation" => {
                let name = self.name_of(items.get(1))?;
                if !name.is_some_and(|name| self.targets.contains(colorant_ink(&name))) {
                    return Ok(None);
                }
                let (alternate, tint) = (
                    items.get(2).cloned().unwrap_or(Object::Null),
                    items.get(3).cloned().unwrap_or(Object::Null),
                );
                if !self.admits(false, self.alternate_name(Some(&alternate))?.as_deref())? {
                    return Ok(None);
                }
                let (alternate, g) = self.alternate_of(alternate, &tint);
                let out = self.out(&alternate, id)?;
                let function = Box::new(self.function(&tint, g)?);
                let space = out.space.clone();
                Ok(Some((
                    Rc::new(Conv::Tint {
                        id: self.values.id(),
                        function,
                        out,
                        tint,
                        g,
                    }),
                    space,
                )))
            }
            b"DeviceN" => self.devicen(items, id),
            b"Pattern" => {
                let Some(base) = items.get(1) else {
                    return Ok(None);
                };
                // The base is the DeviceN of the trace: `[/Pattern <base>]` with the base replaced
                // at write ([`ImageSpace::Wrapped`], item 7, decision 3).
                match self.space(base, depth + 1)? {
                    Some((conv, space)) => Ok(Some((
                        Rc::new(Conv::Pattern(conv)),
                        Object::Array(vec![Object::Name(Name::new("Pattern")), space]),
                    ))),
                    None => Ok(None),
                }
            }
            b"Indexed" | b"I" => self.indexed(items, depth),
            _ => Ok(None),
        }
    }

    fn devicen(
        &mut self,
        items: &[Object],
        id: Option<ObjId>,
    ) -> Result<Option<(Rc<Conv>, Object)>, Error> {
        if !self.admits(true, self.alternate_name(items.get(2))?.as_deref())? {
            return Ok(None);
        }
        let Some(names) = self.names_of(items.get(1))? else {
            return Ok(None);
        };
        if !names
            .iter()
            .any(|name| self.targets.contains(colorant_ink(name)))
        {
            return Ok(None);
        }
        let attributes = items.get(4);
        let mut source = self.source();
        let held = match attributes {
            Some(attributes) => at(attributes, &mut source)?,
            None => None,
        };
        let nchannel = match held.as_ref().and_then(At::dict) {
            Some(attributes) => nchannel(attributes, &mut source)?,
            None => false,
        };
        // `/Components` names of a CMYK `/Process` are process components by place, never
        // converted (ISO 32000-2 §8.6.6.5).
        let cmyk = self.process_inks(attributes)?;
        if !names.iter().any(|name| {
            self.targets.contains(colorant_ink(name)) && cmyk.plane(&name.ink).is_none()
        }) {
            return Ok(None);
        }
        let others = names.iter().filter(|name| {
            let key = colorant_ink(name);
            !self.targets.contains(key)
                && !process(key)
                && cmyk.plane(&name.ink).is_none()
                && !ifpdf_content::no_ink(key)
        });
        let others: Vec<String> = distinct(others.map(|name| (&name.ink, name.cut())))
            .map(|(ink, _)| ifpdf_info::name(ink.as_bytes()))
            .collect();
        if nchannel {
            if !others.is_empty() {
                return Err(Error::new(
                    "inks.convert_unsupported",
                    format!(
                        "NChannel with the ink to convert and other spot inks ({}): a new NChannel without it is needed",
                        others.join(", ")
                    ),
                ));
            }
            // The tint transform of an NChannel is not evaluated in mixing, but neither the render
            // nor gs draws such a space with an unusable one: the conversion does not 'repair' it.
            //
            let tint = items.get(3).cloned().unwrap_or(Object::Null);
            let g = self.mapped(items.get(2).unwrap_or(&Object::Null), &tint);
            if let Err(error) = self.function(&tint, g.map(|(_, _, g)| g)) {
                return Err(match id.or(self.holder) {
                    Some(object) => error.at(object),
                    None => error,
                });
            }
            // Off DeviceCMYK the whole space at once, with no mix.
            if !self.compose.whole_nchannel {
                let colorants = match held.as_ref().and_then(At::dict) {
                    Some(attributes) => match attributes.get(b"Colorants") {
                        Some(colorants) => at(colorants, &mut self.source())?,
                        None => None,
                    },
                    None => None,
                };
                let colorants = colorants.as_ref().and_then(At::dict);
                let mut parts = Vec::with_capacity(names.len());
                let mut whole = false;
                for name in &names {
                    if let Some(k) = cmyk
                        .plane(&name.ink)
                        .or_else(|| PROCESS.iter().position(|p| *p == name.ink.as_bytes()))
                    {
                        parts.push(Part::Process(k));
                        continue;
                    }
                    if !self.targets.contains(colorant_ink(name)) {
                        parts.push(Part::Skip);
                        continue;
                    }
                    let entry = match colorants {
                        Some(dict) => {
                            self.kept.budget.spend(dict.len())?;
                            colorant_key(dict.iter().map(|(key, _)| key), &name.ink)
                                .and_then(|key| dict.get(key.as_bytes()))
                        }
                        None => None,
                    };
                    let entry = match entry {
                        Some(object) => self.deref(object)?,
                        None => Object::Null,
                    };
                    let list = match &entry {
                        Object::Array(list)
                            if list
                                .first()
                                .and_then(|n| self.links.name(n))
                                .is_some_and(|n| n.as_bytes() == b"Separation") =>
                        {
                            list.as_slice()
                        }
                        _ => &[],
                    };
                    if self.alternate_name(list.get(2))?.as_deref() == Some(b"DeviceCMYK") {
                        if let Some(tint) = list.get(3).cloned() {
                            let g = self.mapped_colorant(&tint)?;
                            let function = Box::new(self.function(&tint, g)?);
                            parts.push(Part::Spot(function, tint));
                            continue;
                        }
                    } else if let Some((alternate, tint, function)) = self.own_entry(list) {
                        if names.len() == 1 {
                            let out = self.out(&alternate, id)?;
                            let space = out.space.clone();
                            let conv = Conv::Tint {
                                id: self.values.id(),
                                function,
                                out,
                                tint,
                                g: None,
                            };
                            return Ok(Some((Rc::new(conv), space)));
                        }
                        // The mix adds CMYK: a colour of another space, or a clamp, has no place in it.
                        if self.output_alternate(&alternate)? {
                            parts.push(Part::Spot(function, tint));
                            continue;
                        }
                    }
                    whole = true;
                    break;
                }
                // Process components are interpreted in `/Process /ColorSpace` (ISO 32000-2, Table 71):
                // not on the caller's output profile — mixing in DeviceCMYK changes the colour; the
                // caller refuses.
                if !whole
                    && !matches!(self.destination, crate::plan::Destination::Render)
                    && parts.iter().any(|part| matches!(part, Part::Process(_)))
                    && !self.process_on_destination(attributes.unwrap_or(&Object::Null))?
                {
                    self.process_off.insert(self.holder.or(id));
                }
                if !whole {
                    return Ok(Some((
                        Rc::new(Conv::Mix {
                            id: self.values.id(),
                            parts,
                        }),
                        Object::Name(Name::new("DeviceCMYK")),
                    )));
                }
                self.nchannel += 1;
            }
        } else if !others.is_empty() {
            self.devicen
                .extend(others.into_iter().map(String::into_bytes));
        }
        let alternate = items.get(2).cloned().unwrap_or(Object::Null);
        let tint = items.get(3).cloned().unwrap_or(Object::Null);
        let (alternate, g) = self.alternate_of(alternate, &tint);
        let out = self.out(&alternate, id)?;
        let function = Box::new(self.function(&tint, g)?);
        let space = out.space.clone();
        Ok(Some((
            Rc::new(Conv::Tint {
                id: self.values.id(),
                function,
                out,
                tint,
                g,
            }),
            space,
        )))
    }

    /// The alternate, the tint function's record and the function of the `/Colorants` entry `entry`, a
    /// Separation: the render paints the ink of an NChannel by it (ISO 32000-2, 8.6.6.5). `None` — the
    /// whole alternate stands: with a colour target or a map of the caller, who composes the DeviceN
    /// by its own function; an alternate that the caller's scope or [`Self::out`] does not take; a
    /// function not of one input and of the alternate's components.
    fn own_entry(&mut self, entry: &[Object]) -> Option<(Object, Object, Box<Function>)> {
        let (alternate, tint) = (entry.get(2)?, entry.get(3)?);
        if !matches!(self.destination, crate::plan::Destination::Render)
            || self.compose.alternates.is_some()
        {
            return None;
        }
        let name = self.alternate_name(Some(alternate)).ok()?;
        let scope = self.compose.scope.alternate.as_ref();
        if scope.is_some_and(|scope| name.as_deref() != Some(scope.as_bytes())) {
            return None;
        }
        let n = match self.deref(alternate).ok()? {
            Object::Name(name) => match name.as_bytes() {
                b"DeviceGray" => 1,
                b"DeviceRGB" => 3,
                _ => return None,
            },
            Object::Array(items) => match items.first()?.as_name()? {
                b"CalGray" => 1,
                b"CalRGB" | b"Lab" => 3,
                b"ICCBased" => match self.profile_n(items.get(1)?.as_ref_id()?).ok()? {
                    Some(n @ (1 | 3 | 4)) => n as usize,
                    _ => return None,
                },
                _ => return None,
            },
            _ => return None,
        };
        let function = self.function(tint, None).ok()?;
        (function.inputs() == 1 && function.outputs() == n)
            .then(|| (alternate.clone(), tint.clone(), Box::new(function)))
    }

    /// The alternate is an ICCBased equal to the output profile, without a clamp of its `/Range`.
    fn output_alternate(&mut self, alternate: &Object) -> Result<bool, Error> {
        let Object::Array(items) = self.deref(alternate)? else {
            return Ok(false);
        };
        let profile = items.get(1).and_then(Object::as_ref_id);
        let Some(id) = profile.filter(|_| {
            let family = items.first().and_then(Object::as_name);
            family == Some(b"ICCBased")
        }) else {
            return Ok(false);
        };
        Ok(self.profile_n(id)? == Some(4)
            && self.output_profile(id)?
            && self.output_clamp(id).is_none())
    }

    /// Indexed over a converted base (R12, R13): the table is converted, the base is new.
    fn indexed(
        &mut self,
        items: &[Object],
        depth: usize,
    ) -> Result<Option<(Rc<Conv>, Object)>, Error> {
        let Some(base) = items.get(1) else {
            return Ok(None);
        };
        let Some((conv, space)) = self.space(base, depth + 1)? else {
            return Ok(None);
        };
        // The base is the DeviceN of the trace (item 7, decision 3): the table holds the converted
        // values in the trace channels (ISO 32000-1 §8.6.6.3 allows a DeviceN base), the base is
        // replaced at write.
        let mask = self.process_mask(&conv);
        if !matches!(&*conv, Conv::Tint { .. } | Conv::Mix { .. }) {
            return Err(Error::new(
                "inks.convert_unsupported",
                "Indexed over a pattern or Indexed",
            ));
        }
        let base = self.base(&self.out_of(&conv))?;
        let hival = match self.deref(items.get(2).unwrap_or(&Object::Null))? {
            Object::Int(v) if (0..=255).contains(&v) => v as usize,
            _ => {
                return Err(Error::new(
                    "inks.malformed",
                    "Indexed: hival is outside 0..=255",
                ));
            }
        };
        let lookup = match items.get(3) {
            Some(Object::Ref(id)) => match self.doc.value(*id)? {
                Some(value) => match (value.object(), value.stream()) {
                    (Some(Object::Str(bytes)), _) => bytes.clone(),
                    (_, Some(stream)) => {
                        let mut data = Vec::new();
                        self.doc
                            .decode(stream, 1 << 20, &mut self.work, |b| {
                                data.extend_from_slice(b)
                            })
                            .map_err(malformed)?;
                        data
                    }
                    _ => Vec::new(),
                },
                None => Vec::new(),
            },
            Some(Object::Str(bytes)) => bytes.clone(),
            _ => Vec::new(),
        };
        let n = conv.inputs();
        let mut table = Vec::new();
        for i in 0..=hival {
            let inputs: Vec<f32> = (0..n)
                .map(|k| f32::from(lookup.get(i * n + k).copied().unwrap_or(0)) / 255.0)
                .collect();
            let values = self.values.get(&conv, &inputs)?;
            match mask {
                Some(mask) => {
                    if values
                        .iter()
                        .enumerate()
                        .any(|(k, v)| mask & (1 << k) == 0 && *v != 0.0)
                    {
                        let error = Error::new(
                            "inks.convert_unsupported",
                            "Indexed: the conversion of a table entry gives an ink outside the trace found by probing the tint function",
                        );
                        return Err(match self.holder {
                            Some(holder) => error.at(holder),
                            None => error,
                        });
                    }
                    for (k, v) in values.iter().enumerate().take(4) {
                        if mask & (1 << k) != 0 {
                            table.push((v.clamp(0.0, 1.0) * 255.0).round() as u8);
                        }
                    }
                }
                None => base.quantize(&values, &mut table),
            }
        }
        let _ = space;
        Ok(Some((
            Rc::new(Conv::Indexed(mask)),
            Object::Array(vec![
                Object::Name(Name::new("Indexed")),
                base.space,
                Object::Int(hival as i64),
                Object::Str(table),
            ]),
        )))
    }

    /// Paintings of the kind `kind` with a trace zero under overprint — into the warning count.
    pub(crate) fn zero_paints(&mut self, kind: usize, paints: usize, at: ObjId) {
        if let Some(slot) = self.op_zero.get_mut(kind) {
            *slot = slot.saturating_add(paints);
        }
        self.op_zero_at.get_or_insert(at);
    }

    /// Mask of an image under overprint (`paints` of paintings; item 8, decision 2): `erase` — the
    /// whole trace, a zero too; `keep` and `erase_vector` — the channels that are not zero in at
    /// least one sample. A sample outside the trace — a refusal at any value. A trace channel that
    /// is zero in all samples, and a written channel that is zero in at least one sample or table
    /// entry, are paintings for the count `inks.convert_overprint_zero`.
    ///
    fn image_mask(&mut self, found: &Translated, at: ObjId, paints: usize) -> Result<u8, Error> {
        let trace = found.overprint_mask(at)?;
        let nonzero = found.nonzero();
        let mask = match self.mode {
            OverprintZero::Erase => trace,
            OverprintZero::Keep | OverprintZero::EraseVector => nonzero,
        };
        // Into the count — also a written channel with a possible zero sample (M1): it erases at
        // any value of the parameter.
        if trace & !nonzero != 0 || found.zero_in(mask) {
            self.zero_paints(IMAGE, paints, at);
        }
        Ok(mask)
    }

    /// Warnings about affected inks and a non-CMYK result.
    pub(crate) fn warnings(&self) -> Vec<Warning> {
        let mut out = Vec::new();
        if !self.devicen.is_empty() {
            let names: Vec<String> = self.devicen.iter().map(|n| ifpdf_info::name(n)).collect();
            out.push(Warning {
                object: None,
                code: "inks.convert_devicen",
                text: format!(
                    "DeviceN with the ink to convert was converted as a whole: {} went to process colours too",
                    names.join(", ")
                ),
            });
        }
        if self.nchannel > 0 {
            out.push(Warning {
                object: None,
                code: "inks.convert_nchannel",
                text: format!(
                    "NChannel converted as a whole, not by the /Colorants entry of the ink to convert: {}",
                    self.nchannel
                ),
            });
        }
        if self.icc_unasked > 0 {
            out.push(Warning {
                object: None,
                code: "info.limit",
                text: format!(
                    "ICC profiles of alternate colour spaces read as ones that open, past the budget of the colour conversion: {}",
                    self.icc_unasked
                ),
            });
        }
        let zero: usize = self.op_zero.iter().sum();
        if zero > 0 {
            let [vector, image, shading, pattern] = self.op_zero;
            let mode = match self.mode {
                OverprintZero::Keep => {
                    "keep: a zero of the trace paints nothing (a vector and a pattern at /OPM ≠ 1 erase)"
                }
                OverprintZero::Erase => "erase: a zero of the trace erases the channel for all",
                OverprintZero::EraseVector => {
                    "erase_vector: a zero of the trace erases the channel for a vector (and for a pattern at /OPM ≠ 1)"
                }
            };
            out.push(Warning {
                object: None,
                code: "inks.convert_overprint_zero",
                text: format!(
                    "paintings under overprint with a zero in a process ink of the conversion trace (in the input they erase the plate of their own ink): {zero}: vector {vector}, images with a possible zero {image}, shadings {shading}, patterns {pattern}; overprint_zero = {mode}; the first is in object {}",
                    self.op_zero_at.map_or(0, |id| id.num)
                ),
            });
        }
        if self.paints_nothing > 0 {
            out.push(Warning {
                object: None,
                code: "inks.convert_paints_nothing",
                text: format!(
                    "images and shadings under overprint without painting channels removed: {}",
                    self.paints_nothing
                ),
            });
        }
        if self.sampled > 0 {
            out.push(Warning {
                object: None,
                code: "inks.convert_sampled",
                text: format!(
                    "shadings whose function was converted by sampling (1024 samples per piece): {}",
                    self.sampled
                ),
            });
        }
        let not_cmyk = self.not_cmyk.len() + self.not_cmyk_direct;
        if not_cmyk > 0 {
            out.push(Warning {
                object: None,
                code: "inks.convert_not_cmyk",
                text: format!("definitions converted to a space other than CMYK: {not_cmyk}"),
            });
        }
        out
    }
}

/// Colour of a state in the pass over a stream.
#[derive(Clone)]
enum Cur {
    Known(Option<Rc<Conv>>),
    /// From the caller: the interpreter decides.
    Inherited,
}

/// A place that the interpreter decides: the stream, the start of the operator, fill or stroke,
/// `cs` (inserting the initial colour) or `sc` (operands).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Need {
    stream: ObjId,
    offset: u64,
    stroke: bool,
    set: bool,
}

/// Stream edits without repeats: one place — one edit, different ones — `inks.convert_context`.
/// In streams that are passed more than once (a shared part of `/Contents`, a glyph in two fonts)
/// the decision 'no edit' is recorded too: a place that one pass edits and another does not is
/// also `inks.convert_context` (R12).
#[derive(Default)]
struct Edits {
    by_place: BTreeMap<(ObjId, u64, u64), (Span, Vec<u8>)>,
    /// Streams that are passed more than once.
    shared: BTreeSet<ObjId>,
    /// Places of shared streams without an edit.
    kept: BTreeSet<(ObjId, u64, u64)>,
    /// Memory estimate of the edits, of the places without an edit and of the places for the
    /// interpreter, bytes: at most `cap` (`Limits::edit_memory`), beyond that — `pdf.limit`
    /// before the growth. The default is 256 MiB — about 1.6·10⁶ `sc` edits (the bomb A12 '10⁶
    /// `scn`' is within the limit; a 64 MiB stream of `0.5 scn` — 8·10⁶ edits — is not).
    ///
    held: usize,
    cap: usize,
}

/// Budget of the repeated decompression of shared streams per `prepare`: the first pass over a
/// stream is free, each next one charges its decompressed size (the size — by a decompression
/// count without a buffer on the second pass, once per stream).
struct Repeats {
    left: usize,
    cap: usize,
    passed: BTreeMap<ObjId, Option<usize>>,
}

impl Repeats {
    fn new(cap: usize) -> Repeats {
        Repeats {
            left: cap,
            cap,
            passed: BTreeMap::new(),
        }
    }

    /// Pass over the stream `id`; a shared one (`Edits::shared`) and already passed — charge the
    /// size.
    fn charge(&mut self, doc: &Document, id: ObjId, edits: &mut Edits) -> Result<(), Error> {
        if !edits.shared.contains(&id) {
            return Ok(());
        }
        let size = match self.passed.get(&id) {
            None => {
                edits.charge(NODE + size_of::<(ObjId, Option<usize>)>(), "shared streams")?;
                self.passed.insert(id, None);
                return Ok(());
            }
            Some(Some(size)) => *size,
            Some(None) => {
                let parsed = doc.get(id)?;
                let Some(Body::Stream(stream)) = parsed.as_deref().map(|p| &p.body) else {
                    return Ok(());
                };
                let cap = ifpdf_content::Limits::default().decoded;
                let mut size = 0usize;
                doc.decode(stream, cap, &mut Work::new(cap), |block| {
                    size += block.len()
                })
                .map_err(Error::from)?;
                self.passed.insert(id, Some(size));
                size
            }
        };
        self.left = self.left.checked_sub(size).ok_or_else(|| {
            Error::new(
                "pdf.limit",
                format!(
                    "spot ink replacement: repeated decompression of shared streams exceeds the Limits::repeat_decoded limit ({} bytes, {} MiB per document); exhausted: stream {} ({size} bytes decompressed)",
                    self.cap,
                    self.cap >> 20,
                    id.num
                ),
            )
            .at(id)
        })?;
        Ok(())
    }
}

/// Text of `pdf.limit` of the limit of the edit memory estimate: the limit and what exhausted it.
fn held_limit(cap: usize, held: usize, what: &str) -> Error {
    Error::new(
        "pdf.limit",
        format!(
            "spot ink replacement: the memory estimate of stream edits, {held} bytes, exceeds the Limits::edit_memory limit ({cap} bytes, {} MiB per document); exhausted: {what}",
            cap >> 20
        ),
    )
}

/// Memory estimate of a `BTreeMap`/`BTreeSet` entry beyond the key and the value: the node and the
/// allocation.
const NODE: usize = 48;

fn place_key(span: &Span) -> (ObjId, u64, u64) {
    (span.from.stream.id(), span.from.offset, span.to.offset)
}

fn conflict(id: ObjId) -> Error {
    Error::new(
        "inks.convert_context",
        format!(
            "the shared part of stream {} is converted differently on different pages",
            id.num
        ),
    )
    .at(id)
}

impl Edits {
    /// Memory estimate of a new entry — before the insertion; `what` — the kind of the entry for
    /// the limit text.
    fn charge(&mut self, bytes: usize, what: &str) -> Result<(), Error> {
        self.held = self.held.saturating_add(bytes);
        if self.held > self.cap {
            return Err(held_limit(
                self.cap,
                self.held,
                &format!(
                    "{what} (colour edits {}, places without an edit {})",
                    self.by_place.len(),
                    self.kept.len()
                ),
            ));
        }
        Ok(())
    }

    fn put(&mut self, span: Span, bytes: Vec<u8>) -> Result<(), Error> {
        let key = place_key(&span);
        if self.kept.contains(&key) {
            return Err(conflict(key.0));
        }
        match self.by_place.get(&key) {
            Some((_, old)) if *old != bytes => Err(conflict(key.0)),
            Some(_) => Ok(()),
            None => {
                self.charge(
                    size_of::<((ObjId, u64, u64), (Span, Vec<u8>))>() + bytes.len() + NODE,
                    "colour edits",
                )?;
                self.by_place.insert(key, (span, bytes));
                Ok(())
            }
        }
    }

    /// A place for the interpreter ([`Need`]): in the same estimate.
    fn need(&mut self, needs: &mut BTreeMap<Need, Vec<u8>>, need: Need) -> Result<(), Error> {
        if let std::collections::btree_map::Entry::Vacant(slot) = needs.entry(need) {
            self.charge(
                size_of::<(Need, Vec<u8>)>() + NODE,
                "places for the interpreter",
            )?;
            slot.insert(Vec::new());
        }
        Ok(())
    }

    /// A place without an edit: remembered in a shared stream; an edit there is a conflict.
    fn keep(&mut self, span: Span) -> Result<(), Error> {
        let key = place_key(&span);
        if !self.shared.contains(&key.0) {
            return Ok(());
        }
        if self.by_place.contains_key(&key) {
            return Err(conflict(key.0));
        }
        if !self.kept.contains(&key) {
            self.charge(
                size_of::<(ObjId, u64, u64)>() + NODE,
                "places without an edit",
            )?;
            self.kept.insert(key);
        }
        Ok(())
    }
}

fn op_bytes(values: &[f32], op: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for value in values {
        write_number(&mut out, *value);
        out.push(b' ');
    }
    out.extend_from_slice(op);
    out
}

/// Stream of the pass: the `/ColorSpace` spaces of its own resources; part of `/Contents` or not.
struct Stream<'s> {
    spaces: Option<ResourceCategory<'s>>,
    page: bool,
    /// Annotation appearance (`/AP`): starts with DeviceGray, as a part of `/Contents`; a name
    /// outside its own resources — as with a form.
    appearance: bool,
}

/// Fill and stroke colour in the pass and the `q` stack.
struct PassState {
    fill: Cur,
    stroke: Cur,
    stack: Vec<(Cur, Cur)>,
}

impl Converter<'_> {
    fn lookup(
        &mut self,
        spaces: &Option<ResourceCategory<'_>>,
        name: &[u8],
    ) -> Result<Option<Object>, Error> {
        let Some(spaces) = spaces else {
            return Ok(None);
        };
        Ok(spaces.lookup(name)?.value.map(|value| match value.id() {
            Some(id) => Object::Ref(id),
            None => value.object().cloned().unwrap_or(Object::Null),
        }))
    }

    /// Pass over the stream `target` (R12): records one by one, without a vector (A-S5).
    fn pass(
        &mut self,
        target: OpTarget<'_, '_>,
        stream: &Stream,
        edits: &mut Edits,
        needs: &mut BTreeMap<Need, Vec<u8>>,
    ) -> Result<(), Error> {
        let start = if stream.page || stream.appearance {
            Cur::Known(None)
        } else {
            Cur::Inherited
        };
        let mut state = PassState {
            fill: start.clone(),
            stroke: start,
            stack: Vec::new(),
        };
        let mut failed = None;
        let doc = self.doc;
        each_operator(doc, target, &mut |record| match self
            .step(&record, stream, &mut state, edits, needs)
        {
            Ok(()) => true,
            Err(error) => {
                failed = Some(error);
                false
            }
        })?;
        match failed {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// One record of the pass.
    fn step(
        &mut self,
        record: &OpRecord,
        stream: &Stream,
        state: &mut PassState,
        edits: &mut Edits,
        needs: &mut BTreeMap<Need, Vec<u8>>,
    ) -> Result<(), Error> {
        let PassState {
            fill,
            stroke,
            stack,
        } = state;
        let name = record.name.as_slice();
        match name {
            b"q" => stack.push((fill.clone(), stroke.clone())),
            b"Q" => {
                if let Some((f, s)) = stack.pop() {
                    *fill = f;
                    *stroke = s;
                }
            }
            b"g" | b"rg" | b"k" => *fill = Cur::Known(None),
            b"G" | b"RG" | b"K" => *stroke = Cur::Known(None),
            b"cs" | b"CS" => {
                let is_stroke = name == b"CS";
                let space = match record.operands.last() {
                    Some(Object::Name(space)) => space.as_bytes().to_vec(),
                    _ => return Ok(()),
                };
                let cur = if matches!(
                    space.as_slice(),
                    b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK" | b"Pattern"
                ) {
                    Cur::Known(None)
                } else {
                    match self.lookup(&stream.spaces, &space)? {
                        Some(object) => Cur::Known(self.space(&object, 0)?.map(|(c, _)| c)),
                        // The name is not in the page resources — the render will not find it.
                        None if stream.page => Cur::Known(None),
                        None => {
                            edits.need(
                                needs,
                                Need {
                                    stream: record.span.from.stream.id(),
                                    offset: record.span.from.offset,
                                    stroke: is_stroke,
                                    set: true,
                                },
                            )?;
                            Cur::Inherited
                        }
                    }
                };
                let at = Span {
                    from: record.span.to,
                    to: record.span.to,
                };
                match &cur {
                    Cur::Known(Some(conv)) => match conv.initial(&mut self.values)? {
                        Some(values) => {
                            let site = (record.span.from.stream.id(), record.span.from.offset);
                            let values = self.masked(conv, values, site)?;
                            let op: &[u8] = if is_stroke { b"SC" } else { b"sc" };
                            edits.put(at, op_bytes(&values, op))?;
                        }
                        None => edits.keep(at)?,
                    },
                    Cur::Known(None) => edits.keep(at)?,
                    Cur::Inherited => {}
                }
                if is_stroke {
                    *stroke = cur;
                } else {
                    *fill = cur;
                }
            }
            b"sc" | b"scn" | b"SC" | b"SCN" => {
                let is_stroke = name.first() == Some(&b'S');
                let cur = if is_stroke { &*stroke } else { &*fill };
                match cur {
                    Cur::Known(Some(conv)) => {
                        let site = (record.span.from.stream.id(), record.span.from.offset);
                        match conv.operands(&record.operands, &mut self.values, site)? {
                            Some((values, pattern)) => {
                                let values = self.masked(conv, values, site)?;
                                let mut bytes = operand_bytes(&values, pattern.as_ref())?;
                                bytes.extend_from_slice(name);
                                edits.put(record.span, bytes)?;
                            }
                            None => edits.keep(record.span)?,
                        }
                    }
                    Cur::Known(None) => edits.keep(record.span)?,
                    Cur::Inherited => {
                        edits.need(
                            needs,
                            Need {
                                stream: record.span.from.stream.id(),
                                offset: record.span.from.offset,
                                stroke: is_stroke,
                                set: false,
                            },
                        )?;
                    }
                }
            }
            b"BI" | b"Do" | b"sh" => {
                let key = (record.span.from.stream.id(), record.span.from.offset);
                // The place of the call — in the memory estimate of the edits before the
                // insertion.
                if let std::collections::btree_map::Entry::Vacant(slot) = self.calls.entry(key) {
                    edits.charge(
                        size_of::<((ObjId, u64), Span)>() + NODE,
                        "places of Do/sh/BI calls",
                    )?;
                    slot.insert(record.span);
                }
                if name == b"BI" {
                    let before = (self.inlines.len(), self.inline_names.len());
                    self.inline(stream, record)?;
                    if before == (self.inlines.len(), self.inline_names.len()) {
                        edits.keep(record.span)?;
                    }
                    // An image waiting for the overprint decision — in the memory estimate of the
                    // edits.
                    if self.inlines.len() > before.0
                        && let Some(inline) = self.inlines.last()
                    {
                        edits.charge(
                            size_of::<Inline>()
                                + inline.tail.len()
                                + inline.translated.values.len()
                                + NODE,
                            "inline images awaiting an overprint decision",
                        )?;
                    }
                    if self.inline_names.len() > before.1 {
                        edits.charge(
                            size_of::<(ObjId, u64)>() + NODE,
                            "inline images with a space name",
                        )?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Inline image (R12): `/CS` of a converted Separation with a Device alternate — `Indexed` in
    /// the `BI` dictionary, `/D` folded into the table; other converted ones — a refusal.
    /// The `BI` record — after the overprint decision ([`Converter::finish_inline`]).
    fn inline(&mut self, stream: &Stream, record: &OpRecord) -> Result<(), Error> {
        let Some(inline) = &record.inline else {
            return Ok(());
        };
        let Some(dict) = &inline.dict else {
            return Ok(());
        };
        let key = |short: &[u8], long: &[u8]| dict.get(short).or_else(|| dict.get(long)).cloned();
        let Some(cs) = key(b"CS", b"ColorSpace") else {
            return Ok(());
        };
        let object = match &cs {
            Object::Name(name) if is_device(name.as_bytes()) => return Ok(()),
            Object::Name(name) => match self.lookup(&stream.spaces, name.as_bytes())? {
                Some(object) => object,
                // The name is not in the page resources — the render will not find it.
                None if stream.page => return Ok(()),
                // Outside `/Contents` the name is taken from the caller: the interpreter
                // decides the space by the executions.
                None => {
                    self.inline_names
                        .insert((record.span.from.stream.id(), record.span.from.offset));
                    return Ok(());
                }
            },
            other => other.clone(),
        };
        let Some((conv, _)) = self.space(&object, 0)? else {
            return Ok(());
        };
        // Indexed over a converted ink in resources: the resource record is converted (the table),
        // the `BI` indices are as before — no edit (V6).
        if matches!(&*conv, Conv::Indexed(_)) && matches!(cs, Object::Name(_)) {
            return Ok(());
        }
        let refuse =
            |why: &str| Error::new("inks.convert_unsupported", format!("inline image: {why}"));
        let Conv::Tint { out, .. } = &*conv else {
            return Err(refuse("Indexed or a pattern over the ink to convert"));
        };
        let out = &out.clone();
        if !out.device || conv.inputs() != 1 {
            return Err(refuse("the alternate is not Device or DeviceN"));
        }
        let int = |o: Option<Object>| match o {
            Some(Object::Int(v)) => Some(v),
            _ => None,
        };
        let bpc = int(key(b"BPC", b"BitsPerComponent")).unwrap_or(8);
        if !matches!(bpc, 1 | 2 | 4 | 8) || key(b"IM", b"ImageMask") == Some(Object::Bool(true)) {
            return Err(refuse("depth is not 1, 2, 4, 8, or a stencil mask"));
        }
        let (d0, d1) = match key(b"D", b"Decode") {
            Some(Object::Array(list)) => (
                list.first().map_or(0.0, number),
                list.get(1).map_or(1.0, number),
            ),
            _ => (0.0, 1.0),
        };
        let hival = (1u32 << bpc) - 1;
        let base = self.base(out)?;
        let mut table = Vec::new();
        for i in 0..=hival {
            let t = d0 + i as f32 * (d1 - d0) / hival as f32;
            let values = self.values.get(&conv, &[t])?;
            base.quantize(&values, &mut table);
        }
        let mut new = Dict::default();
        for (name, value) in dict.iter() {
            if !matches!(name.as_bytes(), b"CS" | b"ColorSpace" | b"D" | b"Decode") {
                new.insert(name.clone(), value.clone());
            }
        }
        self.inlines.push(Inline {
            span: record.span,
            dict: new,
            tail: inline.tail.clone(),
            translated: Translated {
                base,
                hival: Some(i64::from(hival)),
                values: table,
                keys: Vec::new(),
                dct: None,
                trace: self.traces.get(&conv.key()).map(|t| t.1),
                process: None,
            },
        });
        Ok(())
    }

    /// A `BI` record with the space `space` (Indexed over it with a table); under overprint without
    /// painting channels — `BI … EI` is removed.
    fn finish_inline(
        &mut self,
        inline: &Inline,
        op: Option<bool>,
        edits: &mut Edits,
    ) -> Result<(), Error> {
        let translated = Translated {
            base: inline.translated.base.clone(),
            hival: inline.translated.hival,
            values: inline.translated.values.clone(),
            keys: Vec::new(),
            dct: None,
            trace: inline.translated.trace,
            process: None,
        };
        let base = match &translated.base.space {
            Object::Name(n) if n.as_bytes() == b"DeviceCMYK" => Object::Name(Name::new("CMYK")),
            Object::Name(n) if n.as_bytes() == b"DeviceGray" => Object::Name(Name::new("G")),
            _ => Object::Name(Name::new("RGB")),
        };
        if translated.base.cmyk && op == Some(true) {
            let mask = self.image_mask(&translated, inline.span.from.stream.id(), 1)?;
            if mask == 0 {
                self.paints_nothing += 1;
                return edits.put(inline.span, Vec::new());
            }
            // The standard does not allow a special space directly in `BI` (ISO 32000-1 §8.9.7): a
            // DeviceN of process inks — only through the name of a `/ColorSpace` resource.
            //
            if mask != 0xF {
                return Err(Error::new(
                    "inks.convert_unsupported",
                    format!(
                        "stream {}: an inline image under overprint needs a DeviceN of process inks, and a special space is not written in BI (§8.9.7)",
                        inline.span.from.stream.id().num
                    ),
                )
                .at(inline.span.from.stream.id()));
            }
        }
        let mut new = inline.dict.clone();
        new.insert(
            Name::new("CS"),
            Object::Array(vec![
                Object::Name(Name::new("I")),
                base,
                Object::Int(translated.hival.unwrap_or(0)),
                Object::Str(translated.values),
            ]),
        );
        let mut bytes = b"BI".to_vec();
        for (name, value) in new.iter() {
            bytes.push(b' ');
            ifpdf_cos::write::object(&mut bytes, &Object::Name(name.clone()))
                .map_err(|e| malformed(e.message))?;
            bytes.push(b' ');
            ifpdf_cos::write::object(&mut bytes, value).map_err(|e| malformed(e.message))?;
        }
        bytes.push(b'\n');
        bytes.extend_from_slice(&inline.tail);
        edits.put(inline.span, bytes)
    }
}

/// Name of a Device space in the `BI` dictionary (§8.9.7, Table 91): full or abbreviated; it is not
/// looked up in resources.
fn is_device(name: &[u8]) -> bool {
    matches!(
        name,
        b"G" | b"RGB" | b"CMYK" | b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK"
    )
}

/// Image: an XObject (number, `None`) or inline (stream, start of `BI`).
type ImageKey = (ObjId, Option<u64>);

/// Collector of interpreter events for the places [`Need`]: the space after an operator; for images
/// — the places of the call and the fill overprint (`state.overprint.fill`, R13).
struct Collect<'n> {
    wanted: &'n BTreeSet<(ObjId, u64)>,
    found: BTreeMap<(ObjId, u64), Site>,
    /// The space involves a converted ink ([`involves`]).
    involves: &'n dyn Fn(&ColorSpace) -> bool,
    /// Memory estimate of what has been collected — a continuation of the edit count
    /// (`Edits::cap`); beyond it — `over`, the run is stopped.
    held: usize,
    cap: usize,
    over: bool,
    images: &'n BTreeSet<ImageKey>,
    paints: BTreeMap<ImageKey, BTreeMap<(ObjId, u64), BTreeSet<bool>>>,
    /// DeviceN images with DCT: the first draw event — for the decompression of `ifpdf-image`.
    dct: &'n BTreeSet<ObjId>,
    dct_images: BTreeMap<ObjId, ifpdf_content::Image>,
    /// Shadings (R14): the place `sh` or `None` — painting with a shading pattern.
    shadings: &'n BTreeSet<ShadingKey>,
    shading_paints: BTreeMap<ShadingKey, Sites>,
    /// Inline images with the name `/CS` from the caller: whether the space involves a converted
    /// ink in at least one execution (no record — not executed).
    inline_names: &'n BTreeSet<(ObjId, u64)>,
    inline_spaces: BTreeMap<(ObjId, u64), bool>,
    /// What a `Do`/`sh` place draws by executions: `Some` — one image or shading in all of them,
    /// `None` — different ones, a form or nothing (a Type 3 glyph without its own resources, a
    /// shared stream): such a place cannot be removed.
    ///
    draws: BTreeMap<(ObjId, u64), Option<Drawn>>,
    /// The last drawing of an image or shading (the place and what) — before the event of its
    /// `Do`/`sh`.
    last_draw: Option<((ObjId, u64), Drawn)>,
}

/// What the place `Do`/`sh` drew.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Drawn {
    Image(ImageKey),
    Shading(Option<ShadingKey>),
}

impl Drawn {
    /// Memory estimate of a record (the key of a direct shading — its record).
    fn held(&self) -> usize {
        match self {
            Drawn::Shading(Some(ShadingKey::Direct(bytes))) => bytes.len(),
            _ => 0,
        }
    }
}

/// A place with a colour from the caller by executions: the first space and a flag that another one
/// was met, and one of the two involves a converted ink (not a vector of all executions).
///
pub(crate) struct Site {
    first: Arc<ColorSpace>,
    first_involves: bool,
    mixed: bool,
}

/// One space by value: as [`ColorSpace::same`], but file values without the holder (the same
/// indirect object or equal direct values): identical direct definitions in different resource
/// dictionaries are converted identically (a refusal only if the conversions differ).
///
fn same_value(a: &ColorSpace, b: &ColorSpace, depth: usize) -> bool {
    use ColorSpace as S;
    if depth > DEPTH {
        return false;
    }
    let src = |a: &Src, b: &Src| match (a, b) {
        (Src::Value(a), Src::Value(b)) => a.id() == b.id() && a.object() == b.object(),
        (Src::Inline(a), Src::Inline(b)) => a == b,
        _ => false,
    };
    let boxed = |a: &Option<Box<ColorSpace>>, b: &Option<Box<ColorSpace>>| match (a, b) {
        (Some(a), Some(b)) => same_value(a, b, depth + 1),
        (None, None) => true,
        _ => false,
    };
    match (a, b) {
        (S::DeviceGray, S::DeviceGray)
        | (S::DeviceRGB, S::DeviceRGB)
        | (S::DeviceCMYK, S::DeviceCMYK) => true,
        (S::CalGray(a), S::CalGray(b))
        | (S::CalRGB(a), S::CalRGB(b))
        | (S::CalCMYK(a), S::CalCMYK(b))
        | (S::Lab(a), S::Lab(b)) => src(a, b),
        (
            S::IccBased {
                n,
                alternate,
                profile,
                ..
            },
            S::IccBased {
                n: n2,
                alternate: alternate2,
                profile: profile2,
                ..
            },
        ) => n == n2 && src(profile, profile2) && boxed(alternate, alternate2),
        (
            S::Indexed {
                base,
                hival,
                lookup,
            },
            S::Indexed {
                base: base2,
                hival: hival2,
                lookup: lookup2,
            },
        ) => hival == hival2 && src(lookup, lookup2) && same_value(base, base2, depth + 1),
        (S::Pattern { base }, S::Pattern { base: base2 }) => boxed(base, base2),
        (
            S::Separation {
                name,
                alternate,
                tint,
                cut,
            },
            S::Separation {
                name: name2,
                alternate: alternate2,
                tint: tint2,
                cut: cut2,
            },
        ) => {
            name == name2
                && cut == cut2
                && src(tint, tint2)
                && same_value(alternate, alternate2, depth + 1)
        }
        (
            S::DeviceN {
                names,
                alternate,
                tint,
                attributes,
                ..
            },
            S::DeviceN {
                names: names2,
                alternate: alternate2,
                tint: tint2,
                attributes: attributes2,
                ..
            },
        ) => {
            names == names2
                && src(tint, tint2)
                && same_value(alternate, alternate2, depth + 1)
                && match (attributes, attributes2) {
                    (Some(a), Some(b)) => src(a, b),
                    (None, None) => true,
                    _ => false,
                }
        }
        _ => false,
    }
}

/// The space involves an ink of the conversion: Separation, DeviceN, the base of Indexed and of a
/// pattern — the same parsing as in [`Converter::parsed`] (`Some` or a refusal).
fn involves(space: &ColorSpace, targets: &BTreeSet<Vec<u8>>, depth: usize) -> bool {
    if depth > DEPTH {
        return true;
    }
    let target = |(index, name): (usize, &Name)| targets.contains(key(name, space.cut_name(index)));
    match space {
        ColorSpace::Separation { name, .. } => target((0, name)),
        ColorSpace::DeviceN { names, .. } => names.iter().enumerate().any(target),
        ColorSpace::Pattern { base: Some(base) } => involves(base, targets, depth + 1),
        ColorSpace::Indexed { base, .. } => involves(base, targets, depth + 1),
        _ => false,
    }
}

impl Collect<'_> {
    /// A new record — in the estimate before the insertion; beyond the limit — `false` (stop the
    /// run).
    fn charge(&mut self, bytes: usize) -> bool {
        self.held = self.held.saturating_add(bytes);
        if self.held > self.cap {
            self.over = true;
        }
        !self.over
    }

    fn shading(&mut self, key: Option<ShadingKey>, site: Option<(ObjId, u64)>, op: bool) -> bool {
        if let Some(key) = key
            && self.shadings.contains(&key)
        {
            let known = self
                .shading_paints
                .get(&key)
                .and_then(|sites| sites.get(&site))
                .is_some();
            if !known
                && !self.charge(size_of::<(Option<(ObjId, u64)>, BTreeSet<bool>)>() + 2 * NODE)
            {
                return false;
            }
            self.shading_paints
                .entry(key)
                .or_default()
                .entry(site)
                .or_default()
                .insert(op);
        }
        true
    }
}

/// Drawing places of a shading (`None` — painting with a pattern) and the overprint on them.
type Sites = BTreeMap<Option<(ObjId, u64)>, BTreeSet<bool>>;

/// The shading of a pattern of the painting colour.
fn pattern_key(color: &ifpdf_content::Color<'_>) -> Option<ShadingKey> {
    let pattern = color.pattern.as_ref()?;
    pattern.shading.as_ref()?;
    match pattern.pattern.dict()?.get(b"Shading")? {
        Object::Ref(id) => Some(ShadingKey::Id(*id)),
        other => direct_key(other),
    }
}

impl Sink for Collect<'_> {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn operator(&mut self, op: &Operator<'_>) -> ifpdf_content::Flow {
        let key = (op.span.from.stream.id(), op.span.from.offset);
        if op.name == b"Do" || op.name == b"sh" {
            // An image and a shading give a draw event before the event of their own operator; a
            // form does not.
            let drawn = self
                .last_draw
                .take()
                .filter(|(site, _)| *site == key)
                .map(|(_, drawn)| drawn);
            match self.draws.get_mut(&key) {
                Some(slot) => {
                    if slot.is_some() && *slot != drawn {
                        *slot = None;
                    }
                }
                None => {
                    let size = size_of::<((ObjId, u64), Option<Drawn>)>()
                        + NODE
                        + drawn.as_ref().map_or(0, Drawn::held);
                    if !self.charge(size) {
                        return ifpdf_content::Flow::Stop;
                    }
                    self.draws.insert(key, drawn);
                }
            }
        }
        if self.wanted.contains(&key) {
            let stroke = op.name.first().is_some_and(u8::is_ascii_uppercase);
            let space = if stroke {
                &op.state.stroke.space
            } else {
                &op.state.fill.space
            };
            match self.found.get_mut(&key) {
                Some(site) => {
                    if !site.mixed
                        && !Arc::ptr_eq(&site.first, space)
                        && !same_value(&site.first, space, 0)
                        && (site.first_involves || (self.involves)(space))
                    {
                        site.mixed = true;
                    }
                }
                None => {
                    if !self.charge(size_of::<((ObjId, u64), Site)>() + NODE) {
                        return ifpdf_content::Flow::Stop;
                    }
                    let first_involves = (self.involves)(space);
                    self.found.insert(
                        key,
                        Site {
                            first: space.clone(),
                            first_involves,
                            mixed: false,
                        },
                    );
                }
            }
        }
        ifpdf_content::Flow::Continue
    }

    fn paint(&mut self, paint: &ifpdf_content::Paint<'_>) -> ifpdf_content::Flow {
        let state = paint.state;
        match &paint.kind {
            ifpdf_content::PaintKind::Shading { shading, .. } => {
                let site = paint
                    .spans
                    .first()
                    .map(|span| (span.from.stream.id(), span.from.offset));
                let key = match shading.id() {
                    Some(id) => Some(ShadingKey::Id(id)),
                    None => shading.object().and_then(direct_key),
                };
                if let Some(site) = site {
                    self.last_draw = Some((site, Drawn::Shading(key.clone())));
                }
                if site.is_some() && !self.shading(key, site, state.overprint.fill) {
                    return ifpdf_content::Flow::Stop;
                }
            }
            ifpdf_content::PaintKind::Path { fill, stroke, .. } => {
                if fill.is_some()
                    && !self.shading(pattern_key(&state.fill), None, state.overprint.fill)
                {
                    return ifpdf_content::Flow::Stop;
                }
                if *stroke
                    && !self.shading(pattern_key(&state.stroke), None, state.overprint.stroke)
                {
                    return ifpdf_content::Flow::Stop;
                }
            }
            ifpdf_content::PaintKind::Text { .. } => {
                if !self.shading(pattern_key(&state.fill), None, state.overprint.fill)
                    || !self.shading(pattern_key(&state.stroke), None, state.overprint.stroke)
                {
                    return ifpdf_content::Flow::Stop;
                }
            }
            ifpdf_content::PaintKind::Image(_) => {}
        }
        if let ifpdf_content::PaintKind::Image(image) = &paint.kind
            && let Some(span) = paint.spans.first()
        {
            let site = (span.from.stream.id(), span.from.offset);
            let key = match &image.dict {
                Src::Value(value) => value.id().map(|id| (id, None)),
                Src::Inline(_) => Some((site.0, Some(site.1))),
            };
            self.last_draw = key.map(|key| (site, Drawn::Image(key)));
            if let Src::Inline(_) = &image.dict
                && self.inline_names.contains(&site)
            {
                let touches = image.space.as_ref().is_some_and(|s| (self.involves)(s));
                match self.inline_spaces.get_mut(&site) {
                    Some(any) => *any |= touches,
                    None => {
                        if !self.charge(size_of::<((ObjId, u64), bool)>() + NODE) {
                            return ifpdf_content::Flow::Stop;
                        }
                        self.inline_spaces.insert(site, touches);
                    }
                }
            }
            if let Some((id, None)) = key
                && self.dct.contains(&id)
            {
                self.dct_images
                    .entry(id)
                    .or_insert_with(|| (*image).clone());
            }
            if let Some(key) = key
                && self.images.contains(&key)
            {
                let known = self
                    .paints
                    .get(&key)
                    .and_then(|sites| sites.get(&site))
                    .is_some();
                if !known && !self.charge(size_of::<((ObjId, u64), BTreeSet<bool>)>() + 2 * NODE) {
                    return ifpdf_content::Flow::Stop;
                }
                self.paints
                    .entry(key)
                    .or_default()
                    .entry(site)
                    .or_default()
                    .insert(paint.state.overprint.fill);
            }
        }
        ifpdf_content::Flow::Continue
    }
}

/// Paintings of a unit of vector Separation or DeviceN under overprint at `/OPM 1`: values of the
/// tint transform input (f32 bits) → (paintings, the stream of the first one). Indexed and a
/// pattern under overprint — as at `/OPM` ≠ 1.
#[derive(Default)]
struct Opm1 {
    values: BTreeMap<Vec<u32>, (usize, Option<ObjId>)>,
}

/// Overprint pass (item 10): classes of executions of vector paintings by units.
struct Overprints<'n> {
    involves: &'n dyn Fn(&ColorSpace) -> bool,
    /// Unit → (classes of executions, kinds at `/OPM` ≠ 1).
    units: BTreeMap<Vec<u8>, (u8, u8)>,
    sites: BTreeSet<(ObjId, u64)>,
    opm1: BTreeMap<Vec<u8>, Opm1>,
    /// The last space of a side and its unit (the space is kept — the address is not reused).
    last: [Option<(Arc<ColorSpace>, Option<Unit>)>; 2],
    held: usize,
    cap: usize,
    over: bool,
}

impl Overprints<'_> {
    fn charge(&mut self, bytes: usize) -> bool {
        self.held = self.held.saturating_add(bytes);
        if self.held > self.cap {
            self.over = true;
        }
        !self.over
    }

    /// Painting by a side (`side` 0 — fill, 1 — stroke) with the colour `color`.
    fn side(&mut self, side: usize, color: &ifpdf_content::Color<'_>, on: bool, mode: u8) -> bool {
        let unit = match self.last.get(side) {
            Some(Some((space, unit))) if Arc::ptr_eq(space, &color.space) => unit.clone(),
            _ => {
                let unit = if (self.involves)(&color.space) {
                    op_unit(&color.space, 0)
                } else {
                    None
                };
                if let Some(slot) = self.last.get_mut(side) {
                    *slot = Some((color.space.clone(), unit.clone()));
                }
                unit
            }
        };
        let Some((key, kind)) = unit else {
            return true;
        };
        // Indexed and a pattern (`kind` ≠ 0) — as at `/OPM` ≠ 1 at any `/OPM`: a non-zero overprint
        // mode acts only when the current space is DeviceCMYK (ISO 32000-2 §8.6.7), while for them
        // the current one is Indexed or Pattern; the record is the DeviceN of the trace, the
        // conversion does not rely on the rule of `/OPM 1`.
        //
        let class = match (on, mode, kind) {
            (false, _, _) => NO_OP,
            (true, 1, 0) => OP_OPM1,
            _ => OP_OTHER,
        };
        let kinds = if class == OP_OTHER { 1u8 << kind } else { 0 };
        if class == OP_OPM1 && !self.opm1_paint(&key, color) {
            return false;
        }
        match self.units.get_mut(&key) {
            Some(found) => {
                found.0 |= class;
                found.1 |= kinds;
            }
            None => {
                if !self.charge(key.len() + size_of::<(Vec<u8>, (u8, u8))>() + NODE) {
                    return false;
                }
                self.units.insert(key, (class, kinds));
            }
        }
        if class == OP_OTHER
            && let Some(span) = color.set_by
        {
            let site = (span.from.stream.id(), span.from.offset);
            if !self.sites.contains(&site) {
                if !self.charge(size_of::<(ObjId, u64)>() + NODE) {
                    return false;
                }
                self.sites.insert(site);
            }
        }
        true
    }

    /// Painting of a unit `key` of Separation or DeviceN under overprint at `/OPM 1`: the tint
    /// transform input values are the colour components.
    fn opm1_paint(&mut self, key: &[u8], color: &ifpdf_content::Color<'_>) -> bool {
        let at = color.set_by.map(|span| span.from.stream.id());
        let values: Vec<u32> = color
            .components
            .iter()
            .map(|v| (*v as f32).to_bits())
            .collect();
        if !self.opm1.contains_key(key) {
            if !self.charge(key.len() + size_of::<(Vec<u8>, Opm1)>() + NODE) {
                return false;
            }
            self.opm1.insert(key.to_vec(), Opm1::default());
        }
        let bytes = values.len() * 4;
        let Some(unit) = self.opm1.get_mut(key) else {
            return true;
        };
        match unit.values.get_mut(&values) {
            Some(found) => found.0 = found.0.saturating_add(1),
            None => {
                self.held = self
                    .held
                    .saturating_add(bytes + size_of::<(Vec<u32>, (usize, Option<ObjId>))>() + NODE);
                if self.held > self.cap {
                    self.over = true;
                    return false;
                }
                unit.values.insert(values, (1, at));
            }
        }
        true
    }

    fn census(&self) -> Census {
        let mut census = Census {
            sites: self.sites.len(),
            ..Census::default()
        };
        for (classes, kinds) in self.units.values() {
            match (classes & OP_OPM1 != 0, classes & OP_OTHER != 0) {
                (false, false) => census.none += 1,
                (true, false) => census.opm1 += 1,
                (false, true) => census.other += 1,
                (true, true) => census.mixed += 1,
            }
            if kinds & !1 != 0 {
                census.wrapped += 1;
            }
        }
        census
    }
}

impl Sink for Overprints<'_> {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &ifpdf_content::Paint<'_>) -> ifpdf_content::Flow {
        let state = paint.state;
        let (fill, stroke) = match &paint.kind {
            ifpdf_content::PaintKind::Path { fill, stroke, .. } => (fill.is_some(), *stroke),
            ifpdf_content::PaintKind::Text { .. } => {
                let mode = state.text.render;
                (matches!(mode, 0 | 2 | 4 | 6), matches!(mode, 1 | 2 | 5 | 6))
            }
            // A stencil (`/ImageMask true`, `BI /IM true`) paints with a constant fill colour —
            // like an outline (ISO 32000-2 §8.9.6.2).
            //
            ifpdf_content::PaintKind::Image(image) if image.masks.stencil => (true, false),
            _ => (false, false),
        };
        let mode = state.overprint.mode;
        if (fill && !self.side(0, &state.fill, state.overprint.fill, mode))
            || (stroke && !self.side(1, &state.stroke, state.overprint.stroke, mode))
        {
            return ifpdf_content::Flow::Stop;
        }
        ifpdf_content::Flow::Continue
    }
}

/// Separation and DeviceN spaces with a converted ink inside a direct value `object` (references
/// are not expanded, except those to the names; nesting up to 32): resource records,
/// `/ColorSpace` of images and shadings, bases of Indexed and patterns, `/Colorants`.
fn spaces_in<'o>(
    object: &'o Object,
    converter: &mut Converter<'_>,
    depth: usize,
    out: &mut Vec<&'o Object>,
) -> Result<(), Error> {
    if depth > 32 {
        return Ok(());
    }
    match object {
        Object::Array(items) => {
            let links = converter.links;
            let family = items.first().and_then(|family| links.name(family));
            let hit = match (family.map(Name::as_bytes), items.get(1)) {
                (Some(b"Separation"), name) => converter
                    .name_of(name)?
                    .is_some_and(|name| converter.targets.contains(colorant_ink(&name))),
                (Some(b"DeviceN"), Some(names)) => converter.wanted(names)?,
                _ => false,
            };
            if hit {
                out.push(object);
            }
            for item in items {
                spaces_in(item, converter, depth + 1, out)?;
            }
        }
        Object::Dict(dict) => {
            for (_, value) in dict.iter() {
                spaces_in(value, converter, depth + 1, out)?;
            }
        }
        _ => {}
    }
    Ok(())
}

impl Converter<'_> {
    /// The records of the survey: the own traces of the conversions of the spaces `surveyed`, by a
    /// separate converter (its decisions and warnings are not needed). A refusal of the survey — a
    /// refusal of the operation.
    fn survey(&mut self, surveyed: &[(ObjId, Object)]) -> Result<Vec<Surveyed>, Error> {
        let mut survey = Converter::new(self.doc, self.links, self.targets.clone());
        survey.kept = std::mem::take(&mut self.kept);
        survey.icc = std::mem::take(&mut self.icc);
        survey.icc_work = self.icc_work;
        survey.icc_unasked = self.icc_unasked;
        survey.output = std::mem::take(&mut self.output);
        survey.destination = self.destination;
        survey.risky = true;
        survey.survey = Some(Vec::new());
        survey.opm1 = std::mem::take(&mut self.opm1);
        // A survey error is an operation error: otherwise the traces of the other spaces would
        // silently come out incomplete (the `function_ops` budget of the survey). An error without
        // an object — with the object where the space lies.
        //
        for (id, object) in surveyed {
            survey
                .space(object, 0)
                .map_err(|error| match error.object {
                    Some(_) => error,
                    None => error.at(*id),
                })?;
        }
        self.opm1 = std::mem::take(&mut survey.opm1);
        self.kept = std::mem::take(&mut survey.kept);
        self.icc = std::mem::take(&mut survey.icc);
        self.icc_work = survey.icc_work;
        self.icc_unasked = survey.icc_unasked;
        self.output = std::mem::take(&mut survey.output);
        Ok(survey.survey.take().unwrap_or_default())
    }

    /// Survey of the document's spaces: inks of one DeviceN — one group, the trace of a group —
    /// a union.
    fn survey_traces(&mut self, surveyed: &[(ObjId, Object)]) -> Result<(), Error> {
        let records = self.survey(surveyed)?;
        let mut parent: Vec<usize> = Vec::new();
        fn root(parent: &mut [usize], mut i: usize) -> usize {
            while let Some(&up) = parent.get(i) {
                if up == i {
                    break;
                }
                let grand = parent.get(up).copied().unwrap_or(up);
                if let Some(slot) = parent.get_mut(i) {
                    *slot = grand;
                }
                i = up;
            }
            i
        }
        for (names, _, _) in &records {
            let mut first = None;
            for name in names {
                let index = match self.groups.get(name) {
                    Some(index) => *index,
                    None => {
                        let index = parent.len();
                        parent.push(index);
                        self.groups.insert(name.clone(), index);
                        index
                    }
                };
                let here = root(&mut parent, index);
                match first {
                    None => first = Some(here),
                    Some(f) if f != here => {
                        if let Some(slot) = parent.get_mut(here) {
                            *slot = f;
                        }
                    }
                    Some(_) => {}
                }
            }
        }
        let mut traces = vec![(0u8, 0u8); parent.len()];
        for (names, p, s) in &records {
            if let Some(index) = names.first().and_then(|n| self.groups.get(n)) {
                let r = root(&mut parent, *index);
                if let Some(slot) = traces.get_mut(r) {
                    slot.0 |= p;
                    slot.1 |= s;
                }
            }
        }
        let roots: BTreeMap<Name, usize> = self
            .groups
            .iter()
            .map(|(name, index)| (name.clone(), root(&mut parent, *index)))
            .collect();
        self.groups = roots;
        self.group_traces = traces;
        Ok(())
    }
}

/// An `ExtGState` dictionary turns overprint on or sets `/OPM` ≠ 1 (item 10; a trace zero under
/// overprint). None in the document — there is no overprint, the overprint pass is not needed.
///
fn op_risky(dict: &Dict, converter: &Converter) -> Result<bool, Error> {
    // A value by reference (`/OP 12 0 R`, ISO 32000-2 §7.3.10) is read: an object that cannot be
    // read is a broken-input error; a reference to a missing object is `null` (§7.3.10) and does
    // not turn overprint on, as in the interpreter.
    let value = |key: &[u8]| dict.get(key).map(|o| converter.deref(o)).transpose();
    let on = |key: &[u8]| Ok::<_, Error>(matches!(value(key)?, Some(Object::Bool(true))));
    let opm = value(b"OPM")?;
    let one = opm
        .as_ref()
        .is_some_and(|o| matches!(o, Object::Int(_) | Object::Real(_)) && number(o) == 1.0);
    Ok(on(b"OP")? || on(b"op")? || (opm.is_some() && !one))
}

impl Converter<'_> {
    /// Conversion of a space parsed by the interpreter (values only).
    fn parsed(&mut self, space: &ColorSpace, depth: usize) -> Result<Option<Rc<Conv>>, Error> {
        if depth > DEPTH {
            return Err(Error::new("pdf.limit", "nesting of colour spaces"));
        }
        let tint_object = |tint: &Src| match tint {
            Src::Value(value) => value.id().map_or_else(
                || value.object().cloned().unwrap_or(Object::Null),
                Object::Ref,
            ),
            Src::Inline(object) => object.clone(),
        };
        let device = |alternate: &ColorSpace| -> Option<&'static [u8]> {
            match alternate {
                ColorSpace::DeviceCMYK => Some(b"DeviceCMYK"),
                ColorSpace::DeviceGray => Some(b"DeviceGray"),
                ColorSpace::DeviceRGB => Some(b"DeviceRGB"),
                _ => None,
            }
        };
        match space {
            ColorSpace::Separation {
                name,
                alternate,
                tint,
                ..
            } => {
                let cut = space.cut_name(0);
                if !self.targets.contains(key(name, cut))
                    || !self.admits(false, device(alternate))?
                {
                    return Ok(None);
                }
                let record = tint_object(tint);
                let mapped = self.mapped_parsed(alternate, &record)?;
                let (out, cmyk) = self.parsed_out(mapped.as_ref(), alternate, device(alternate))?;
                let g = mapped.map(|(_, g)| g);
                let conv = self.parsed_tint(record.clone(), out, g)?;
                let names = self.inks_of(std::iter::once((name, cut)));
                self.decide(Some(&record), &conv, cmyk, 0, &names)?;
                Ok(Some(conv))
            }
            ColorSpace::DeviceN {
                names,
                alternate,
                tint,
                nchannel,
                ..
            } => {
                // A `/Components` name of a CMYK `/Process` is a process component, not a
                // target.
                if !names.iter().enumerate().any(|(index, n)| {
                    self.targets.contains(key(n, space.cut_name(index)))
                        && space.process_plane(index).is_none()
                }) || !self.admits(true, device(alternate))?
                {
                    return Ok(None);
                }
                if *nchannel {
                    return Err(Error::new(
                        "inks.convert_context",
                        "NChannel with the ink to convert in an inherited colour",
                    ));
                }
                let record = tint_object(tint);
                let mapped = self.mapped_parsed(alternate, &record)?;
                let (out, cmyk) = self.parsed_out(mapped.as_ref(), alternate, device(alternate))?;
                let g = mapped.map(|(_, g)| g);
                let conv = self.parsed_tint(record.clone(), out, g)?;
                let named = self.named_process(names.iter().map(|n| n.as_bytes()));
                let keys = names.iter().enumerate();
                let inks = self.inks_of(keys.map(|(index, n)| (n, space.cut_name(index))));
                self.decide(Some(&record), &conv, cmyk, named, &inks)?;
                Ok(Some(conv))
            }
            ColorSpace::Pattern { base: Some(base) } => Ok(self
                .parsed(base, depth + 1)?
                .map(|conv| Rc::new(Conv::Pattern(conv)))),
            ColorSpace::Indexed { base, .. } => {
                let found = self.parsed(base, depth + 1)?;
                Ok(found.map(|conv| Rc::new(Conv::Indexed(self.process_mask(&conv)))))
            }
            _ => Ok(None),
        }
    }

    /// Where a parsed space with the alternate `alternate` goes (its Device name `device`), and
    /// whether that is DeviceCMYK: the mapped alternate (decision 5) replaces the file's, and an
    /// ICCBased one of four components equal to the output profile is DeviceCMYK with the clamp of
    /// its `/Range`, as in [`Self::out`].
    fn parsed_out(
        &mut self,
        mapped: Option<&(Name, ObjId)>,
        alternate: &ColorSpace,
        device: Option<&[u8]>,
    ) -> Result<(Out, bool), Error> {
        let mut out = Out {
            space: Object::Null,
            device: true,
            clamp: None,
        };
        if let Some(name) = mapped.map(|(name, _)| name.as_bytes()).or(device) {
            return Ok((out, name == b"DeviceCMYK"));
        }
        if let ColorSpace::IccBased {
            n: 4,
            profile: Src::Value(profile),
            ..
        } = alternate
            && let Some(id) = profile.id()
            && self.output_profile(id)?
        {
            out.clamp = self.output_clamp(id);
            return Ok((out, true));
        }
        out.device = false;
        Ok((out, false))
    }

    /// Conversion by the tint transform of a parsed space — one per [`ParsedKey`]: places with
    /// one space share the conversion and the value cache, the function is parsed once.
    ///
    fn parsed_tint(&mut self, tint: Object, out: Out, g: Option<ObjId>) -> Result<Rc<Conv>, Error> {
        let mut key = Vec::new();
        ifpdf_cos::write::object(&mut key, &tint)
            .map_err(|e| Error::new("inks.malformed", e.message))?;
        let key = (key, out.device, out.clamp_bits(), g);
        if let Some(found) = self.parsed_memo.get(&key) {
            return Ok(found.clone());
        }
        let function = Box::new(self.function(&tint, g)?);
        let conv = Rc::new(Conv::Tint {
            id: self.values.id(),
            function,
            out,
            tint,
            g,
        });
        self.parsed_memo.insert(key, conv.clone());
        Ok(conv)
    }
}

/// Conversion of the vector of a document (R11, R12): resource records and stream edits.
pub(crate) fn prepare(
    doc: &Document,
    (links, seen): (&Links, BTreeSet<ObjId>),
    targets: BTreeSet<Vec<u8>>,
    limits: &crate::Limits,
    mode: OverprintZero,
    destination: crate::plan::Destination<'_>,
    compose: crate::plan::Compose<'_>,
) -> Result<Conversion, Error> {
    let edit_memory = limits.edit_memory;
    let mut conversion = Conversion::default();
    if targets.is_empty() {
        return Ok(conversion);
    }
    let mut converter = Converter::new(doc, links, targets);
    // An object the walk has warned about is not named again.
    converter.kept.faults.seen = seen;
    converter.mode = mode;
    converter.destination = destination;
    converter.compose = compose;
    let ids = live(doc)?;
    // Overprint without `/OPM 1` is possible (item 10) — the overprint pass before the resource
    // records.
    let mut risky = limits.overprint_census;
    // `/ColorSpace` records of all resource dictionaries: holder and path.
    let mut places: BTreeSet<(ObjId, Vec<Step>)> = BTreeSet::new();
    let mut streams: Vec<ObjId> = Vec::new();
    // Type 3 glyphs: the stream, the font holder and the path to it (empty — the font is indirect).
    let mut glyphs: Vec<(ObjId, ObjId, Vec<Step>)> = Vec::new();
    let mut direct_fonts: BTreeSet<(ObjId, Vec<Step>)> = BTreeSet::new();
    let mut pending: Vec<(ObjId, Vec<Step>, Object)> = Vec::new();
    let mut images: Vec<ObjId> = Vec::new();
    // Resource XObjects (by reference): an annotation appearance that is also called by `Do`
    // (A-M1).
    let mut xobjects: BTreeSet<ObjId> = BTreeSet::new();
    // Shadings (R14): objects with `/ShadingType` and direct dictionaries (a type 2 pattern,
    // resources).
    let mut shading_places: Vec<(ObjId, Vec<Step>, Dict, ShadingKey)> = Vec::new();
    let mut direct_places: BTreeMap<(ObjId, Vec<Step>), (Dict, ShadingKey)> = BTreeMap::new();
    let mut surveyed: Vec<(ObjId, Object)> = Vec::new();
    let mut survey_held = 0usize;
    for &id in &ids {
        let Some(parsed) = doc.get(id)? else {
            continue;
        };
        // Spaces with a converted ink — for the trace by ink (item 7, decision 1): an indirect
        // array (the space as an object) — by reference (item 8: before, it was cut off by the
        // dictionary selection above and did not get into the survey).
        if let Body::Object(object @ Object::Array(_)) = &parsed.body {
            let mut found = Vec::new();
            spaces_in(object, &mut converter, 0, &mut found)?;
            if !found.is_empty() {
                surveyed.push((id, Object::Ref(id)));
            }
            continue;
        }
        let dict = match &parsed.body {
            Body::Object(Object::Dict(dict)) => dict,
            Body::Stream(stream) => &stream.dict,
            _ => continue,
        };
        risky = risky || op_risky(dict, &converter)?;
        // Spaces inside dictionaries — as direct values.
        let object = Object::Dict(dict.clone());
        let mut spaces = Vec::new();
        spaces_in(&object, &mut converter, 0, &mut spaces)?;
        for found in spaces {
            let mut bytes = Vec::new();
            value_key(&mut bytes, found)?;
            survey_held = survey_held.saturating_add(bytes.len() + NODE);
            if survey_held > edit_memory {
                return Err(held_limit(
                    edit_memory,
                    survey_held,
                    "spaces of the trace survey",
                ));
            }
            surveyed.push((id, found.clone()));
        }
        let name = |key: &[u8]| match dict.get(key) {
            Some(Object::Name(n)) => Some(n.as_bytes().to_vec()),
            _ => None,
        };
        if dict.get(b"ShadingType").is_some() {
            shading_places.push((id, Vec::new(), dict.clone(), ShadingKey::Id(id)));
        }
        if matches!(dict.get(b"PatternType"), Some(Object::Int(2)))
            && let Some(inner @ Object::Dict(shading)) = dict.get(b"Shading")
            && let Some(key) = direct_key(inner)
        {
            direct_places.insert(
                (id, vec![Step::Key(Name::new("Shading"))]),
                (shading.clone(), key),
            );
        }
        if let Body::Stream(_) = &parsed.body
            && name(b"Subtype").as_deref() == Some(b"Image")
        {
            images.push(id);
            if let Some(Object::Ref(mask)) = dict.get(b"SMask") {
                *converter.smask_users.entry(*mask).or_default() += 1;
            }
        }
        if let Body::Stream(_) = &parsed.body
            && (name(b"Subtype").as_deref() == Some(b"Form")
                || matches!(dict.get(b"PatternType"), Some(Object::Int(1))))
        {
            streams.push(id);
        }
        if name(b"Subtype").as_deref() == Some(b"Type3")
            && let Some(procs) = dict.get(b"CharProcs")
        {
            let procs = converter.deref(procs)?;
            if let Some(procs) = procs.as_dict() {
                for (_, value) in procs.iter() {
                    if let Object::Ref(glyph) = value {
                        glyphs.push((*glyph, id, Vec::new()));
                    }
                }
            }
        }
        let Some(resources) = dict.get(b"Resources") else {
            continue;
        };
        pending.push(match resources {
            Object::Ref(r) => (*r, Vec::new(), converter.deref(resources)?),
            other => (id, vec![Step::Key(Name::new("Resources"))], other.clone()),
        });
    }
    // Resource dictionaries: holder, path and value; a Type 3 font as a direct dictionary in
    // `/Font` adds its own `/Resources` and glyphs.
    while let Some((holder, prefix, resources)) = pending.pop() {
        if let Some(entry) = resources.as_dict().and_then(|d| d.get(b"Font")).cloned() {
            let (owner, base) = match &entry {
                Object::Ref(r) => (*r, Vec::new()),
                _ => {
                    let mut path = prefix.clone();
                    path.push(Step::Key(Name::new("Font")));
                    (holder, path)
                }
            };
            if let Some(map) = converter.deref(&entry)?.as_dict() {
                for (name, value) in map.iter() {
                    let Object::Dict(font) = value else {
                        continue;
                    };
                    if !matches!(font.get(b"Subtype"), Some(Object::Name(n)) if n.as_bytes() == b"Type3")
                    {
                        continue;
                    }
                    let mut at = base.clone();
                    at.push(Step::Key(name.clone()));
                    if !direct_fonts.insert((owner, at.clone())) {
                        continue;
                    }
                    if let Some(procs) = font.get(b"CharProcs")
                        && let Some(procs) = converter.deref(procs)?.as_dict()
                    {
                        for (_, glyph) in procs.iter() {
                            if let Object::Ref(glyph) = glyph {
                                glyphs.push((*glyph, owner, at.clone()));
                            }
                        }
                    }
                    if let Some(inner) = font.get(b"Resources") {
                        pending.push(match inner {
                            Object::Ref(r) => (*r, Vec::new(), converter.deref(inner)?),
                            other => {
                                let mut path = at.clone();
                                path.push(Step::Key(Name::new("Resources")));
                                (owner, path, other.clone())
                            }
                        });
                    }
                }
            }
        }
        if let Some(entry) = resources.as_dict().and_then(|d| d.get(b"XObject"))
            && let Some(map) = converter.deref(entry)?.as_dict()
        {
            xobjects.extend(map.iter().filter_map(|(_, value)| match value {
                Object::Ref(id) => Some(*id),
                _ => None,
            }));
        }
        // Direct `ExtGState` dictionaries (references — among the objects above).
        if !risky
            && let Some(states) = resources.as_dict().and_then(|d| d.get(b"ExtGState"))
            && let Some(states) = converter.deref(states)?.as_dict()
        {
            for (_, state) in states.iter() {
                if let Object::Dict(d) = state
                    && op_risky(d, &converter)?
                {
                    risky = true;
                    break;
                }
            }
        }
        for (category, pattern) in [("Shading", false), ("Pattern", true)] {
            let Some(entry) = resources
                .as_dict()
                .and_then(|d| d.get(category.as_bytes()))
                .cloned()
            else {
                continue;
            };
            let (owner, base) = match &entry {
                Object::Ref(r) => (*r, Vec::new()),
                _ => {
                    let mut path = prefix.clone();
                    path.push(Step::Key(Name::new(category)));
                    (holder, path)
                }
            };
            let Some(map) = converter.deref(&entry)?.as_dict().cloned() else {
                continue;
            };
            for (key, value) in map.iter() {
                let Object::Dict(inner) = value else {
                    continue;
                };
                let mut at = base.clone();
                at.push(Step::Key(key.clone()));
                let (shading, object) = if pattern {
                    match inner.get(b"Shading") {
                        Some(object @ Object::Dict(shading))
                            if matches!(inner.get(b"PatternType"), Some(Object::Int(2))) =>
                        {
                            at.push(Step::Key(Name::new("Shading")));
                            (shading, object)
                        }
                        _ => continue,
                    }
                } else {
                    (inner, value)
                };
                if let Some(key) = direct_key(object) {
                    direct_places.insert((owner, at), (shading.clone(), key));
                }
            }
        }
        let Some(spaces) = resources
            .as_dict()
            .and_then(|d| d.get(b"ColorSpace"))
            .cloned()
        else {
            continue;
        };
        let (holder, path) = match &spaces {
            Object::Ref(r) => (*r, Vec::new()),
            _ => {
                let mut path = prefix;
                path.push(Step::Key(Name::new("ColorSpace")));
                (holder, path)
            }
        };
        places.insert((holder, path));
    }
    let mut held = 0;
    if risky {
        let targets = converter.targets.clone();
        let touches = |space: &ColorSpace| involves(space, &targets, 0);
        let mut sink = Overprints {
            involves: &touches,
            units: BTreeMap::new(),
            sites: BTreeSet::new(),
            opm1: BTreeMap::new(),
            last: [None, None],
            held: 0,
            cap: edit_memory,
            over: false,
        };
        let interpreter = ifpdf_content::Interpreter::new(doc, ifpdf_content::Options::default())
            .map_err(Error::from)?
            .value;
        for number in 1..=doc.page_count() {
            if let Some(page) = doc.page(number).transpose()? {
                interpreter.run(&page, &mut sink).map_err(Error::from)?;
            }
            if sink.over {
                return Err(held_limit(
                    sink.cap,
                    sink.held,
                    "units and places of the colour of the overprint pass",
                ));
            }
        }
        conversion.census = Some(sink.census());
        converter.overprint = sink
            .units
            .iter()
            .filter(|(_, (classes, _))| classes & OP_OTHER != 0)
            .map(|(key, _)| key.clone())
            .collect();
        converter.op_sites = sink.sites;
        converter.opm1 = sink.opm1;
        held = sink.held;
        converter.risky = true;
        converter.survey_traces(&surveyed)?;
    }
    drop(surveyed);
    for (holder, path) in places {
        let Some(value) = doc.value(holder)? else {
            continue;
        };
        let mut object = match (value.object(), value.dict()) {
            (Some(object), _) => object.clone(),
            (None, Some(dict)) => Object::Dict(dict.clone()),
            _ => continue,
        };
        for step in &path {
            object = match (step, &object) {
                (Step::Key(key), Object::Dict(dict)) => {
                    dict.get(key.as_bytes()).cloned().unwrap_or(Object::Null)
                }
                _ => Object::Null,
            };
        }
        let Object::Dict(spaces) = object else {
            continue;
        };
        for (name, entry) in spaces.iter() {
            converter.holder = Some(holder);
            let found = converter.space(entry, 0);
            converter.holder = None;
            let found = found?;
            // `/DefaultCMYK` etc. (§8.6.5.6) with a converted ink: a replacement would affect all
            // Device* colours of the page — a refusal (V14).
            if found.is_some()
                && matches!(
                    name.as_bytes(),
                    b"DefaultCMYK" | b"DefaultRGB" | b"DefaultGray"
                )
            {
                return Err(Error::new(
                    "inks.convert_unsupported",
                    format!(
                        "/{} with the ink to convert is not converted",
                        String::from_utf8_lossy(name.as_bytes())
                    ),
                )
                .at(holder));
            }
            if let Some((conv, new)) = found {
                let mut at = path.clone();
                at.push(Step::Key(name.clone()));
                let new = match (converter.process_mask(&conv), converter.wrap_mask(&conv)) {
                    (Some(mask), _) => ImageSpace::Process(mask),
                    (None, Some(mask)) => ImageSpace::Wrapped(mask, new),
                    (None, None) => ImageSpace::Object(new),
                };
                conversion.entries.push((holder, at, new));
            }
        }
    }
    // Streams: pages, forms and cells, Type 3 glyphs.
    let mut edits = Edits {
        cap: edit_memory,
        held,
        ..Edits::default()
    };
    // Annotation appearances (A-M1): the `/AP` streams (`/N`, `/R`, `/D`, direct or by states) of
    // page annotations. A stream that is also a resource XObject (called by `Do`) goes as a form;
    // the colour from the caller in it — `inks.convert_context` (an appearance starts with
    // DeviceGray).
    let mut appearances: BTreeSet<ObjId> = BTreeSet::new();
    for number in 1..=doc.page_count() {
        let Some(page) = doc.page(number).transpose()? else {
            continue;
        };
        let Some(annots) = page.dict().get(b"Annots") else {
            continue;
        };
        let Object::Array(annots) = converter.deref(annots)? else {
            continue;
        };
        for annot in &annots {
            let Object::Dict(annot) = converter.deref(annot)? else {
                continue;
            };
            let Some(Object::Dict(ap)) =
                annot.get(b"AP").map(|o| converter.deref(o)).transpose()?
            else {
                continue;
            };
            for key in [&b"N"[..], b"R", b"D"] {
                match ap.get(key) {
                    Some(Object::Ref(id)) => {
                        appearances.insert(*id);
                    }
                    Some(states) => {
                        if let Object::Dict(states) = converter.deref(states)? {
                            for (_, state) in states.iter() {
                                if let Object::Ref(id) = state {
                                    appearances.insert(*id);
                                }
                            }
                        }
                    }
                    None => {}
                }
            }
        }
    }
    edits.charge(
        appearances.len().saturating_mul(size_of::<ObjId>() + NODE),
        "annotation appearances",
    )?;
    let called: BTreeSet<ObjId> = appearances.intersection(&xobjects).copied().collect();
    let mut list: Vec<(ObjId, ObjId, Vec<Step>)> =
        streams.iter().map(|id| (*id, *id, Vec::new())).collect();
    // An appearance without `/Subtype /Form` is also a content stream (§12.5.5).
    let known: BTreeSet<ObjId> = streams.iter().copied().collect();
    list.extend(
        appearances
            .iter()
            .filter(|id| {
                !known.contains(id)
                    && matches!(doc.get(**id), Ok(Some(p)) if matches!(p.body, Body::Stream(_)))
            })
            .map(|id| (*id, *id, Vec::new())),
    );
    list.extend(glyphs);
    // Streams that are passed more than once (A-S3): a part of `/Contents` of several pages or
    // twice in one, a glyph of several fonts, a page stream and a form.
    let mut passes: BTreeMap<ObjId, usize> = BTreeMap::new();
    for number in 1..=doc.page_count() {
        let Some(page) = doc.page(number).transpose()? else {
            continue;
        };
        for part in page.contents()?.value {
            if let Some(id) = part.id() {
                *passes.entry(id).or_default() += 1;
            }
        }
    }
    for (id, _, _) in &list {
        *passes.entry(*id).or_default() += 1;
    }
    edits.shared = passes
        .into_iter()
        .filter(|(_, n)| *n > 1)
        .map(|(id, _)| id)
        .collect();
    let mut needs: BTreeMap<Need, Vec<u8>> = BTreeMap::new();
    let mut repeats = Repeats::new(limits.repeat_decoded);
    for number in 1..=doc.page_count() {
        let Some(page) = doc.page(number).transpose()? else {
            continue;
        };
        for part in page.contents()?.value {
            if let Some(id) = part.id() {
                repeats.charge(doc, id, &mut edits)?;
            }
        }
        let spaces = page.resources().category(Category::ColorSpace)?.value;
        converter.pass(
            OpTarget::Page(&page),
            &Stream {
                spaces,
                page: true,
                appearance: false,
            },
            &mut edits,
            &mut needs,
        )?;
    }
    let own = |holder: ObjId, path: &[Step]| -> Result<Option<ResourceCategory<'_>>, Error> {
        let Some(mut value) = doc.value(holder)? else {
            return Ok(None);
        };
        // A Type 3 font as a direct dictionary (A-M5): the path from the holder.
        for step in path {
            let Step::Key(key) = step else {
                return Ok(None);
            };
            let Some(next) = value.key(key.as_bytes()) else {
                return Ok(None);
            };
            value = next;
        }
        Ok(match ifpdf_model::Resources::of(doc, &value)?.value {
            Some(resources) => resources.category(Category::ColorSpace)?.value,
            None => None,
        })
    };
    for (id, holder, path) in list {
        repeats.charge(doc, id, &mut edits)?;
        let spaces = own(holder, &path)?;
        let appearance = holder == id && appearances.contains(&id) && !called.contains(&id);
        converter.pass(
            OpTarget::Stream(id),
            &Stream {
                spaces,
                page: false,
                appearance,
            },
            &mut edits,
            &mut needs,
        )?;
        // Places of a stream — by a key range (a scan of all places for every stream is
        // O(streams × places) time).
        let first = Need {
            stream: id,
            offset: 0,
            stroke: false,
            set: false,
        };
        if called.contains(&id)
            && needs
                .range(first..)
                .next()
                .is_some_and(|(need, _)| need.stream == id)
        {
            return Err(Error::new(
                "inks.convert_context",
                format!(
                    "stream {} is both an annotation appearance (starting with DeviceGray) and a form with the caller's colour",
                    id.num
                ),
            )
            .at(id));
        }
    }
    let mut translated = Vec::new();
    for id in images {
        if let Some(found) = converter.image(id)? {
            translated.push((id, found));
        }
    }
    for (mask, (value, count)) in std::mem::take(&mut converter.mattes) {
        if count < converter.smask_users.get(&mask).copied().unwrap_or(0) {
            return Err(Error::new(
                "inks.convert_unsupported",
                format!(
                    "mask {} with /Matte is shared with an image that is not converted",
                    mask.num
                ),
            )
            .at(mask));
        }
        conversion.images.push(ImageEdit {
            id: mask,
            space: None,
            keys: vec![(Name::new("Matte"), Some(value))],
            data: None,
        });
    }
    let mut shadings: Vec<ShadingTr> = Vec::new();
    let direct = direct_places
        .into_iter()
        .map(|((holder, path), (dict, key))| (holder, path, dict, key));
    for (holder, path, dict, key) in shading_places.into_iter().chain(direct) {
        if let Some(found) = converter.shading(holder, path, key, &dict)? {
            shadings.push(found);
        }
    }
    let shading_keys: BTreeSet<ShadingKey> = shadings
        .iter()
        .filter(|s| s.cmyk)
        .map(|s| s.key.clone())
        .collect();
    // Overprint is decided by the interpreter: needed if there are CMYK images.
    let keys: BTreeSet<ImageKey> = translated
        .iter()
        .filter(|(_, t)| t.base.cmyk)
        .map(|(id, _)| (*id, None))
        .chain(
            converter
                .inlines
                .iter()
                .filter(|i| i.translated.base.cmyk)
                .map(|i| (i.span.from.stream.id(), Some(i.span.from.offset))),
        )
        .collect();
    let wanted: BTreeSet<(ObjId, u64)> = needs.keys().map(|n| (n.stream, n.offset)).collect();
    let inline_names = std::mem::take(&mut converter.inline_names);
    let dct: BTreeSet<ObjId> = translated
        .iter()
        .filter(|(_, t)| t.dct.is_some())
        .map(|(id, _)| *id)
        .collect();
    // The copy of the places for the interpreter — in the memory estimate of the edits.
    edits.charge(
        wanted
            .len()
            .saturating_mul(size_of::<(ObjId, u64)>() + NODE),
        "places for the interpreter",
    )?;
    let targets = converter.targets.clone();
    let touches = |space: &ColorSpace| involves(space, &targets, 0);
    let mut collect = Collect {
        wanted: &wanted,
        found: BTreeMap::new(),
        involves: &touches,
        held: edits.held,
        cap: edits.cap,
        over: false,
        images: &keys,
        paints: BTreeMap::new(),
        dct: &dct,
        dct_images: BTreeMap::new(),
        shadings: &shading_keys,
        shading_paints: BTreeMap::new(),
        inline_names: &inline_names,
        inline_spaces: BTreeMap::new(),
        draws: BTreeMap::new(),
        last_draw: None,
    };
    if !wanted.is_empty()
        || !keys.is_empty()
        || !shading_keys.is_empty()
        || !dct.is_empty()
        || !inline_names.is_empty()
    {
        let interpreter = ifpdf_content::Interpreter::new(doc, ifpdf_content::Options::default())
            .map_err(Error::from)?
            .value;
        for number in 1..=doc.page_count() {
            if let Some(page) = doc.page(number).transpose()? {
                interpreter.run(&page, &mut collect).map_err(Error::from)?;
            }
            if collect.over {
                return Err(held_limit(
                    collect.cap,
                    collect.held,
                    "execution places collected by the interpreter",
                ));
            }
        }
    }
    edits.held = collect.held;
    if !needs.is_empty() {
        resolve(doc, &mut converter, &needs, &collect.found, &mut edits)?;
    }
    // `BI` with a name from the caller: the data of an inline image is not converted by an
    // inherited name — a converted space or a stream that is not executed — `inks.convert_context`
    // (otherwise the resource record of the caller is converted, but the `BI` data is not).
    for site in &inline_names {
        let convertible = collect.inline_spaces.get(site).is_none_or(|any| *any);
        if !convertible {
            if let Some(span) = converter.calls.get(site) {
                edits.keep(*span)?;
            }
            continue;
        }
        return Err(Error::new(
            "inks.convert_context",
            format!(
                "stream {}: an inline image with the caller's space by name is not converted, or the stream is not executed",
                site.0.num
            ),
        )
        .at(site.0));
    }
    let empty = BTreeMap::new();
    for (id, mut found) in translated {
        converter.dct(id, &mut found, collect.dct_images.get(&id))?;
        let sites = collect.paints.get(&(id, None)).unwrap_or(&empty);
        let mut space = match found.process {
            Some(mask) => ImageSpace::Process(mask),
            None => ImageSpace::Object(found.base.space.clone()),
        };
        let under_op = sites.values().filter(|s| s.contains(&true)).count();
        if found.base.cmyk && under_op > 0 {
            let mask = converter.image_mask(&found, id, under_op)?;
            if mask == 0 {
                converter.remove_under_op(id, sites, &collect.draws, &mut edits)?;
            } else if mask != 0xF {
                found.keep(mask);
                space = ImageSpace::Process(mask);
            }
        }
        let (table, data) = match found.hival {
            Some(hival) => (Some((hival, found.values)), None),
            None => (None, Some(found.values)),
        };
        conversion.images.push(ImageEdit {
            id,
            space: Some((space, table)),
            keys: found.keys,
            data,
        });
    }
    let no_sites = BTreeMap::new();
    for found in &shadings {
        let sites = collect.shading_paints.get(&found.key).unwrap_or(&no_sites);
        let under_op = sites.values().filter(|s| s.contains(&true)).count();
        let edit = match converter.finish_shading(found, under_op)? {
            Some(edit) => edit,
            None => {
                converter.remove_shading(&found.key, sites, &collect.draws, &mut edits)?;
                match converter.finish_shading(found, 0)? {
                    Some(edit) => edit,
                    None => continue,
                }
            }
        };
        conversion.shadings.push(edit);
    }
    for inline in std::mem::take(&mut converter.inlines) {
        let key = (inline.span.from.stream.id(), Some(inline.span.from.offset));
        let states: BTreeSet<bool> = collect
            .paints
            .get(&key)
            .map(|sites| sites.values().flatten().copied().collect())
            .unwrap_or_default();
        if states.len() > 1 {
            return Err(context_error(key.0));
        }
        converter.finish_inline(&inline, states.first().copied(), &mut edits)?;
    }
    conversion.edits = edits.by_place.len();
    conversion.streams = edits.by_place.into_values().collect();
    conversion.warnings = std::mem::take(&mut converter.kept.faults.warnings);
    conversion.warnings.extend(converter.warnings());
    conversion.process_off = std::mem::take(&mut converter.process_off);
    Ok(conversion)
}

fn context_error(stream: ObjId) -> Error {
    Error::new(
        "inks.convert_context",
        format!(
            "stream {}: an image without painting channels is drawn in one place both under overprint and without it",
            stream.num
        ),
    )
    .at(stream)
}

impl Converter<'_> {
    /// An image without painting channels under overprint (R13): the places of the call under
    /// overprint are removed; a place that is sometimes under overprint and sometimes not —
    /// `inks.convert_context`.
    fn remove_under_op(
        &mut self,
        id: ObjId,
        sites: &BTreeMap<(ObjId, u64), BTreeSet<bool>>,
        draws: &BTreeMap<(ObjId, u64), Option<Drawn>>,
        edits: &mut Edits,
    ) -> Result<(), Error> {
        let drawn = Some(Drawn::Image((id, None)));
        for (site, states) in sites {
            if states.len() > 1 {
                return Err(context_error(site.0).at(id));
            }
            if states.contains(&true) {
                // The place draws something else in other executions — it cannot be removed.
                //
                if draws.get(site).is_some_and(|found| *found != drawn) {
                    return Err(context_error(site.0).at(id));
                }
                let Some(span) = self.calls.get(site).copied() else {
                    return Err(context_error(site.0).at(id));
                };
                edits.put(span, Vec::new())?;
                self.paints_nothing += 1;
            }
        }
        Ok(())
    }
}

impl Converter<'_> {
    /// A shading without painting channels under overprint (R14): the `sh` places under overprint
    /// are removed; a place that is sometimes under overprint and sometimes not —
    /// `inks.convert_context`; painting with a shading pattern under overprint —
    /// `inks.convert_unsupported` (nothing to remove).
    fn remove_shading(
        &mut self,
        key: &ShadingKey,
        sites: &Sites,
        draws: &BTreeMap<(ObjId, u64), Option<Drawn>>,
        edits: &mut Edits,
    ) -> Result<(), Error> {
        let drawn = Some(Drawn::Shading(Some(key.clone())));
        for (site, states) in sites {
            if !states.contains(&true) {
                continue;
            }
            let Some(site) = site else {
                return Err(Error::new(
                    "inks.convert_unsupported",
                    "shading pattern under overprint without painting channels: the painting cannot be removed",
                ));
            };
            if states.len() > 1 || draws.get(site).is_some_and(|found| *found != drawn) {
                return Err(context_error(site.0));
            }
            let Some(span) = self.calls.get(site).copied() else {
                return Err(context_error(site.0));
            };
            edits.put(span, Vec::new())?;
            self.paints_nothing += 1;
        }
        Ok(())
    }
}

/// Places with a colour from the caller (R12): the interpreter over all pages; one space in all
/// calls — an edit by it; different ones with a conversion or no calls — `inks.convert_context`.
fn resolve(
    doc: &Document,
    converter: &mut Converter<'_>,
    needs: &BTreeMap<Need, Vec<u8>>,
    found: &BTreeMap<(ObjId, u64), Site>,
    edits: &mut Edits,
) -> Result<(), Error> {
    // Stream records are needed again: operands and places — only the `needs` places of the current
    // stream (the places are ordered by stream; without a vector of all records and without a
    // scan).
    let mut current: Option<(ObjId, BTreeMap<u64, OpRecord>)> = None;
    for need in needs.keys() {
        let context = || {
            Error::new(
                "inks.convert_context",
                format!(
                    "stream {}: the caller's colour is converted differently, or the stream is not executed",
                    need.stream.num
                ),
            )
            .at(need.stream)
        };
        // Not executed or different spaces, one with a converted ink — a refusal.
        let Some(site) = found.get(&(need.stream, need.offset)) else {
            return Err(context());
        };
        if site.mixed {
            return Err(context());
        }
        let conv = converter.parsed(&site.first, 0)?;
        if conv.is_none() && !edits.shared.contains(&need.stream) {
            continue;
        }
        if current.as_ref().is_none_or(|(id, _)| *id != need.stream) {
            let from = Need {
                stream: need.stream,
                offset: 0,
                stroke: false,
                set: false,
            };
            let wanted: BTreeSet<u64> = needs
                .range(from..)
                .take_while(|(n, _)| n.stream == need.stream)
                .map(|(n, _)| n.offset)
                .collect();
            let mut list = BTreeMap::new();
            // A part of `/Contents` is not an object stream: the places are decided by a lexical
            // pass.
            each_operator(doc, OpTarget::Stream(need.stream), &mut |record| {
                if wanted.contains(&record.span.from.offset) {
                    list.insert(record.span.from.offset, record);
                }
                true
            })
            .map_err(|_| context())?;
            current = Some((need.stream, list));
        }
        let Some(record) = current
            .as_ref()
            .and_then(|(_, list)| list.get(&need.offset))
        else {
            return Err(context());
        };
        let site = (need.stream, need.offset);
        if need.set {
            let at: Pos = record.span.to;
            let at = Span { from: at, to: at };
            match &conv {
                Some(c) => match c.initial(&mut converter.values)? {
                    Some(values) => {
                        let values = converter.masked(c, values, site)?;
                        let op: &[u8] = if need.stroke { b"SC" } else { b"sc" };
                        edits.put(at, op_bytes(&values, op))?;
                    }
                    None => edits.keep(at)?,
                },
                None => edits.keep(at)?,
            }
        } else {
            let operands = match &conv {
                Some(c) => c.operands(&record.operands, &mut converter.values, site)?,
                None => None,
            };
            match (operands, &conv) {
                (Some((values, pattern)), Some(c)) => {
                    let values = converter.masked(c, values, site)?;
                    let mut bytes = operand_bytes(&values, pattern.as_ref())?;
                    bytes.extend_from_slice(&record.name);
                    edits.put(record.span, bytes)?;
                }
                _ => edits.keep(record.span)?,
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use ifpdf_model::filter::Work;
    use ifpdf_model::{Limits, ObjId, Object};

    use super::image::IccReading;
    use super::{ColorLimits, Converter, Out, PROBE_LIMIT, probe_grid};

    /// The survey holds the records of all spaces at once, so the inks in them and in the groups
    /// share the one copy of the name object, whatever the number of spaces over it.
    ///
    #[test]
    fn surveyed_inks_share_the_name_object() {
        let mut bodies = vec![format!("/{}#00X", "N".repeat(1000))];
        for k in 1..=50 {
            let tint = format!(
                "<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0.{k:02} 0 0 0] /N 1>>"
            );
            bodies.push(format!("[/Separation 4 0 R /DeviceCMYK {tint}]"));
            bodies.push(format!("[/DeviceN [4 0 R] /DeviceCMYK {tint}]"));
        }
        let doc = crate::walk::tests::document(&bodies, &Limits::default());
        let walked = crate::walk::walk(&doc, &mut Default::default()).expect("walk");
        let written = Object::Ref(ObjId::new(4, 0));
        let mut converter = Converter::new(&doc, &walked.links, BTreeSet::new());
        let name = converter.name_of(Some(&written)).expect("name");
        let ink = name.expect("a name").ink;
        converter.targets.insert(ink.as_bytes().to_vec());
        let spaces: Vec<(ObjId, Object)> = (5..5 + 100)
            .map(|number| ObjId::new(number, 0))
            .map(|id| (id, Object::Ref(id)))
            .collect();
        let records = converter.survey(&spaces).expect("survey");
        assert_eq!(records.len(), spaces.len());
        for (names, _, _) in &records {
            assert!(names.len() == 1 && names[0].shares(&ink));
        }
        converter.survey_traces(&spaces).expect("groups");
        assert_eq!(converter.groups.len(), 1);
        assert!(converter.groups.keys().all(|name| name.shares(&ink)));
    }

    /// The bodies of ICCBased spaces over a copy each of an ICC profile with `keys`: the spaces are
    /// the objects from 4 on, the streams follow them. The profile, in hexadecimal: a header with
    /// the data colour space `data` (ICC.1:2022 7.2) and `size` bytes in all.
    fn over_copies(copies: usize, keys: &str, data: &[u8; 4], size: usize) -> Vec<String> {
        let mut profile = vec![0u8; size];
        profile[16..20].copy_from_slice(data);
        profile[36..40].copy_from_slice(b"acsp");
        let hex: String = profile.iter().map(|byte| format!("{byte:02x}")).collect();
        let spaces = (0..copies).map(|k| format!("[/ICCBased {} 0 R]", 4 + copies + k));
        let stream = format!(
            "<</Filter /ASCIIHexDecode {keys} /Length {}>>\nstream\n{hex}>\nendstream",
            hex.len() + 1
        );
        spaces.chain(std::iter::repeat_n(stream, copies)).collect()
    }

    /// Over profiles whose numbers are [0 1], or clamped by a `/Range` that needs no answer of the
    /// render, the bases of any number of inks, a copy of the profile each, take nothing of a budget
    /// smaller than one copy, neither the document's nor that of the questions to the render, from
    /// which each converter made takes the price of a link.
    ///
    #[test]
    fn plain_profiles_are_not_asked_about() {
        let ones = |n: usize| "/Range [".to_string() + &"0 1 ".repeat(n) + "]";
        for (n, data, range) in [
            (3, b"RGB ", String::new()),
            (3, b"RGB ", ones(3)),
            (3, b"RGB ", "/Range [0 .5]".into()),
            (3, b"RGB ", "/Range [0 .5 0 .5 0 .5]".into()),
            (4, b"CMYK", String::new()),
            (4, b"CMYK", ones(4)),
            (
                4,
                b"CMYK",
                "/Range [0 .5 0 .5 0 .5 0 .5] /Alternate /DeviceCMYK".into(),
            ),
            (1, b"GRAY", String::new()),
        ] {
            let bodies = over_copies(40, &format!("/N {n} {range}"), data, 30_000);
            let doc = crate::walk::tests::document(&bodies, &Limits::default());
            let walked = crate::walk::walk(&doc, &mut Default::default()).expect("walk");
            let mut converter = Converter::new(&doc, &walked.links, BTreeSet::new());
            converter.work = Work::new(20_000);
            let asked = converter.icc_work.left();
            for number in 4..44 {
                let base = converter.base(&Out {
                    space: Object::Ref(ObjId::new(number, 0)),
                    device: false,
                    clamp: None,
                });
                assert_eq!(base.expect("a base").n(), n);
            }
            let left = (converter.work.left(), converter.icc_work.left());
            assert_eq!(left, (20_000, asked), "{n} {range}");
        }
    }

    /// The header of a profile larger than the budget of its decode is read, whatever the
    /// filters: Lab data without a `/Range` is asked about.
    #[test]
    fn lab_data_is_found_in_a_large_profile() {
        let mut profile = vec![0u8; 30_001];
        profile[16..20].copy_from_slice(b"Lab ");
        profile[36..40].copy_from_slice(b"acsp");
        let hex = |data: &[u8]| -> String {
            let digits = data.iter().map(|byte| format!("{byte:02x}"));
            digits.chain([">".to_string()]).collect()
        };
        // The profile in one stored block (RFC 1950 2.2, RFC 1951 3.2.4), 30 008 bytes, then in groups
        // of five digits (ISO 32000-2 7.4.3).
        let size = (profile.len() as u16).to_le_bytes();
        let [low, high] = size;
        let mut flate = vec![0x78, 0x01, 1, low, high, !low, !high];
        flate.extend(&profile);
        let groups = flate.as_chunks::<4>().0.iter().flat_map(|group| {
            let value = u32::from_be_bytes(*group);
            [4, 3, 2, 1, 0].map(|power| char::from(b'!' + (value / 85u32.pow(power) % 85) as u8))
        });
        let ascii: String = groups.chain(['~', '>']).collect();
        let (once, whole) = (hex(&profile), String::from_utf8(profile).expect("ASCII"));
        let bodies = [
            ("", &whole),
            ("/Filter []", &whole),
            ("/Filter /ASCIIHexDecode", &once),
            (
                "/Filter [/ASCIIHexDecode /ASCIIHexDecode]",
                &hex(once.as_bytes()),
            ),
            ("/Filter [/ASCII85Decode /FlateDecode]", &ascii),
        ]
        .map(|(filter, data)| {
            let length = data.len();
            format!("<</N 3 {filter} /Length {length}>>\nstream\n{data}\nendstream")
        });
        let doc = crate::walk::tests::document(&bodies, &Limits::default());
        let walked = crate::walk::walk(&doc, &mut Default::default()).expect("walk");
        let converter = Converter::new(&doc, &walked.links, BTreeSet::new());
        for (number, body) in (4..).zip(&bodies) {
            let reading = converter.icc_reading(ObjId::new(number, 0), 0);
            assert!(matches!(reading, IccReading::Ask), "{}", &body[..60]);
        }
    }

    /// An unusual `/Range` is asked about once per profile, the survey included; with no budget left
    /// for it the base is still given, as of a profile that opens, and the document's budget is whole.
    /// The byte of a component is its place on [0 1] after the clamp, by which 1 becomes 0 in the
    /// reversed pair. Of Lab data the pairs are the Lab range (ISO 32000-2 8.6.5.5), whatever the
    /// `/Range`. The warning counts both spaces without an answer.
    #[test]
    fn questions_to_the_render_have_a_budget() {
        let mut bodies = over_copies(3, "/N 3 /Range [1 0 0 .5 0 1]", b"RGB ", 200);
        bodies.push(
            "[/Indexed [/Separation /X 4 0 R <</FunctionType 2 /Domain [0 1] /C0 [0 0 0] \
             /C1 [1 1 1] /N 1>>] 1 <00FF>]"
                .into(),
        );
        bodies.push("[/ICCBased 12 0 R]".into());
        bodies.extend(over_copies(1, "/N 3 /Range [0 1 0 1 0 1]", b"Lab ", 200).pop());
        let doc = crate::walk::tests::document(&bodies, &Limits::default());
        let walked = crate::walk::walk(&doc, &mut Default::default()).expect("walk");
        let mut converter = Converter::new(&doc, &walked.links, BTreeSet::from([b"X".to_vec()]));
        let link = crate::equivalent::LINK;
        converter.icc_work = Work::new(2 * link + link / 2);
        let indexed = ObjId::new(10, 0);
        converter
            .survey(&[(indexed, Object::Ref(indexed))])
            .expect("survey");
        let mut left = vec![converter.icc_work.left() / link];
        let mut read = Vec::new();
        let mut bytes = Vec::new();
        for (number, values) in [
            (4, [0.0; 3]),
            (5, [0.0; 3]),
            (6, [1.0, 0.25, 1.0]),
            (11, [50.0, 127.0, -128.0]),
        ] {
            let base = converter.base(&Out {
                space: Object::Ref(ObjId::new(number, 0)),
                device: false,
                clamp: None,
            });
            bytes.clear();
            base.expect("a base").quantize(&values, &mut bytes);
            read.push(bytes.clone());
            left.push(converter.icc_work.left() / link);
        }
        assert_eq!(left, [1, 1, 0, 0, 0]);
        assert_eq!(read[2..], [[0, 64, 255], [128, 255, 0]]);
        let warnings = converter.warnings();
        let [warning] = warnings.as_slice() else {
            panic!("{warnings:?}");
        };
        assert!(warning.code == "info.limit" && warning.text.ends_with(": 2"));
        // The third found less than a link.
        assert_eq!(converter.icc_work.left(), 0);
        assert_eq!(converter.work.left(), ColorLimits::default().decoded);
    }

    /// Probe grid of the trace: one input — 1 025 points k/1024 with the ends; several —
    /// corners, axes, a diagonal, a coarse grid; not more than the limit.
    ///
    #[test]
    fn probe_grid_shape() {
        let one = probe_grid(1);
        assert_eq!(one.len(), 1025);
        assert_eq!(one.first(), Some(&vec![0.0]));
        assert_eq!(one.last(), Some(&vec![1.0]));
        assert!(
            one.windows(2)
                .all(|w| (w[1][0] - w[0][0] - 1.0 / 1024.0).abs() < 1e-6)
        );
        for n in [2usize, 3, 4, 8, 12, 32] {
            let grid = probe_grid(n);
            assert!(grid.len() <= PROBE_LIMIT, "{n}: {}", grid.len());
            assert!(grid.iter().all(|p| p.len() == n));
            assert!(grid.contains(&vec![0.0; n]) && grid.contains(&vec![1.0; n]));
            assert!(grid.contains(&vec![0.5; n]), "{n}: diagonal");
            for i in 0..n {
                let mut axis = vec![0.0; n];
                axis[i] = 0.25;
                assert!(grid.contains(&axis), "{n}: axis {i}");
            }
        }
        let two = probe_grid(2);
        for corner in [[0.0, 1.0], [1.0, 0.0]] {
            assert!(two.contains(&corner.to_vec()));
        }
        // Coarse grid of two inputs — the step is not coarser than 1/32: points with both inputs
        // strictly inside (0, 1) and not on the diagonal — not fewer than 31 · 30.
        let inner = two
            .iter()
            .filter(|p| p.iter().all(|v| *v > 0.0 && *v < 1.0) && p[0] != p[1])
            .count();
        assert!(inner >= 31 * 30, "{inner}");
    }
}
