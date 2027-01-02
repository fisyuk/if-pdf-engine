//! `run` (T14): preparation of all steps on `&Document` — the context pass, checks and
//! refusals, new bytes; then the write by one `commit` with no refusals except memory. Annotations
//! that a later step must see are written before that preparation.
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;

use ifpdf_color::{Converter, Profiles};
use ifpdf_conform::Part;
use ifpdf_content::edit::{self, Rewrite, resolve, resolve_dict};
use ifpdf_content::{Interpreter, Options};
use ifpdf_flatten::Target;
use ifpdf_model::{
    AnnotationChoice, Bytes, Category, Dict, Document, Name, ObjId, Object, Page, PageEdit, Put,
    StreamData, Value,
};

use crate::annots::Stage;
use crate::black::{Black, Both};
use crate::error::{Error, code};
use crate::lexical::{self, DEVICEN};
use crate::pass::{
    Collected, Colors, DEFAULT_NAMES, DnPath, DnUse, Edit, EntryDict, GroupAt, KeepMap, KeepSet,
    Kept, Pass, Place, Places, PosKey, ResDict, ResEntry, SetKey, Unconverted, Unit, Whole, Wholes,
    Written, at_end, contains_ref, end_of, place_of,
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
pub(crate) fn composed<'d>(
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
    /// for each byte of their samples; comparing the samples of converted tint functions to find
    /// equal ones counts one for each 64 bytes. Each result of a tint function and each use of a
    /// shading that a stream is compared with counts one. Comparing tint functions, tables and
    /// colour spaces to find equal ones counts what the comparison goes through, the decoding of
    /// streams by the black paint counts as that of the conversion, and an inline image counts what
    /// each of its filters gives. What is read of the three `/Default*` colour spaces, of functions,
    /// of JPX codestreams and of the profiles that come from these counts one for each 64 bytes, and
    /// each state of an appearance and each item of an `/OutputIntents` array one. What no page
    /// shows is converted within half of the work that is left when it begins; a pass that such an
    /// object ends in a refusal is made again without it and does not count. Where a pass names them
    /// all, that half holds for the passes together.
    ///
    pub work: u64,
    /// New bytes (streams and objects) that `commit` writes. The streams edited in place do not count against it.
    /// Before that the conversion counts against it what it keeps, at its size in memory: a record
    /// for each operator that sets a colour, for each painting and each place where an object is
    /// used, the converted tables and functions, the colour profiles of JPX images without
    /// `/ColorSpace`, each once, the cells of meshes, before and after a split, the dictionaries of
    /// shadings and patterns that are written anew, the states of appearances and the texts of
    /// messages. The pages and what nothing calls count together in one pass over the document, and
    /// each pass begins from zero; the black paint has a count of its own. The functions read are held
    /// apart from it, within `decoded` of [`Self::color`].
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
pub(crate) struct Prepared {
    pub streams: edit::Prepared,
    /// Where the resource dictionaries of the entries below lie.
    pub places: Places,
    /// Entries of `/XObject` dictionaries whose object nothing paints: removed.
    left: crate::calls::Left,
    /// `/ColorSpace` entries: `Some` — the new value, `None` — remove.
    resources: BTreeMap<ResEntry, Option<Object>>,
    /// Direct `/Pattern` and `/Shading` entries of converted shadings (step 2.1): new
    /// value.
    patterns: BTreeMap<ResEntry, Option<Object>>,
    pub shading_entries: BTreeMap<ResEntry, Option<Object>>,
    /// Direct entries of indirect `/Pattern` and `/Shading` subdictionaries: the
    /// subdictionary object, the name and the new value.
    pub sub_entries: BTreeMap<(ObjId, Name), Option<Object>>,
    /// New bytes counted against `Limits::memory` so far (`decide`, the output intent
    /// `Replace`); the copies of streams take what is left.
    bytes: usize,
    /// Indirect objects of composite spaces — a new value in place under the same number.
    pub objects: BTreeMap<ObjId, Object>,
    /// New alternate functions: the number (predicted by `next_id`), the dictionary and the
    /// compressed samples.
    pub functions: Vec<(ObjId, Dict, Bytes)>,
    /// Image streams: new dictionary, new data.
    pub images: Vec<crate::images::ImageEdit>,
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
    pub versions: crate::spaces::Versions,
    /// New names of colour spaces, each with its array and the dictionaries that get it.
    pub names: Vec<(Name, ObjId, BTreeSet<ResDict>)>,
    /// DeviceN under `OPM 1`.
    devicen: Option<DeviceN>,
    /// Spot colourants to process: objects and entries — after the colour entries.
    inks: Option<ifpdf_inks::Plan>,
    /// Copies on write: numbered after DeviceN, written before the rest.
    copies: crate::copies::Copies,
    pub report: Report,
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
    /// The DeviceN of the process inks as the objects `next` and the one behind it, under `name` in
    /// `dicts`: for settings that are written elsewhere.
    pub(crate) fn add_devicen(&mut self, next: u32, name: Name, dicts: BTreeSet<ResDict>) {
        self.report.devicen_dicts = dicts.len();
        self.devicen = Some(DeviceN {
            function: ObjId::new(next, 0),
            array: ObjId::new(next + 1, 0),
            name,
            dicts,
            settings: BTreeMap::new(),
            inserts: BTreeMap::new(),
        });
    }

    /// Written by one `edit_pages` if at least one step is non-empty: resource entries and output
    /// intent, colour streams, then a flattening without them, then annotations, unless they are
    /// written already. `/LastModified` — one `touch_contents` ([`crate::annots::touch`]): pages
    /// rewritten by colour, flattenable pages and annotation pages; a flattening after this write
    /// has its own. New objects with numbers predicted at preparation are written first; the
    /// `commit` of flatten and annotations creates objects and goes after them.
    ///
    ///
    pub(crate) fn commit(
        self,
        doc: &mut Document,
        annotations: Option<Stage>,
    ) -> Result<Report, Error> {
        let Prepared {
            streams,
            places,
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
            names,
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
                write_resources(page_edit, &places, b"ColorSpace", &resources)?;
                write_resources(page_edit, &places, b"Pattern", &patterns)?;
                write_resources(page_edit, &places, b"Shading", &shading_entries)?;
                write_sub_entries(page_edit, &sub_entries)?;
                let own = devicen.iter().map(|dn| (&dn.name, dn.array, &dn.dicts));
                let names = names
                    .iter()
                    .map(|(name, array, dicts)| (name, *array, dicts));
                write_names(page_edit, &places, own.chain(names))?;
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
    run_all(doc, plan, limits, None)
}

/// [`run`] whose annotations step lays out the text of own appearances with `gauge`: flattening
/// writes such a drawing, which [`run`] refuses with `annots.own_view`.
pub fn run_gauged(
    doc: &mut Document,
    plan: &Plan,
    limits: &Limits,
    gauge: &dyn crate::annots::GlyphGauge,
) -> Result<Report, Error> {
    run_all(doc, plan, limits, Some(gauge))
}

/// [`run`] and [`run_gauged`].
pub(crate) fn run_all(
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

/// The colour options of a conversion to `target`.
pub(crate) fn color_options(target: &ColorTarget, limits: &Limits) -> ifpdf_color::Options {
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
    ifpdf_color::Options {
        profiles,
        limits: limits.color,
        bpc: target.bpc,
        keep_black: target.keep_black,
        ..ifpdf_color::Options::default()
    }
}

/// The options of the run over the pages.
pub(crate) fn print_options() -> Options {
    Options {
        annotations: AnnotationChoice::Print,
        ..Options::default()
    }
}

/// The colours of a run to `target`, whose `options` are those of [`color_options`].
pub(crate) fn set_up<'d>(
    doc: &'d Document,
    target: &'d ColorTarget,
    options: &ifpdf_color::Options,
    limits: &Limits,
) -> Result<Colors<'d>, Error> {
    let planes =
        ifpdf_color::planes(&ifpdf_content::Inks::default(), &limits.color).map_err(color_error)?;
    let mut converter = Converter::new(doc, &planes, options).map_err(color_error)?;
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
    Ok(colors)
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
    let options = color_options(target, limits);
    let mut colors = set_up(doc, target, &options, limits)?;
    colors.inks = inks
        .as_deref()
        .map(|step| crate::pass::InksIndex::new(&step.plan));
    // Every layer on: the state of a layer is the reader's choice. The file's own layers count
    // only where the render's answer is asked ([`composed`]); an `/OCProperties` that cannot be
    // read refuses there.
    let content = print_options;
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
    // The `/Default*` of each page, numbered; the first round counts on from the reading of
    // them.
    let mut signatures = crate::calls::Signatures::default();
    let mut pages = Vec::with_capacity(doc.page_count());
    for number in 1..=doc.page_count() {
        pages.push(match doc.page(number) {
            Some(page) => signatures.of(page_defaults(&page?), number),
            None => 0,
        });
    }
    spent += signatures.work;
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
        colors.swap_damaged(Default::default());
        // The `BlackPaint` step goes first: the conversion does not see the paintings of its class.
        //
        let mut black = plan.black.as_ref().map(|options| {
            let p = target.destination.clone();
            let mut black = Black::new(doc, options, target.model, p, limits);
            black.out.work = black_spent;
            black.places = colors.places.clone();
            black
        });
        let mut out = {
            let mut pass = Pass::new(&mut colors, limits.work, limits.memory);
            pass.depth_limit = limits.depth;
            pass.out.unconverted = unconverted.clone();
            pass.out.work = spent;
            pass.out.stored = pass.colors.places.bytes();
            pass.colors.places.take_stored();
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
                            return Err(Error::new(code::LIMIT, black.limit()));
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
        let mut states = crate::calls::States::default();
        uncalled(
            doc,
            &interpreter,
            &mut colors,
            &mut out,
            &mut report,
            limits,
            (&signatures, &pages, &mut states),
            naming,
        )?;
        if let Some(black) = black.as_mut() {
            // Before the rule of the entries: its writes are uses of them too.
            black.uncalled(
                limits,
                &mut states,
                Some(&out.extra),
                &out.named,
                naming.held,
            )?;
            for (entry, value) in std::mem::take(&mut black.out.defaults) {
                out.default_used(&mut colors, entry, &value);
            }
        }
        out.colorant_defaults();
        if out.work > limits.work || out.stored > limits.memory {
            // A walk of streams without calls ended in the refusal `pdf.limit` with a place.
            refusal(&out)?;
            let what = match out.work > limits.work {
                true => "work limit exceeded",
                false => "memory limit exceeded",
            };
            return Err(Error::new(code::LIMIT, what));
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
            limits,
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
            let inserts =
                crate::black::inserts(doc, &mut black.out, Some(&out.places), wholes, limits)?;
            crate::black::refusal(&black.out)?;
            report.black = black.out.report;
            inserts
        }
        None => BTreeMap::new(),
    };
    if out.opm_zero > 0 {
        report.warnings.push(opm_zero(out.opm_zero));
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
    // `write_groups` (`/Group /CS`, only where it is absent), `write_name` (the new DeviceN name in
    // `/ColorSpace`) and `drop_output_intents` (`/OutputIntents` of the catalog) are not included:
    // `ifpdf-inks` does not write these keys, and both sides write the objects by the current state
    // of the transaction.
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
        } else if place.name.as_slice() != b"BI" {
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
                .filter_map(|entry| crate::inks::entry_path(doc, &colors.places, entry))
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
    let inserts = crate::black::inserts(doc, &mut out, None, None, limits)?;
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
    prepared.places = colors.places.clone();
    let memory = limits.memory;
    let mut edited_streams: BTreeSet<ObjId> = BTreeSet::new();
    let mut conflicts: Vec<(String, Unit)> = Vec::new();
    for (key, place) in &mut out.places {
        if let Some((stays, foreign)) = out.taken.get(key) {
            place.stays |= stays;
            place.foreign |= foreign;
        }
        // A call where the numbers stay is a result too, painted with or not.
        if place.stays && place.is_painted() {
            place.paint(None, &mut out.stored);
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
    let index = [&mut out.table_index, &mut out.function_index].map(std::mem::take);
    let [table_index, function_index] = &index;
    let index = [table_index, function_index];
    colors.charge(&mut out.work, limits.work)?;
    let left = limits.work.saturating_sub(out.work);
    let next = doc.store().next_id().num;
    let mut rewrite = crate::spaces::Rewrite::new(doc, &tables, &functions, index, next, left);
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
    colors.charge(&mut out.work, limits.work)?;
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
    let mut images = crate::images::decide(doc, colors, out, &mut rewrite, (memory, limits.work))?;
    rewrite.count(&mut out.work, limits.work)?;
    colors.charge(&mut out.work, limits.work)?;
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
    prepared.devicen = devicen(doc, &colors.places, out, report, rewrite.next);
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
    if prepared.bytes > memory || out.stored > memory {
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
        let Some(value) = usage.value.as_ref().and_then(Value::object) else {
            continue;
        };
        // `gray: KOnly` (decision 3): the uses of a replaced `/DefaultGray` keep their
        // operators as DeviceGray, so the entry goes; seen by a mask (which keeps it) and by
        // a converted frame, the area would read it two ways. Seen only by masks: as at `OFF`
        // (decisions 1, 5).
        if usage.gray == Some(true) && !(usage.incomplete && !usage.converted) {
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
    prepared.copies =
        crate::copies::plan_named(doc, &colors.places, out, seeds, copies_next, limits.work)?;
    report.copies = prepared.copies.route.len();
    report.copy_kinds = prepared.copies.kinds.clone();
    prepared.resources = edits;
    prepared.objects = objects;
    Ok(())
}

/// Inline images (step 1.2): one written result per span across calls, else `transform.context`;
/// a new text becomes a place edit of the whole span (a stream a mask shares is copied).
///
fn inline_places(out: &mut Collected, inline: Vec<crate::images::InlineText>) {
    type Calls = (Vec<Option<Arc<[u8]>>>, BTreeSet<String>);
    let mut spans: BTreeMap<SetKey, Calls> = BTreeMap::new();
    for (span, text, mut places) in inline {
        let calls = spans.entry(SetKey(span)).or_default();
        // One text is shared by the records that it was made for.
        let same = |known: &Option<Arc<[u8]>>| match (known, &text) {
            (Some(known), Some(text)) => Arc::ptr_eq(known, text) || known == text,
            (known, text) => known.is_none() && text.is_none(),
        };
        if !calls.0.iter().any(same) {
            calls.0.push(text);
        }
        calls.1.append(&mut places);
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
        let mut place = Place::new(b"BI", &[]);
        place.paint(Some(Edit::Replace(text.to_vec())), &mut out.stored);
        out.places.keep_at(key, &mut out.stored, || place);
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

pub(crate) fn refusal(out: &Collected) -> Result<(), Error> {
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
/// signature of each page's `/Default*`; `states`: the states of the appearances.
#[allow(clippy::too_many_arguments)]
fn uncalled<'d>(
    doc: &'d Document,
    interpreter: &Interpreter<'d>,
    colors: &mut Colors<'d>,
    out: &mut Collected,
    report: &mut Report,
    limits: &Limits,
    (signatures, pages, states): (
        &crate::calls::Signatures,
        &[usize],
        &mut crate::calls::States,
    ),
    naming: crate::calls::Naming<'_>,
) -> Result<(), Error> {
    let relative = Name::new(&b"RelativeColorimetric"[..]);
    let mut done: BTreeSet<ObjId> = BTreeSet::new();
    // One set of walks for all roots: a form shared by many roots is walked once.
    let mut seen = lexical::Seen::default();
    // Streams without calls by pages with a signature of the page's `/Default*`: a stream reachable
    // from two pages with different `/Default*` — `transform.context` (T9).
    let mut by_page: Vec<PageStreams> = Vec::new();
    let mut passed = crate::calls::Passed::default();
    let mut signed = crate::calls::Signed::default();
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
        let counts = (&mut out.work, &mut out.stored);
        let views = crate::calls::views(doc, &page, states, counts, &mut |dict| {
            a.da += usize::from(dict.get(b"DA").is_some());
            a.mk += usize::from(dict.get(b"MK").is_some());
            a.c += usize::from(dict.get(b"C").is_some());
            a.ic += usize::from(dict.get(b"IC").is_some());
            crate::calls::icons(doc, dict, &mut own);
        })?;
        for view in &views {
            let Some(id) = view.current.filter(|id| !out.entered.contains(id)) else {
                continue;
            };
            own.insert(id);
            if crate::calls::left_out(doc, out, view) {
                lost.insert((id, Vec::new()));
            }
        }
        for id in &own {
            let on = shown_on.entry(*id).or_default();
            on.keep(*signature, &mut out.stored);
        }
        unentered.append(&mut own);
        let defaults = signatures.first.get(*signature);
        let defaults = defaults.is_some_and(|first| first.0);
        // A dictionary of states that an earlier page went through adds nothing: a stream is walked
        // once, from the first page and by the first kind.
        for view in &views {
            signed.view(view, *signature, &mut out.stored);
            let fresh = passed.fresh(view, (), &mut out.stored);
            by_page.push((*signature, defaults, view.kind, fresh));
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
    for (signature, defaults, kind, streams) in by_page {
        out.signature = signature;
        for id in streams.iter() {
            if out.entered.contains(&id) || !done.insert(id) {
                continue;
            }
            if naming.held.contains(&id) {
                continue;
            }
            let before = out.refused;
            if signed.many(id) {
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
        once: crate::calls::Once::default(),
    }
    .finish(pages)
}

/// The signature of a page's `/Default*`, whether it has any, and streams without calls of one
/// kind.
type PageStreams = (usize, bool, &'static str, crate::calls::Fresh);

/// The default colour spaces of a page (ISO 32000-2, 8.6.5.6). One that cannot be read is none,
/// whatever stands beside it.
fn page_defaults(page: &Page<'_>) -> [Option<Value>; 3] {
    let spaces = page.resources().category(Category::ColorSpace);
    let spaces = spaces.ok().and_then(|read| read.value);
    DEFAULT_NAMES.map(|name| spaces.as_ref()?.lookup(name).ok()?.value)
}

pub(crate) fn need_appearances(doc: &Document) -> bool {
    doc.catalog()
        .get(b"AcroForm")
        .and_then(|form| resolve_dict(doc, form).ok().flatten())
        .and_then(|form| form.get(b"NeedAppearances").cloned())
        .and_then(|value| resolve(doc, &value).ok().flatten())
        .is_some_and(|value| value == Object::Bool(true))
}

/// The `/OutputIntents` arrays of the pages, each read once: pages can share one.
#[derive(Default)]
pub(crate) struct PageIntents {
    /// By the object that is the array, or by the page (`false`) that holds it.
    known: BTreeMap<(ObjId, bool), Option<Intents>>,
}

/// The number of intents of an array, and their profiles other than the destination.
pub(crate) type Intents = Rc<(usize, BTreeSet<ObjId>)>;

impl PageIntents {
    /// Of a page with the key; the inner `None`: its value is no array.
    pub(crate) fn of(
        &mut self,
        doc: &Document,
        colors: &mut Colors<'_>,
        out: &mut Collected,
        page: &Page<'_>,
    ) -> Option<Option<Intents>> {
        let list = page.dict().get(b"OutputIntents")?;
        // An array of a page that is no object itself is read for each page.
        let key = match end_of(doc, list) {
            Some(end) => Some((end, true)),
            None => page.id().map(|id| (id, false)),
        };
        if let Some(known) = key.and_then(|key| self.known.get(&key)) {
            return Some(known.clone());
        }
        let found = at_end(doc, list, |list| {
            let Object::Array(items) = list else {
                return None;
            };
            let mut profiles = BTreeSet::new();
            for item in items {
                let profile = at_end(doc, item, |item| {
                    item.as_dict()?.get(b"DestOutputProfile")?.as_ref_id()
                });
                if let Some(id) = profile
                    && !profiles.contains(&id)
                    && !colors.is_p_id(id)
                {
                    profiles.insert(id);
                }
            }
            out.work = out.work.saturating_add(items.len() as u64);
            Some(Rc::new((items.len(), profiles)))
        });
        if let Some(key) = key {
            self.known.insert(key, found.clone());
        }
        Some(found)
    }
}

/// Output intent (T10).
fn output_intent(
    doc: &Document,
    colors: &mut Colors<'_>,
    target: &ColorTarget,
    out: &mut Collected,
    prepared: &mut Prepared,
    report: &mut Report,
    limits: &Limits,
) -> Result<(), Error> {
    let intents = doc.output_intents()?.value;
    let differing: Vec<ObjId> = intents
        .iter()
        .filter_map(|intent| intent.profile)
        .filter(|id| !colors.is_p_id(*id))
        .collect();
    let mut known = PageIntents::default();
    match &target.output_intent {
        None => {
            let differs = |out: &mut Collected, place: String| {
                let text = "output intent profile differs from destination";
                out.refuse(code::INTENT_MISMATCH, text, place, Unit::None);
            };
            for id in differing {
                let place = format!("OutputIntents profile obj {} {}", id.num, id.r#gen);
                differs(out, place);
            }
            // Page intents (PDF 2.0, §14.11.5): a profile ≠ P — the same as for the catalog.
            for number in 1..=doc.page_count() {
                let Some(Ok(page)) = doc.page(number) else {
                    continue;
                };
                let Some(Some(found)) = known.of(doc, colors, out, &page) else {
                    continue;
                };
                for id in &found.1 {
                    // Pages by profiles: a product that no single object bounds.
                    if out.stored > limits.memory {
                        return Err(Error::new(code::LIMIT, "memory limit exceeded"));
                    }
                    let place = format!(
                        "page {number} OutputIntents profile obj {} {}",
                        id.num, id.r#gen
                    );
                    differs(out, place);
                }
            }
        }
        Some(OutputIntentRule::Drop) => {
            let mut pages = Vec::new();
            let mut removed = intents.len();
            for number in 1..=doc.page_count() {
                if let Some(Ok(page)) = doc.page(number)
                    && let Some(found) = known.of(doc, colors, out, &page)
                {
                    pages.push(number);
                    removed += found.map_or(1, |found| found.0);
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
    if out.work > limits.work || out.stored > limits.memory {
        let what = match out.work > limits.work {
            true => "work limit exceeded",
            false => "memory limit exceeded",
        };
        return Err(Error::new(code::LIMIT, what));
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
    if dict.get(first).and_then(Object::as_dict).is_none() {
        return;
    }
    // Taken out of its place and put back there: no copy of it.
    if let Some(mut child) = dict.insert(Name::new(*first), Object::Null) {
        if let Object::Dict(child) = &mut child {
            modify(child, rest, f);
        }
        dict.insert(Name::new(*first), child);
    }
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
    places: &Places,
    category: &[u8],
    resources: &BTreeMap<ResEntry, Option<Object>>,
) -> Result<(), ifpdf_model::Error> {
    let mut by: BTreeMap<ResDict, Vec<(Name, Option<Object>)>> = BTreeMap::new();
    for ((dict, name), value) in resources {
        by.entry(*dict)
            .or_default()
            .push((name.clone(), value.clone()));
    }
    // A subdictionary that many pages share is written once, with what each of them changes in it.
    let mut shared: BTreeMap<(ObjId, Name), Option<Object>> = BTreeMap::new();
    // And so is an object with several dictionaries in it.
    type Changes = Vec<(ResDict, Vec<(Name, Option<Object>)>)>;
    let mut holders: BTreeMap<ObjId, Changes> = BTreeMap::new();
    for (dict, entries) in by {
        let Some(parsed) = edit.batch().get(dict.holder)? else {
            continue;
        };
        let Some(res) = places.find(dict, &parsed.body) else {
            continue;
        };
        match res.get(category) {
            Some(Object::Ref(id)) => {
                let entries = entries.into_iter();
                shared.extend(entries.map(|(name, value)| ((*id, name), value)));
            }
            Some(Object::Dict(_)) => {
                let changes = holders.entry(dict.holder).or_default();
                changes.push((dict, entries));
            }
            _ => {}
        }
    }
    for (holder, changes) in holders {
        edit.batch().edit(holder, |put| {
            for (dict, entries) in &changes {
                places.edit(*dict, put, &|res| {
                    modify(res, &[category], &|cs| apply_entries(cs, entries));
                });
            }
            Ok(())
        })?;
    }
    write_sub_entries(edit, &shared)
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

/// The DeviceN names in the dictionaries that paint with them: an indirect `/ColorSpace` — edited
/// in place, a direct one — an edit of the holder; with no `/ColorSpace` — a new dictionary. An
/// object is edited once, with all that its dictionaries get.
fn write_names<'a>(
    edit: &mut PageEdit<'_>,
    places: &Places,
    names: impl Iterator<Item = (&'a Name, ObjId, &'a BTreeSet<ResDict>)>,
) -> Result<(), ifpdf_model::Error> {
    // By the object: the category that it is (`None`) or those of the dictionaries in it. Each name
    // at the place of its first array, with the last one.
    type Entries<'a> = BTreeMap<&'a Name, (usize, ObjId)>;
    let mut by: BTreeMap<ObjId, BTreeMap<Option<ResDict>, Entries<'a>>> = BTreeMap::new();
    for (order, (name, array, dicts)) in names.enumerate() {
        for dict in dicts {
            let Some(parsed) = edit.batch().get(dict.holder)? else {
                continue;
            };
            let res = places.find(*dict, &parsed.body);
            let (holder, at) = match res.and_then(|res| res.get(b"ColorSpace")) {
                Some(Object::Ref(id)) => (*id, None),
                _ => (dict.holder, Some(*dict)),
            };
            let entries = by.entry(holder).or_default().entry(at).or_default();
            entries.entry(name).or_insert((order, array)).1 = array;
        }
    }
    for (holder, dicts) in by {
        edit.batch().edit(holder, |put| {
            for (at, entries) in &dicts {
                let mut entries: Vec<_> = entries.iter().collect();
                entries.sort_unstable_by_key(|(_, (order, _))| *order);
                let array = |(name, (_, array)): (&&Name, &(usize, ObjId))| {
                    ((*name).clone(), Some(Object::Ref(*array)))
                };
                let entries: Vec<_> = entries.into_iter().map(array).collect();
                match at {
                    None => {
                        if let Some(d) = dict_mut(put) {
                            apply_entries(d, &entries);
                        }
                    }
                    Some(dict) => places.edit(*dict, put, &|res| {
                        let key = Name::new(&b"ColorSpace"[..]);
                        let mut cs = match res.insert(key.clone(), Object::Null) {
                            Some(Object::Dict(cs)) => cs,
                            _ => Dict::default(),
                        };
                        apply_entries(&mut cs, &entries);
                        res.insert(key, Object::Dict(cs));
                    }),
                }
            }
            Ok(())
        })?;
    }
    Ok(())
}

/// The `/ColorSpace` names of the resource dictionary `dict` (for the DeviceN name) into `taken`.
/// `read`: the category objects whose names are there, which other dictionaries share. How many
/// names it went through.
pub(crate) fn colorspace_names(
    doc: &Document,
    places: &Places,
    dict: ResDict,
    read: &mut BTreeSet<ObjId>,
    taken: &mut BTreeSet<Vec<u8>>,
) -> usize {
    let count = places.read(doc, dict, |res| {
        let spaces = res.get(b"ColorSpace")?;
        if crate::pass::end_of(doc, spaces).is_some_and(|id| !read.insert(id)) {
            return None;
        }
        let spaces = crate::pass::lent(doc, spaces)?;
        taken.extend(spaces.iter().map(|(k, _)| k.as_bytes().to_vec()));
        Some(spaces.len())
    });
    count.unwrap_or(0)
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
fn own_numbers(operands: &Kept) -> Option<String> {
    match operands {
        Kept::Numbers(numbers) => Some(numbers.map(crate::numbers::operand).join(" ")),
        Kept::Name(_) | Kept::None => None,
    }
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
fn devicen(
    doc: &Document,
    places: &Places,
    out: &mut Collected,
    report: &mut Report,
    next: u32,
) -> Option<DeviceN> {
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
    let mut read = BTreeSet::new();
    for dict in &dicts {
        colorspace_names(doc, places, *dict, &mut read, &mut taken);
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

/// What `overprint: Gs` writes in DeviceCMYK though a zero leaves the plate.
pub(crate) fn opm_zero(count: usize) -> Warning {
    Warning {
        code: code::OPM_ZERO.to_string(),
        message: format!(
            "{count} objects under overprint mode 1 with zero tone written as DeviceCMYK"
        ),
        places: Vec::new(),
    }
}

/// The damaged profiles of the options, read or not, each once by its first place, in the words of
/// the drawing.
pub(crate) fn damaged_sources(target: &ColorTarget) -> Vec<Warning> {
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
pub(crate) fn check_destination(target: &ColorTarget) -> Result<(), Error> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ColorTarget, ImageEncode, Model, OutputIntentRule, Sources};
    use ifpdf_cos::testing::{zlib, zlib_unfinished};
    use ifpdf_model::{Bytes, Limits as OpenLimits};
    use std::sync::Arc;

    fn target() -> ColorTarget {
        let builtin = ifpdf_color::Profiles::builtin();
        let cmyk: Arc<[u8]> = ifpdf_color::transform_api::output(&builtin).to_vec().into();
        let sources = Sources::new(
            Arc::from(ifpdf_color::transform_api::gray(&builtin)),
            Arc::from(ifpdf_color::transform_api::rgb(&builtin)),
            cmyk.clone(),
        );
        let mut target = ColorTarget::new(cmyk, sources);
        target.model = Model::Cmyk;
        target.image_encode = Some(ImageEncode::Flate);
        target.output_intent = Some(OutputIntentRule::Drop);
        target
    }

    fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
        let head = format!("<<{dict}/Length {}>>\nstream\n", data.len());
        [head.as_bytes(), data, b"\nendstream"].concat()
    }

    /// Pages from object 10 on, each `page` with the contents 3; `rest` from object 4, at most six.
    fn document(pages: usize, page: &str, content: &str, rest: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
        let kids: String = (0..pages).map(|i| format!("{} 0 R ", 10 + i)).collect();
        let mut all = vec![
            b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
            format!("<</Type/Pages/Kids[{kids}]/Count {pages}>>").into_bytes(),
            stream("", content.as_bytes()),
        ];
        all.extend(rest);
        all.resize(9, b"null".to_vec());
        let page = format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]/Contents 3 0 R{page}>>");
        all.extend((0..pages).map(|_| page.clone().into_bytes()));
        all
    }

    /// One thread converts `objects` under `count`, a counter of [`heap`]; what comes of it is
    /// whether the file is converted.
    fn heap_of(
        count: fn(&mut dyn FnMut()) -> usize,
        objects: &[Vec<u8>],
        target: &ColorTarget,
        memory: Option<usize>,
    ) -> (usize, Result<Report, Error>) {
        let bytes = Bytes::from(ifpdf_cos::testing::document(objects));
        let mut doc = Document::open(bytes, &OpenLimits::default()).expect("open");
        let plan = Plan {
            colors: Some(target.clone()),
            ..Plan::default()
        };
        let mut limits = Limits::default();
        limits.threads = 1;
        limits.memory = memory.unwrap_or(limits.memory);
        let mut made = None;
        let counted = count(&mut || made = Some(run(&mut doc, &plan, &limits)));
        (counted, made.expect("run"))
    }

    fn peak(f: &mut dyn FnMut()) -> usize {
        crate::rows::tests::heap::peak(f)
    }

    fn taken(f: &mut dyn FnMut()) -> usize {
        crate::rows::tests::heap::taken(f)
    }

    /// What `many` uses of a shared thing take for its length, in units of what `few` take: `make`
    /// gives the objects for a number of uses and a length. The same outcome at every size.
    fn growth(
        count: fn(&mut dyn FnMut()) -> usize,
        make: &dyn Fn(usize, usize) -> Vec<Vec<u8>>,
        target: &ColorTarget,
        (few, many): (usize, usize),
        (short, long): (usize, usize),
    ) -> f64 {
        // The built-in profiles and their tables are made once for the process: not in the first count.
        let _ = heap_of(count, &make(few, short), target, None);
        let mut outcome = BTreeSet::new();
        let mut of = |uses: usize| {
            let [short, long] = [short, long].map(|length| {
                let (heap, made) = heap_of(count, &make(uses, length), target, None);
                outcome.insert(made.map(|_| ()).map_err(|e| (e.code, e.message)));
                heap
            });
            long.saturating_sub(short)
        };
        let (few, many) = (of(few), of(many));
        assert_eq!(outcome.len(), 1, "{outcome:?}");
        let growth = many as f64 / few.max(1) as f64;
        println!("few {few}, many {many}: {growth:.1}; {outcome:?}");
        growth
    }

    /// What the pass counts is what it holds, under the mode that keeps the most.
    #[test]
    fn records_count_what_they_hold() {
        let target = target();
        let held = |settings: usize| {
            let content = "1 0 0 rg 0 0 1 1 re f ".repeat(settings);
            let objects = document(1, "", &content, Vec::new());
            let bytes = Bytes::from(ifpdf_cos::testing::document(&objects));
            let doc = Document::open(bytes, &OpenLimits::default()).expect("open");
            let options = ifpdf_color::Options::default();
            let inks = ifpdf_content::Inks::default();
            let planes = ifpdf_color::planes(&inks, &options.limits).expect("planes");
            let converter = ifpdf_color::Converter::new(&doc, &planes, &options);
            let mut colors = Colors::new(&doc, &target, converter.expect("converter"));
            let interpreter = Interpreter::new(&doc, Options::default());
            let interpreter = interpreter.expect("interpreter").value;
            let page = doc.page(1).expect("page").expect("read");
            let mut pass = Pass::new(&mut colors, u64::MAX, usize::MAX);
            let peak = peak(&mut || {
                pass.start(1, false);
                interpreter.run(&page, &mut pass).expect("run");
            });
            assert_eq!(pass.out.places.len(), settings);
            (peak, pass.out.stored)
        };
        let ((few, counted), (many, all)) = (held(1_000), held(10_000));
        let (grown, counted) = (many - few, all - counted);
        println!("held {grown}, counted {counted}");
        assert!(4 * grown <= 5 * counted, "{grown} {counted}");
    }

    /// A mesh of random colours stays near the limit: its cells, both generations of a split and
    /// the colours that the conversion remembers.
    #[test]
    fn meshes_hold_the_memory() {
        const MEMORY: usize = 2 << 20;
        let mesh = |cells: usize| {
            let mut data = Vec::new();
            for noise in ifpdf_cos::testing::noise(15 * cells, 255, 7).chunks(5) {
                data.push(0);
                data.extend_from_slice(noise);
            }
            let dict = "/ShadingType 4/ColorSpace/DeviceRGB/BitsPerCoordinate 8/BitsPerComponent 8\
                        /BitsPerFlag 8/Decode[0 9 0 9 0 1 0 1 0 1]";
            let page = "/Resources<</Shading<</S 4 0 R>>>>";
            let objects = document(1, page, "/S sh", vec![stream(dict, &data)]);
            heap_of(peak, &objects, &target(), Some(MEMORY)).0
        };
        // What the profiles and their tables take is in both.
        let (one, many) = (mesh(1), mesh(240));
        println!("{one} {many}");
        assert!(many.saturating_sub(one) <= 2 * MEMORY, "{one} {many}");
    }

    /// What the pages share is read once: a category of colour spaces with names outside the
    /// standard beside the three of it, an array of output intents.
    #[test]
    fn shared_by_pages_is_read_once() {
        let spaces = |pages: usize, length: usize| {
            let numbers = "0 ".repeat(length);
            let names: String = (0..100)
                .map(|i| format!("/Default{i}[{numbers}]"))
                .collect();
            let own = "/DefaultGray/DeviceGray/DefaultRGB/DeviceRGB/DefaultCMYK/DeviceCMYK";
            let shared = format!("<<{own}{names}>>").into_bytes();
            let page = "/Resources<</ColorSpace 4 0 R>>";
            document(pages, page, "0 0 1 1 re f", vec![shared])
        };
        let drop = target();
        let growth_of =
            |target: &ColorTarget, make: &dyn Fn(usize, usize) -> Vec<Vec<u8>>, pages| {
                growth(taken, make, target, (1, pages), (1, 1_000))
            };
        let found = growth_of(&drop, &spaces, 10);
        let mut all = vec![("spaces", found, 3.0)];
        let intents = |pages: usize, length: usize| {
            let intent = "<</Type/OutputIntent/S/GTS_PDFX/OutputConditionIdentifier(x)>>";
            let shared = format!("[{}]", intent.repeat(10 * length)).into_bytes();
            document(pages, "/OutputIntents 4 0 R", "0 0 1 1 re f", vec![shared])
        };
        let mut none = target();
        none.output_intent = None;
        for (what, target) in [("dropped intents", &drop), ("intents", &none)] {
            let found = growth_of(target, &intents, 100);
            all.push((what, found, 10.0));
        }
        assert!(all.iter().all(|(_, found, most)| found < most), "{all:?}");
    }

    /// What a form or an annotation shares is held once, not for each call: the data of an inline
    /// image, the states of an appearance.
    #[test]
    fn shared_by_calls_is_held_once() {
        let inline = |calls: usize, rows: usize| {
            let mut content = format!("BI/W 100/H {rows}/BPC 8/CS/RGB ID ").into_bytes();
            content.extend(ifpdf_cos::testing::noise(300 * rows, 255, 3));
            content.extend_from_slice(b"\nEI");
            let form = stream("/Type/XObject/Subtype/Form/BBox[0 0 9 9]", &content);
            let page = "/Resources<</XObject<</F 4 0 R>>>>";
            document(1, page, &"/F Do ".repeat(calls), vec![form])
        };
        let inline = growth(peak, &inline, &target(), (1, 1_000), (1, 33));
        let states = |annots: usize, length: usize| {
            let names: String = (0..length).map(|i| format!("/S{i} 5 0 R")).collect();
            let annot = |i: usize| {
                let box_ = "/Type/Annot/Subtype/Widget/FT/Btn/F 4/Rect[0 0 9 9]/AS/S0";
                format!("<<{box_}/T(b{i})/AP {} 0 R>>", 11 + i)
            };
            let all: String = (0..annots).map(annot).collect();
            let form = stream("/Type/XObject/Subtype/Form/BBox[0 0 9 9]", b"0 0 1 1 re f");
            let rest = vec![format!("<<{names}>>").into_bytes(), form];
            let mut all = document(1, &format!("/Annots[{all}]"), "", rest);
            all.extend((0..annots).map(|_| b"<</N 4 0 R>>".to_vec()));
            all
        };
        let states = growth(peak, &states, &target(), (1, 100), (1, 10_000));
        assert!(
            inline < 20.0 && states < 10.0,
            "inline image: {inline}; states: {states}"
        );
    }

    /// What many draws or spaces share is opened once, also where it cannot be read.
    #[test]
    fn shared_by_uses_is_decoded_once() {
        const MIB: usize = 1 << 20;
        let jp2: &[u8] = include_bytes!("../../ifpdf-jpx/tests/fixtures/gray8_53.jp2");
        let target = target();
        let found = |what: &str, make: &dyn Fn(usize, usize) -> Vec<Vec<u8>>, uses, long| {
            let found = growth(taken, make, &target, uses, (1, long));
            println!("{what}: {found:.1}");
            (what.to_string(), found)
        };
        let jpx = |cut: bool| {
            move |draws: usize, length: usize| {
                let image = if cut { &jp2[..jp2.len() / 2] } else { jp2 };
                let code = jp2.windows(4).position(|w| w == b"jp2c").expect("box") - 4;
                // A box that no reader looks into, before the codestream.
                let free = [
                    &(length as u32 + 8).to_be_bytes()[..],
                    b"free",
                    &vec![0; length],
                ];
                let data = [&image[..code], &free.concat(), &image[code..]].concat();
                let dict = "/Type/XObject/Subtype/Image/Width 37/Height 23\
                            /Filter[/FlateDecode/JPXDecode]";
                let page = "/Resources<</XObject<</I 4 0 R>>>>";
                let rest = vec![stream(dict, &zlib(&data))];
                document(1, page, &"/I Do ".repeat(draws), rest)
            }
        };
        let paint = |spaces: usize, sets: usize| -> String {
            let set = |i: usize| format!("/C{} cs 1 scn 0 0 1 1 re f ", i % spaces);
            (0..sets).map(set).collect()
        };
        let spots = |spaces: usize, sets: usize, alternate: &str, rest: Vec<Vec<u8>>| {
            let space = |i: usize| format!("/C{i}[/Separation/Ink{i} {alternate} 4 0 R]");
            let all: String = (0..spaces).map(space).collect();
            let page = format!("/Resources<</ColorSpace<<{all}>>>>");
            document(1, &page, &paint(spaces, sets), rest)
        };
        let sampled = |data: &[u8], samples: usize, more: &str| {
            let dict = format!(
                "/FunctionType 0/Domain[0 1]/Range[0 1 0 1 0 1]/BitsPerSample 8/Size[{samples}]{more}"
            );
            stream(&dict, data)
        };
        let functions = |spaces: usize, length: usize| {
            let samples = length + 1;
            let rest = vec![sampled(&vec![9; 3 * samples], samples, "")];
            spots(spaces, spaces, "/DeviceRGB", rest)
        };
        let broken = |sets: usize, length: usize| {
            let samples = length + 1;
            let data = zlib_unfinished(&vec![9; 3 * samples]);
            let rest = vec![sampled(&data, 2 * samples, "/Filter/FlateDecode")];
            spots(1, sets, "/DeviceRGB", rest)
        };
        // A table of one colour, whatever number of them the space tells.
        let table = |sets: usize, hival: usize| {
            let own = format!("/C0[/Indexed/DeviceRGB {hival} 4 0 R]");
            let page = format!("/Resources<</ColorSpace<<{own}>>>>");
            document(1, &page, &paint(1, sets), vec![stream("", b"abc")])
        };
        let builtin = ifpdf_color::Profiles::builtin();
        let rgb = ifpdf_color::transform_api::rgb(&builtin).to_vec();
        let alternates = |spaces: usize, length: usize| {
            let mut profile = rgb.clone();
            let size = rgb.len().next_multiple_of(4) + 4 * length;
            profile.resize(size, 0);
            profile[..4].copy_from_slice(&(size as u32).to_be_bytes());
            let function = "<</FunctionType 2/Domain[0 1]/C0[1 1 1]/C1[1 0 0]/N 1>>";
            let icc = stream("/N 3/Filter/FlateDecode", &zlib(&profile));
            let rest = vec![function.as_bytes().to_vec(), icc];
            spots(spaces, spaces, "[/ICCBased 5 0 R]", rest)
        };
        let wrong = |parts: usize, length: usize| {
            let refs: String = (0..parts).map(|i| format!("{} 0 R ", 11 + i)).collect();
            let shading =
                format!("<</ShadingType 2/ColorSpace/DeviceRGB/Coords[0 0 9 0]/Function[{refs}]>>");
            let page = "/Resources<</Shading<</S 4 0 R>>>>";
            let mut all = document(1, page, "/S sh", vec![shading.into_bytes()]);
            for part in 0..parts {
                let mut data = vec![9u8; length + 1];
                data[length] = part as u8;
                let dict = format!(
                    "/FunctionType 0/Domain[0 1]/Range[0 1]/BitsPerSample 8/Size[{}]",
                    length + 1
                );
                all.push(stream(&dict, &data));
            }
            all
        };
        let all = [
            found("JPX", &jpx(false), (1, 100), MIB),
            found("a cut JPX", &jpx(true), (1, 100), MIB),
            found("one function", &functions, (1, 100), MIB / 12),
            found("a cut function", &broken, (1, 100), MIB / 12),
            found("a short table", &table, (1, 100), 255),
            found("one alternate", &alternates, (1, 100), MIB / 16),
            found("a wrong number of functions", &wrong, (4, 200), MIB / 16),
        ];
        for (what, found) in &all {
            assert!(*found < 10.0, "{what}: {found}");
        }
    }

    /// What a file repeats costs as the sum of its parts, not as their product. The counts are steps
    /// told by the loops that copy nothing, and bytes of the heap.
    mod costs {
        use super::*;
        use crate::rows::tests::steps;

        const CAL: &str = "[/CalRGB<</WhitePoint[0.95 1 1.09]>>]";
        const TINT: &str = "<</FunctionType 2/Domain[0 1]/C0[1 1 1]/C1[1 0 0]/N 1>>";
        const CMYK_TINT: &str = "<</FunctionType 2/Domain[0 1]/C0[0 0 0 0]/C1[0 1 0 0]/N 1>>";
        const FORM: &str = "/Type/XObject/Subtype/Form/BBox[0 0 9 9]";
        /// An appearance that no page shows.
        const HIDDEN: &str = "/Annots[<</Type/Annot/Subtype/Stamp/Rect[0 0 1 1]/AP<</D 5 0 R>>>>]";
        const PAINT: &str = "0 0 1 1 re f ";

        type Objects = Vec<Vec<u8>>;
        type Count = fn(&mut dyn FnMut()) -> usize;
        type Row<'a> = (&'a str, Box<dyn Fn(usize, usize) -> Objects + 'a>);

        /// The page is object 4, `rest` from 5 on.
        fn one(page: &str, content: &str, rest: Objects) -> Objects {
            let mut all = vec![
                b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
                b"<</Type/Pages/Kids[4 0 R]/Count 1>>".to_vec(),
                stream("", content.as_bytes()),
                format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]/Contents 3 0 R{page}>>")
                    .into(),
            ];
            all.extend(rest);
            all
        }

        fn names(count: usize, of: impl Fn(usize) -> String) -> String {
            (0..count).map(|i| format!("/N{i} {}", of(i))).collect()
        }

        /// Names that nobody asks for.
        fn idle(count: usize) -> String {
            names(count, |_| "0".to_string())
        }

        fn colors() -> Plan {
            Plan {
                colors: Some(target()),
                ..Plan::default()
            }
        }

        fn visible() -> Plan {
            let mut plan = colors();
            if let Some(target) = &mut plan.colors {
                target.overprint = crate::plan::Overprint::Visible;
            }
            plan
        }

        fn black() -> Plan {
            Plan {
                black: Some(crate::black::BlackPaint {
                    text: true,
                    vector: true,
                    threshold_l: 90.0,
                    threshold_c: 3.0,
                    sources: ifpdf_color::Profiles::builtin(),
                }),
                ..Plan::default()
            }
        }

        fn inks() -> Plan {
            Plan {
                inks: Some(ifpdf_inks::Convert {
                    inks: vec!["*".into()],
                    ..Default::default()
                }),
                ..colors()
            }
        }

        fn told(f: &mut dyn FnMut()) -> usize {
            steps::taken(f)
        }

        /// What one run over `objects` counts, and what it says.
        fn ran(count: Count, objects: &[Vec<u8>], plan: &Plan, memory: usize) -> (usize, Report) {
            let bytes = Bytes::from(ifpdf_cos::testing::document(objects));
            let mut doc = Document::open(bytes, &OpenLimits::default()).expect("open");
            let limits = Limits {
                threads: 1,
                work: u64::MAX,
                memory,
                ..Limits::default()
            };
            let mut made = None;
            let counted = count(&mut || made = Some(run(&mut doc, plan, &limits)));
            (counted, made.expect("run").expect("converted"))
        }

        fn counted(count: Count, objects: &[Vec<u8>], plan: &Plan) -> usize {
            // The built-in profiles are made once for the process: not in the count.
            let _ = ran(
                count,
                &one("", "1 0 0 rg 0 0 1 1 re f", vec![]),
                plan,
                usize::MAX,
            );
            ran(count, objects, plan, usize::MAX).0
        }

        /// What the interpreter alone counts on the page of `objects`.
        fn walked(count: Count, objects: &[Vec<u8>]) -> usize {
            use ifpdf_content::{Flow, Lookup, Omitted, Operator, Paint, Scope};
            struct Nothing;
            impl ifpdf_content::Sink for Nothing {
                fn omitted(&mut self, _: Omitted) {}
                fn enter(&mut self, _: &Scope<'_>) -> Flow {
                    Flow::Continue
                }
                fn leave(&mut self, _: &Scope<'_>) {}
                fn operator(&mut self, _: &Operator<'_>) -> Flow {
                    Flow::Continue
                }
                fn paint(&mut self, _: &Paint<'_>) -> Flow {
                    Flow::Continue
                }
                fn lookup(&mut self, _: &Lookup<'_>) {}
            }
            let bytes = Bytes::from(ifpdf_cos::testing::document(objects));
            let doc = Document::open(bytes, &OpenLimits::default()).expect("open");
            let page = doc.page(1).expect("page").expect("page");
            let interpreter = Interpreter::with_layers(
                &doc,
                doc.layers_ignored(),
                ifpdf_content::Options::default(),
            );
            count(&mut || drop(interpreter.run(&page, &mut Nothing)))
        }

        /// A hundred uses of a thing take for its length less than three times what one takes.
        fn shared(count: Count, plan: &Plan, rows: Vec<Row<'_>>) {
            let mut failed = Vec::new();
            for (name, make) in rows {
                let of = |uses: usize| {
                    let [short, long] = [1, 2_000].map(|n| counted(count, &make(uses, n), plan));
                    long.saturating_sub(short)
                };
                let (few, many) = (of(1), of(100));
                println!("{name}: {few} {many}");
                if many >= 3 * few.max(2_000) {
                    failed.push((name.to_string(), few, many));
                }
            }
            assert!(failed.is_empty(), "{failed:?}");
        }

        /// Twice as many things that could be compared with each other take less than three times.
        fn in_line(count: Count, plan: &Plan, size: usize, rows: Vec<Row<'_>>) {
            let mut failed = Vec::new();
            for (name, make) in rows {
                let [half, whole] = [size, 2 * size].map(|n| counted(count, &make(n, 1), plan));
                println!("{name}: {half} {whole}");
                if whole >= 3 * half {
                    failed.push((name.to_string(), half, whole));
                }
            }
            assert!(failed.is_empty(), "{failed:?}");
        }

        /// A form that no page calls, with its `resources`.
        fn hidden(content: &str, resources: &str, mut rest: Objects) -> Objects {
            let dict = format!("{FORM}/Resources<<{resources}>>");
            rest.insert(0, stream(&dict, content.as_bytes()));
            one(HIDDEN, "", rest)
        }

        /// D2: a look-up goes through what it finds once.
        #[test]
        fn a_space_is_gone_through_once() {
            let space = |l: usize| {
                format!("[/CalRGB<</WhitePoint[0.95 1 1.09]>>{}]", " 0".repeat(l)).into_bytes()
            };
            let rows: Vec<Row<'_>> = vec![
                (
                    "cs",
                    Box::new(move |u, l| {
                        one(
                            "/Resources<</ColorSpace<</C 5 0 R>>>>",
                            &"/C cs ".repeat(u),
                            vec![space(l)],
                        )
                    }),
                ),
                (
                    "names",
                    Box::new(move |u, l| {
                        // Each by a reference of its own.
                        let all = names(u, |i| format!("{} 0 R", 6 + i));
                        let content: String = (0..u).map(|i| format!("/N{i} cs ")).collect();
                        let mut rest = vec![space(l)];
                        rest.extend((0..u).map(|_| b"5 0 R".to_vec()));
                        one(
                            &format!("/Resources<</ColorSpace<<{all}>>>>"),
                            &content,
                            rest,
                        )
                    }),
                ),
                (
                    "default",
                    Box::new(move |u, l| {
                        let content = format!("1 0 0 rg {PAINT}").repeat(u);
                        one(
                            "/Resources<</ColorSpace<</DefaultRGB 5 0 R>>>>",
                            &content,
                            vec![space(l)],
                        )
                    }),
                ),
            ];
            shared(told, &colors(), rows);
        }

        /// D1: an entry of a large category is read, and the category not copied.
        #[test]
        fn a_category_is_lent() {
            let rows: Vec<Row<'_>> = vec![
                (
                    "hidden cs",
                    Box::new(|u, l| {
                        hidden(
                            &"/C cs ".repeat(u),
                            &format!("/ColorSpace<</C {CAL}{}>>", idle(l)),
                            vec![],
                        )
                    }),
                ),
                (
                    "hidden gs",
                    Box::new(|u, l| {
                        hidden(
                            &"/G gs ".repeat(u),
                            &format!("/ExtGState<</G<</LW 1>>{}>>", idle(l)),
                            vec![],
                        )
                    }),
                ),
                (
                    "hidden Do",
                    Box::new(|u, l| {
                        // Each form reads the names of its calls in one category.
                        let form = stream(&format!("{FORM}/Resources 6 0 R"), b"/F Do");
                        let calls: String = (0..u).map(|i| format!("/N{i} Do ")).collect();
                        let all = names(u, |i| format!("{} 0 R", 8 + i));
                        let shared = format!("<</XObject<</F 7 0 R{}>>>>", idle(l));
                        let mut rest = vec![shared.into(), stream(FORM, b"")];
                        rest.extend((0..u).map(|_| form.clone()));
                        hidden(&calls, &format!("/XObject<<{all}>>"), rest)
                    }),
                ),
                (
                    "pattern",
                    Box::new(|u, l| {
                        let shading = format!(
                            "<</ShadingType 2/ColorSpace/DeviceRGB/Coords[0 0 9 9]/Function{TINT}>>"
                        );
                        let pattern = format!(
                            "<</PatternType 2/ExtGState<<{}>>/Shading{shading}>>",
                            idle(l)
                        );
                        let content =
                            format!("/Pattern cs {}", format!("/P scn {PAINT}").repeat(u));
                        one(
                            "/Resources<</Pattern<</P 5 0 R>>>>",
                            &content,
                            vec![pattern.into()],
                        )
                    }),
                ),
                (
                    "forms",
                    Box::new(|u, l| {
                        let mut rest = vec![format!("<<{}>>", idle(l)).into_bytes()];
                        let form = format!("{FORM}/Resources<</ColorSpace 5 0 R>>");
                        rest.extend((0..u).map(|_| stream(&form, b"1 0 0 rg 0 0 1 1 re f")));
                        let content: String = (0..u).map(|i| format!("/N{i} Do ")).collect();
                        let all = names(u, |i| format!("{} 0 R", 6 + i));
                        one(&format!("/Resources<</XObject<<{all}>>>>"), &content, rest)
                    }),
                ),
            ];
            shared(taken, &colors(), rows);
            // A tiling pattern that no page shows calls a form of the page.
            let rows: Vec<Row<'_>> = vec![(
                "skim",
                Box::new(|u, l| {
                    let tile =
                        "/PatternType 1/PaintType 1/TilingType 1/BBox[0 0 9 9]/XStep 9/YStep 9";
                    let tile = stream(
                        &format!("{tile}/Resources<</XObject<</F 6 0 R>>>>"),
                        b"/F Do",
                    );
                    let form = format!("{FORM}/Resources<</XObject<</G 7 0 R{}>>>>", idle(l));
                    let form = stream(&form, "/G Do ".repeat(u).as_bytes());
                    let page = "/Resources<</Pattern<</P 5 0 R>>/XObject<</F 6 0 R>>>>";
                    one(
                        page,
                        "/F Do",
                        vec![tile, form, stream(FORM, b"0 0 1 1 re f")],
                    )
                }),
            )];
            shared(taken, &visible(), rows);
        }

        /// D1 in black: the same for a graphics state and for the parameters of a space.
        #[test]
        fn a_category_is_lent_to_black() {
            let rows: Vec<Row<'_>> = vec![
                (
                    "gs",
                    Box::new(|u, l| {
                        hidden(
                            &"/G gs ".repeat(u),
                            &format!("/ExtGState<</G<</LW 1{}>>>>", idle(l)),
                            vec![],
                        )
                    }),
                ),
                (
                    "CalRGB",
                    Box::new(|u, l| {
                        let space = format!("[/CalRGB<</WhitePoint[0.95 1 1.09]{}>>]", idle(l));
                        let content = format!("/C cs {}", format!("0 0 0 sc {PAINT}").repeat(u));
                        hidden(&content, "/ColorSpace<</C 6 0 R>>", vec![space.into()])
                    }),
                ),
            ];
            shared(taken, &black(), rows);
        }

        /// D1 in the entries of annotations: what the widgets and the pages share is lent.
        #[test]
        fn what_widgets_share_is_lent() {
            let form = |fields: &str, kids: &str, annots: &str| -> Objects {
                vec![
                    format!("<</Type/Catalog/Pages 2 0 R/AcroForm<</NeedAppearances true/DA(0 0 0 1 k)/Fields[{fields}]>>>>").into(),
                    format!("<</Type/Pages/Kids[{kids}]/Count {}>>", kids.matches('R').count()).into(),
                    stream("", b""),
                    format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]/Contents 3 0 R/Annots[{annots}]>>").into(),
                ]
            };
            let refs = |from: usize, count: usize| -> String {
                (from..from + count).map(|i| format!("{i} 0 R ")).collect()
            };
            let widget = "/Type/Annot/Subtype/Widget/Rect[0 0 1 1]";
            in_line(
                taken,
                &colors(),
                500,
                vec![(
                    "one field",
                    Box::new(|n, _| {
                        let kids = refs(6, n);
                        let mut all = form("5 0 R", "4 0 R", &kids);
                        all.push(format!("<</FT/Tx/T(a)/DA(0 0 0 1 k)/Kids[{kids}]>>").into());
                        all.extend(
                            (0..n).map(|_| format!("<<{widget}/Parent 5 0 R>>").into_bytes()),
                        );
                        all
                    }),
                )],
            );
            let rows: Vec<Row<'_>> = vec![
                (
                    "states",
                    Box::new(|u, l| {
                        let kids = refs(7, u);
                        let mut all = form(&kids, "4 0 R", &kids);
                        all.push(format!("<</S0 6 0 R{}>>", idle(l)).into());
                        let dict = format!("{FORM}/Resources<</ColorSpace<<{}>>>>", idle(l));
                        all.push(stream(&dict, b""));
                        let own = format!("<<{widget}/FT/Btn/T(a)/AS/S0/AP<</N 5 0 R>>>>");
                        all.extend((0..u).map(|_| own.clone().into_bytes()));
                        all
                    }),
                ),
                (
                    "annotation",
                    Box::new(|u, l| {
                        let mut all = form("", &refs(6, u), "");
                        all.push(
                            format!("[<<{widget}/FT/Tx/T(a)/DA(0 0 0 1 k){}>>]", idle(l)).into(),
                        );
                        let page = "<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]/Annots 5 0 R>>";
                        all.extend((0..u).map(|_| page.as_bytes().to_vec()));
                        all
                    }),
                ),
            ];
            shared(taken, &colors(), rows);
        }

        fn paints(count: usize) -> String {
            (0..count)
                .map(|i| format!("/N{i} cs 1 scn {PAINT}"))
                .collect()
        }

        fn spaces(all: &str) -> String {
            format!("/Resources<</ColorSpace<<{all}>>>>")
        }

        /// `count` DeviceN spaces, each with attributes of its own over one `/Colorants` of `length`
        /// spaces with the function of object `tint`.
        fn over_one_colorants(count: usize, length: usize, tint: &str) -> Objects {
            let own = names(length, |i| format!("[/Separation/N{i}{tint}]"));
            let mut rest = vec![
                format!("<<{own}>>").into_bytes(),
                TINT.into(),
                CMYK_TINT.into(),
            ];
            let space = |i| format!("[/DeviceN[/N{i}]/DeviceRGB 6 0 R<</Colorants 5 0 R>>]");
            rest.extend((0..count).map(|i| space(i).into_bytes()));
            let all = names(count, |i| format!("{} 0 R", 8 + i));
            one(&spaces(&all), &paints(count), rest)
        }

        /// D3: the colorants that DeviceN spaces share are parsed and judged once.
        #[test]
        fn colorants_are_judged_once() {
            let rows: Vec<Row<'_>> = vec![
                (
                    "paints",
                    Box::new(|u, l| {
                        let own = names(l / 4, |i| format!("[/Separation/N{i}/DeviceCMYK 7 0 R]"));
                        let space =
                            format!("[/DeviceN[/N0]/DeviceRGB 6 0 R<</Colorants<<{own}>>>>]");
                        let content = format!("/C cs {}", format!("1 scn {PAINT}").repeat(u));
                        one(
                            &spaces("/C 5 0 R"),
                            &content,
                            vec![space.into(), TINT.into(), CMYK_TINT.into()],
                        )
                    }),
                ),
                (
                    "written anew",
                    Box::new(|u, l| over_one_colorants(u, l / 4, "/DeviceCMYK 7 0 R")),
                ),
            ];
            shared(told, &colors(), rows);
            // The interpreter reads the keys for each space: not in the count.
            let held = |uses, length| {
                let objects = over_one_colorants(uses, length, "/DeviceCMYK 7 0 R");
                counted(taken, &objects, &colors()).saturating_sub(walked(taken, &objects))
            };
            let [few, many] = [1, 100].map(|uses| held(uses, 500).saturating_sub(held(uses, 0)));
            println!("held: {few} {many}");
            assert!(many < 3 * few, "{few} {many}");
        }

        /// D3: the colorants of one object are reported once, however many spaces have it.
        #[test]
        fn shared_colorants_are_reported_once() {
            let of = |count, tint| {
                let objects = over_one_colorants(count, 10, tint);
                ran(told, &objects, &colors(), usize::MAX).1.colorants
            };
            for tint in ["/DeviceCMYK 7 0 R", "/DeviceRGB 6 0 R"] {
                println!("{tint}: {} {}", of(1, tint), of(3, tint));
                assert_eq!(of(3, tint), of(1, tint), "{tint}");
            }
            // Where the entries are objects the dictionary stays, and each space counts them.
            let of = |count: usize| {
                let own = names(10, |i| format!("{} 0 R", 8 + count + i));
                let mut objects = over_one_colorants(count, 10, "/DeviceRGB 6 0 R");
                let at = objects.len() - count - 3;
                objects[at] = format!("<<{own}>>").into();
                let entry = |i: usize| separation(i, "6 0 R").into_bytes();
                objects.extend((0..10).map(entry));
                ran(told, &objects, &colors(), usize::MAX).1.colorants
            };
            assert_eq!((of(1), of(3)), (10, 30));
        }

        fn separation(name: usize, function: &str) -> String {
            format!("[/Separation/N{name}/DeviceRGB {function}]")
        }

        /// D4: a space, a function and a shading are found by their place.
        #[test]
        fn uses_are_found_by_place() {
            in_line(
                told,
                &colors(),
                500,
                vec![(
                    "objects",
                    Box::new(|n, _| {
                        let mut rest = Objects::new();
                        for i in 0..n {
                            rest.push(separation(i, &format!("{} 0 R", 6 + 2 * i)).into());
                            rest.push(TINT.into());
                        }
                        one(
                            &spaces(&names(n, |i| format!("{} 0 R", 5 + 2 * i))),
                            &paints(n),
                            rest,
                        )
                    }),
                )],
            );
            let direct = |times: usize| {
                let tint = |i: usize| TINT.replace("/N 1", &format!("/N {}", i + 1));
                let all = names(300, |i| separation(i, &tint(i)));
                one(&spaces(&all), &paints(300).repeat(times), vec![])
            };
            let [once, often] = [1, 10].map(|times| counted(told, &direct(times), &colors()));
            println!("direct: {once} {often}");
            assert!(often < 2 * once, "{once} {often}");
            let spot = format!("[/Separation/S/DeviceCMYK{CMYK_TINT}]");
            let shading = |i: usize| {
                let function = "<</FunctionType 2/Domain[0 1]/C0[0]/C1[1]/N 1>>";
                format!("<</ShadingType 2/ColorSpace 5 0 R/Coords[0 0 9 {i}]/Function{function}>>")
            };
            let drawn = |n: usize| -> String { (0..n).map(|i| format!("/N{i} sh ")).collect() };
            in_line(
                told,
                &inks(),
                300,
                vec![
                    (
                        "shadings",
                        Box::new(|n, _| {
                            let mut rest: Objects = vec![spot.clone().into()];
                            rest.extend((0..n).map(|i| shading(i).into_bytes()));
                            let all = names(n, |i| format!("{} 0 R", 6 + i));
                            one(&format!("/Resources<</Shading<<{all}>>>>"), &drawn(n), rest)
                        }),
                    ),
                    (
                        "direct shadings",
                        Box::new(|n, _| {
                            let all = names(n, shading);
                            one(
                                &format!("/Resources<</Shading<<{all}>>>>"),
                                &drawn(n),
                                vec![spot.clone().into()],
                            )
                        }),
                    ),
                ],
            );
        }

        /// D4: two equal functions at two places of one holder are one use.
        #[test]
        fn equal_functions_are_one_use() {
            let of = |other: &str| {
                let all = format!("/N0{}/N1{}", separation(0, TINT), separation(1, other));
                let objects = one(&spaces(&all), &paints(2), vec![]);
                ran(told, &objects, &colors(), usize::MAX).1.functions
            };
            let other = TINT.replace("/C1[1 0 0]", "/C1[0 1 0]");
            println!("{:?} {:?}", of(TINT), of(&other));
            let sum = |other: &str| of(other).values().sum::<usize>();
            assert_eq!(2 * sum(TINT), sum(&other));
        }

        /// D5: the spot colour step reads a definition in its place and makes its key once.
        #[test]
        fn definitions_are_read_in_place() {
            let mut rgb = inks();
            let builtin = ifpdf_color::Profiles::builtin();
            if let Some(target) = &mut rgb.colors {
                let profile = Arc::from(ifpdf_color::transform_api::rgb(&builtin));
                *target = ColorTarget::new(profile, target.sources.clone());
                target.model = Model::Rgb;
                target.output_intent = Some(OutputIntentRule::Drop);
            }
            in_line(
                taken,
                &rgb,
                100,
                vec![(
                    "entries",
                    Box::new(|n, _| {
                        let all = names(n, |i| format!("[/Separation/S{i}/DeviceCMYK{CMYK_TINT}]"));
                        one(&spaces(&all), &paints(1), vec![])
                    }),
                )],
            );
            let rows: Vec<Row<'_>> = vec![(
                "paints",
                Box::new(|u, l| {
                    let alternate = format!(
                        "[/CalRGB<</WhitePoint[0.95 1 1.09]/X[{}]>>]",
                        "0 ".repeat(l)
                    );
                    let space = format!("[/Separation/S{alternate}{TINT}]");
                    let dict = "/Type/XObject/Subtype/Image/Width 1/Height 1/BitsPerComponent 8";
                    let image = stream(&format!("{dict}/ColorSpace{space}"), b"0");
                    one(
                        "/Resources<</XObject<</I 5 0 R>>>>",
                        &"/I Do ".repeat(u),
                        vec![image],
                    )
                }),
            )];
            shared(taken, &inks(), rows);
        }

        /// D6: what the walk of the black paint holds: no operators of a form, one decoded stream at
        /// a time, a bounded number of states.
        #[test]
        fn black_holds_little() {
            let held = |objects: &[Vec<u8>]| ran(peak, objects, &black(), 16 << 20).0;
            let _ = held(&hidden("0 g", "", vec![]));
            // The run of a file with nothing in it: its profiles.
            let empty = held(&hidden("0 g", "", vec![]));
            let operators = held(&hidden(&"0 g ".repeat(100_000), "", vec![]));
            let refs = |count: usize| {
                format!("/XObject<<{}>>", names(count, |i| format!("{} 0 R", 6 + i)))
            };
            let blanks = [&vec![b' '; 1 << 20][..], b"/F Do"].concat();
            let nested = |i: usize| {
                let names = format!("/Resources<</XObject<</F {} 0 R>>>>", 7 + i);
                stream(&format!("{FORM}{names}/Filter/FlateDecode"), &zlib(&blanks))
            };
            let mut rest: Objects = (0..20).map(nested).collect();
            rest.push(stream(FORM, b""));
            let streams = held(&hidden("/N0 Do", &refs(1), rest));
            let calls: String = (0..50).map(|i| format!("/N{i} Do ")).collect();
            let own: String = (0..1_000).map(|i| format!("0.{i:04} g /F Do ")).collect();
            let form = stream(
                &format!("{FORM}/Resources<</XObject<</F 56 0 R>>>>"),
                own.as_bytes(),
            );
            let mut rest = vec![form; 50];
            rest.push(stream(FORM, b""));
            let states = held(&hidden(&calls, &refs(50), rest));
            println!("empty {empty}, operators {operators}, streams {streams}, states {states}");
            // The file itself is outside the count, but for what is decoded of it.
            assert!(
                operators < empty + (1 << 20) && streams < 8 << 20,
                "{empty} {operators} {streams}"
            );
            assert!(states < 4 << 20, "{states}");
        }

        /// D6: the names that a form does not call are gone through once, not for each of its states.
        #[test]
        fn black_gathers_names_once() {
            let rows: Vec<Row<'_>> = vec![(
                "states",
                Box::new(|u, l| {
                    let states: String = (0..u).map(|i| format!("0.{i:04} g /F Do ")).collect();
                    let all = names(l, |_| "7 0 R".to_string());
                    let inner = stream(&format!("{FORM}/Resources<</XObject<<{all}>>>>"), b"");
                    hidden(
                        &states,
                        "/XObject<</F 6 0 R>>",
                        vec![inner, stream(FORM, b"")],
                    )
                }),
            )];
            shared(told, &black(), rows);
        }

        /// D7: what waits for a later colour is kept once for each place, whatever the calls.
        #[test]
        fn the_places_after_a_walk_are_kept_once() {
            let of = |levels: usize| {
                let call = |i: usize| {
                    let dict = format!("{FORM}/Resources<</XObject<</F {} 0 R>>>>", 6 + i);
                    let head = if i == 0 { "/DeviceRGB cs " } else { "" };
                    stream(&dict, format!("{head}/F Do /F Do").as_bytes())
                };
                let mut rest: Objects = (0..levels).map(call).collect();
                rest.push(stream(FORM, b"1 0 0 sc 0 0 1 1 re f"));
                counted(peak, &one(HIDDEN, "", rest), &visible())
            };
            let [few, many] = [7, 14].map(of);
            println!("{few} {many}");
            assert!(many < few + few / 4, "{few} {many}");
        }

        /// D9: an object that many dictionaries or pages share is edited and read once.
        #[test]
        fn one_object_is_edited_once() {
            let rows: Vec<Row<'_>> = vec![(
                "names",
                Box::new(|u, l| {
                    let mut rest = vec![format!("<<{}>>", idle(l)).into_bytes()];
                    let state = "/ExtGState<</G<</OP true/op true/OPM 1>>>>";
                    let dict = format!("{FORM}/Resources<</ColorSpace 5 0 R{state}>>");
                    rest.extend((0..u).map(|_| stream(&dict, b"/G gs 1 0 0 rg 0 0 1 1 re f")));
                    let content: String = (0..u).map(|i| format!("/N{i} Do ")).collect();
                    let all = names(u, |i| format!("{} 0 R", 6 + i));
                    one(&format!("/Resources<</XObject<<{all}>>>>"), &content, rest)
                }),
            )];
            shared(taken, &visible(), rows);
            let mut kept = colors();
            kept.keep_unconverted = true;
            in_line(
                taken,
                &kept,
                300,
                vec![(
                    "pages",
                    Box::new(|n, _| {
                        // A soft mask of the first page paints in the space of all: the space is copied.
                        let kids: String = (0..n).map(|i| format!("{} 0 R ", 6 + i)).collect();
                        let group = "/Group<</S/Transparency/CS/DeviceGray>>";
                        let mut all = vec![
                            b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
                            format!("<</Type/Pages/Kids[{kids}]/Count {n}>>").into(),
                            stream("", b"/C cs 1 scn 0 0 1 1 re f /I gs 0 0 1 1 re f"),
                            separation(0, TINT).into(),
                            stream(
                                &format!("{FORM}{group}{}", spaces("/C 4 0 R")),
                                b"/C cs 1 scn 0 0 1 1 re f",
                            ),
                        ];
                        let mask = "/ExtGState<</I<</SMask<</S/Luminosity/G 5 0 R>>>>>>";
                        all.extend((0..n).map(|i| {
                            let mask = if i == 0 { mask } else { "" };
                            let page = "<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]/Contents 3 0 R";
                            format!("{page}/Resources<</ColorSpace<</C 4 0 R>>{mask}>>>>").into()
                        }));
                        all
                    }),
                )],
            );
        }
    }
}
