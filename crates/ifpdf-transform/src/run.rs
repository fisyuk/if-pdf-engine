//! `run` (T14): preparation of all steps on `&Document` — the context pass, checks and
//! refusals, new bytes; then the write by one `commit` with no refusals except memory. Annotations
//! that a later step must see are written before that preparation.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_color::{Converter, Profiles};
use ifpdf_conform::Part;
use ifpdf_content::edit::{self, Rewrite, resolve, resolve_dict};
use ifpdf_content::{Interpreter, Options};
use ifpdf_flatten::Target;
use ifpdf_model::{
    AnnotationChoice, Body, Bytes, Category, Dict, Document, Name, ObjId, Object, Page, PageEdit,
    Put, StreamData,
};

use crate::annots::Stage;
use crate::black::{Black, Both};
use crate::error::{Error, code};
use crate::lexical::{self, DEVICEN};
use crate::pass::{
    Collected, Colors, DnPath, DnUse, Edit, EntryDict, GroupAt, Pass, Place, PosKey, ResDict,
    ResEntry, SetKey, Unconverted, Unit, Whole, Wholes, Written, contains_ref, place_of,
};
use crate::plan::{ColorTarget, Model, OutputIntentRule, Plan};
use crate::report::{Report, Warning};
use ifpdf_content::Span;

/// Whether the render composes the page: only then it builds group spaces, the page group included,
/// so only then a group kept by `Blend::Keep` takes the keep-black correction away
/// (`Pass::kept_non_cmyk`). The walk does not find every blend mode: `/BM` as an array is no sign
/// to it (ISO 32000-1 §11.3.5), and it does not enter an appearance given as a dictionary of
/// states, which the content run does draw. So the census is not guessed from the resources:
/// whenever the walk finds no sign the content is run once more, within the interpreter limits.
/// Asked only where the answer is used: a keep-black mode, a CMYK target, `Blend::Keep`; elsewhere
/// `true`.
///
///
///
///
///
///
///
///
///
fn composed<'d>(
    doc: &'d Document,
    page: &Page<'d>,
    interpreter: &Interpreter<'d>,
    target: &ColorTarget,
    color: &ifpdf_color::Options,
) -> Result<bool, Error> {
    if target.keep_black == ifpdf_color::KeepBlack::OFF
        || target.blend != Some(crate::Blend::Keep)
        || target.model != Model::Cmyk
    {
        return Ok(true);
    }
    let limits = &interpreter.options().limits;
    let walked =
        ifpdf_content::compositor::signs(doc, page, AnnotationChoice::Print, false, limits)
            .map_err(|_| Error::new(code::LIMIT, "work limit exceeded"))?;
    if walked.found {
        return Ok(true);
    }
    let census = interpreter.inks(page)?;
    if ifpdf_content::compositor::content_composes(&census.features) {
        return Ok(true);
    }
    ifpdf_color::page_group_composes(doc, page, census.page_cs.as_deref(), color)
        .map_err(color_error)
}

/// Limits of `run`; exceeding one gives `pdf.limit`.
#[non_exhaustive]
#[derive(Clone, Debug)]
pub struct Limits {
    /// Work: operators and events of the walk over all streams; a stream read outside the run of
    /// the pages also counts one for each 64 encoded and one for each 64 decoded bytes.
    /// Telling apart the results of tint functions that several rendering intents need counts one
    /// for each byte of their samples; comparing the samples of converted tint functions to find equal
    /// ones counts one for each 64 bytes. Each result of a tint function and each use of a shading that
    /// a stream is compared with counts one. What no page shows is converted within half of the work
    /// that is left when it begins; a pass that such an object ends in a refusal is made again without
    /// it and does not count. Where a pass names them all, that half holds for the passes together.
    ///
    pub work: u64,
    /// New bytes (streams and objects) that `commit` writes. The streams edited in place do not count against it.
    /// Before that the walk counts against it what it keeps for them: the converted tables and
    /// functions, each `cs`/`CS` through a resource name with its values and paintings, and the colour
    /// profiles of JPX images without `/ColorSpace`, each once. What it keeps for the streams and
    /// images that nothing calls counts together, apart from the pages.
    pub memory: usize,
    /// Nesting depth of forms (forms in forms): for the lexical walk and for the called forms
    /// of the walk (`pdf.limit` 'form nesting'). `ifpdf-content` itself allows deeper: this limit
    /// is stricter for the called forms.
    pub depth: usize,
    /// The colour conversion limits.
    pub color: ifpdf_color::Limits,
    /// Flattening limits; `None` is `ifpdf_flatten::Limits::for_ppi(ppi)`. Flattening does not
    /// count against `work` and `memory`: it has its own `bytes` and `pixels`.
    pub flatten: Option<ifpdf_flatten::Limits>,
    /// Limits of spot colourants to process; `None` is `ifpdf_inks::Limits::default()`.
    pub inks: Option<ifpdf_inks::Limits>,
    /// Split rounds of a mesh without `/Function` (types 4–7): each round splits every
    /// cell of the mesh into four; more needed: `transform.not_ready` 'mesh subdivision
    /// limit'.
    pub mesh_rounds: u32,
    /// Threads of the conversion of tint functions and images. The output does not depend on
    /// the number.
    pub threads: usize,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            work: 1 << 32,
            memory: 1 << 30,
            depth: 64,
            color: ifpdf_color::Limits::default(),
            flatten: None,
            inks: None,
            mesh_rounds: 6,
            threads: 1,
        }
    }
}

/// The prepared write: stream edits, resource entries, output intent and the result.
#[derive(Default)]
struct Prepared {
    streams: edit::Prepared,
    /// Entries of `/XObject` dictionaries whose object nothing paints: removed.
    left: crate::calls::Left,
    /// `/ColorSpace` entries: `Some` — the new value, `None` — remove.
    resources: BTreeMap<ResEntry, Option<Object>>,
    /// Direct `/Pattern` and `/Shading` entries of converted shadings (step 2.1): new
    /// value.
    patterns: BTreeMap<ResEntry, Option<Object>>,
    shading_entries: BTreeMap<ResEntry, Option<Object>>,
    /// Direct entries of indirect `/Pattern` and `/Shading` subdictionaries: the
    /// subdictionary object, the name and the new value.
    sub_entries: BTreeMap<(ObjId, Name), Option<Object>>,
    /// New bytes counted against `Limits::memory` so far (`decide`, the output intent
    /// `Replace`); the copies of streams take what is left.
    bytes: usize,
    /// Indirect objects of composite spaces — a new value in place under the same number.
    objects: BTreeMap<ObjId, Object>,
    /// New alternate functions: the number (predicted by `next_id`), the dictionary and the
    /// compressed samples.
    functions: Vec<(ObjId, Dict, Bytes)>,
    /// Image streams: new dictionary, new data.
    images: Vec<crate::images::ImageEdit>,
    /// Remove `/OutputIntents` of the catalog and pages (numbers from 1).
    drop_intents: Option<Vec<usize>>,
    /// Prepared flatten, when no colours, black paint or inks go before it.
    flatten: Option<ifpdf_flatten::Prepared>,
    /// The refusal of `/NeedAppearances` that waits for the flattening.
    held: Option<Error>,
    /// Groups for which `Replace` writes `/CS` with the Device name of the model.
    ///
    groups: BTreeSet<GroupAt>,
    group_cs: Option<Name>,
    /// `gray: KOnly`: kept groups whose `/CS` is written `/DeviceGray`.
    ///
    gray_groups: BTreeSet<GroupAt>,
    /// Versions of colour spaces: arrays numbered after the new functions and before
    /// DeviceN; their entries are in `resources`.
    versions: crate::spaces::Versions,
    /// DeviceN under `OPM 1`.
    devicen: Option<DeviceN>,
    /// Spot colourants to process: objects and entries — after the colour entries.
    inks: Option<ifpdf_inks::Plan>,
    /// Copies on write: numbered after DeviceN, written before the rest.
    copies: crate::copies::Copies,
    report: Report,
}

/// The DeviceN space of the process colourants: a type 4 function `{}` and the array with new
/// numbers (after the new alternate functions), the name in the dictionaries, setting edits and
/// insertions.
struct DeviceN {
    function: ObjId,
    array: ObjId,
    name: Name,
    dicts: BTreeSet<ResDict>,
    /// The settings written whole: in place, and `k` after one of those.
    settings: Wholes,
    /// Insertions in place: returns, then settings.
    inserts: BTreeMap<PosKey, (Vec<u8>, Vec<u8>)>,
}

impl DeviceN {
    /// The function stream dictionary: `/Domain`, `/Range` — `[0 1]` × 4 (§7.10.5).
    fn function_dict() -> Dict {
        let unit = Object::Array(
            (0..4)
                .flat_map(|_| [Object::Int(0), Object::Int(1)])
                .collect(),
        );
        let mut dict = Dict::default();
        dict.insert(Name::new(&b"FunctionType"[..]), Object::Int(4));
        dict.insert(Name::new(&b"Domain"[..]), unit.clone());
        dict.insert(Name::new(&b"Range"[..]), unit);
        dict
    }

    /// `[/DeviceN [/Cyan /Magenta /Yellow /Black] /DeviceCMYK F]` (§8.6.6.5).
    fn array(&self) -> Object {
        let name = |n: &[u8]| Object::Name(Name::new(n));
        Object::Array(vec![
            name(b"DeviceN"),
            Object::Array(vec![
                name(b"Cyan"),
                name(b"Magenta"),
                name(b"Yellow"),
                name(b"Black"),
            ]),
            name(b"DeviceCMYK"),
            Object::Ref(self.function),
        ])
    }
}

impl Prepared {
    /// Written by one `edit_pages` if at least one step is non-empty: resource entries and output
    /// intent, colour streams, then a flattening without them, then annotations, unless they are
    /// written already. `/LastModified` — one `touch_contents` ([`crate::annots::touch`]): pages
    /// rewritten by colour, flattenable pages and annotation pages; a flattening after this write
    /// has its own. New objects with numbers predicted at preparation are written first; the
    /// `commit` of flatten and annotations creates objects and goes after them.
    ///
    ///
    fn commit(self, doc: &mut Document, annotations: Option<Stage>) -> Result<Report, Error> {
        let Prepared {
            streams,
            left,
            resources,
            patterns,
            shading_entries,
            sub_entries,
            bytes: _,
            objects,
            functions,
            images,
            drop_intents,
            flatten,
            held: _,
            groups,
            group_cs,
            gray_groups,
            versions,
            devicen,
            inks,
            copies,
            mut report,
        } = self;
        let flatten = match flatten {
            Some(flatten) if flatten.is_empty() => {
                report.flatten = Some(flatten.into_report());
                None
            }
            flatten => flatten,
        };
        if streams.is_empty()
            && left.is_empty()
            && resources.is_empty()
            && patterns.is_empty()
            && shading_entries.is_empty()
            && sub_entries.is_empty()
            && objects.is_empty()
            && functions.is_empty()
            && images.is_empty()
            && drop_intents.is_none()
            && flatten.is_none()
            // Annotations written already count too: their date and report are still to come.
            && annotations.is_none()
            && groups.is_empty()
            && devicen.is_none()
            && inks.is_none()
            && copies.is_empty()
        {
            return Ok(report);
        }
        // `edit_pages` numbers start from 1.
        let flat_pages: Vec<usize> = flatten
            .as_ref()
            .map(|flatten| flatten.pages().iter().map(|page| page + 1).collect())
            .unwrap_or_default();
        let mut general = Vec::new();
        let step = inks.is_some();
        let (flattened, annotated) = doc
            .edit_pages(|page_edit| {
                for (id, dict, data) in &functions {
                    let added = page_edit.batch().add(Put::Stream {
                        dict: dict.clone(),
                        data: StreamData::Encoded(data.slice(0..data.len())),
                    })?;
                    if added != *id {
                        return Err(ifpdf_model::Error::new(
                            ifpdf_model::ErrorKind::Malformed,
                            "new tint function number differs from the predicted one",
                        ));
                    }
                }
                for (id, array) in (versions.first..).zip(&versions.arrays) {
                    let added = page_edit.batch().add(Put::Object(array.clone()))?;
                    if added != ObjId::new(id, 0) {
                        return Err(ifpdf_model::Error::new(
                            ifpdf_model::ErrorKind::Malformed,
                            "new color space number differs from the predicted one",
                        ));
                    }
                }
                if let Some(dn) = &devicen {
                    let added = page_edit.batch().add(Put::Stream {
                        dict: DeviceN::function_dict(),
                        data: StreamData::Encoded({
                            let data = Bytes::from(b"{}".to_vec());
                            data.slice(0..data.len())
                        }),
                    })?;
                    let array = page_edit.batch().add(Put::Object(dn.array()))?;
                    if added != dn.function || array != dn.array {
                        return Err(ifpdf_model::Error::new(
                            ifpdf_model::ErrorKind::Malformed,
                            "new DeviceN number differs from the predicted one",
                        ));
                    }
                }
                // Before the copies: a copied dictionary loses the entries too.
                for (holder, removal) in crate::calls::removals(&left) {
                    page_edit.batch().edit(holder, |put| {
                        if let Some(dict) = dict_mut(put) {
                            *dict = removal.apply(dict, &mut 0);
                        }
                        Ok(())
                    })?;
                }
                copies.write(page_edit)?;
                write_resources(page_edit, b"ColorSpace", &resources)?;
                write_resources(page_edit, b"Pattern", &patterns)?;
                write_resources(page_edit, b"Shading", &shading_entries)?;
                write_sub_entries(page_edit, &sub_entries)?;
                if let Some(dn) = &devicen {
                    write_devicen(page_edit, dn)?;
                }
                if let Some(cs) = &group_cs {
                    write_groups(page_edit, &groups, cs)?;
                }
                write_groups(page_edit, &gray_groups, &Name::new(&b"DeviceGray"[..]))?;
                for (id, object) in &objects {
                    page_edit.batch().edit(*id, |put| {
                        *put = Put::Object(object.clone());
                        Ok(())
                    })?;
                }
                for image in &images {
                    match &image.data {
                        // New data under new codec keys: a whole new stream value.
                        Some(new) => page_edit.batch().put(
                            image.id,
                            Put::Stream {
                                dict: image.dict.clone(),
                                data: StreamData::Encoded(new.slice(0..new.len())),
                            },
                        )?,
                        None => page_edit.batch().edit(image.id, |put| {
                            let Put::Stream { dict, .. } = put else {
                                return Err(ifpdf_model::Error::new(
                                    ifpdf_model::ErrorKind::Malformed,
                                    "image is not a stream",
                                ));
                            };
                            *dict = image.dict.clone();
                            Ok(())
                        })?,
                    }
                }
                if let Some(pages) = &drop_intents {
                    drop_output_intents(page_edit, pages)?;
                }
                // Spot colourants: by the current state of the transaction.
                if let Some(plan) = &inks {
                    ifpdf_inks::write(page_edit, plan)?;
                }
                let mut rewritten = streams.commit_untouched(page_edit)?;
                let flattened = flatten
                    .map(|flatten| flatten.commit(page_edit))
                    .transpose()?;
                let annotations = match annotations {
                    Some(Stage::Planned(step)) => Some(step.commit(page_edit)?),
                    Some(Stage::Written(report)) => Some(report),
                    None => None,
                };
                // The common `touch` sets the date on flattenable pages.
                rewritten.pages.extend(flat_pages);
                let annotated = crate::annots::touch(
                    page_edit,
                    rewritten,
                    annotations,
                    step.then_some(&mut general),
                )?;
                Ok((flattened, annotated))
            })
            .map_err(crate::annots::error)?;
        if flattened.is_some() {
            report.flatten = flattened;
        }
        report.annotations = annotated;
        if !general.is_empty() {
            report.warnings.extend(general);
            report
                .warnings
                .sort_by(|a, b| (&a.code, &a.message).cmp(&(&b.code, &b.message)));
        }
        Ok(report)
    }
}

/// Executes the plan on the document in one pass (principle 6). A refusal leaves the document
/// unchanged.
///
/// Order of the steps: the removal of [`Plan::settings`]; the annotations; black paint, inks and
/// colours over all pages, in one transaction; the flattening of the document they give. With
/// [`Plan::flatten`] and colours, black paint or inks the outcome is that of two calls, `run`
/// without `flatten` and [`ifpdf_flatten::flatten`], and a refusal of the second takes back the
/// first. On two refusals the first is returned.
///
///
/// # Examples
///
/// ```no_run
/// use std::sync::Arc;
///
/// use ifpdf_color::{Profiles, transform_api};
/// use ifpdf_model::{Bytes, Document, Limits};
/// use ifpdf_transform::{ColorTarget, Plan, Sources};
///
/// let bytes = std::fs::read("input.pdf")?;
/// let mut doc = Document::open(Bytes::from(bytes), &Limits::default())?;
/// let builtin = Profiles::builtin();
/// let sources = Sources::new(
///     Arc::from(transform_api::gray(&builtin)),
///     Arc::from(transform_api::rgb(&builtin)),
///     Arc::from(transform_api::cmyk(&builtin)),
/// );
/// let destination: Arc<[u8]> = Arc::from(std::fs::read("press.icc")?);
/// let mut plan = Plan::default();
/// plan.colors = Some(ColorTarget::new(destination, sources));
/// let report = ifpdf_transform::run(&mut doc, &plan, &ifpdf_transform::Limits::default())?;
/// for warning in &report.warnings {
///     eprintln!("Warning: {}: {}", warning.code, warning.message);
/// }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn run(doc: &mut Document, plan: &Plan, limits: &Limits) -> Result<Report, Error> {
    run_with(doc, plan, limits, None)
}

/// [`run`] whose annotations step lays out the text of own appearances with `gauge`: flattening
/// writes such a drawing, which [`run`] refuses with `annots.own_view`.
pub fn run_gauged(
    doc: &mut Document,
    plan: &Plan,
    limits: &Limits,
    gauge: &dyn crate::annots::GlyphGauge,
) -> Result<Report, Error> {
    run_with(doc, plan, limits, Some(gauge))
}

fn run_with(
    doc: &mut Document,
    plan: &Plan,
    limits: &Limits,
    gauge: Option<&dyn crate::annots::GlyphGauge>,
) -> Result<Report, Error> {
    if let Some(flatten) = &plan.flatten {
        planned_combinations(plan, flatten)?;
    }
    // Every step below reads the document without the removed entries.
    let removal = crate::settings::prepare(doc, &plan.settings);
    if removal.is_empty() {
        return steps(doc, plan, limits, gauge, false);
    }
    doc.all_or_nothing(|doc| {
        let states = removal.states;
        removal.commit(doc)?;
        let mut report = steps(doc, plan, limits, gauge, true)?;
        report.states = states;
        Ok(report)
    })
}

/// The steps after the removal of `Plan::settings`; `held`: the caller is in
/// `all_or_nothing` already, so that one of its own is not needed.
fn steps(
    doc: &mut Document,
    plan: &Plan,
    limits: &Limits,
    gauge: Option<&dyn crate::annots::GlyphGauge>,
    held: bool,
) -> Result<Report, Error> {
    let annotations = match &plan.annotations {
        Some(annotations) => Some(crate::annots::prepare(doc, annotations, gauge)?),
        None => None,
    };
    let first = annotations
        .as_ref()
        .is_some_and(|step| crate::annots::first(plan, step));
    // The raster is drawn from the converted document.
    let after = plan
        .flatten
        .as_ref()
        .filter(|_| plan.colors.is_some() || plan.black.is_some() || plan.inks.is_some());
    if !first && after.is_none() {
        let stage = annotations.map(Stage::Planned);
        return Ok(run_rest(doc, plan, limits, stage, plan.flatten.as_ref())?.0);
    }
    // Several transactions, one result: a refusal of a later step takes the earlier ones back.
    let several = |doc: &mut Document| {
        let stage = match annotations {
            Some(step) if first => Some(Stage::Written(
                doc.edit_pages(|page_edit| step.commit(page_edit))
                    .map_err(crate::annots::error)?,
            )),
            step => step.map(Stage::Planned),
        };
        let Some(flatten) = after else {
            return Ok(run_rest(doc, plan, limits, stage, plan.flatten.as_ref())?.0);
        };
        let (mut report, held) = run_rest(doc, plan, limits, stage, None)?;
        let flattened = ifpdf_flatten::flatten(doc, flatten, &flatten_limits(flatten, limits))?;
        // `/NeedAppearances` goes with `/AcroForm`.
        if let Some(error) = held
            && !flattened.acroform_removed
        {
            return Err(error);
        }
        report.flatten = Some(flattened);
        Ok(report)
    };
    if held {
        several(doc)
    } else {
        doc.all_or_nothing(several)
    }
}

fn flatten_limits(flatten: &ifpdf_flatten::Flatten, limits: &Limits) -> ifpdf_flatten::Limits {
    limits
        .flatten
        .unwrap_or_else(|| ifpdf_flatten::Limits::for_ppi(flatten.ppi))
}

/// The steps after the annotations, prepared on the document as it is now, and their write in one
/// transaction; `flatten`: the flattening that goes into it. The second value is the refusal held
/// back for a flattening after it ([`Prepared::held`]).
fn run_rest(
    doc: &mut Document,
    plan: &Plan,
    limits: &Limits,
    annotations: Option<Stage>,
    flatten: Option<&ifpdf_flatten::Flatten>,
) -> Result<(Report, Option<Error>), Error> {
    let mut inks = match &plan.inks {
        Some(convert) => Some(crate::inks::prepare(
            doc,
            convert,
            plan.colors.as_ref(),
            &plan.inks_scope,
            limits.inks.as_ref(),
        )?),
        None => None,
    };
    let flattening = flatten
        .map(|flatten| ifpdf_flatten::prepare(doc, flatten, &flatten_limits(flatten, limits)))
        .transpose()?;
    let mut prepared = prepare(doc, plan, limits, inks.as_mut())?;
    if let Some(step) = inks {
        prepared.report.inks = Some(step.report);
        if !step.plan.is_empty() {
            prepared.inks = Some(step.plan);
        }
    }
    prepared.flatten = flattening;
    let held = prepared.held.take();
    Ok((prepared.commit(doc, annotations)?, held))
}

/// Combinations of flatten with other steps by the plan — before the render.
///
fn planned_combinations(plan: &Plan, flatten: &ifpdf_flatten::Flatten) -> Result<(), Error> {
    let Some(target) = &plan.colors else {
        return Ok(());
    };
    // The raster is in the space the conversion writes and reads the document through the same
    // profiles (T17): the numbers of the target's own space are those of `destination`.
    let color = &flatten.color;
    let (same, slot) = match target.model {
        Model::Cmyk => (color.target == Target::Cmyk, 2),
        Model::Rgb => (color.target == Target::Rgb, 1),
        Model::Gray => (color.target == Target::Gray, 0),
    };
    let mut differ = Vec::new();
    if !same {
        differ.push("target");
    }
    let sources = &target.sources;
    let pairs = [
        ("gray", &color.gray, &sources.gray),
        ("rgb", &color.rgb, &sources.rgb),
        ("cmyk", &color.cmyk, &sources.cmyk),
    ];
    for (index, (name, given, source)) in pairs.into_iter().enumerate() {
        let wanted = if index == slot {
            &target.destination
        } else {
            source
        };
        if given[..] != wanted[..] {
            differ.push(name);
        }
    }
    if !differ.is_empty() {
        return Err(Error::new(
            code::DESTINATION,
            format!("flatten color differs from colors: {}", differ.join(", ")),
        ));
    }
    Ok(())
}

fn color_error(e: impl std::fmt::Debug) -> Error {
    Error::new(code::NOT_READY, format!("color conversion failed: {e:?}"))
}

fn prepare(
    doc: &Document,
    plan: &Plan,
    limits: &Limits,
    mut inks: Option<&mut crate::inks::Prepared>,
) -> Result<Prepared, Error> {
    if let Some(black) = &plan.black {
        black.check()?;
    }
    let Some(target) = &plan.colors else {
        return match &plan.black {
            Some(black) => black_alone(doc, black, limits, inks.as_deref()),
            None => {
                // Spot colourants without colour (item 2): the `ifpdf-inks` stream edits — one
                // `Rewrite`.
                let mut rewrite = Rewrite::new();
                if let Some(step) = inks {
                    for (scope, span, bytes) in step.plan.stream_edits() {
                        rewrite.replace(scope, span, bytes.to_vec());
                    }
                }
                Ok(Prepared {
                    streams: rewrite.prepare(doc)?,
                    ..Prepared::default()
                })
            }
        };
    };
    check_destination(target)?;
    let sources = &target.sources;
    // For gray and RGB the model slot is P, the output O is a copy of `sources.cmyk` with a zero
    // byte at the end: the same profile but not equal to `cmyk` by bytes, and DeviceCMYK goes into
    // the target group by an ICC link, not by the formula of §10.4.2.3.
    let output = || -> Arc<[u8]> { [&sources.cmyk[..], &[0u8][..]].concat().into() };
    let profiles = Arc::new(match target.model {
        Model::Cmyk => Profiles::new(
            sources.gray.clone(),
            sources.rgb.clone(),
            // DeviceCMYK without `/DefaultCMYK` is not converted (T2); `sources.cmyk` is needed
            // only for ICCBased N = 4 under `override_embedded`.
            if target.override_embedded {
                sources.cmyk.clone()
            } else {
                target.destination.clone()
            },
            target.destination.clone(),
        ),
        Model::Gray => Profiles::new(
            target.destination.clone(),
            sources.rgb.clone(),
            sources.cmyk.clone(),
            output(),
        ),
        Model::Rgb => Profiles::new(
            sources.gray.clone(),
            target.destination.clone(),
            sources.cmyk.clone(),
            output(),
        ),
    });
    let options = ifpdf_color::Options {
        profiles,
        limits: limits.color,
        bpc: target.bpc,
        keep_black: target.keep_black,
        ..ifpdf_color::Options::default()
    };
    let planes =
        ifpdf_color::planes(&ifpdf_content::Inks::default(), &limits.color).map_err(color_error)?;
    let mut converter = Converter::new(doc, &planes, &options).map_err(color_error)?;
    // Gray and RGB: the value is in an isolated group `/CS` of the target model.
    let group = match target.model {
        Model::Cmyk => None,
        Model::Gray => Some(ifpdf_content::ColorSpace::DeviceGray),
        Model::Rgb => Some(ifpdf_content::ColorSpace::DeviceRGB),
    };
    if let Some(group) = group {
        let space = converter
            .group_space(&group)
            .map_err(color_error)?
            .map_err(color_error)?;
        converter.set_target(ifpdf_color::Target::Process(space));
    }
    let mut colors = Colors::new(doc, target, converter);
    colors.color_limits = limits.color;
    colors.threads = limits.threads;
    colors.inks = inks
        .as_deref()
        .map(|step| crate::pass::InksIndex::new(&step.plan));
    // Every layer on: the state of a layer is the reader's choice. The file's own layers count
    // only where the render's answer is asked ([`composed`]); an `/OCProperties` that cannot be
    // read refuses there.
    let content = || Options {
        annotations: AnnotationChoice::Print,
        ..Options::default()
    };
    let shown = Interpreter::new(doc, content())?.value;
    let interpreter = Interpreter::with_layers(doc, doc.layers_ignored(), content());
    // The fixed point: with the key the pass repeats with the kept units until it ends without
    // a refusal the key lifts; the steps after it run once. Without the key: one pass.
    let mut unconverted = crate::pass::Unconverted {
        on: plan.keep_unconverted,
        ..crate::pass::Unconverted::default()
    };
    let mut lifted = Lifted::new();
    // `limits.work` holds for the whole run, not for each repeat: a repeat starts its count where
    // the last one ended (the conversion's and the black paint's apart, as in one pass), so the
    // repeats together end with `code::LIMIT` once they pass it.
    let (mut spent, mut black_spent) = (0u64, 0u64);
    // The `/Default*` of each page, numbered.
    let mut signatures = crate::calls::Signatures::default();
    let mut pages = Vec::with_capacity(doc.page_count());
    for number in 1..=doc.page_count() {
        pages.push(match doc.page(number) {
            Some(page) => signatures.of(page_defaults(&page?), number),
            None => 0,
        });
    }
    // What the inks step writes stays where it is ([`crate::copies::plan_named`]).
    let ink_objects: BTreeSet<ObjId> = inks
        .as_deref()
        .map(|step| crate::inks::writes(&step.plan))
        .unwrap_or_default()
        .iter()
        .map(|write| match write {
            crate::inks::Write::Stream(span) => span.from.stream.id(),
            crate::inks::Write::Path(holder, _) => *holder,
        })
        .collect();
    let ink_objects = std::rc::Rc::new(ink_objects);
    let mut round = |unconverted: &Unconverted,
                     spent: u64,
                     black_spent: u64,
                     naming: crate::calls::Naming<'_>| {
        let mut report = Report::default();
        colors.damaged.clear();
        // The `BlackPaint` step goes first: the conversion does not see the paintings of its class.
        //
        let mut black = plan.black.as_ref().map(|options| {
            let p = target.destination.clone();
            let mut black = Black::new(doc, options, target.model, p, limits.work);
            black.out.work = black_spent;
            black
        });
        let mut out = {
            let mut pass = Pass::new(&mut colors, limits.work, limits.memory);
            pass.depth_limit = limits.depth;
            pass.out.unconverted = unconverted.clone();
            pass.out.work = spent;
            pass.out.ink_objects = ink_objects.clone();
            for number in 1..=doc.page_count() {
                let Some(page) = doc.page(number) else {
                    continue;
                };
                let page = page?;
                let contents: Vec<ObjId> = page
                    .contents()
                    .map(|read| read.value.iter().filter_map(|part| part.id()).collect())
                    .unwrap_or_default();
                pass.start(number, unconverted.page(number, &contents));
                pass.page_resources(page.resources());
                pass.signature = pages.get(number - 1).copied().unwrap_or(0);
                pass.composed = composed(doc, &page, &shown, target, &options)?;
                match black.as_mut() {
                    Some(black) => {
                        black.start();
                        interpreter.run(
                            &page,
                            &mut Both {
                                black,
                                pass: &mut pass,
                            },
                        )?;
                        if black.stopped {
                            return Err(Error::new(code::LIMIT, "work limit exceeded"));
                        }
                    }
                    None => {
                        interpreter.run(&page, &mut pass)?;
                    }
                }
                if pass.stopped {
                    let what = if pass.memory_out {
                        "memory limit exceeded"
                    } else {
                        "work limit exceeded"
                    };
                    return Err(Error::new(code::LIMIT, what));
                }
            }
            pass.settle();
            std::mem::take(&mut pass.out)
        };
        // `gray: KOnly`: an error of the predicate refuses the document before any edit.
        if let Some(text) = colors.gray_error.take() {
            return Err(Error::new(code::NOT_READY, text));
        }
        // No other round helps a page.
        out.page_refused = !out.refusals.is_empty();
        uncalled(
            doc,
            &interpreter,
            &mut colors,
            &mut out,
            &mut report,
            limits,
            &signatures,
            &pages,
            naming,
        )?;
        if let Some(black) = black.as_mut() {
            // Before the rule of the entries: its writes are uses of them too.
            black.uncalled(limits, Some(&out.extra), &out.named, naming.held)?;
            for (entry, value) in std::mem::take(&mut black.out.defaults) {
                out.default_used(&mut colors, entry, &value);
            }
        }
        out.colorant_defaults();
        if out.work > limits.work {
            // A walk of streams without calls ended in the refusal `pdf.limit` with a place.
            refusal(&out)?;
            return Err(Error::new(code::LIMIT, "work limit exceeded"));
        }
        // A refusal only if the widget appearance rebuilt by the reader would give a colour outside
        // the model; `/AcroForm` removes the annotation step at `Widget` ∉ keep.
        //
        let acroform_dropped = plan
            .annotations
            .as_ref()
            .is_some_and(|a| !a.keep.contains(&Name::new(&b"Widget"[..])));
        // The walk of holders — counted against `limits.work` after the streams.
        let mut work = crate::entries::Work {
            used: out.work,
            limit: limits.work,
        };
        let mut held = None;
        if need_appearances(doc)
            && !acroform_dropped
            && crate::entries::appearances_refused(doc, &mut colors, limits.depth, &mut work)?
        {
            // A flattening that renders the annotations may remove `/AcroForm`; the refusal
            // waits for it, with the same text.
            let waits = plan
                .flatten
                .as_ref()
                .is_some_and(|flatten| flatten.annotations == ifpdf_flatten::Annotations::Render);
            let mut apart = Collected::default();
            let to = if waits { &mut apart } else { &mut out };
            to.refuse(
                code::NOT_READY,
                "/NeedAppearances true",
                "AcroForm".to_string(),
                Unit::None,
            );
            held = refusal(&apart).err();
        }
        // The walk of holders is not added to `out.work`; the next repeat counts it.
        let holders = work.used.saturating_sub(out.work);
        let mut prepared = Prepared {
            held,
            ..Prepared::default()
        };
        decide(
            doc,
            &mut colors,
            &mut out,
            &mut prepared,
            &mut report,
            limits,
        )?;
        output_intent(
            doc,
            &mut colors,
            target,
            &mut out,
            &mut prepared,
            &mut report,
        )?;
        Ok::<_, Error>((out, prepared, report, black, holders))
    };
    // A stream that no page shows does not refuse the file: a round that tried one and ended in a
    // refusal is made again, once, from the same counts of work, with all of them named. Nor does a
    // stream of the walks, which no print shows: it is held in the round after the one that refused
    // it. A refusal that names none is that of a try, if there was one, else of some stream of the
    // walks: the last round holds them all.
    let mut stage = Turn::First;
    let (mut held, mut roots) = (BTreeSet::new(), BTreeSet::new());
    let mut today: Option<Error> = None;
    let (tried, used) = (std::cell::Cell::new(false), std::cell::Cell::new(0));
    let (mut out, mut prepared, mut report, mut black) = loop {
        tried.set(false);
        let naming = crate::calls::Naming {
            all: matches!(stage, Turn::All | Turn::Last),
            tried: &tried,
            used: &used,
            held: &held,
        };
        let made = round(&unconverted, spent, black_spent, naming);
        let refused = made
            .as_ref()
            .map_or(true, |(out, ..)| refusal(out).is_err());
        let next = match &made {
            _ if !refused => None,
            // A limit stays an error.
            Ok((out, ..))
                if !plan.keep_unconverted
                    && !out.page_refused
                    && !out.refusals.contains_key(code::LIMIT) =>
            {
                roots.extend(out.roots.iter().copied());
                if matches!(stage, Turn::First | Turn::All) {
                    today = refusal(out).err();
                }
                match stage {
                    Turn::First if !out.refused_roots.is_empty() => {
                        held.clone_from(&out.refused_roots);
                        Some(Turn::Held)
                    }
                    Turn::First if out.tried => Some(Turn::All),
                    Turn::Last => None,
                    _ if roots.is_empty() => None,
                    _ => {
                        held.append(&mut roots);
                        Some(Turn::Last)
                    }
                }
            }
            _ => (tried.get() && stage == Turn::First).then_some(Turn::All),
        };
        if let Some(next) = next {
            stage = next;
            continue;
        }
        let (out, prepared, report, black, holders) = made?;
        // A held stream would find the edits of the page in what they share.
        if out.gave_up
            && !held.is_empty()
            && let Some(today) = today.take()
        {
            return Err(today);
        }
        if !plan.keep_unconverted {
            refusal(&out)?;
            break (out, prepared, report, black);
        }
        if !lift(&out, &mut unconverted, &mut lifted)? {
            break (out, prepared, report, black);
        }
        spent = out.work.saturating_add(holders);
        if spent > limits.work {
            return Err(Error::new(code::LIMIT, "work limit exceeded"));
        }
        black_spent = black.as_ref().map_or(0, |black| black.out.work);
    };
    // The inks, black and flattening steps do not know the kept set.
    //
    if !unconverted.units.is_empty()
        && (plan.inks.is_some() || plan.black.is_some() || plan.flatten.is_some())
    {
        return Err(Error::new(
            code::NOT_READY,
            format!(
                "objects left as written with inks, black paint or flattening in one run: {}",
                units_text(&unconverted.units)
            ),
        ));
    }
    if !out.left.is_empty() {
        let u = &report.uncalled;
        report.warnings.push(Warning {
            code: code::UNCALLED.to_string(),
            message: format!(
                "left out, as nothing paints them: forms {}, images {}",
                u.left_forms, u.left_images
            ),
            places: std::mem::take(&mut out.left_places),
        });
        report.removed_refs += out.left.values().map(Vec::len).sum::<usize>();
        prepared.left = std::mem::take(&mut out.left);
    }
    report.uncalled_kept = out.named.len();
    if !out.named.is_empty() {
        report.warnings.push(Warning {
            code: code::UNCALLED.to_string(),
            message: format!(
                "not converted in full: {} objects that no page shows",
                out.named.len()
            ),
            places: out
                .named
                .iter()
                .map(|id| format!("obj {} {}", id.num, id.r#gen))
                .collect(),
        });
    }
    report.warnings.extend(damaged_sources(target));
    for (message, places) in std::mem::take(&mut colors.damaged) {
        report.warnings.push(Warning {
            code: code::CONTENT.to_string(),
            message,
            places: places.into_iter().collect(),
        });
    }
    // Each lifted refusal is a warning with its own code.
    for ((code, kind), (units, places)) in lifted {
        report.warnings.push(Warning {
            code: code.to_string(),
            message: format!("{kind}; left as written: {}", units_text(&units)),
            places: places.into_iter().collect(),
        });
    }
    // Decision 5: the inks plan with the alternates converted in their contexts.
    if let Some(step) = inks.as_deref_mut() {
        crate::inks::compose(
            doc,
            step,
            &mut colors,
            &mut out,
            limits,
            &mut prepared.bytes,
        )?;
    }
    let inks = inks.as_deref();
    let black_inserts = match black.as_mut() {
        Some(black) => {
            let wholes = prepared.devicen.as_ref().map(|dn| &dn.settings);
            let inserts = crate::black::inserts(doc, &mut black.out, Some(&out.places), wholes);
            crate::black::refusal(&black.out)?;
            report.black = black.out.report;
            inserts
        }
        None => BTreeMap::new(),
    };
    if out.opm_zero > 0 {
        report.warnings.push(Warning {
            code: code::OPM_ZERO.to_string(),
            message: format!(
                "{} objects under overprint mode 1 with zero tone written as DeviceCMYK",
                out.opm_zero
            ),
            places: Vec::new(),
        });
    }
    report
        .warnings
        .sort_by(|a, b| (&a.code, &a.message).cmp(&(&b.code, &b.message)));
    // Insertions and setting edits of DeviceN — counted against `Limits::work`.
    if let Some(dn) = &prepared.devicen {
        out.work = out
            .work
            .saturating_add((dn.inserts.len() + dn.settings.len()) as u64);
        if out.work > limits.work {
            return Err(Error::new(code::LIMIT, "work limit exceeded"));
        }
    }
    let mut rewrite = Rewrite::new();
    // Content edits of copied streams go to the copies.
    let mut copies = std::mem::take(&mut prepared.copies);
    // Colour entries for the comparison with spot colourants. The entries of the objects
    // `write_groups` (`/Group /CS`, only where it is absent), `write_devicen` (the new DeviceN name
    // in `/ColorSpace`) and `drop_output_intents` (`/OutputIntents` of the catalog) are not
    // included: `ifpdf-inks` does not write these keys, and both sides write the objects by the
    // current state of the transaction.
    let mut writes: Vec<crate::inks::Write> = Vec::new();
    for (key, place) in &out.places {
        let span = &key.0;
        let wholes = prepared.devicen.as_ref().map(|dn| &dn.settings);
        let edit = match place.written(key, wholes) {
            Written::Whole(whole) => {
                report.operators += 1;
                writes.push(crate::inks::Write::Stream(*span));
                push_edit(&mut rewrite, &mut copies, *span, whole.text.clone());
                continue;
            }
            Written::Edit(edit) => edit,
            Written::Kept | Written::Several => continue,
        };
        let initial = matches!(place.name.as_slice(), b"cs" | b"CS");
        if initial {
            report.initial_colors += 1;
        } else if place.name != b"BI" {
            // Inline images count in `images` / `image_spaces` (step 1.2).
            report.operators += 1;
        }
        match edit {
            Edit::Replace(bytes) => {
                writes.push(crate::inks::Write::Stream(*span));
                push_edit(&mut rewrite, &mut copies, *span, bytes.clone())
            }
            Edit::Insert(bytes) => {
                let at = Span {
                    from: span.to,
                    to: span.to,
                };
                writes.push(crate::inks::Write::Stream(at));
                push_edit(&mut rewrite, &mut copies, at, bytes.clone())
            }
        }
    }
    for (span, bytes) in &prepared.versions.settings {
        report.operators += 1;
        writes.push(crate::inks::Write::Stream(*span));
        push_edit(&mut rewrite, &mut copies, *span, bytes.clone());
    }
    for SetKey(span) in &out.cuts {
        writes.push(crate::inks::Write::Stream(*span));
        push_edit(&mut rewrite, &mut copies, *span, Vec::new());
    }
    if let Some(dn) = &prepared.devicen {
        for (at, (back, set)) in &dn.inserts {
            let mut bytes = back.clone();
            bytes.extend_from_slice(set);
            let at = at.span();
            writes.push(crate::inks::Write::Stream(at));
            push_edit(&mut rewrite, &mut copies, at, bytes);
        }
    }
    let black_writes: Vec<crate::inks::Write> = black_inserts
        .keys()
        .map(|at| crate::inks::Write::Stream(at.span()))
        .collect();
    for (at, bytes) in black_inserts {
        push_edit(&mut rewrite, &mut copies, at.span(), bytes);
    }
    // Spot colourants (item 4): the comparison of entries before the transaction, then the
    // `ifpdf-inks` stream edits — into the same `Rewrite` after the colour edits.
    if let Some(step) = inks {
        writes.extend(
            prepared
                .resources
                .keys()
                .filter_map(|entry| crate::inks::entry_path(doc, entry))
                .map(|(holder, path)| crate::inks::Write::Path(holder, path)),
        );
        writes.extend(
            prepared
                .objects
                .keys()
                .map(|id| crate::inks::Write::Path(*id, Vec::new())),
        );
        let inks_writes = crate::inks::writes(&step.plan);
        crate::inks::check_three(
            &writes,
            &black_writes,
            &inks_writes,
            &mut out.work,
            limits.work,
        )?;
        // `ifpdf-inks` writes by source numbers: an object copied for the region is refused.
        let copied = inks_writes.iter().any(|write| match write {
            crate::inks::Write::Stream(span) => copies.route.contains_key(&span.from.stream.id()),
            crate::inks::Write::Path(holder, _) => copies.route.contains_key(holder),
        });
        if copied {
            return Err(Error::new(
                code::NOT_READY,
                "inks edit an object copied for the region",
            ));
        }
        for (scope, span, bytes) in step.plan.stream_edits() {
            rewrite.replace(scope, span, bytes.to_vec());
        }
    }
    copies.splice(doc, limits.memory.saturating_sub(prepared.bytes))?;
    route_writes(&mut prepared, &copies);
    prepared.copies = copies;
    prepared.streams = rewrite.prepare(doc)?;
    prepared.report = report;
    Ok(prepared)
}

/// A content edit: kept for the copy of a copied stream, else into `rewrite` (an insertion
/// is an empty span).
fn push_edit(
    rewrite: &mut Rewrite,
    copies: &mut crate::copies::Copies,
    span: Span,
    bytes: Vec<u8>,
) {
    if copies.take(span, &bytes) {
        return;
    }
    if span.from == span.to {
        rewrite.insert(edit::Scope::Object, span.from, bytes);
    } else {
        rewrite.replace(edit::Scope::Object, span, bytes);
    }
}

/// Writes of copied objects go to the copies, and what the values written name of the region is
/// its copy: a mask keeps its originals, since nothing is written to them.
fn route_writes(prepared: &mut Prepared, copies: &crate::copies::Copies) {
    if copies.route.is_empty() {
        return;
    }
    let routed = |mut value: Object| {
        crate::copies::redirect(&mut value, &copies.route);
        value
    };
    let entries = |map: &mut BTreeMap<ResEntry, Option<Object>>| {
        *map = std::mem::take(map)
            .into_iter()
            .map(|((dict, name), value)| ((copies.dict(dict), name), value.map(routed)))
            .collect();
    };
    for array in &mut prepared.versions.arrays {
        crate::copies::redirect(array, &copies.route);
    }
    entries(&mut prepared.resources);
    entries(&mut prepared.patterns);
    entries(&mut prepared.shading_entries);
    prepared.sub_entries = std::mem::take(&mut prepared.sub_entries)
        .into_iter()
        .map(|((id, name), value)| ((copies.id(id), name), value.map(routed)))
        .collect();
    prepared.objects = std::mem::take(&mut prepared.objects)
        .into_iter()
        .map(|(id, object)| (copies.id(id), routed(object)))
        .collect();
    for image in &mut prepared.images {
        image.id = copies.id(image.id);
        crate::copies::redirect_dict(&mut image.dict, &copies.route);
    }
    prepared.groups = std::mem::take(&mut prepared.groups)
        .into_iter()
        .map(|(holder, indirect)| (copies.id(holder), indirect))
        .collect();
    prepared.gray_groups = std::mem::take(&mut prepared.gray_groups)
        .into_iter()
        .map(|(holder, indirect)| (copies.id(holder), indirect))
        .collect();
    if let Some(dn) = &mut prepared.devicen {
        dn.dicts = dn.dicts.iter().map(|dict| copies.dict(*dict)).collect();
    }
}

/// `BlackPaint` without conversion: P is the output profile of `sources` (T9).
fn black_alone(
    doc: &Document,
    options: &crate::black::BlackPaint,
    limits: &Limits,
    inks: Option<&crate::inks::Prepared>,
) -> Result<Prepared, Error> {
    let mut out = crate::black::pass_alone(doc, options, limits)?;
    let inserts = crate::black::inserts(doc, &mut out, None, None);
    crate::black::refusal(&out)?;
    let mut rewrite = Rewrite::new();
    // Inks without colors (decision 5, T1): checked against the black paint insertions,
    // its stream edits in the same `Rewrite`.
    if let Some(step) = inks {
        let black: Vec<crate::inks::Write> = inserts
            .keys()
            .map(|at| crate::inks::Write::Stream(at.span()))
            .collect();
        crate::inks::check_three(
            &[],
            &black,
            &crate::inks::writes(&step.plan),
            &mut out.work,
            limits.work,
        )?;
        for (scope, span, bytes) in step.plan.stream_edits() {
            rewrite.replace(scope, span, bytes.to_vec());
        }
    }
    for (at, bytes) in inserts {
        rewrite.insert(edit::Scope::Object, at.0, bytes);
    }
    let mut report = Report::default();
    report.black = out.report;
    Ok(Prepared {
        streams: rewrite.prepare(doc)?,
        report,
        ..Prepared::default()
    })
}

/// The rounds over the streams that no page shows, in the order they are made: at most three.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Turn {
    First,
    /// The roots of the walks that the first round refused are held.
    Held,
    /// No stream is tried.
    All,
    /// Nor is a root walked.
    Last,
}

/// [`decide`] over the uses of a try, whose edits nobody writes.
pub(crate) fn decide_try(
    doc: &Document,
    colors: &mut Colors<'_>,
    out: &mut Collected,
    limits: &Limits,
) -> Result<(), Error> {
    let (mut prepared, mut report) = (Prepared::default(), Report::default());
    decide(doc, colors, out, &mut prepared, &mut report, limits)
}

/// Resource entries, `/Default*` (T2), masks (T6), context (T9), BPC (T7).
fn decide(
    doc: &Document,
    colors: &mut Colors<'_>,
    out: &mut Collected,
    prepared: &mut Prepared,
    report: &mut Report,
    limits: &Limits,
) -> Result<(), Error> {
    let memory = limits.memory;
    let mut edited_streams: BTreeSet<ObjId> = BTreeSet::new();
    let mut conflicts: Vec<(String, Unit)> = Vec::new();
    for (key, place) in &mut out.places {
        if let Some((stays, foreign)) = out.taken.get(key) {
            place.stays |= stays;
            place.foreign |= foreign;
        }
        // A call where the numbers stay is a result too, painted with or not.
        if place.stays && !place.painted.is_empty() {
            place.painted.insert(None);
        }
        let place = &*place;
        let results = place.results();
        let written = results.iter().any(Option::is_some);
        if results.len() > 1 || place.foreign && written {
            conflicts.extend(
                std::iter::once(&key.0)
                    .chain(&place.also)
                    .map(|span| (place_of(span), Unit::Stream(key.stream()))),
            );
        } else if results.iter().next().is_some_and(Option::is_some) {
            edited_streams.insert(key.stream());
        }
    }
    for (place, unit) in conflicts {
        out.refuse(code::CONTEXT, CALLS_DIFFER, place, unit);
    }
    // An operator cut for an alpha mask is right only where the colour is ignored.
    let conflicts: Vec<SetKey> = out
        .cuts
        .iter()
        .filter(|key| {
            let id = key.stream();
            out.region_streams.contains(&id) || out.foreign_streams.contains(&id)
        })
        .copied()
        .collect();
    for SetKey(span) in conflicts {
        out.refuse(
            code::NOT_READY,
            crate::pass::MASK_INHERITS,
            place_of(&span),
            Unit::None,
        );
    }
    out.work = out.work.saturating_add(out.cuts.len() as u64);
    if out.work > limits.work {
        return Err(Error::new(code::LIMIT, "work limit exceeded"));
    }
    // Objects a mask shares with the region are copied: streams, group holders, space objects, images, shadings, dictionaries.
    let mut seeds = crate::copies::Seeds {
        objects: BTreeSet::new(),
        dicts: BTreeSet::new(),
    };
    let group_edits = std::mem::take(&mut out.group_edits);
    seeds
        .objects
        .extend(group_edits.keys().map(|(holder, _)| *holder));
    report.groups.replaced = group_edits.len();
    report.groups.kept = out.groups_kept.len();
    report.groups.opm_places = out.group_opm.iter().cloned().collect();
    report.groups.dev_places = out.group_dev.iter().cloned().collect();
    if !group_edits.is_empty() {
        prepared.group_cs = Some(Name::new(colors.target.model.device()));
    }
    prepared.groups = group_edits.into_keys().collect();
    // `gray: KOnly` (decision 4): kept groups whose replaced `/CS` is written `/DeviceGray`.
    let gray_groups = std::mem::take(&mut out.gray_groups);
    seeds
        .objects
        .extend(gray_groups.iter().map(|(holder, _)| *holder));
    prepared.gray_groups = gray_groups;
    let mut edits: BTreeMap<ResEntry, Option<Object>> = BTreeMap::new();
    let model = colors.target.model;
    for (entry, old) in &out.resources {
        let name: &[u8] = if out.gray_entries.contains(entry) {
            b"DeviceGray"
        } else {
            model.device()
        };
        edits.insert(entry.clone(), Some(Object::Name(Name::new(name))));
        report.resources += 1;
        if contains_ref(old) {
            report.removed_refs += 1;
        }
    }
    // Objects of composite spaces: an Indexed table — one per object. T14: the object is kept
    // in all its calls: every stream that paints with it.
    type Differ = Vec<(BTreeSet<String>, BTreeSet<Unit>)>;
    let differ = |uses: &[crate::pass::TableUse]| -> Differ {
        uses.iter()
            .filter(|used| used.results().len() > 1)
            .map(|used| (used.places.clone(), used.units.clone()))
            .collect()
    };
    for (places, units) in differ(&out.tables) {
        out.refuse_all(
            code::CONTEXT,
            "different Indexed tables across calls",
            places,
            units,
        );
    }
    let mut wanted = crate::spaces::wanted(colors, out, limits.work)?;
    // PDF/X-4 (6.4.3.4) and PDF/A-2 (6.2.4.4) want the Separation arrays of one name alike: only
    // the conformance guard may write versions into a file with a claim.
    if !wanted.settings.is_empty()
        && !colors.target.claims_guarded
        && !claims(doc).is_ok_and(|found| found.is_empty())
    {
        wanted.settings.clear();
        let several = out.functions.iter().filter(|used| used.base.is_some());
        let functions_differ: Differ = several
            .map(|used| (used.places.clone(), used.units.clone()))
            .collect();
        for (places, units) in functions_differ {
            out.refuse_all(
                code::CONTEXT,
                crate::spaces::FUNCTIONS_DIFFER,
                places,
                units,
            );
        }
    }
    let spaces = std::mem::take(&mut out.spaces);
    let tables = std::mem::take(&mut out.tables);
    let functions = std::mem::take(&mut out.functions);
    let left = limits.work.saturating_sub(out.work);
    let next = doc.store().next_id().num;
    let mut rewrite = crate::spaces::Rewrite::new(doc, &tables, &functions, next, left);
    // New functions — by the number of the nearest indirect object of the source, then by the key
    // path.
    let mut order: Vec<_> = spaces.iter().collect();
    order.sort_by_key(|(entry, (id, _, _))| (id.unwrap_or(entry.0.holder), (*entry).clone()));
    for (entry, (id, value, space)) in order {
        let object = id.map_or_else(|| value.as_ref().clone(), Object::Ref);
        let holder = entry.0.holder;
        let name = String::from_utf8_lossy(entry.1.as_bytes());
        rewrite.at = Some(format!(
            "obj {} {} /ColorSpace /{name}",
            holder.num, holder.r#gen
        ));
        match rewrite.value(colors, &object, space) {
            Ok(new) => {
                if id.is_none() {
                    edits.insert(entry.clone(), Some(new));
                }
            }
            Err(kind) => out.refuse(
                code::NOT_READY,
                &kind,
                format!(
                    "obj {} {} /ColorSpace /{}",
                    entry.0.holder.num,
                    entry.0.holder.r#gen,
                    String::from_utf8_lossy(entry.1.as_bytes())
                ),
                Unit::Entry(entry.clone()),
            ),
        }
    }
    rewrite.at = None;
    rewrite.count(&mut out.work, limits.work)?;
    let mut versions =
        crate::spaces::Versions::build(colors, &mut rewrite, out, wanted, &spaces, &edits, limits)?;
    // Images: space objects of Indexed, Separation, DeviceN images go through the same
    // rewrite, so the shared-object checks below cover them. Shadings: space objects
    // through the rewrite before the image masks are numbered; new pieces numbered
    // after them.
    let mut shadings = crate::shadings::decide(
        doc,
        colors,
        out,
        &mut rewrite,
        (memory, limits.mesh_rounds, limits.work),
    )?;
    let mut images = crate::images::decide(doc, colors, out, &mut rewrite, memory)?;
    rewrite.count(&mut out.work, limits.work)?;
    shadings.number(&mut rewrite.next)?;
    edits.extend(versions.number(&mut rewrite.next));
    report.space_versions = versions.arrays.len();
    seeds
        .objects
        .extend(versions.settings.keys().map(|span| span.from.stream.id()));
    report.shadings += shadings.converted;
    report.shading_spaces += shadings.spaces;
    report.mesh_splits += shadings.splits;
    report.removed_refs += shadings.removed_refs;
    report.images += images.converted;
    report.image_spaces += images.spaces;
    for (mask, text) in std::mem::take(&mut images.notes) {
        report.warnings.push(Warning {
            code: code::CONTENT.to_string(),
            message: text,
            places: vec![format!("obj {} {}", mask.num, mask.r#gen)],
        });
    }
    let readings = std::mem::take(&mut rewrite.notes).into_iter();
    let readings = readings.map(|(message, places)| ((code::GS_READING, message), places));
    let decoded = std::mem::take(&mut images.decoded);
    for ((code, message), places) in decoded.into_iter().chain(readings) {
        report.warnings.push(Warning {
            code: code.to_string(),
            message,
            places: places.into_iter().collect(),
        });
    }
    report.removed_refs += images.removed_refs;
    inline_places(out, std::mem::take(&mut images.inline));
    seeds.objects.extend(rewrite.objects.keys().copied());
    seeds
        .objects
        .extend(images.edits.iter().map(|image| image.id));
    seeds
        .objects
        .extend(shadings.objects.iter().map(|(id, _)| *id));
    seeds
        .objects
        .extend(shadings.streams.iter().map(|stream| stream.id));
    report.removed_refs += rewrite.removed_refs;
    report.indexed_spaces += rewrite.indexed;
    report.pattern_spaces += rewrite.patterns;
    report.separation_spaces += rewrite.separations;
    report.device_n_spaces += rewrite.device_n;
    report.colorants += rewrite.colorants;
    for (_, sampled) in &rewrite.added {
        *report.functions.entry(sampled.size.clone()).or_default() += 1;
        if sampled.ceiling {
            report.functions_ceiling += 1;
        }
    }
    if !out.coarse.is_empty() {
        report.warnings.push(Warning {
            code: code::SAMPLED.to_string(),
            message: "tint function sampled at the node ceiling: its error can exceed half an \
                      8-bit step"
                .to_string(),
            places: out.coarse.iter().cloned().collect(),
        });
    }
    // New bytes of tables and functions — counted against `Limits::memory`.
    let table_bytes: usize = tables
        .iter()
        .flat_map(|used| used.results().iter().flatten())
        .map(Vec::len)
        .sum();
    let function_bytes: usize = rewrite.added.iter().map(|(_, s)| s.data.len()).sum();
    // DeviceN under `OPM 1`: numbers — after the new alternate functions; the bytes of insertions,
    // setting edits and two objects — counted against `Limits::memory`.
    prepared.devicen = devicen(doc, out, report, rewrite.next);
    let copies_next = rewrite.next + if prepared.devicen.is_some() { 2 } else { 0 };
    if let Some(dn) = &prepared.devicen {
        seeds
            .dicts
            .extend(dn.dicts.iter().map(|dict| (*dict, &b"ColorSpace"[..])));
        seeds.objects.extend(dn.settings.keys().map(SetKey::stream));
        seeds
            .objects
            .extend(dn.inserts.keys().map(|at| at.0.stream.id()));
    }
    let devicen_bytes: usize = prepared.devicen.as_ref().map_or(0, |dn| {
        let inserts: usize = dn.inserts.values().map(|(a, b)| a.len() + b.len()).sum();
        let settings: usize = dn.settings.values().map(|whole| whole.text.len()).sum();
        inserts + settings + 256 * (1 + dn.dicts.len())
    });
    prepared.bytes = prepared
        .bytes
        .saturating_add(table_bytes)
        .saturating_add(function_bytes)
        .saturating_add(versions.bytes)
        .saturating_add(devicen_bytes)
        .saturating_add(images.bytes)
        .saturating_add(shadings.bytes);
    if prepared.bytes > memory {
        return Err(Error::new(code::LIMIT, "memory limit exceeded"));
    }
    prepared.versions = versions;
    for (id, sampled) in std::mem::take(&mut rewrite.added) {
        let (dict, data) = sampled.stream().map_err(|e| {
            Error::new(
                code::NOT_READY,
                format!("tint function compression failed: {e}"),
            )
        })?;
        prepared.functions.push((id, dict, Bytes::from(data)));
    }
    // 1-bit masks of colour keys (T16): numbered after the new functions, added after them.
    prepared.functions.append(&mut images.masks);
    // New shading pieces: numbered after the masks, added after them.
    prepared.functions.append(&mut shadings.functions);
    prepared.images = images.edits;
    prepared.images.append(&mut shadings.streams);
    let mut objects = rewrite.objects;
    objects.extend(shadings.objects);
    for (pattern, (dict, name), value) in shadings.entries {
        let dict = match dict {
            EntryDict::Res(dict) => dict,
            // The subdictionary object is the place edited, whoever names it.
            EntryDict::Sub(id) => {
                seeds.objects.insert(id);
                prepared.sub_entries.insert((id, name), Some(value));
                continue;
            }
        };
        let category: &'static [u8] = if pattern { b"Pattern" } else { b"Shading" };
        seeds.dicts.insert((dict, category));
        let entries = if pattern {
            &mut prepared.patterns
        } else {
            &mut prepared.shading_entries
        };
        entries.insert((dict, name), Some(value));
    }
    let defaults: Vec<_> = out
        .defaults
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    // `/DefaultGray` entries removed by `gray: KOnly` (decision 3).
    let mut gray_removed: BTreeSet<ResEntry> = BTreeSet::new();
    for (entry, usage) in defaults {
        let Some(value) = usage.value.as_ref() else {
            continue;
        };
        // `gray: KOnly` (decision 3): the uses of a replaced `/DefaultGray` keep their
        // operators as DeviceGray, so the entry goes; seen by a mask (which keeps it) and by
        // a converted frame, the area would read it two ways. Seen only by masks: as at `OFF`
        // (decisions 1, 5).
        if usage.gray && !(usage.incomplete && !usage.converted) {
            if usage.incomplete {
                out.refuse(
                    code::CONTEXT,
                    "/DefaultGray under gray: KOnly in a partly converted area",
                    format!("obj {} {}", entry.0.holder.num, entry.0.holder.r#gen),
                    Unit::Entry(entry.clone()),
                );
                continue;
            }
            if contains_ref(value) {
                report.removed_refs += 1;
            }
            report.defaults_removed += 1;
            gray_removed.insert(entry.clone());
            edits.insert(entry, None);
            continue;
        }
        // The entry of the target model: `/DefaultCMYK`, `/DefaultGray`, `/DefaultRGB`.
        let own = entry.1.as_bytes() == model.default_name();
        if own && default_is_p(doc, colors, value) {
            continue;
        }
        if usage.incomplete {
            if own {
                let text = match model {
                    Model::Cmyk => "/DefaultCMYK other than destination in a partly converted area",
                    Model::Gray => "/DefaultGray other than destination in a partly converted area",
                    Model::Rgb => "/DefaultRGB other than destination in a partly converted area",
                };
                out.refuse(
                    code::CONTEXT,
                    text,
                    format!("obj {} {}", entry.0.holder.num, entry.0.holder.r#gen),
                    Unit::Entry(entry.clone()),
                );
            }
            continue;
        }
        if contains_ref(value) {
            report.removed_refs += 1;
        }
        report.defaults_removed += 1;
        edits.insert(entry, None);
    }
    seeds
        .dicts
        .extend(edits.keys().map(|(dict, _)| (*dict, &b"ColorSpace"[..])));
    // The Device space of the effective group under a convertible `/Default*` (Table 145: 'shall
    // be subject to remapping').
    let mut under: Vec<(String, Unit)> = Vec::new();
    for (entry, places) in &out.group_defaults {
        // A Device group under a `/DefaultGray` removed by `gray: KOnly` reads DeviceGray,
        // as the render in the mode (decision 3).
        if edits.get(entry).is_some_and(Option::is_none) && !gray_removed.contains(entry) {
            let unit = Unit::Entry(entry.clone());
            under.extend(places.iter().map(|place| (place.clone(), unit.clone())));
        }
    }
    for (place, unit) in under {
        out.refuse(code::NOT_READY, "group /CS under /Default*", place, unit);
    }
    // Streams with content edits, inline images included.
    for (key, place) in &out.places {
        if place.results().iter().next().is_some_and(Option::is_some) {
            seeds.objects.insert(key.stream());
        }
    }
    prepared.copies = crate::copies::plan_named(doc, out, seeds, copies_next, limits.work)?;
    report.copies = prepared.copies.route.len();
    report.copy_kinds = prepared.copies.kinds.clone();
    prepared.resources = edits;
    prepared.objects = objects;
    Ok(())
}

/// Inline images (step 1.2): one written result per span across calls, else `transform.context`;
/// a new text becomes a place edit of the whole span (a stream a mask shares is copied).
///
fn inline_places(out: &mut Collected, inline: Vec<(Span, Option<Vec<u8>>, String)>) {
    type Calls = (BTreeSet<Option<Vec<u8>>>, BTreeSet<String>);
    let mut spans: BTreeMap<SetKey, Calls> = BTreeMap::new();
    for (span, text, place) in inline {
        let calls = spans.entry(SetKey(span)).or_default();
        calls.0.insert(text);
        calls.1.insert(place);
    }
    for (key, (texts, places)) in spans {
        if texts.len() > 1 {
            for place in places {
                out.refuse(
                    code::CONTEXT,
                    "inline image in different contexts",
                    place,
                    Unit::Stream(key.stream()),
                );
            }
            continue;
        }
        let Some(Some(text)) = texts.into_iter().next() else {
            continue;
        };
        out.places.insert(
            key,
            Place {
                painted: BTreeSet::from([Some(Edit::Replace(text))]),
                ..Place::new(b"BI", &[])
            },
        );
    }
}

pub(crate) fn default_is_p(doc: &Document, colors: &mut Colors<'_>, value: &Object) -> bool {
    let value = resolve(doc, value).ok().flatten().unwrap_or(Object::Null);
    let Object::Array(items) = value else {
        return false;
    };
    items.first().and_then(Object::as_name) == Some(&b"ICCBased"[..])
        && items
            .get(1)
            .and_then(Object::as_ref_id)
            .is_some_and(|id| colors.icc_is_p(id))
}

const CALLS_DIFFER: &str = "different results across calls";

/// A refusal by the seniority of codes; places — in ascending order.
/// The refusing codes by seniority: first what the caller's confirmation does not lift.
///
const SENIORITY: [&str; 9] = [
    code::LIMIT,
    code::NOT_READY,
    // Images (P2): not lifted by the caller's confirmation either.
    code::IMAGE_ENCODE,
    code::MATTE,
    code::COLOR_KEY,
    code::CLAIM,
    code::CONTEXT,
    code::INTENT_MISMATCH,
    // Groups at `blend: None` and T6 (a) at `Keep`.
    code::GROUP_SPACE,
];

/// Refusals the key lifted: (code, kind) → the units left as written and the places.
type Lifted = BTreeMap<(&'static str, String), (BTreeSet<Unit>, BTreeSet<String>)>;

/// Units in a message: `obj N G`, `page N`, joined by `, `.
fn units_text(units: &BTreeSet<Unit>) -> String {
    let texts: Vec<String> = units.iter().map(ToString::to_string).collect();
    texts.join(", ")
}

/// One repeat under the key: a class N refusal, or one whose units are all kept already,
/// refuses the run by seniority as without the key; every other refusal is lifted, its units
/// join the kept set, as do the streams that looked up a kept entry. `Ok(true)`: the set grew,
/// the pass runs again.
fn lift(
    out: &Collected,
    unconverted: &mut Unconverted,
    lifted: &mut Lifted,
) -> Result<bool, Error> {
    let mut stays = Collected::default();
    let mut grown: BTreeSet<Unit> = BTreeSet::new();
    for code in SENIORITY {
        let Some(kinds) = out.refusals.get(code) else {
            continue;
        };
        for (kind, places) in kinds {
            let units = out
                .units
                .get(code)
                .and_then(|by_kind| by_kind.get(kind))
                .cloned()
                .unwrap_or_default();
            let new: BTreeSet<Unit> = units
                .iter()
                .filter(|unit| !unconverted.has(unit))
                .cloned()
                .collect();
            if units.is_empty() || units.contains(&Unit::None) || new.is_empty() {
                stays
                    .refusals
                    .entry(code)
                    .or_default()
                    .insert(kind.clone(), places.clone());
                continue;
            }
            let (kept, at) = lifted.entry((code, kind.clone())).or_default();
            kept.extend(new.iter().cloned());
            at.extend(places.iter().cloned());
            grown.extend(new);
        }
    }
    refusal(&stays)?;
    grown.extend(
        out.pulled
            .iter()
            .filter(|unit| !unconverted.has(unit))
            .cloned(),
    );
    if grown.is_empty() {
        return Ok(false);
    }
    unconverted.units.extend(grown);
    Ok(true)
}

fn refusal(out: &Collected) -> Result<(), Error> {
    for code in SENIORITY {
        let Some(kinds) = out.refusals.get(code) else {
            continue;
        };
        let names: Vec<&str> = kinds.keys().map(String::as_str).collect();
        let message = match code {
            code::NOT_READY => format!("not supported yet: {}", names.join("; ")),
            _ => names.join("; "),
        };
        let places = kinds.values().flatten().cloned();
        return Err(Error::new(code, message).with_places(places));
    }
    Ok(())
}

/// Streams without calls (T9), annotation entries (item 9) and what nothing paints. `pages`: the
/// signature of each page's `/Default*`.
#[allow(clippy::too_many_arguments)]
fn uncalled<'d>(
    doc: &'d Document,
    interpreter: &Interpreter<'d>,
    colors: &mut Colors<'d>,
    out: &mut Collected,
    report: &mut Report,
    limits: &Limits,
    signatures: &crate::calls::Signatures,
    pages: &[usize],
    naming: crate::calls::Naming<'_>,
) -> Result<(), Error> {
    let relative = Name::new(&b"RelativeColorimetric"[..]);
    let mut done: BTreeSet<ObjId> = BTreeSet::new();
    // One set of walks for all roots: a form shared by many roots is walked once.
    let mut seen = lexical::Seen::default();
    // Streams without calls by pages with a signature of the page's `/Default*`: a stream reachable
    // from two pages with different `/Default*` — `transform.context` (T9).
    let mut by_page: Vec<PageStreams> = Vec::new();
    let mut unentered: BTreeSet<ObjId> = BTreeSet::new();
    let mut lost: BTreeSet<crate::pass::ValueAt> = BTreeSet::new();
    let mut shown_on: BTreeMap<ObjId, BTreeSet<usize>> = BTreeMap::new();
    for (number, signature) in (1..=doc.page_count()).zip(pages) {
        let Some(page) = doc.page(number) else {
            continue;
        };
        let page = page?;
        let mut own: BTreeSet<ObjId> = BTreeSet::new();
        let a = &mut report.annotation_entries;
        let views = crate::calls::views(doc, &page, &mut |dict| {
            a.da += usize::from(dict.get(b"DA").is_some());
            a.mk += usize::from(dict.get(b"MK").is_some());
            a.c += usize::from(dict.get(b"C").is_some());
            a.ic += usize::from(dict.get(b"IC").is_some());
            crate::calls::icons(doc, dict, &mut own);
        })?;
        let current = views.iter().filter(|view| view.current);
        let current = current.filter(|view| !out.entered.contains(&view.id));
        for view in current {
            own.insert(view.id);
            if crate::calls::left_out(doc, out, view) {
                lost.insert((view.id, Vec::new()));
            }
        }
        for id in &own {
            shown_on.entry(*id).or_default().insert(*signature);
        }
        unentered.append(&mut own);
        let streams = views
            .iter()
            .filter(|view| !view.current)
            .map(|view| (view.kind, view.id))
            .collect();
        by_page.push((*signature, !page_defaults(&page).is_empty(), streams));
    }
    let mut keys: BTreeMap<ObjId, BTreeSet<usize>> = BTreeMap::new();
    for (signature, _, streams) in &by_page {
        for (_, id) in streams {
            keys.entry(*id).or_default().insert(*signature);
        }
    }
    out.lost.append(&mut lost);
    out.keep_unread();
    // First what the pages call: a walk of what no page shows does not take its forms from it.
    let forms: Vec<(ObjId, BTreeSet<usize>)> = out
        .shown
        .iter()
        .filter(|(id, _)| out.unread(**id) && lexical::is_form(doc, **id))
        .map(|(id, signatures)| (*id, signatures.clone()))
        .collect();
    out.walk_shown = true;
    for (id, on) in &forms {
        crate::calls::walk(
            doc, colors, out, report, limits, &mut seen, signatures, *id, on,
        );
    }
    out.walk_shown = false;
    for (signature, defaults, streams) in by_page {
        out.signature = signature;
        for (kind, id) in streams {
            if out.entered.contains(&id) || !done.insert(id) {
                continue;
            }
            if naming.held.contains(&id) {
                continue;
            }
            let before = out.refused;
            if keys.get(&id).is_some_and(|k| k.len() > 1) {
                out.refuse(
                    code::CONTEXT,
                    "uncalled stream under different /Default*",
                    format!("obj {} {}", id.num, id.r#gen),
                    Unit::Stream(id),
                );
                out.root(id, before, true);
                continue;
            }
            let u = &mut report.uncalled;
            match kind {
                "unp" => u.non_printing += 1,
                "down" => u.down += 1,
                "roll" => u.rollover += 1,
                _ => u.unselected += 1,
            }
            let answer = lexical::walk(
                doc,
                colors,
                out,
                id,
                relative.clone(),
                lexical::Caller::initial(colors.target.model),
                // The T6 (a) chain — of the walk groups.
                None,
                defaults,
                0,
                limits,
                &mut seen,
            );
            out.root(id, before, answer.refused);
        }
    }
    crate::calls::Calls {
        doc,
        interpreter,
        colors,
        out,
        report,
        limits,
        walked: forms.into_iter().map(|(id, _)| id).collect(),
        seen: &mut seen,
        signatures,
        unentered,
        shown_on,
        dicts: BTreeSet::new(),
        templates: BTreeSet::new(),
        naming,
        share: (u64::MAX, false),
        fonts: BTreeMap::new(),
    }
    .finish(pages)
}

/// The signature of a page's `/Default*`, whether it has any, and its streams without calls with
/// their kind.
type PageStreams = (usize, bool, Vec<(&'static str, ObjId)>);

/// The signature of the page resources' `/Default*` (name and value); empty — there are none.
fn page_defaults(page: &Page<'_>) -> Vec<String> {
    page.resources()
        .entries(Category::ColorSpace)
        .map(|read| {
            read.value
                .iter()
                .filter(|(name, _)| name.as_bytes().starts_with(b"Default"))
                .map(|(name, value)| format!("{name:?}={:?}", value.object()))
                .collect()
        })
        .unwrap_or_default()
}

fn need_appearances(doc: &Document) -> bool {
    doc.catalog()
        .get(b"AcroForm")
        .and_then(|form| resolve_dict(doc, form).ok().flatten())
        .and_then(|form| form.get(b"NeedAppearances").cloned())
        .and_then(|value| resolve(doc, &value).ok().flatten())
        .is_some_and(|value| value == Object::Bool(true))
}

/// Output intent (T10).
fn output_intent(
    doc: &Document,
    colors: &mut Colors<'_>,
    target: &ColorTarget,
    out: &mut Collected,
    prepared: &mut Prepared,
    report: &mut Report,
) -> Result<(), Error> {
    let intents = doc.output_intents()?.value;
    let mut differing: Vec<String> = Vec::new();
    for intent in &intents {
        if let Some(id) = intent.profile
            && !colors.is_p_id(id)
        {
            differing.push(format!("OutputIntents profile obj {} {}", id.num, id.r#gen));
        }
    }
    // Page intents (PDF 2.0, §14.11.5): a profile ≠ P — the same as for the catalog.
    for number in 1..=doc.page_count() {
        let Some(Ok(page)) = doc.page(number) else {
            continue;
        };
        let Some(Object::Array(items)) = page
            .dict()
            .get(b"OutputIntents")
            .and_then(|list| resolve(doc, list).ok().flatten())
        else {
            continue;
        };
        for item in &items {
            if let Some(intent) = resolve_dict(doc, item).ok().flatten()
                && let Some(id) = intent.get(b"DestOutputProfile").and_then(Object::as_ref_id)
                && !colors.is_p_id(id)
            {
                differing.push(format!(
                    "page {number} OutputIntents profile obj {} {}",
                    id.num, id.r#gen
                ));
            }
        }
    }
    match &target.output_intent {
        None => {
            for place in differing {
                out.refuse(
                    code::INTENT_MISMATCH,
                    "output intent profile differs from destination",
                    place,
                    Unit::None,
                );
            }
        }
        Some(OutputIntentRule::Drop) => {
            let mut pages = Vec::new();
            let mut removed = intents.len();
            for number in 1..=doc.page_count() {
                if let Some(Ok(page)) = doc.page(number)
                    && let Some(list) = page.dict().get(b"OutputIntents")
                {
                    pages.push(number);
                    removed += resolve(doc, list)
                        .ok()
                        .flatten()
                        .and_then(|l| match l {
                            Object::Array(items) => Some(items.len()),
                            _ => None,
                        })
                        .unwrap_or(1);
                }
            }
            if doc.catalog().get(b"OutputIntents").is_some() || !pages.is_empty() {
                // Empty arrays: `Drop` removes no intent, the claim is false already
                // on input.
                if removed > 0 {
                    drop_claims(doc, target, &intents, out, report);
                }
                report.removed_refs += removed;
                prepared.drop_intents = Some(pages);
            }
        }
    }
    Ok(())
}

/// Held by T2, T3, T5 of `tests/claims.rs` (`GUARDED_PARTS`).
///
///
///
///
///
const GUARDED: [&Part; 15] = [
    &ifpdf_pdfx::X4,
    &ifpdf_pdfx::X4p,
    &ifpdf_pdfa::A1B,
    &ifpdf_pdfa::A1A,
    &ifpdf_pdfa::A2B,
    &ifpdf_pdfa::A2A,
    &ifpdf_pdfa::A2U,
    &ifpdf_pdfa::A3B,
    &ifpdf_pdfa::A3A,
    &ifpdf_pdfa::A3U,
    &ifpdf_pdfx::X1_2001,
    &ifpdf_pdfx::X1a2001,
    &ifpdf_pdfx::X3_2002,
    &ifpdf_pdfx::X1a2003,
    &ifpdf_pdfx::X3_2003,
];

/// Parts that the guard removes only if the catalog's `/OutputIntents` holds exactly one
/// intent `/S /GTS_PDFX` (ISO 15930-7 §6.4.2.1): otherwise `pdfx.oi.count` is violated already on
/// input, and the edit gives no new violation. The old PDF/X parts ask the same (ISO 15930-1
/// §6.3.2, 15930-3 and 15930-4 §6.2.2, 15930-6 §6.2.2).
const ONE_GTS_PDFX: [&Part; 7] = [
    &ifpdf_pdfx::X4,
    &ifpdf_pdfx::X4p,
    &ifpdf_pdfx::X1_2001,
    &ifpdf_pdfx::X1a2001,
    &ifpdf_pdfx::X3_2002,
    &ifpdf_pdfx::X1a2003,
    &ifpdf_pdfx::X3_2003,
];

/// A file's claim: the place in a refusal or warning and the part; `None` — unrecognized (the guard
/// does not see it and will not remove it).
struct Found {
    place: String,
    part: Option<&'static Part>,
}

/// PDF/X and PDF/A claims at `Drop` that removes intents: without confirmation — the refusal
/// `transform.claim`; with it — a warning if the guard will remove each claim, otherwise
/// `transform.not_ready` with the places of such claims only.
fn drop_claims(
    doc: &Document,
    target: &ColorTarget,
    intents: &[ifpdf_model::OutputIntent],
    out: &mut Collected,
    report: &mut Report,
) {
    let Ok(found) = claims(doc) else {
        out.refuse(
            code::NOT_READY,
            "output intent Drop with claims that cannot be identified",
            "Catalog".to_string(),
            Unit::None,
        );
        return;
    };
    if found.is_empty() {
        return;
    }
    if !target.claims_guarded {
        for claim in found {
            out.refuse(
                code::CLAIM,
                "output intent Drop with a PDF/X or PDF/A claim: write through the conformance guard and set claims_guarded",
                claim.place, Unit::None
            );
        }
        return;
    }
    // The count is as for `pdfx.oi.count`: by array elements, references resolved, repeats are not
    // collapsed (`Document::output_intents`).
    let gts = intents
        .iter()
        .filter(|intent| {
            intent
                .subtype
                .as_ref()
                .is_some_and(|name| name.as_bytes() == b"GTS_PDFX")
        })
        .count();
    let mut refused = false;
    for claim in &found {
        let Some(part) = claim
            .part
            .filter(|part| GUARDED.iter().any(|g| **g == **part))
        else {
            out.refuse(
                code::NOT_READY,
                "output intent Drop with a claim the conformance guard cannot drop yet",
                claim.place.clone(),
                Unit::None,
            );
            refused = true;
            continue;
        };
        if gts != 1 && ONE_GTS_PDFX.iter().any(|p| **p == *part) {
            out.refuse(
                code::NOT_READY,
                "output intent Drop with a PDF/X claim already broken by its output intents: the conformance guard keeps it",
                claim.place.clone(), Unit::None
            );
            refused = true;
        }
    }
    if !refused {
        let places: BTreeSet<String> = found.into_iter().map(|claim| claim.place).collect();
        report.warnings.push(Warning {
            code: code::CLAIM.to_string(),
            message: "output intent dropped: these claims become false; the conformance guard must drop them".to_string(),
            places: places.into_iter().collect(),
        });
    }
}

/// File claims: recognized — `identify` of the PDF/X and PDF/A sets with `Limits::default()`, the
/// place `<part> /Info` or `<part> XMP`; unrecognized PDF/X — notes `pdfx.id.unknown` (the place
/// is the note's text); unrecognized PDF/A — the property `pdfaid:part` in the catalog XMP without
/// a recognized PDF/A claim, the place `XMP pdfaid:part`.
fn claims(doc: &Document) -> Result<Vec<Found>, ifpdf_conform::Error> {
    use ifpdf_conform::RuleSet;
    let limits = ifpdf_conform::Limits::default();
    let pdfx = ifpdf_pdfx::SET.identify(doc, &limits)?;
    let pdfa = ifpdf_pdfa::SET.identify(doc, &limits)?;
    let unknown_pdfa = pdfa.claims.is_empty() && pdfaid_part(doc);
    let mut found: Vec<Found> = pdfx
        .claims
        .iter()
        .chain(&pdfa.claims)
        .map(|claim| {
            let carrier = match claim.carrier {
                ifpdf_conform::Carrier::Info => "/Info",
                ifpdf_conform::Carrier::Xmp => "XMP",
            };
            Found {
                place: format!("{} {carrier}", claim.part.name),
                part: Some(claim.part),
            }
        })
        .collect();
    found.extend(
        pdfx.notes
            .into_iter()
            .filter(|note| note.code == "pdfx.id.unknown")
            .map(|note| Found {
                place: note.text,
                part: None,
            }),
    );
    if unknown_pdfa {
        found.push(Found {
            place: "XMP pdfaid:part".to_string(),
            part: None,
        });
    }
    Ok(found)
}

/// Whether the catalog XMP has the property `part` of the namespace `pdfaid` (a namespace
/// declaration without the property is not a claim).
fn pdfaid_part(doc: &Document) -> bool {
    doc.catalog()
        .get(b"Metadata")
        .and_then(Object::as_ref_id)
        .and_then(|id| crate::pass::decoded(doc, id))
        .and_then(|bytes| ifpdf_xmp::parse(&bytes).ok())
        .is_some_and(|packet| packet.get(ifpdf_pdfa::PDFAID, "part").is_some())
}

/// The dictionary of an entry's value, for editing.
fn dict_mut(put: &mut Put) -> Option<&mut Dict> {
    match put {
        Put::Object(Object::Dict(dict)) => Some(dict),
        Put::Stream { dict, .. } => Some(dict),
        Put::Object(_) => None,
    }
}

/// Editing a nested direct dictionary by a key path.
fn modify(dict: &mut Dict, path: &[&[u8]], f: &dyn Fn(&mut Dict)) {
    let Some((first, rest)) = path.split_first() else {
        f(dict);
        return;
    };
    let Some(mut child) = dict.get(first).and_then(Object::as_dict).cloned() else {
        return;
    };
    modify(&mut child, rest, f);
    dict.insert(Name::new(*first), Object::Dict(child));
}

fn apply_entries(dict: &mut Dict, entries: &[(Name, Option<Object>)]) {
    for (name, value) in entries {
        match value {
            Some(value) => {
                dict.insert(name.clone(), value.clone());
            }
            None => {
                dict.remove(name.as_bytes());
            }
        }
    }
}

/// Entries of `category` (`/ColorSpace`, `/Pattern`, `/Shading`) of resource
/// dictionaries, in the transaction `edit` before the stream edits.
fn write_resources(
    edit: &mut PageEdit<'_>,
    category: &[u8],
    resources: &BTreeMap<ResEntry, Option<Object>>,
) -> Result<(), ifpdf_model::Error> {
    let mut by: BTreeMap<ResDict, Vec<(Name, Option<Object>)>> = BTreeMap::new();
    for ((dict, name), value) in resources {
        by.entry(*dict)
            .or_default()
            .push((name.clone(), value.clone()));
    }
    for (dict, entries) in by {
        let Some(parsed) = edit.batch().get(dict.holder)? else {
            continue;
        };
        let holder = match &parsed.body {
            Body::Object(Object::Dict(d)) => d.clone(),
            Body::Stream(s) => s.dict.clone(),
            Body::Object(_) => continue,
        };
        let resources_path: &[&[u8]] = if dict.indirect { &[] } else { &[b"Resources"] };
        let res = if dict.indirect {
            Some(holder)
        } else {
            holder.get(b"Resources").and_then(Object::as_dict).cloned()
        };
        let Some(res) = res else {
            continue;
        };
        match res.get(category) {
            Some(Object::Ref(id)) => {
                let id = *id;
                edit.batch().edit(id, |put| {
                    if let Some(d) = dict_mut(put) {
                        apply_entries(d, &entries);
                    }
                    Ok(())
                })?;
            }
            Some(Object::Dict(_)) => {
                let mut path: Vec<&[u8]> = resources_path.to_vec();
                path.push(category);
                edit.batch().edit(dict.holder, |put| {
                    if let Some(d) = dict_mut(put) {
                        modify(d, &path, &|cs| apply_entries(cs, &entries));
                    }
                    Ok(())
                })?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Entries of indirect `/Pattern` and `/Shading` subdictionaries, written in the
/// subdictionary objects.
fn write_sub_entries(
    edit: &mut PageEdit<'_>,
    entries: &BTreeMap<(ObjId, Name), Option<Object>>,
) -> Result<(), ifpdf_model::Error> {
    let mut by: BTreeMap<ObjId, Vec<(Name, Option<Object>)>> = BTreeMap::new();
    for ((id, name), value) in entries {
        by.entry(*id)
            .or_default()
            .push((name.clone(), value.clone()));
    }
    for (id, entries) in by {
        edit.batch().edit(id, |put| {
            if let Some(d) = dict_mut(put) {
                apply_entries(d, &entries);
            }
            Ok(())
        })?;
    }
    Ok(())
}

/// `/CS` of groups at `Replace`: with a single `/ColorSpace`, `/CS` is written and `/ColorSpace`
/// is removed; a direct `/Group` — an edit of the page or form dictionary, an indirect one — in
/// place.
fn write_groups(
    edit: &mut PageEdit<'_>,
    groups: &BTreeSet<GroupAt>,
    cs: &Name,
) -> Result<(), ifpdf_model::Error> {
    let set = |group: &mut Dict| {
        if group.get(b"CS").is_none() {
            group.remove(b"ColorSpace");
        }
        group.insert(Name::new(b"CS"), Object::Name(cs.clone()));
    };
    for &(holder, indirect) in groups {
        edit.batch().edit(holder, |put| {
            if let Some(d) = dict_mut(put) {
                if indirect {
                    set(d);
                } else {
                    modify(d, &[b"Group"], &set);
                }
            }
            Ok(())
        })?;
    }
    Ok(())
}

/// The DeviceN name in the dictionaries `dn.dicts`: an indirect `/ColorSpace` — edited in place, a
/// direct one — an edit of the holder; with no `/ColorSpace` (or `/Resources`) — a new dictionary.
///
fn write_devicen(edit: &mut PageEdit<'_>, dn: &DeviceN) -> Result<(), ifpdf_model::Error> {
    let entry = [(dn.name.clone(), Some(Object::Ref(dn.array)))];
    for dict in &dn.dicts {
        let Some(parsed) = edit.batch().get(dict.holder)? else {
            continue;
        };
        let holder = match &parsed.body {
            Body::Object(Object::Dict(d)) => d.clone(),
            Body::Stream(s) => s.dict.clone(),
            Body::Object(_) => continue,
        };
        let res = if dict.indirect {
            Some(holder)
        } else {
            holder.get(b"Resources").and_then(Object::as_dict).cloned()
        };
        if let Some(Object::Ref(id)) = res.as_ref().and_then(|r| r.get(b"ColorSpace")) {
            let id = *id;
            edit.batch().edit(id, |put| {
                if let Some(d) = dict_mut(put) {
                    apply_entries(d, &entry);
                }
                Ok(())
            })?;
            continue;
        }
        let indirect = dict.indirect;
        edit.batch().edit(dict.holder, |put| {
            let Some(d) = dict_mut(put) else {
                return Ok(());
            };
            let with_cs = |res: &mut Dict| {
                let mut cs = res
                    .get(b"ColorSpace")
                    .and_then(Object::as_dict)
                    .cloned()
                    .unwrap_or_default();
                apply_entries(&mut cs, &entry);
                res.insert(Name::new(&b"ColorSpace"[..]), Object::Dict(cs));
            };
            if indirect {
                with_cs(d);
            } else {
                let mut res = d
                    .get(b"Resources")
                    .and_then(Object::as_dict)
                    .cloned()
                    .unwrap_or_default();
                with_cs(&mut res);
                d.insert(Name::new(&b"Resources"[..]), Object::Dict(res));
            }
            Ok(())
        })?;
    }
    Ok(())
}

/// The `/ColorSpace` names of the resource dictionary `dict` (for the DeviceN name).
pub(crate) fn colorspace_names(doc: &Document, dict: ResDict) -> BTreeSet<Vec<u8>> {
    let holder = resolve_dict(doc, &Object::Ref(dict.holder)).ok().flatten();
    let res = if dict.indirect {
        holder
    } else {
        holder
            .and_then(|h| h.get(b"Resources").cloned())
            .and_then(|r| resolve_dict(doc, &r).ok().flatten())
    };
    res.and_then(|r| r.get(b"ColorSpace").cloned())
        .and_then(|cs| resolve_dict(doc, &cs).ok().flatten())
        .map(|cs| cs.iter().map(|(k, _)| k.as_bytes().to_vec()).collect())
        .unwrap_or_default()
}

/// The four numbers of a written DeviceCMYK of the place (T15): the numbers of the edit in order.
fn edit_numbers(edit: &Edit) -> Option<String> {
    let (Edit::Replace(bytes) | Edit::Insert(bytes)) = edit;
    let text = String::from_utf8_lossy(bytes);
    let numbers: Vec<&str> = text
        .split_ascii_whitespace()
        .filter(|t| t.parse::<f64>().is_ok())
        .collect();
    (numbers.len() == 4).then(|| numbers.join(" "))
}

/// The four operands of a setting that is written as it stands.
fn own_numbers(operands: &[Object]) -> Option<String> {
    let numbers: Option<Vec<String>> = operands
        .iter()
        .map(|o| crate::entries::number(o).map(crate::numbers::operand))
        .collect();
    numbers.filter(|n| n.len() == 4).map(|n| n.join(" "))
}

/// Whether the setting `key`, painted with under the rule, is written in DeviceN itself.
pub(crate) fn in_place(out: &Collected, key: &SetKey, use_: &DnUse) -> bool {
    let Some(fill) = out.places.get(key).map(Place::fill) else {
        return false;
    };
    let mut under = use_.wraps.iter().map(|(_, _, dict)| dict);
    let first = under.next();
    let one_dict = first.is_some() && under.all(|dict| Some(dict) == first);
    // The wrapper's position was reached by another path too (another setting of the caller, a
    // painting without a wrapper): the wrapper in a shared stream would give it these numbers.
    // A wrapper inside gives the source colour back before the path is painted.
    //
    let shared = |(before, _, _): &(PosKey, PosKey, Option<ResDict>)| {
        let stream = before.0.stream.id();
        out.dn_paths.get(&(*before, fill)) == Some(&DnPath::Many)
            || out.dn_nested.contains(&(*before, fill))
            || stream != key.stream() && out.walk_streams.contains(&stream)
    };
    out.dn_marks.contains(key)
        || one_dict && !out.dn_plain.contains(key) && !out.dn_blocked.contains(key)
        || use_.wraps.iter().any(shared)
}

/// The four numbers of the written DeviceCMYK of a setting.
fn written_numbers(out: &Collected, key: &SetKey) -> Option<String> {
    let place = out.places.get(key)?;
    match place.results().iter().next()? {
        Some(edit) => edit_numbers(edit),
        // The operator keeps its numbers: an ICCBased that is P only by `override_embedded`.
        None => own_numbers(&place.operands),
    }
}

/// Whether [`devicen`] refuses nothing that the walk of a try marked: a try that it would refuse
/// is left as written, not the file stopped. `masks`: the dictionaries of soft masks.
pub(crate) fn devicen_fits(own: &Collected, masks: &BTreeSet<ResDict>) -> bool {
    let fits = |key: &SetKey| {
        written_numbers(own, key).is_some() && own.places.get(key).is_some_and(|p| !p.foreign)
    };
    let covers = |key: &SetKey| {
        // Its zeros cover for every caller.
        !own.dn_own.contains(key)
    };
    let named = |key: &SetKey| {
        let dicts = own.places.get(key).map(|place| place.dicts.as_slice());
        dicts.is_some_and(|dicts| {
            let shared = |dict: &Option<ResDict>| dict.is_none_or(|dict| masks.contains(&dict));
            !dicts.is_empty() && !dicts.iter().any(shared)
        })
    };
    own.dn_marks
        .iter()
        .all(|key| fits(key) && covers(key) && named(key))
        && (own.dn_pairs.iter()).all(|(key, before)| !own.dn_marks.contains(before) || fits(key))
}

/// DeviceN under `OPM 1` at `Visible`: the name is the smallest `/DN<n>` that is not looked up by
/// the interpreter and is free in all the dictionaries that get it. A setting is written in DeviceN
/// itself, in place, if all its paintings are under the rule and after it, until the next setting
/// of the channel's space, there is no channel `sc`/`scn`, no `Do` of a form and no Type 3 text; or
/// if a wrapper cannot carry its colour: the walk of a stream without calls marked it, another
/// colour reaches a wrapper's position, or a walk read the stream of a wrapper. Otherwise —
/// wrappers. An `sc` after a setting in place is written with `k` (D2).
fn devicen(doc: &Document, out: &mut Collected, report: &mut Report, next: u32) -> Option<DeviceN> {
    let mut uses = std::mem::take(&mut out.dn);
    for key in std::mem::take(&mut out.dn_marks) {
        uses.entry(key).or_default().whole = true;
    }
    if uses.is_empty() {
        return None;
    }
    for (key, use_) in &mut uses {
        use_.whole |= in_place(out, key, use_);
    }
    // The dictionaries that get the name: those in force at a setting in place, else at the
    // paintings; and the streams that look it up.
    let mut dicts: BTreeSet<ResDict> = BTreeSet::new();
    let mut streams: BTreeSet<ObjId> = BTreeSet::new();
    let mut refused: BTreeSet<SetKey> = BTreeSet::new();
    let mut foreign: Vec<SetKey> = Vec::new();
    for (key, use_) in &uses {
        let place = out.places.get(key);
        let mut named: Vec<Option<ResDict>> = Vec::new();
        if use_.whole {
            named.extend(place.into_iter().flat_map(|place| &place.dicts));
            streams.insert(key.stream());
        } else {
            for (before, after, dict) in &use_.wraps {
                named.push(*dict);
                if before.0.stream.id() == key.stream() {
                    let none = place.is_some_and(|place| place.dicts.contains(&None));
                    named.extend(none.then_some(None));
                }
                streams.insert(before.0.stream.id());
                streams.insert(after.0.stream.id());
            }
        }
        if named.contains(&None) || named.is_empty() {
            refused.insert(*key);
        }
        dicts.extend(named.into_iter().flatten());
        // Nor does DeviceN serve a call in DeviceCMYK whose zeros leave what lies beneath.
        if place.is_some_and(|place| place.foreign) || out.dn_own.contains(key) {
            foreign.push(*key);
        }
    }
    for dict in &dicts {
        let place = format!("obj {} {}", dict.holder.num, dict.holder.r#gen);
        if out.mask_dicts.contains(dict) {
            // T4: the streams of the wrappers.
            out.refuse_all(
                code::NOT_READY,
                DEVICEN,
                [place],
                streams.iter().map(|id| Unit::Stream(*id)),
            );
        }
    }
    let mut taken = out.cs_names.clone();
    for dict in &dicts {
        taken.extend(colorspace_names(doc, *dict));
    }
    let name = (0u32..)
        .map(|n| format!("DN{n}").into_bytes())
        .find(|n| !taken.contains(n))
        .unwrap_or_default();
    let token = String::from_utf8_lossy(&name).into_owned();
    let mut dn = DeviceN {
        function: ObjId::new(next, 0),
        array: ObjId::new(next + 1, 0),
        name: Name::new(&name[..]),
        dicts,
        settings: BTreeMap::new(),
        inserts: BTreeMap::new(),
    };
    for (key, use_) in &uses {
        let Some(fill) = out.places.get(key).map(Place::fill) else {
            continue;
        };
        let Some(numbers) = written_numbers(out, key) else {
            refused.insert(*key);
            continue;
        };
        let (cs, scn, k) = if fill {
            ("cs", "scn", "k")
        } else {
            ("CS", "SCN", "K")
        };
        let set = format!("/{token} {cs} {numbers} {scn}");
        if use_.whole {
            let text = set.into_bytes();
            dn.settings.insert(*key, Whole { text, named: true });
            report.devicen_settings += 1;
            continue;
        }
        for (before, after, _) in &use_.wraps {
            let back = format!(" {numbers} {k} ");
            dn.inserts.entry(*after).or_default().0.extend(back.bytes());
            let wrap = format!(" {set} ");
            dn.inserts
                .entry(*before)
                .or_default()
                .1
                .extend(wrap.bytes());
            report.devicen += 1;
        }
    }
    // `sc` and `scn` that can follow a setting in place in its space (Table 73): `k` leaves DeviceN,
    // and what follows is in DeviceCMYK again.
    for (key, before) in std::mem::take(&mut out.dn_pairs) {
        let whole = |key: &SetKey| uses.get(key).is_some_and(|use_| use_.whole);
        if !whole(&before) || dn.settings.contains_key(&key) {
            continue;
        }
        let Some(numbers) = written_numbers(out, &key) else {
            refused.insert(key);
            continue;
        };
        let place = out.places.get(&key);
        let k = if place.is_some_and(Place::fill) {
            "k"
        } else {
            "K"
        };
        let text = format!("{numbers} {k}").into_bytes();
        dn.settings.insert(key, Whole { text, named: false });
        if place.is_some_and(|place| place.foreign) {
            foreign.push(key);
        }
    }
    for key in refused {
        out.refuse(
            code::NOT_READY,
            DEVICEN,
            place_of(&key.0),
            Unit::Stream(key.stream()),
        );
    }
    // A call in a space that stays has numbers of its own there.
    for key in foreign {
        out.refuse(
            code::CONTEXT,
            CALLS_DIFFER,
            place_of(&key.0),
            Unit::Stream(key.stream()),
        );
    }
    report.devicen_dicts = dn.dicts.len();
    Some(dn)
}

fn drop_output_intents(edit: &mut PageEdit<'_>, pages: &[usize]) -> Result<(), ifpdf_model::Error> {
    if let Some(root) = edit.batch().store().root() {
        edit.batch().edit(root, |put| {
            if let Some(d) = dict_mut(put) {
                d.remove(b"OutputIntents");
            }
            Ok(())
        })?;
    }
    for page in pages {
        let id = edit.page_id(*page)?;
        edit.batch().edit(id, |put| {
            if let Some(d) = dict_mut(put) {
                d.remove(b"OutputIntents");
            }
            Ok(())
        })?;
    }
    Ok(())
}

/// The damaged profiles of the options, read or not, each once by its first place, in the words of
/// the drawing.
fn damaged_sources(target: &ColorTarget) -> Vec<Warning> {
    let sources = &target.sources;
    let slots = [
        ("output", &target.destination),
        ("DeviceCMYK", &sources.cmyk),
        ("DeviceRGB", &sources.rgb),
        ("DeviceGray", &sources.gray),
    ];
    let mut told: Vec<&[u8]> = Vec::new();
    let mut found = Vec::new();
    for (slot, bytes) in slots {
        let Some(damage) = ifpdf_icc::damage(bytes) else {
            continue;
        };
        if told.contains(&&bytes[..]) {
            continue;
        }
        told.push(bytes);
        found.push(Warning {
            code: "render.profile".to_string(),
            message: format!(
                "the {slot} profile is damaged, {damage} (ICC.1:2022, 7.2.2, 7.3.4, 7.3.5): read \
                 without what is missing; colours may come from the table of another rendering \
                 intent"
            ),
            places: Vec::new(),
        });
    }
    found
}

/// The destination profile: the ICC header (ICC.1:2022 §7.2) — class `prtr` (§7.2.5), data colour
/// space `CMYK` (§7.2.6). For gray and RGB — a class that is not `link`, `abst`, `nmcl`, the data
/// space of the model, and the link `sources` of the model → P is built (the tags are not parsed:
/// the path from the PCS is checked by the CMM).
fn check_destination(target: &ColorTarget) -> Result<(), Error> {
    let header = &target.destination;
    let class = header.get(12..16);
    let space = header.get(16..20);
    let shown = |bytes: Option<&[u8]>| {
        bytes.map_or_else(
            || "-".to_string(),
            |b| String::from_utf8_lossy(b).into_owned(),
        )
    };
    let (want, source, model, name) = match target.model {
        Model::Cmyk => (
            &b"CMYK"[..],
            &target.sources.cmyk,
            ifpdf_icc::Model::Cmyk,
            "cmyk",
        ),
        Model::Gray => (
            &b"GRAY"[..],
            &target.sources.gray,
            ifpdf_icc::Model::Gray,
            "gray",
        ),
        Model::Rgb => (
            &b"RGB "[..],
            &target.sources.rgb,
            ifpdf_icc::Model::Rgb,
            "rgb",
        ),
    };
    if target.model != Model::Cmyk {
        let class_ok = class.is_some_and(|c| !matches!(c, b"link" | b"abst" | b"nmcl"));
        let bad = || {
            Error::new(
                code::DESTINATION,
                format!(
                    "destination profile must be a {} profile with a path from PCS (not link, abstract, named color), got class {} space {}",
                    String::from_utf8_lossy(want).trim_end(),
                    shown(class),
                    shown(space)
                ),
            )
        };
        if header.len() < 128 || !class_ok || space != Some(want) {
            return Err(bad());
        }
        let limits = ifpdf_icc::Limits::default();
        // A parse error of the source profile — with its own text, not the text of P.
        //
        let from = ifpdf_icc::Profile::from_bytes(source, &limits).map_err(|e| {
            Error::new(
                code::DESTINATION,
                format!("sources.{name} profile does not parse: {e}"),
            )
        })?;
        let options = ifpdf_icc::Options {
            intent: ifpdf_icc::Intent::Perceptual,
            black_point_compensation: false,
            precalc: ifpdf_icc::Precalc::High,
        };
        let link = ifpdf_icc::Profile::from_bytes(header, &limits).is_ok_and(|to| {
            ifpdf_icc::Transform::new(&from, model, &to, model, &options, &limits).is_ok()
        });
        if !link {
            return Err(bad());
        }
        return Ok(());
    }
    if header.len() < 128 || class != Some(&b"prtr"[..]) || space != Some(&b"CMYK"[..]) {
        return Err(Error::new(
            code::DESTINATION,
            format!(
                "destination profile must be an output (prtr) CMYK profile, got class {} space {}",
                shown(class),
                shown(space)
            ),
        ));
    }
    Ok(())
}
