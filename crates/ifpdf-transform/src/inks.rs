//! The 'spot colourants into process' step of `run`: the mechanism of `ifpdf-inks` as a step
//! before colour conversion (T1). Preparation is on the source `&Document` ([`prepare`]); the
//! write is in the `run` transaction: the objects and entries of [`ifpdf_inks::write`] after the
//! colour writes, the stream edits in the shared `Rewrite` after the colour edits (T14). An
//! ICCBased N = 4 alternate is compared with P (T3), without colour — with the render profile, as
//! in `ifpdf-inks`.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_content::{ColorSpace, Span, Src};
use ifpdf_inks::walk::Step;
use ifpdf_inks::{Destination, Output, Place, Ticket};
use ifpdf_model::{Document, Name, ObjId, Object, Value};

use crate::error::{Error, code};
use crate::pass::{Collected, Colors, Places, ResEntry, ValueAt, same_profile};
use crate::plan::{ColorTarget, InksScope, Model};
use crate::report::Warning;
use crate::spaces::{ENTRY, Sampled};

/// Result of the step in [`crate::Report::inks`].
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Inks {
    /// Warnings of the `ifpdf-inks` plan (any code, and `info.limit`): code, text, object.
    pub warnings: Vec<Warning>,
    /// Replaced `/ColorSpace` entries.
    pub definitions: usize,
    /// Stream edits.
    pub streams: usize,
    /// Images and masks.
    pub images: usize,
    /// Shadings.
    pub shadings: usize,
}

/// The prepared step: the `ifpdf-inks` plan and the result; the ticket, limits and filter — for the
/// plan with the alternates map (decision 5).
pub(crate) struct Prepared {
    pub plan: ifpdf_inks::Plan,
    pub report: Inks,
    ticket: Ticket,
    limits: ifpdf_inks::Limits,
    filter: ifpdf_inks::Filter,
}

/// An object's place in a refusal text.
fn obj(id: ObjId) -> String {
    format!("obj {} {}", id.num, id.r#gen)
}

/// An entry path in a refusal text: `/Resources/ColorSpace/CS1`, an index — `[2]`.
fn path_text(path: &[Step]) -> String {
    path.iter()
        .map(|step| match step {
            Step::Key(name) => format!("/{}", String::from_utf8_lossy(name.as_bytes())),
            Step::Index(index) => format!("[{index}]"),
        })
        .collect()
}

/// An `ifpdf-inks` entry place in a refusal text.
pub(crate) fn place_text(place: &Place) -> String {
    match place {
        Place::Entry { holder, path } | Place::Shading { holder, path } => {
            format!("{} {}", obj(*holder), path_text(path))
        }
        Place::Image(id) => obj(*id),
    }
}

impl From<ifpdf_inks::Error> for Error {
    fn from(error: ifpdf_inks::Error) -> Error {
        Error::new(&error.code, error.text).with_places(error.object.map(obj))
    }
}

/// The definition filter of `scope` (decision 6; ruling 5b): «alternate only» names the
/// target's own Device space, DeviceCMYK without `colors`.
fn filter(scope: &InksScope, colors: Option<&ColorTarget>) -> ifpdf_inks::Filter {
    let model = colors.map_or(Model::Cmyk, |target| target.model);
    ifpdf_inks::Filter::new(
        scope.separation,
        scope.device_n,
        scope
            .cmyk_alternate_only
            .then(|| ifpdf_model::Name::new(model.device())),
    )
}

/// Report of a `ifpdf-inks` plan.
fn report_of(plan: &ifpdf_inks::Plan) -> Inks {
    let mut report = Inks {
        warnings: plan
            .warnings
            .iter()
            .map(|w| Warning {
                code: w.code.to_string(),
                message: w.text.clone(),
                places: w.object.map(obj).into_iter().collect(),
            })
            .collect(),
        streams: plan.stream_edits().count(),
        ..Inks::default()
    };
    for replaced in plan.replaced() {
        match replaced.place {
            Place::Entry { .. } => report.definitions += 1,
            Place::Image(_) => report.images += 1,
            Place::Shading { .. } => report.shadings += 1,
        }
    }
    report
}

//
//
//
//
pub(crate) fn prepare(
    doc: &Document,
    convert: &ifpdf_inks::Convert,
    colors: Option<&ColorTarget>,
    scope: &InksScope,
    limits: Option<&ifpdf_inks::Limits>,
) -> Result<Prepared, Error> {
    let ticket = Ticket {
        convert: Some(convert.clone()),
    };
    let limits = limits.cloned().unwrap_or_default();
    let filter = filter(scope, colors);
    let plan = plan(doc, &ticket, &limits, colors, &filter, None)?;
    Ok(Prepared {
        report: report_of(&plan),
        plan,
        ticket,
        limits,
        filter,
    })
}

/// The `ifpdf-inks` plan with the caller's profile rule, filter and alternate map.
fn plan(
    doc: &Document,
    ticket: &Ticket,
    limits: &ifpdf_inks::Limits,
    colors: Option<&ColorTarget>,
    filter: &ifpdf_inks::Filter,
    alternates: Option<&ifpdf_inks::Alternates>,
) -> Result<ifpdf_inks::Plan, Error> {
    let same = |bytes: &[u8]| colors.is_some_and(|target| same_profile(bytes, &target.destination));
    let destination = match colors {
        None => Destination::Render,
        Some(target) if target.override_embedded => {
            Destination::Known(same_profile(&target.sources.cmyk, &target.destination))
        }
        Some(_) => Destination::Bytes(&same),
    };
    let compose = ifpdf_inks::Compose {
        alternates,
        scope: filter.clone(),
        whole_nchannel: colors.is_some_and(|target| target.model != Model::Cmyk),
    };
    Ok(ifpdf_inks::plan_composed(
        doc,
        ticket,
        limits,
        destination,
        compose,
    )?)
}

/// Decision 5: the alternate map from the colors pass's compositions (one written result
/// per definition, else `transform.context`), then the plan with it. A composition is
/// a function into the model's Device space: DeviceCMYK plates, at gray and RGB the target
/// group's values. Definitions the pass did not reach join the map by [`unreached`].
/// `bytes`: the new bytes counted against `Limits::memory` so far.
pub(crate) fn compose(
    doc: &Document,
    step: &mut Prepared,
    colors: &mut Colors<'_>,
    out: &mut Collected,
    limits: &crate::Limits,
    bytes: &mut usize,
) -> Result<(), Error> {
    let model = colors.target.model;
    let mut alternates = ifpdf_inks::Alternates {
        functions: Document::new(
            ifpdf_model::Version { major: 1, minor: 7 },
            &ifpdf_model::Limits::default(),
        )
        .map_err(map_error)?,
        map: BTreeMap::new(),
    };
    // The map is keyed by the definition (its alternate and its tint function record), and
    // the pass keeps one use per definition: two definitions with one tint function record
    // and different alternates get a composition each. Functions are added in the order
    // the pass met their definitions.
    let slots: BTreeMap<usize, &Arc<ifpdf_inks::DefinitionKey>> = out
        .inks_definitions
        .iter()
        .map(|(key, slot)| (*slot, key))
        .collect();
    for (slot, used) in out.inks_functions.iter().enumerate() {
        let results: BTreeSet<&Option<Sampled>> =
            used.painted.iter().chain(&used.unpainted).collect();
        if results.len() > 1 {
            return Err(
                Error::new(code::CONTEXT, "inks alternate in different contexts")
                    .with_places(used.places.iter().cloned()),
            );
        }
        if let (Some(Some(sampled)), Some(key)) = (results.into_iter().next(), slots.get(&slot)) {
            add(&mut alternates, (***key).clone(), sampled, model)?;
        }
    }
    for round in 0..2 {
        if round == 1 && !unreached(doc, step, colors, out, limits, bytes, &mut alternates)? {
            break;
        }
        if !alternates.map.is_empty() {
            step.plan = plan(
                doc,
                &step.ticket,
                &step.limits,
                Some(colors.target),
                &step.filter,
                Some(&alternates),
            )?;
            step.report = report_of(&step.plan);
        }
    }
    self::alternates(doc, step, colors, &alternates)?;
    out.work = out.work.saturating_add(colors.take_scanned());
    match out.work > limits.work {
        true => Err(crate::spaces::over("work")),
        false => Ok(()),
    }
}

/// Failure of the in-memory document of composed functions.
fn map_error(error: ifpdf_model::Error) -> Error {
    Error::new(code::NOT_READY, format!("inks alternate map: {error:?}"))
}

/// The composition `sampled` of the definition `key` into the map.
fn add(
    alternates: &mut ifpdf_inks::Alternates,
    key: ifpdf_inks::DefinitionKey,
    sampled: &Sampled,
    model: Model,
) -> Result<(), Error> {
    let id = alternates
        .functions
        .add(ifpdf_model::Put::Stream {
            dict: sampled.dict(),
            data: ifpdf_model::StreamData::Plain(ifpdf_model::Bytes::from(sampled.data.to_vec())),
        })
        .map_err(map_error)?;
    alternates
        .map
        .insert(key, (ifpdf_model::Name::new(model.device()), id));
    Ok(())
}

/// The alternate `object` of a definition as a colour space: a Device space, ICCBased with
/// N = 1, 3 or 4, CalGray, CalRGB, CalCMYK or Lab (the parameter dictionary as the second
/// item, the form the called path has). Another value is not composed by [`unreached`].
fn alternate_space(doc: &Document, object: &Object) -> Option<ColorSpace> {
    match object {
        Object::Name(name) => match name.as_bytes() {
            b"DeviceGray" => Some(ColorSpace::DeviceGray),
            b"DeviceRGB" => Some(ColorSpace::DeviceRGB),
            b"DeviceCMYK" => Some(ColorSpace::DeviceCMYK),
            _ => None,
        },
        Object::Array(items) => {
            let inline = || Src::Inline(items.get(1).cloned().unwrap_or(Object::Null));
            match items.first().and_then(Object::as_name)? {
                b"ICCBased" => {
                    let value = doc.value(items.get(1)?.as_ref_id()?).ok()??;
                    let n = match value.dict()?.get(b"N")? {
                        Object::Ref(id) => doc.value(*id).ok()??.object()?.as_int()?,
                        direct => direct.as_int()?,
                    };
                    let n = u8::try_from(n).ok().filter(|n| matches!(n, 1 | 3 | 4))?;
                    Some(ColorSpace::IccBased {
                        n,
                        p: None,
                        alternate: None,
                        alternate_dropped: false,
                        profile: Src::Value(value),
                    })
                }
                b"CalGray" => Some(ColorSpace::CalGray(inline())),
                b"CalRGB" => Some(ColorSpace::CalRGB(inline())),
                b"CalCMYK" => Some(ColorSpace::CalCMYK(inline())),
                b"Lab" => Some(ColorSpace::Lab(inline())),
                _ => None,
            }
        }
        _ => None,
    }
}

/// A replaced definition the pass did not reach (an unused resource entry, a stream nobody
/// calls) whose output is off the target is composed in the context of uncalled streams:
/// the default intent (§8.4.1, RelativeColorimetric), Device alternates by the target's
/// sources, no `/Default*` (an uncalled stream that selects a replaced entry under
/// `/Default*` is refused by `crate::lexical`). A converted document then holds no such
/// definition off the target, and content nobody paints refuses nothing. A definition the
/// pass met keeps the pass's result. An alternate the conversion leaves as it is, an
/// alternate [`alternate_space`] does not read and a composition that fails stay out of
/// the map: the check of [`alternates`] judges them. Sampling is charged to `out.work`,
/// the samples to `bytes`; past the limits: `pdf.limit`. Returns whether the map grew.
///
fn unreached(
    doc: &Document,
    step: &Prepared,
    colors: &mut Colors<'_>,
    out: &mut Collected,
    limits: &crate::Limits,
    bytes: &mut usize,
    alternates: &mut ifpdf_inks::Alternates,
) -> Result<bool, Error> {
    let model = colors.target.model;
    // Definitions the pass met, with a composition or «as it is».
    let reached: BTreeSet<_> = out.inks_definitions.keys().cloned().collect();
    let mut grew = false;
    for replaced in step.plan.replaced() {
        if !off(doc, colors, alternates, &replaced) {
            continue;
        }
        let Some(definition) = definition_at(doc, &replaced.place) else {
            continue;
        };
        let Some(key) = colors.keys.of(doc, &definition) else {
            continue;
        };
        *bytes = bytes.saturating_add(std::mem::take(&mut colors.keys.stored));
        out.work = out.work.saturating_add(colors.take_scanned());
        if out.work > limits.work {
            return Err(crate::spaces::over("work"));
        }
        if *bytes > limits.memory {
            return Err(crate::spaces::over("memory"));
        }
        if alternates.map.contains_key(&*key) || reached.contains(&key) {
            continue;
        }
        let Definition {
            alternate,
            tint,
            inputs,
        } = definition;
        let (Some(alternate), Some(tint)) = (alternate.object(), tint.object()) else {
            continue;
        };
        let Some(space) = alternate_space(doc, alternate) else {
            continue;
        };
        let composed = colors.kind(&space).inks_composed(model);
        let src = match tint {
            Object::Ref(id) => doc.value(*id).ok().flatten().map(Src::Value),
            direct => Some(Src::Inline(direct.clone())),
        };
        let (true, Some(src)) = (composed, src) else {
            continue;
        };
        let left = limits.work.saturating_sub(out.work);
        let way = colors.way(&Name::new(&b"RelativeColorimetric"[..]), None);
        let mut work = crate::spaces::Meter::new(left);
        let sampled = crate::spaces::sampled_parts(colors, &space, &src, inputs, way, &mut work);
        out.work = out.work.saturating_add(work.spent);
        match sampled {
            Ok(sampled) => {
                *bytes = bytes.saturating_add(sampled.data.len());
                if *bytes > limits.memory {
                    return Err(Error::new(code::LIMIT, "memory limit exceeded"));
                }
                if sampled.ceiling {
                    out.coarse.insert(place_text(&replaced.place));
                }
                add(alternates, (*key).clone(), &sampled, model)?;
                grew = true;
            }
            Err(crate::spaces::Refused::Limit) => {
                return Err(Error::new(code::LIMIT, "work limit exceeded"));
            }
            Err(crate::spaces::Refused::NotReady(_)) => {}
        }
    }
    Ok(grew)
}

/// A Separation or DeviceN of the file, as it is written there.
pub(crate) struct Definition {
    /// Its alternate, at the end of one reference.
    pub alternate: Value,
    /// The record of its tint function: a reference stays one.
    pub tint: Value,
    /// The number of its names.
    inputs: usize,
}

/// `value`, or what it refers to.
fn followed(doc: &Document, value: Value) -> Option<Value> {
    match value.object() {
        Some(Object::Ref(id)) => doc.value(*id).ok()?,
        _ => Some(value),
    }
}

/// The definition written at `place`, read from the source document: a Separation or DeviceN space,
/// also as the base of Indexed or a pattern space.
fn definition_at(doc: &Document, place: &Place) -> Option<Definition> {
    let (holder, path, keyed): (ObjId, &[Step], bool) = match place {
        Place::Entry { holder, path } => (*holder, path, false),
        Place::Shading { holder, path } => (*holder, path, true),
        Place::Image(id) => (*id, &[], true),
    };
    let mut value = doc.value(holder).ok()??;
    for step in path {
        let next = match step {
            Step::Key(name) => value.key(name.as_bytes()),
            Step::Index(index) => value.item(*index),
        };
        value = followed(doc, next?)?;
    }
    if keyed {
        value = space_of(&value)?;
    }
    definition_in(doc, value)
}

/// The colour space record of an image or shading dictionary: `/ColorSpace`, or `/CS`, by which
/// `ifpdf-inks` converts an image without it.
fn space_of(holder: &Value) -> Option<Value> {
    holder.key(b"ColorSpace").or_else(|| holder.key(b"CS"))
}

/// The definition in the colour space record `space` (a reference or the direct value).
pub(crate) fn definition_in(doc: &Document, space: Value) -> Option<Definition> {
    let mut space = followed(doc, space)?;
    for _ in 0..4 {
        let family = space.item(0)?;
        match family.object()?.as_name()? {
            family @ (b"Separation" | b"DeviceN") => {
                let inputs = match family {
                    b"Separation" => 1,
                    _ => match followed(doc, space.item(1)?)?.object()? {
                        Object::Array(names) => names.len(),
                        _ => return None,
                    },
                };
                let alternate = followed(doc, space.item(2)?)?;
                alternate.object()?;
                return Some(Definition {
                    alternate,
                    tint: space.item(3)?,
                    inputs,
                });
            }
            b"Indexed" | b"Pattern" => space = followed(doc, space.item(1)?)?,
            _ => return None,
        }
    }
    None
}

/// The definition in the colour space ([`space_of`]) of `holder`: an image or shading dictionary or
/// stream, or a reference to one.
pub(crate) fn definition_of(doc: &Document, holder: &Value) -> Option<Definition> {
    let holder = followed(doc, holder.clone())?;
    definition_in(doc, space_of(&holder)?)
}

/// The map keys of definitions ([`ifpdf_inks::definition_key`]), each written once for the alternate
/// and the tint function: many definitions can share a long one.
#[derive(Default)]
pub(crate) struct Keys {
    known: BTreeMap<[ValueAt; 2], Option<Arc<ifpdf_inks::DefinitionKey>>>,
    /// The bytes written and looked up by, in units of 64, and those kept: not yet in a count.
    pub work: u64,
    pub stored: usize,
}

impl Keys {
    /// The key of `definition`, for one look-up by it.
    pub(crate) fn of(
        &mut self,
        doc: &Document,
        definition: &Definition,
    ) -> Option<Arc<ifpdf_inks::DefinitionKey>> {
        let place = |value: &Value| (value.holder(), value.path().to_vec());
        // The key writes the number of this reference, not of the object where its chain ends.
        let tint = match definition.tint.object()? {
            Object::Ref(id) => (*id, Vec::new()),
            _ => place(&definition.tint),
        };
        let at = [place(&definition.alternate), tint];
        let (mut work, mut stored) = (0, 0);
        let key = self.known.entry(at).or_insert_with_key(|at| {
            let (alternate, tint) = (definition.alternate.object()?, definition.tint.object()?);
            let key = ifpdf_inks::definition_key(doc, alternate, tint)?;
            let steps = at.iter().map(|(_, path)| size_of_val(&**path));
            stored = ENTRY + steps.sum::<usize>() + key.0.len() + key.1.len();
            work = units(&key);
            Some(Arc::new(key))
        });
        work += key.as_ref().map_or(1, |key| units(key));
        let key = key.clone();
        self.work = self.work.saturating_add(work);
        self.stored = self.stored.saturating_add(stored);
        key
    }
}

/// What writing `key` or a look-up by it counts.
pub(crate) fn units(key: &ifpdf_inks::DefinitionKey) -> u64 {
    1 + (key.0.len() + key.1.len()) as u64 / 64
}

/// Output off the target after the alternate map (decision 5): a definition the map did not
/// reach (no painting in a converted context) keeps its alternate, `transform.not_ready`
/// with places. At CMYK the output must be DeviceCMYK (or its DeviceN); at gray also
/// DeviceGray; at RGB DeviceGray and the file's alternates are left to the reader as the
/// colors step leaves them ('as is'). NChannel with its process space off P — too; its
/// holders that did not get into the writes are places as whole objects.
///
fn alternates(
    doc: &Document,
    prepared: &Prepared,
    colors: &mut Colors<'_>,
    map: &ifpdf_inks::Alternates,
) -> Result<(), Error> {
    let mut places: Vec<String> = prepared
        .plan
        .replaced()
        .iter()
        .filter(|r| off(doc, colors, map, r))
        .map(|r| place_text(&r.place))
        .collect();
    if places.is_empty() {
        places.extend(
            prepared
                .plan
                .process_off()
                .into_iter()
                .map(|holder| match holder {
                    Some(id) => obj(id),
                    None => "NChannel process space".to_string(),
                }),
        );
    }
    match places.is_empty() {
        true => Ok(()),
        false => Err(
            Error::new(code::NOT_READY, "inks alternate not on destination").with_places(places),
        ),
    }
}

/// The output of `replaced` is off the target (see [`alternates`]).
fn off(
    doc: &Document,
    colors: &mut Colors<'_>,
    map: &ifpdf_inks::Alternates,
    replaced: &ifpdf_inks::Replaced,
) -> bool {
    match (colors.target.model, replaced.output) {
        (_, None) => false,
        (Model::Cmyk, Some(output)) => output == Output::Alternate,
        (Model::Gray, Some(output)) => output != Output::DeviceGray,
        (Model::Rgb, Some(Output::DeviceGray)) => false,
        // `ifpdf-inks` reports DeviceRGB as «alternate as in the file»: the place is on the
        // target if its definition is in the map or has DeviceRGB itself.
        (Model::Rgb, Some(Output::Alternate)) => {
            definition_at(doc, &replaced.place).is_none_or(|definition| {
                let name = definition.alternate.object().and_then(Object::as_name);
                name != Some(&b"DeviceRGB"[..])
                    && (colors.keys.of(doc, &definition))
                        .is_none_or(|key| !map.map.contains_key(&*key))
            })
        }
        (Model::Rgb, Some(_)) => true,
    }
}

/// A write of one step for the conflict cross-check (item 4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Write {
    /// A stream edit: a segment (an insertion is an empty segment).
    Stream(Span),
    /// An object write: the holder and the path (an empty one — the whole object).
    Path(ObjId, Vec<Step>),
}

/// The `ifpdf-inks` writes: stream edits and the places of [`ifpdf_inks::Plan::replaced`].
pub(crate) fn writes(plan: &ifpdf_inks::Plan) -> Vec<Write> {
    let streams = plan.stream_edits().map(|(_, span, _)| Write::Stream(span));
    let objects = plan.replaced().into_iter().map(|r| match r.place {
        Place::Entry { holder, path } | Place::Shading { holder, path } => {
            Write::Path(holder, path)
        }
        Place::Image(id) => Write::Path(id, Vec::new()),
    });
    streams.chain(objects).collect()
}

/// The stream (an object number) and the segment offsets, if both ends are in one stream.
fn bounds(span: &Span) -> Option<(ObjId, u64, u64)> {
    let (a, b) = (span.from.stream.id(), span.to.stream.id());
    (a == b).then_some((a, span.from.offset, span.to.offset))
}

/// Two stream edits conflict: the segments intersect or an insertion lies strictly inside
/// another's; an insertion on a boundary does not. A segment across the boundary of `/Contents`
/// parts conflicts with any edit of the same streams (to be safe).
#[cfg(test)]
fn streams_conflict(a: &Span, b: &Span) -> bool {
    match (bounds(a), bounds(b)) {
        (Some((sa, fa, ta)), Some((sb, fb, tb))) => {
            if sa != sb {
                return false;
            }
            match (fa == ta, fb == tb) {
                (true, true) => false,
                (true, false) => fb < fa && fa < tb,
                (false, true) => fa < fb && fb < ta,
                (false, false) => fa < tb && fb < ta,
            }
        }
        _ => {
            let ids = |s: &Span| [s.from.stream.id(), s.to.stream.id()];
            ids(a).iter().any(|id| ids(b).contains(id))
        }
    }
}

/// One list of writes indexed for the check: a query costs a search, not a scan of the
/// list (a file with many colour edits and many inks edits would otherwise cost their
/// product; engine principle 7).
struct Index<'a> {
    /// Stream → spans inside it sorted by start, each with the largest end up to it.
    spans: BTreeMap<ObjId, Vec<(u64, u64)>>,
    /// Streams of the spans inside one stream.
    touched: BTreeSet<ObjId>,
    /// Streams of the spans across parts of `/Contents`.
    crossing: BTreeSet<ObjId>,
    /// Holder → paths written in it.
    paths: BTreeMap<ObjId, BTreeSet<&'a [Step]>>,
}

impl<'a> Index<'a> {
    fn new(writes: &'a [Write]) -> Index<'a> {
        let mut index = Index {
            spans: BTreeMap::new(),
            touched: BTreeSet::new(),
            crossing: BTreeSet::new(),
            paths: BTreeMap::new(),
        };
        for write in writes {
            match write {
                Write::Stream(span) => match bounds(span) {
                    Some((stream, from, to)) => {
                        index.spans.entry(stream).or_default().push((from, to));
                        index.touched.insert(stream);
                    }
                    None => {
                        index
                            .crossing
                            .extend([span.from.stream.id(), span.to.stream.id()]);
                    }
                },
                Write::Path(holder, path) => {
                    index.paths.entry(*holder).or_default().insert(path);
                }
            }
        }
        for spans in index.spans.values_mut() {
            spans.sort_unstable();
            let mut end = 0;
            for span in spans.iter_mut() {
                end = end.max(span.1);
                span.1 = end;
            }
        }
        index
    }

    /// A span of the list conflicts with `span` ([`streams_conflict`]): inside one stream
    /// every case of that rule is «starts before the other ends, ends after the other
    /// starts» with an insertion as an empty span.
    fn stream(&self, span: &Span) -> bool {
        match bounds(span) {
            Some((stream, from, to)) => {
                self.crossing.contains(&stream)
                    || self.spans.get(&stream).is_some_and(|spans| {
                        let before = spans.partition_point(|(start, _)| *start < to);
                        before
                            .checked_sub(1)
                            .and_then(|last| spans.get(last))
                            .is_some_and(|(_, end)| from < *end)
                    })
            }
            None => [span.from.stream.id(), span.to.stream.id()]
                .iter()
                .any(|id| self.crossing.contains(id) || self.touched.contains(id)),
        }
    }

    /// The longer path of a conflict with `path` in `holder`: `path` itself if a written
    /// path is its prefix (or equal), else the first written path it is a prefix of.
    fn path(&self, holder: ObjId, path: &'a [Step]) -> Option<&'a [Step]> {
        let written = self.paths.get(&holder)?;
        if (0..=path.len()).any(|n| path.get(..n).is_some_and(|head| written.contains(head))) {
            return Some(path);
        }
        written
            .range::<[Step], _>((std::ops::Bound::Included(path), std::ops::Bound::Unbounded))
            .next()
            .copied()
            .filter(|longer| longer.starts_with(path))
    }
}

/// The cross-check of two lists before the transaction (item 4): the first `colors` write in
/// conflict — a place; one holder and the path of one is a prefix of the other's (an empty path —
/// the whole object); different keys of one dictionary — no conflict. The check is charged to
/// `work` (one unit per write of either list); past `limit`: `pdf.limit`.
pub(crate) fn conflict(
    colors: &[Write],
    inks: &[Write],
    work: &mut u64,
    limit: u64,
) -> Result<Option<String>, Error> {
    *work = work
        .saturating_add(colors.len() as u64)
        .saturating_add(inks.len() as u64);
    if *work > limit {
        return Err(Error::new(code::LIMIT, "work limit exceeded"));
    }
    let index = Index::new(inks);
    for write in colors {
        match write {
            Write::Stream(span) if index.stream(span) => {
                return Ok(Some(crate::pass::place_of(span)));
            }
            Write::Path(holder, path) => {
                if let Some(longer) = index.path(*holder, path) {
                    return Ok(Some(format!("{} {}", obj(*holder), path_text(longer))));
                }
            }
            Write::Stream(_) => {}
        }
    }
    Ok(None)
}

/// The three-list check (decision 5; T1): black paint against inks, then colors against
/// inks; the first shared place is refused. Charged to `work` as [`conflict`].
pub(crate) fn check_three(
    colors: &[Write],
    black: &[Write],
    inks: &[Write],
    work: &mut u64,
    limit: u64,
) -> Result<(), Error> {
    if let Some(place) = conflict(black, inks, work, limit)? {
        return Err(
            Error::new(code::NOT_READY, "inks and black paint edit one place").with_places([place]),
        );
    }
    match conflict(colors, inks, work, limit)? {
        Some(place) => {
            Err(Error::new(code::NOT_READY, "inks and colors edit one place").with_places([place]))
        }
        None => Ok(()),
    }
}

/// A colour `/ColorSpace` write → the holder and the path to the key, as in `ifpdf-inks`: an
/// indirect `/ColorSpace` dictionary is itself plus `[name]`; a direct one — the holder of the
/// resource dictionary and the path through `/Resources` (if the resource dictionary is direct) and
/// `/ColorSpace`.
pub(crate) fn entry_path(
    doc: &Document,
    places: &Places,
    entry: &ResEntry,
) -> Option<(ObjId, Vec<Step>)> {
    let (dict, name) = entry;
    places.read(doc, *dict, |resources| {
        let (holder, mut path) = match resources.get(b"ColorSpace")? {
            Object::Ref(id) => (*id, Vec::new()),
            Object::Dict(_) => {
                let mut path = steps(&places.path(*dict));
                path.push(Step::Key(ifpdf_model::Name::new(&b"ColorSpace"[..])));
                (dict.holder, path)
            }
            _ => return None,
        };
        path.push(Step::Key(name.clone()));
        Some((holder, path))
    })
}

/// The path of a value in the words of `ifpdf-inks`.
pub(crate) fn steps(path: &[ifpdf_model::Step]) -> Vec<Step> {
    let step = |step: &ifpdf_model::Step| match step {
        ifpdf_model::Step::Key(key) => Step::Key(key.name().clone()),
        ifpdf_model::Step::Index(index) => Step::Index(*index),
    };
    path.iter().map(step).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ifpdf_content::{Pos, StreamRef};
    use ifpdf_model::Name;

    /// The key writes the number of the reference to the tint function, so two that lead to one
    /// function give two keys, and two definitions with one reference share theirs.
    #[test]
    fn a_key_is_that_of_the_reference() {
        let objects = [
            "<</Type/Catalog/Pages 2 0 R>>",
            "<</Type/Pages/Kids[]/Count 0>>",
            "[[/Separation/A 4 0 R 5 0 R][/Separation/B 4 0 R 6 0 R][/Separation/C 4 0 R 5 0 R]]",
            "[/Lab<</WhitePoint[0.95 1 1.09]>>]",
            "<</FunctionType 2/Domain[0 1]/C0[0 0 0]/C1[1 0 0]/N 1>>",
            "5 0 R",
        ];
        let objects = objects.map(|object| object.as_bytes().to_vec());
        let bytes = ifpdf_model::Bytes::from(ifpdf_cos::testing::document(&objects));
        let doc = Document::open(bytes, &ifpdf_model::Limits::default()).expect("open");
        let all = doc.value(ObjId { num: 3, r#gen: 0 }).expect("read");
        let mut keys = Keys::default();
        let found = [0, 1, 2].map(|index| {
            let space = all.as_ref().and_then(|all| all.item(index)).expect("space");
            let definition = definition_in(&doc, space.clone()).expect("definition");
            let Some(Object::Array(items)) = space.object() else {
                panic!("array");
            };
            let key = keys.of(&doc, &definition).expect("key");
            let own = ifpdf_inks::definition_key(&doc, &items[2], &items[3]);
            assert_eq!(Some(&*key), own.as_ref(), "{index}");
            key
        });
        assert_ne!(found[0], found[1]);
        assert!(Arc::ptr_eq(&found[0], &found[2]));
    }

    fn span(id: u32, from: u64, to: u64) -> Span {
        let at = |offset| Pos {
            stream: StreamRef::Object(ObjId { num: id, r#gen: 0 }),
            offset,
        };
        Span {
            from: at(from),
            to: at(to),
        }
    }

    fn path(id: u32, keys: &[&[u8]]) -> Write {
        Write::Path(
            ObjId { num: id, r#gen: 0 },
            keys.iter().map(|k| Step::Key(Name::new(*k))).collect(),
        )
    }

    #[test]
    fn conflicts_of_two_lists() {
        let conflict = |a: &[Write], b: &[Write]| {
            super::conflict(a, b, &mut 0, u64::MAX).expect("within the limit")
        };
        let s = |id, a, b| Write::Stream(span(id, a, b));
        // Intersecting segments and an insertion strictly inside — a conflict.
        assert!(conflict(&[s(5, 10, 20)], &[s(5, 15, 25)]).is_some());
        assert!(conflict(&[s(5, 10, 20)], &[s(5, 12, 12)]).is_some());
        assert!(conflict(&[s(5, 12, 12)], &[s(5, 10, 20)]).is_some());
        // An insertion on a boundary, adjacent segments, another stream — none.
        assert_eq!(conflict(&[s(5, 10, 20)], &[s(5, 20, 20)]), None);
        assert_eq!(conflict(&[s(5, 10, 20)], &[s(5, 10, 10)]), None);
        assert_eq!(conflict(&[s(5, 10, 20)], &[s(5, 20, 30)]), None);
        assert_eq!(conflict(&[s(5, 10, 20)], &[s(6, 10, 20)]), None);
        // A path is a prefix of another, and an empty one (the whole object) — a conflict.
        let cs = |k: &[u8]| path(7, &[b"Resources", b"ColorSpace", k]);
        assert!(conflict(&[cs(b"CS1")], &[cs(b"CS1")]).is_some());
        assert!(conflict(&[path(7, &[b"Resources"])], &[cs(b"CS1")]).is_some());
        assert!(conflict(&[cs(b"CS1")], &[path(7, &[])]).is_some());
        // Different keys of one `/ColorSpace` dictionary, another holder — none.
        assert_eq!(conflict(&[cs(b"CS0")], &[cs(b"CS1")]), None);
        assert_eq!(conflict(&[path(8, &[])], &[cs(b"CS1")]), None);
        assert_eq!(
            conflict(&[cs(b"CS1")], &[cs(b"CS1")]).as_deref(),
            Some("obj 7 0 /Resources/ColorSpace/CS1")
        );
    }

    #[test]
    fn black_paint_is_the_third_list() {
        let s = |id, a, b| Write::Stream(span(id, a, b));
        // A black paint insertion strictly inside an inks edit: refused with its own text,
        // though colors do not touch the place.
        let check_three =
            |a: &[Write], b: &[Write], c: &[Write]| super::check_three(a, b, c, &mut 0, u64::MAX);
        let error = check_three(&[s(6, 0, 4)], &[s(5, 12, 12)], &[s(5, 10, 20)])
            .expect_err("black and inks share a place");
        assert_eq!(error.message, "inks and black paint edit one place");
        assert_eq!(error.places, ["obj 5 0 offset 12"]);
        // At the boundary: no conflict; colors against inks keep their text.
        assert!(check_three(&[], &[s(5, 20, 20)], &[s(5, 10, 20)]).is_ok());
        let error = check_three(&[s(5, 15, 25)], &[], &[s(5, 10, 20)]).expect_err("colors");
        assert_eq!(error.message, "inks and colors edit one place");
    }

    /// The pair rule the index must answer as: the first write of `a` in conflict with any
    /// write of `b` (the scan the index replaced).
    fn scan(a: &[Write], b: &[Write]) -> Option<usize> {
        a.iter().position(|x| {
            b.iter().any(|y| match (x, y) {
                (Write::Stream(x), Write::Stream(y)) => streams_conflict(x, y),
                (Write::Path(h1, p1), Write::Path(h2, p2)) => {
                    h1 == h2 && (p1.starts_with(p2) || p2.starts_with(p1))
                }
                _ => false,
            })
        })
    }

    /// The check answers as the pair scan on every pair of small lists (spans, insertions,
    /// spans across `/Contents` parts, nested paths), is charged to the work limit, and
    /// does not cost the product of the list lengths.
    ///
    #[test]
    fn conflict_index_equals_the_pair_scan_and_is_charged() {
        let cross = |a: u32, b: u32| {
            let mut s = span(a, 3, 0);
            s.to = span(b, 0, 2).to;
            Write::Stream(s)
        };
        let mut pool = vec![cross(5, 6), cross(6, 7)];
        for id in [5, 6] {
            for from in 0..5u64 {
                for to in from..5 {
                    pool.push(Write::Stream(span(id, from, to)));
                }
            }
        }
        let nested: [&[&[u8]]; 5] = [&[], &[b"A"], &[b"A", b"B"], &[b"A", b"C"], &[b"D"]];
        for keys in nested {
            pool.push(path(7, keys));
            pool.push(path(8, keys));
        }
        for x in &pool {
            for y in &pool {
                for z in &pool {
                    let (a, b) = ([x.clone()], [y.clone(), z.clone()]);
                    let got = super::conflict(&a, &b, &mut 0, u64::MAX).expect("limit");
                    assert_eq!(got.is_some(), scan(&a, &b).is_some(), "{a:?} {b:?}");
                }
            }
        }
        // The first write of the first list in conflict gives the place.
        let a = [Write::Stream(span(5, 0, 1)), Write::Stream(span(5, 30, 40))];
        let b = [Write::Stream(span(5, 35, 36)), Write::Stream(span(5, 2, 9))];
        assert_eq!(scan(&a, &b), Some(1));
        let place = super::conflict(&a, &b, &mut 0, u64::MAX).expect("limit");
        assert_eq!(place, Some(crate::pass::place_of(&span(5, 30, 40))));
        // The charge: one unit per write; past the limit `pdf.limit`.
        let mut work = 0;
        super::conflict(&a, &b, &mut work, 4).expect("at the limit");
        assert_eq!(work, 4);
        // The second check of the three lists passes the limit before its conflict is
        // looked for.
        let apart = [Write::Stream(span(9, 0, 1)), Write::Stream(span(9, 2, 3))];
        let error = super::check_three(&a, &apart, &b, &mut 0, 7).expect_err("past the limit");
        assert_eq!(error.code, code::LIMIT);
        let error = super::check_three(&a, &apart, &b, &mut 0, 8).expect_err("the conflict");
        assert_eq!(error.code, code::NOT_READY);
        // 300 000 spans against 300 000 insertions with no conflict: 9·10¹⁰ pairs for a
        // pair scan, a second for the index.
        let many = |shift: u64| -> Vec<Write> {
            (0..300_000u64)
                .map(|i| Write::Stream(span(5, 10 * i + shift, 10 * i + shift)))
                .collect()
        };
        let spans: Vec<Write> = (0..300_000u64)
            .map(|i| Write::Stream(span(5, 10 * i + 1, 10 * i + 5)))
            .collect();
        let started = std::time::Instant::now();
        assert_eq!(
            super::conflict(&many(7), &spans, &mut 0, u64::MAX).expect("limit"),
            None
        );
        assert!(
            super::conflict(&many(3), &spans, &mut 0, u64::MAX)
                .expect("limit")
                .is_some()
        );
        assert!(started.elapsed() < std::time::Duration::from_secs(60));
    }
}
