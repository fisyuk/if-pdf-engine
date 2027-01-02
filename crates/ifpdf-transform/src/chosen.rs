//! A list of chosen objects: what the pages show of each item, and its outcome. Nothing unnamed is
//! opened, counted or refused: the list has a receiver of its own, which takes from [`Pass`] the
//! state of the run and hands it the named uses alone.
#[cfg(test)]
mod bounds;
mod colour;
mod image;
mod inline;
mod own;
mod shading;
mod write;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_content::edit::{Reach, Selection};
use ifpdf_content::{
    Flow, Interpreter, Lookup, Omitted, Operator, Paint, PaintKind, Scope, Sink, Span, Src,
};
use ifpdf_model::{Category, Document, ErrorKind, ObjId, Object, Value};

use crate::error::{Error, code};
use crate::pass::{Frame, Held, KeepList, KeepMap, KeepSet, Pass, ShadingAt};
use crate::plan::{Blend, ColorTarget, Plan};
use crate::report::Report;
use crate::run::{
    Limits, PageIntents, Prepared, check_destination, color_options, composed, need_appearances,
    print_options, refusal, run_all, set_up,
};
use colour::Shape;
use shading::{Defaults, Fate, Finder, Looked, ResKey, Shade};

/// What [`run_with`] changes; by default the whole document, as [`crate::run`].
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunOptions {
    /// The objects to convert, and nothing else; `None`: all. The list holds for the document as it
    /// is at the call: a run that changes a stream moves the operators behind the change, so a new
    /// list is made for the next one.
    pub only: Option<Selection>,
    /// An item whose colour something unnamed uses too gets a colour of its own: operators around a
    /// path or a show, a copy of the shading for `sh`. Without it such an item is left
    /// ([`Outcome::Shared`]). An object of the list, an image or a shading, is never copied.
    pub copy_shared: bool,
}

/// Result of [`run_with`].
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct RunReport {
    pub report: Report,
    /// Each item of the list once: the objects, then the operators by stream and offset.
    pub items: Vec<Item>,
}

/// An item of the list and what became of it.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub target: Target,
    /// The pages where it ran or was drawn, from 1, ascending.
    pub pages: Vec<usize>,
    pub outcome: Outcome,
}

/// An object, or an operator by the place where it begins.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Target {
    Object(ObjId),
    Operator { stream: ObjId, offset: u64 },
}

/// What became of an item.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Changed,
    /// The plan asks for no change of it.
    Unchanged,
    /// No page paints with it.
    NotPainted,
    /// Left: what it needs changed is also used by this, which is not in the list or stays itself.
    ///
    /// - A path, a show, an image mask: another paint in the colour that the same operator sets, or
    ///   an `sc`, `scn` in the space that it sets; the page, where a page that fails has the
    ///   operator.
    /// - `sh`: another user of the shading, an `sh`, a pattern or an object that no page runs.
    /// - An image: the image that has it for a mask, or that has the same soft mask with `/Matte`.
    Shared(Target),
    /// Left for the reason of the code.
    Left {
        code: &'static str,
        text: Arc<str>,
    },
}

/// The operators that a list can name (`Do`: of an image mask).
const NAMES: [&[u8]; 16] = [
    b"S", b"s", b"f", b"F", b"f*", b"B", b"B*", b"b", b"b*", b"Tj", b"TJ", b"'", b"\"", b"sh",
    b"BI", b"Do",
];

/// Why an item is left; the text is shared by all items that have it.
type Reason = (&'static str, Arc<str>);

/// An item over all its runs.
#[derive(Default)]
struct Known {
    pages: Vec<usize>,
    /// A paint of it came, on a side of the list.
    painted: bool,
    /// The first reason met.
    left: Option<Reason>,
    /// It painted in a soft mask; outside.
    masked: bool,
    plain: bool,
    /// It ran outside the appearances of widgets.
    lasting: bool,
    /// What became of it, by the kinds that are converted.
    fate: Option<Fate>,
}

/// What becomes of the items, by item.
type Outcomes = BTreeMap<Target, Fate>;

impl Held for Known {}

impl Held for Target {}

/// [`crate::run`] with `options`: with a list only the objects in it are converted, and the report
/// says of each what became of it.
///
/// An item is an image, a shading, or an operator that paints: a path, a show, `sh`, `BI`, `Do` of
/// an image mask, by a [`Span`] that the interpreter gives for it. What is not in the list keeps
/// its colour to the last number, and the streams keep their bytes outside the changes. An operator
/// that sets a colour no paint uses keeps its bytes too. An object is changed for all that draw it.
///
/// # Errors
///
/// As [`crate::run`]; [`code::COLOR_PLAN`] for a list that names what has no colour of its own, or
/// with a plan of more than colours. An object that cannot be converted is no error: it is left.
///
/// # Examples
///
/// The paths of the first page that are filled in DeviceRGB, and nothing else:
///
/// ```no_run
/// use std::sync::Arc;
///
/// use ifpdf_color::{Profiles, transform_api};
/// use ifpdf_content::{
///     ColorSpace, Flow, Interpreter, Omitted, Options, Paint, PaintKind, Scope, Sink,
/// };
/// use ifpdf_model::{Bytes, Document, Limits};
/// use ifpdf_transform::{
///     ColorTarget, Outcome, Plan, RunOptions, Selection, Side, Sources, run_with,
/// };
///
/// struct RgbPaths(Selection);
///
/// impl Sink for RgbPaths {
///     fn enter(&mut self, _: &Scope<'_>) -> Flow {
///         Flow::Continue
///     }
///
///     fn omitted(&mut self, _: Omitted) {}
///
///     fn paint(&mut self, paint: &Paint<'_>) -> Flow {
///         if let PaintKind::Path { fill: Some(_), .. } = &paint.kind
///             && matches!(*paint.state.fill.space, ColorSpace::DeviceRGB)
///             && let Some(operator) = paint.spans.last()
///         {
///             self.0.add_side(*operator, Side::Fill);
///         }
///         Flow::Continue
///     }
/// }
///
/// let bytes = std::fs::read("input.pdf")?;
/// let mut doc = Document::open(Bytes::from(bytes), &Limits::default())?;
/// let mut paths = RgbPaths(Selection::default());
/// if let Some(page) = doc.page(1) {
///     let interpreter = Interpreter::new(&doc, Options::default())?.value;
///     interpreter.run(&page?, &mut paths)?;
/// }
///
/// let builtin = Profiles::builtin();
/// let sources = Sources::new(
///     Arc::from(transform_api::gray(&builtin)),
///     Arc::from(transform_api::rgb(&builtin)),
///     Arc::from(transform_api::cmyk(&builtin)),
/// );
/// let destination: Arc<[u8]> = Arc::from(std::fs::read("press.icc")?);
/// let mut plan = Plan::default();
/// plan.colors = Some(ColorTarget::new(destination, sources));
/// let mut options = RunOptions::default();
/// options.only = Some(paths.0);
/// options.copy_shared = true;
/// let report = run_with(&mut doc, &plan, &options, &ifpdf_transform::Limits::default())?;
/// for item in &report.items {
///     if let Outcome::Left { code, text } = &item.outcome {
///         eprintln!("{:?}: {code}: {text}", item.target);
///     }
/// }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn run_with(
    doc: &mut Document,
    plan: &Plan,
    options: &RunOptions,
    limits: &Limits,
) -> Result<RunReport, Error> {
    let Some(list) = &options.only else {
        return Ok(RunReport {
            report: run_all(doc, plan, limits, None)?,
            items: Vec::new(),
        });
    };
    let target = check_plan(plan)?;
    let nothing = list.operators().next().is_none() && list.objects().next().is_none();
    if nothing {
        return Ok(RunReport {
            report: Report::default(),
            items: Vec::new(),
        });
    }
    let (prepared, items) = collect(doc, &target, options, list, limits)?;
    Ok(RunReport {
        report: prepared.commit(doc, None)?,
        items,
    })
}

/// The colour step of a plan that goes with a list: every other step changes what is unnamed.
fn check_plan(plan: &Plan) -> Result<ColorTarget, Error> {
    let error = |what: &str| {
        let text = format!("a list of chosen objects takes a plan of colours alone: {what}");
        Err(Error::new(code::COLOR_PLAN, text))
    };
    let Some(target) = &plan.colors else {
        return error("colors is absent");
    };
    let others = [
        (plan.settings != crate::Settings::default(), "settings"),
        (plan.black.is_some(), "black"),
        (plan.annotations.is_some(), "annotations"),
        (plan.flatten.is_some(), "flatten"),
        (plan.inks.is_some(), "inks"),
        (target.blend == Some(Blend::Replace), "blend"),
        (target.output_intent.is_some(), "output_intent"),
    ];
    if let Some((_, field)) = others.iter().find(|(set, _)| *set) {
        return error(&format!("{field} is set"));
    }
    let mut target = target.clone();
    target.blend = Some(Blend::Keep);
    Ok(target)
}

/// The pass over all pages, the check of the list and the outcomes.
fn collect(
    doc: &Document,
    target: &ColorTarget,
    asked: &RunOptions,
    list: &Selection,
    limits: &Limits,
) -> Result<(Prepared, Vec<Item>), Error> {
    check_destination(target)?;
    let options = color_options(target, limits);
    let mut colors = set_up(doc, target, &options, limits)?;
    for id in (doc.output_intents()?.value.iter()).filter_map(|intent| intent.profile) {
        if !colors.is_p_id(id) {
            let text = "output intent profile differs from destination";
            let place = format!("OutputIntents profile obj {} {}", id.num, id.r#gen);
            return Err(Error::new(code::INTENT_MISMATCH, text).with_places([place]));
        }
    }
    let shown = Interpreter::new(doc, print_options())?.value;
    let interpreter = Interpreter::with_layers(doc, doc.layers_ignored(), print_options());
    let mut pass = Pass::new(&mut colors, limits.work, limits.memory);
    pass.depth_limit = limits.depth;
    let mut run = Chosen::new(pass, list);
    run.copy_shared = asked.copy_shared;
    let mut intents = PageIntents::default();
    for number in 1..=doc.page_count() {
        let Some(page) = doc.page(number) else {
            continue;
        };
        let page = match page {
            Ok(page) => page,
            Err(error) => {
                if !run.every {
                    run.leave_every(&error);
                }
                continue;
            }
        };
        run.begin(number);
        if let Some(id) = page.id() {
            run.ran.keep(id, &mut run.pass.out.stored);
        }
        run.pass.page_resources(page.resources());
        run.colours_begin(page.resources());
        let out = &mut run.pass.out;
        let differs = intents
            .of(doc, run.pass.colors, out, &page)
            .flatten()
            .is_some_and(|found| !found.1.is_empty());
        run.pass.composed = composed(doc, &page, &shown, target, &options)?;
        let ran = interpreter.run(&page, &mut run);
        if let Some(error) = run.failure.take() {
            return Err(error);
        }
        if run.pass.stopped || run.pass.out.stored > limits.memory {
            let what = match run.pass.memory_out || run.pass.out.stored > limits.memory {
                true => "memory limit exceeded",
                false => "work limit exceeded",
            };
            return Err(Error::new(code::LIMIT, what));
        }
        // The nesting of forms, the one refusal of the frames.
        refusal(&run.pass.out)?;
        if let Err(error) = ran {
            run.failed(doc, &page, &error)?;
        }
        if differs {
            let text = "the output intent of a page differs from the destination";
            let reason = run.reason(code::INTENT_MISMATCH, text);
            for at in run.here.clone() {
                run.leave(at, &reason);
            }
        }
    }
    run.check(doc)?;
    run.conclude(doc, target, limits)
}

/// The receiver of a run with a list.
struct Chosen<'l, 'c, 'd> {
    pass: Pass<'c, 'd>,
    list: &'l Selection,
    items: BTreeMap<Target, Known>,
    /// The items of the page that runs.
    here: BTreeSet<Target>,
    /// The texts of the reasons, each once.
    texts: BTreeSet<Arc<str>>,
    /// The first item met that has no colour of its own, and what it is.
    bad: Option<(Target, String)>,
    /// What the last look-up of an `XObject` found, for the `Do` behind it.
    drawn: Option<bool>,
    reach: Reach,
    /// All items are left: a page does not open.
    every: bool,
    copy_shared: bool,
    /// The list has operators.
    operators: bool,
    /// The list has objects.
    objects: bool,
    /// The appearances of widgets that run.
    widgets: usize,
    /// The pages, forms, cells, fonts and shading patterns that ran or painted.
    ran: BTreeSet<ObjId>,
    shades: Vec<Shade>,
    shade_at: BTreeMap<ShadingAt, usize>,
    finders: BTreeMap<Target, Finder>,
    /// What the last `sh` found, until its paint or its event.
    looked: Option<Looked>,
    defaults: BTreeMap<ResKey, Defaults>,
    /// Names of shadings that a stream looks up and does not find.
    missed: BTreeSet<Vec<u8>>,
    /// The units that the sampled functions of shadings took.
    sampled: u64,
    inlines: BTreeMap<Target, inline::Inline>,
    images: crate::images::Images,
    colours: colour::Colours,
    pictures: image::Pictures,
    /// The error that ended the run from inside.
    failure: Option<Error>,
}

fn target(span: &Span) -> Target {
    Target::Operator {
        stream: span.from.stream.id(),
        offset: span.from.offset,
    }
}

fn place(at: Target) -> String {
    match at {
        Target::Object(id) => format!("obj {} {}", id.num, id.r#gen),
        Target::Operator { stream, offset } => {
            format!("stream {} {}, offset {offset}", stream.num, stream.r#gen)
        }
    }
}

impl<'l, 'c, 'd> Chosen<'l, 'c, 'd> {
    fn new(mut pass: Pass<'c, 'd>, list: &'l Selection) -> Chosen<'l, 'c, 'd> {
        let mut items = BTreeMap::new();
        let objects = list.objects().map(Target::Object);
        let operators = list
            .operators()
            .map(|(stream, offset)| Target::Operator { stream, offset });
        for at in objects.chain(operators) {
            items.keep_at(at, &mut pass.out.stored, Known::default);
        }
        Chosen {
            pass,
            list,
            items,
            here: BTreeSet::new(),
            texts: BTreeSet::new(),
            bad: None,
            drawn: None,
            reach: Reach::default(),
            every: false,
            copy_shared: false,
            operators: list.operators().next().is_some(),
            objects: list.objects().next().is_some(),
            widgets: 0,
            ran: BTreeSet::new(),
            shades: Vec::new(),
            shade_at: BTreeMap::new(),
            finders: BTreeMap::new(),
            looked: None,
            defaults: BTreeMap::new(),
            missed: BTreeSet::new(),
            sampled: 0,
            inlines: BTreeMap::new(),
            images: crate::images::Images::default(),
            colours: colour::Colours::default(),
            pictures: image::Pictures::default(),
            failure: None,
        }
    }

    fn begin(&mut self, page: usize) {
        self.pass.start(page, false);
        // What the last page kept is given back.
        let held = self.here.len() * 2 * size_of::<Target>();
        self.pass.out.stored = self.pass.out.stored.saturating_sub(held);
        self.here.clear();
        self.drawn = None;
        self.looked = None;
        self.widgets = 0;
    }

    /// An item paints here, in a mask or outside. In an uncoloured cell or glyph a colour of its own
    /// has no effect.
    fn drawn_here(&mut self, at: Target) {
        let frame = self.pass.frame();
        if let Some(item) = self.items.get_mut(&at) {
            item.masked |= frame == Frame::Mask;
            item.plain |= frame == Frame::Plain;
            item.fate.get_or_insert(Fate::Same);
        }
    }

    /// It is the mask of an image that is drawn: a mask has no colour.
    fn drawn_as_mask(&mut self, at: Target) {
        if let Some(item) = self.items.get_mut(&at) {
            item.fate.get_or_insert(Fate::Same);
        }
    }

    /// An item runs or is drawn on this page.
    fn runs(&mut self, at: Target, painted: bool) {
        let page = self.pass.page;
        let stored = &mut self.pass.out.stored;
        let Some(item) = self.items.get_mut(&at) else {
            return;
        };
        item.painted |= painted;
        item.lasting |= self.widgets == 0;
        if item.pages.last() != Some(&page) {
            item.pages.keep_bare(page, stored);
            self.here.keep(at, stored);
        }
    }

    fn reason(&mut self, code: &'static str, text: &str) -> Reason {
        if let Some(text) = self.texts.get(text) {
            return (code, text.clone());
        }
        let text: Arc<str> = text.into();
        let counts = 2 * size_of::<usize>() + 2 * size_of::<Arc<str>>();
        self.pass.out.store(text.len().saturating_add(counts));
        self.texts.insert(text.clone());
        (code, text)
    }

    fn model_reason(&mut self, error: &ifpdf_model::Error) -> Reason {
        let at = error
            .object
            .map(|id| format!(" ({})", place(Target::Object(id))));
        let text = format!("{}{}", error.message, at.unwrap_or_default());
        self.reason(error.kind.code(), &text)
    }

    /// As [`Chosen::reason`], with the text that `run` has for the same refusal.
    fn refused(&mut self, code: &'static str, text: &str) -> Reason {
        match code {
            code::NOT_READY => self.reason(code, &format!("not supported yet: {text}")),
            _ => self.reason(code, text),
        }
    }

    /// The item is left; the first reason stays.
    fn leave(&mut self, at: Target, reason: &Reason) {
        if let Some(item) = self.items.get_mut(&at) {
            item.left.get_or_insert_with(|| reason.clone());
        }
    }

    /// A page does not open: what it runs is not known.
    fn leave_every(&mut self, error: &ifpdf_model::Error) {
        self.every = true;
        let reason = self.model_reason(error);
        for item in self.items.values_mut() {
            item.left.get_or_insert_with(|| reason.clone());
        }
    }

    /// The run of `page` failed: the items that ran on it are left, and those it reaches.
    fn failed(
        &mut self,
        doc: &Document,
        page: &ifpdf_model::Page<'_>,
        error: &ifpdf_model::Error,
    ) -> Result<(), Error> {
        let reason = self.model_reason(error);
        for at in self.here.clone() {
            self.leave(at, &reason);
        }
        let mut reach = std::mem::take(&mut self.reach);
        let (visited, held) = (reach.visited(), reach.held());
        let left = self.pass.work_limit.saturating_sub(self.pass.out.work);
        let limit = usize::try_from(left).unwrap_or(usize::MAX);
        let walked = reach.page(doc, page, visited.saturating_add(limit), &mut |id| {
            self.leave(Target::Object(id), &reason);
            let from = |offset| Target::Operator { stream: id, offset };
            for (_, item) in self.items.range_mut(from(0)..=from(u64::MAX)) {
                item.left.get_or_insert_with(|| reason.clone());
            }
        });
        let out = &mut self.pass.out;
        out.work = (out.work).saturating_add((reach.visited() - visited) as u64);
        out.store(reach.held() - held);
        self.reach = reach;
        walked.map_err(|_| Error::new(code::LIMIT, "work limit exceeded"))
    }

    fn bad(&mut self, at: Target, what: &str) {
        self.bad.get_or_insert_with(|| (at, what.to_string()));
    }

    /// What the pass has not met has to be in the document, and of a kind that has a colour.
    fn check(&mut self, doc: &Document) -> Result<(), Error> {
        let error = |at: Target, what: &str| {
            Error::new(code::COLOR_PLAN, format!("{}: {what}", place(at))).with_places([place(at)])
        };
        if let Some((at, what)) = &self.bad {
            return Err(error(*at, what));
        }
        let met = |id: &ObjId| {
            let item = self.items.get(&Target::Object(*id));
            item.is_some_and(|item| !item.pages.is_empty())
        };
        for id in self.list.objects().filter(|id| !met(id)) {
            check_object(doc, id).map_err(|what| error(Target::Object(id), &what))?;
        }
        let mut rest = Selection::default();
        for (at, item) in &self.items {
            if let (Target::Operator { stream, offset }, true) = (*at, item.pages.is_empty()) {
                let at = ifpdf_content::Pos {
                    stream: ifpdf_content::StreamRef::Object(stream),
                    offset,
                };
                rest.add_operator(Span { from: at, to: at });
            }
        }
        rest.check_operators(doc, &NAMES).map_err(|e| match e.kind {
            ErrorKind::Argument => {
                let place = e.object.zip(e.offset).map(|(stream, offset)| {
                    let offset = offset as u64;
                    place(Target::Operator { stream, offset })
                });
                Error::new(code::COLOR_PLAN, e.message).with_places(place)
            }
            _ => Error::from(e),
        })
    }

    fn finish(mut self) -> Vec<Item> {
        let later = self.reason(
            code::NOT_READY,
            "the conversion of a chosen object of this kind",
        );
        self.items
            .into_iter()
            .map(|(target, item)| Item {
                target,
                pages: item.pages,
                outcome: match (item.left, item.fate) {
                    (Some((code, text)), _) | (None, Some(Fate::Left((code, text)))) => {
                        Outcome::Left { code, text }
                    }
                    (None, Some(Fate::Shared(with))) => Outcome::Shared(with),
                    (None, Some(Fate::Place | Fate::Copy)) => Outcome::Changed,
                    (None, Some(Fate::Same)) => Outcome::Unchanged,
                    (None, None) if !item.painted => Outcome::NotPainted,
                    (None, None) => Outcome::Left {
                        code: later.0,
                        text: later.1.clone(),
                    },
                },
            })
            .collect()
    }
}

/// Whether the appearance of a widget runs in `scope`.
fn is_widget(scope: &Scope<'_>) -> bool {
    matches!(scope, Scope::Annotation { annotation, .. } if annotation.subtype.as_bytes() == b"Widget")
}

/// The number of a value that is an object, or a reference to one.
fn object_id(value: &Value) -> Option<ObjId> {
    match value.object() {
        Some(Object::Ref(id)) => Some(*id),
        _ => value.id(),
    }
}

/// The memory limit, asked before `bytes` more are made.
fn room(pass: &Pass<'_, '_>, bytes: usize) -> Result<(), Error> {
    match pass.out.stored.saturating_add(bytes) > pass.memory_limit {
        true => Err(Error::new(code::LIMIT, "memory limit exceeded")),
        false => Ok(()),
    }
}

/// `bytes` more are kept.
fn store(pass: &mut Pass<'_, '_>, bytes: usize) -> Result<(), Error> {
    pass.out.store(bytes);
    room(pass, 0)
}

/// `units` more of work begin.
fn work(pass: &mut Pass<'_, '_>, units: u64) -> Result<(), Error> {
    match pass.spend(units) {
        true => Ok(()),
        false => Err(Error::new(code::LIMIT, "work limit exceeded")),
    }
}

/// An object that can be an item: an image, a shading, a type 2 pattern that holds its shading.
fn check_object(doc: &Document, id: ObjId) -> Result<(), String> {
    let value = doc.value(id).map_err(|e| e.message)?;
    let value = value.ok_or("there is no such object")?;
    let dict = value.dict().ok_or("no image and no shading")?;
    // Both can be references (ISO 32000-2, 7.3.10).
    let key = |key: &[u8]| {
        dict.get(key)
            .and_then(|value| crate::pass::last(doc, value))
    };
    let image = key(b"Subtype").is_some_and(|own| own.as_name() == Some(b"Image"));
    if image && value.stream().is_some() || dict.get(b"ShadingType").is_some() {
        return Ok(());
    }
    if key(b"PatternType").and_then(|own| own.as_int()) != Some(2) {
        return Err("no image and no shading".to_string());
    }
    match dict.get(b"Shading") {
        Some(Object::Ref(id)) => Err(format!(
            "the pattern has its shading as an object, obj {} {}: name that",
            id.num, id.r#gen
        )),
        Some(_) => Ok(()),
        None => Err("a pattern without /Shading".to_string()),
    }
}

impl Sink for Chosen<'_, '_, '_> {
    fn omitted(&mut self, _: Omitted) {}

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        self.widgets += usize::from(is_widget(scope));
        let id = match scope {
            Scope::Form { form: value, .. }
            | Scope::Pattern { pattern: value, .. }
            | Scope::Glyph { font: value, .. } => value.id(),
            Scope::SoftMask { mask, .. } => mask.group.id(),
            Scope::Page { .. } | Scope::Annotation { .. } => None,
        };
        if let Some(id) = id {
            self.ran.keep(id, &mut self.pass.out.stored);
        }
        self.colours_enter(scope);
        self.pass.enter(scope)
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        self.widgets -= usize::from(is_widget(scope));
        self.colours_leave();
        self.pass.leave(scope);
    }

    fn lookup(&mut self, lookup: &Lookup<'_>) {
        if lookup.category == Category::Shading {
            self.shading_looked(lookup);
        }
        if lookup.category == Category::ColorSpace {
            self.space_looked(lookup.name);
        }
        if lookup.category == Category::XObject {
            self.drawn = lookup.found.map(|(value, _)| {
                let key = |key: &[u8]| value.dict().and_then(|dict| dict.get(key));
                let doc: &Document = self.pass.colors.doc;
                let image = |own: &Object| (own.as_name() == Some(b"Image")).then_some(());
                let kind = key(b"Subtype").and_then(|own| crate::pass::at_end(doc, own, image));
                kind.is_some()
                    && matches!(key(b"ImageMask"), Some(Object::Bool(true) | Object::Ref(_)))
            });
        }
    }

    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        let at = target(&op.span);
        let drawn = self.drawn.take();
        if self.items.contains_key(&at) {
            if !NAMES.contains(&op.name) {
                self.bad(
                    at,
                    &format!(
                        "no painting operator begins there, but {}",
                        String::from_utf8_lossy(op.name)
                    ),
                );
            } else if op.name == b"Do" && drawn == Some(false) {
                self.bad(
                    at,
                    "Do draws no image mask: name the image, or the operators of the form",
                );
            }
            self.runs(at, false);
        }
        if op.name == b"sh" {
            self.shading_operator(&op.span);
        }
        self.colours_operator(op);
        self.pass.follow(op)
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let state = paint.state;
        // Glyphs of a mode that only clips or hides paint nothing.
        let (fill, stroke) = match &paint.kind {
            PaintKind::Path { fill, stroke, .. } => (fill.is_some(), *stroke),
            PaintKind::Text { .. } => {
                let render = state.text.render;
                (
                    matches!(render, 0 | 2 | 4 | 6),
                    matches!(render, 1 | 2 | 5 | 6),
                )
            }
            PaintKind::Image(image) => (image.space.is_none() && image.masks.stencil, false),
            PaintKind::Shading { .. } => (false, false),
        };
        match &paint.kind {
            PaintKind::Image(image) => {
                if let Src::Value(value) = &image.dict {
                    self.picture_paint(value, image, state, paint.resources);
                }
            }
            PaintKind::Shading { shading, space } => {
                if let Some(id) = object_id(shading) {
                    self.runs(Target::Object(id), true);
                }
                let way = self.pass.colors.way_of(state);
                if let Some(span) = paint.spans.last() {
                    self.shading_paint(span, shading, space, way, paint.resources);
                }
            }
            PaintKind::Path { .. } | PaintKind::Text { .. } => {}
        }
        for (used, color) in [(fill, &state.fill), (stroke, &state.stroke)] {
            if used && let Some(pattern) = &color.pattern {
                let page = || Target::Object(pattern.pattern.holder());
                let by = paint.spans.last().map_or_else(page, target);
                let way = self.pass.colors.pattern_way(pattern, state);
                self.shading_pattern(pattern, by, way);
            }
        }
        if let Some(Target::Operator { stream, offset }) = paint.spans.last().map(target)
            && self.list.side(stream, offset).is_some()
        {
            let at = Target::Operator { stream, offset };
            self.runs(at, true);
            self.drawn_here(at);
            if let (PaintKind::Image(image), Some(span)) = (&paint.kind, paint.spans.last())
                && let (Src::Inline(_), Some(space)) = (&image.dict, &image.space)
            {
                self.inline_paint(at, *span, image, space, state, paint.resources);
            }
        }
        if let (Some(by), Some(begin)) = (paint.spans.last(), paint.spans.first()) {
            let shape = match &paint.kind {
                PaintKind::Path { .. } => Shape::Path,
                PaintKind::Text { .. } => Shape::Show,
                PaintKind::Image(_) | PaintKind::Shading { .. } => Shape::Mask,
            };
            // The glyphs of a Type 3 font are streams, and paint for themselves.
            let glyphs =
                matches!(&paint.kind, PaintKind::Text { font, .. } if font.type3.is_some());
            if !glyphs {
                let sides = [(fill, &state.fill), (stroke, &state.stroke)];
                self.colours_paint(sides, state, by, begin.from, shape);
            }
        }
        self.pass.follow_paint()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Sources, run_with};
    use ifpdf_model::{Bytes, Limits as OpenLimits};
    use std::cell::RefCell;

    /// What a run did: judgements of a use, shadings opened, steps and bytes kept at the end,
    /// comparisons of dictionaries.
    #[derive(Clone, Copy, Default)]
    pub(super) struct Counts {
        pub judged: usize,
        pub opened: usize,
        pub steps: u64,
        pub stored: usize,
        pub compared: usize,
        /// Entries of resource dictionaries gone over or copied.
        pub gone: u64,
        /// Inline images converted.
        pub made: usize,
        /// Bytes of settings and of mesh data copied.
        pub copied: usize,
        /// Dictionary entries weighed for a copy of a shading.
        pub weighed: usize,
        /// Images looked at for the image of a mask.
        pub searched: usize,
    }

    thread_local! {
        static COUNTS: RefCell<Counts> = RefCell::default();
    }

    pub(super) fn count(add: impl FnOnce(&mut Counts)) {
        COUNTS.with_borrow_mut(add);
    }

    pub(super) fn stream(dict: &str, data: &str) -> String {
        let length = data.len();
        format!("<< /Length {length} {dict} >>\nstream\n{data}\nendstream")
    }

    pub(super) fn axial() -> String {
        "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 99 0] /Function << /FunctionType 2 \
         /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >>"
            .into()
    }

    /// The list of the first `named` operators of object 4 over `objects`, from 1 on: one at
    /// `first` and then one each `step` bytes.
    fn counted(
        objects: &[String],
        named: usize,
        (first, step): (usize, usize),
    ) -> (RunReport, Counts) {
        let mut only = Selection::default();
        for n in 0..named {
            let at = ifpdf_content::Pos {
                stream: ifpdf_content::StreamRef::Object(ObjId::new(4, 0)),
                offset: (first + n * step) as u64,
            };
            only.add_operator(Span { from: at, to: at });
        }
        counted_list(objects, only)
    }

    fn counted_list(objects: &[String], only: Selection) -> (RunReport, Counts) {
        counted_with(objects, only, false)
    }

    fn counted_with(objects: &[String], only: Selection, copy_shared: bool) -> (RunReport, Counts) {
        let (report, counts) = counted_in(objects, only, copy_shared, &Limits::default());
        (report.unwrap(), counts)
    }

    /// The report, or the error that ended the run, with the counts up to it.
    pub(super) fn counted_in(
        objects: &[String],
        only: Selection,
        copy_shared: bool,
        limits: &Limits,
    ) -> (Result<RunReport, Error>, Counts) {
        let objects: Vec<Vec<u8>> = objects.iter().map(|own| own.as_bytes().to_vec()).collect();
        let bytes = Bytes::from(ifpdf_cos::testing::document(&objects));
        let mut doc = Document::open(bytes, &OpenLimits::default()).unwrap();
        let profile = |name: &str| -> Arc<[u8]> {
            let path = format!(
                "{}/../ifpdf-color/profiles/{name}",
                env!("CARGO_MANIFEST_DIR")
            );
            std::fs::read(path).unwrap().into()
        };
        let cmyk = profile("ISOcoated_v2_bas.ICC");
        let sources = Sources::new(profile("sGrey-v4.icc"), profile("sRGB.icc"), cmyk.clone());
        let mut colors = ColorTarget::new(cmyk, sources);
        colors.image_encode = Some(crate::ImageEncode::Flate);
        let plan = Plan {
            colors: Some(colors),
            ..Plan::default()
        };
        let options = RunOptions {
            only: Some(only),
            copy_shared,
            ..RunOptions::default()
        };
        COUNTS.take();
        let report = run_with(&mut doc, &plan, &options, limits);
        (report, COUNTS.take())
    }

    /// T10: 1,000 chosen `sh` of one shading whose data cannot be read: it is judged and opened
    /// once, and all have one text.
    #[test]
    fn a_refused_shading_is_opened_once() {
        let mesh = "/ShadingType 4 /ColorSpace /DeviceRGB /BitsPerCoordinate 8 /BitsPerComponent 8 \
                    /BitsPerFlag 8 /Decode [0 99 0 99 0 1 0 1 0 1] /Filter /FlateDecode";
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".into(),
            "<< /Type /Pages /Count 1 /MediaBox [0 0 99 99] /Kids [3 0 R] >>".into(),
            "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /Shading << /A 5 0 R >> >> >>"
                .into(),
            stream("", &"/A sh ".repeat(1000)),
            stream(mesh, "no data"),
        ];
        let (report, counts) = counted(&objects, 1000, (0, 6));
        let mut texts = report.items.iter().map(|item| match &item.outcome {
            Outcome::Left { code, text } if *code == code::NOT_READY => text,
            other => panic!("{other:?}"),
        });
        let first = texts.next().unwrap();
        assert!(texts.all(|text| Arc::ptr_eq(text, first)));
        assert_eq!(
            (report.items.len(), counts.judged, counts.opened),
            (1000, 1, 1)
        );
    }

    /// T10: a chosen image whose data cannot be read, shown by 1,000 `Do`: judged and opened once.
    #[test]
    fn a_refused_image_is_opened_once() {
        let image = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceRGB \
                     /BitsPerComponent 8 /Filter /DCTDecode";
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".into(),
            "<< /Type /Pages /Count 1 /MediaBox [0 0 99 99] /Kids [3 0 R] >>".into(),
            "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /XObject << /A 5 0 R >> >> >>"
                .into(),
            stream("", &"/A Do ".repeat(1000)),
            stream(image, "no data"),
        ];
        let mut only = Selection::default();
        only.add_object(ObjId::new(5, 0));
        let (report, counts) = counted_list(&objects, only);
        let left = |item: &Item| matches!(item.outcome, Outcome::Left { .. });
        assert!(report.items.iter().all(left), "{:?}", report.items);
        assert_eq!(
            (report.items.len(), counts.judged, counts.opened),
            (1, 1, 1)
        );
    }

    /// T10: n chosen `sh` beside m objects that hold shadings and m pages that fail: twice as many
    /// of both cost about twice the steps.
    #[test]
    fn the_steps_grow_with_the_items_and_the_objects() {
        let steps = |n: usize, m: usize| {
            let mut objects: Vec<String> = vec![String::new(); 6];
            let mut put = |object: String| {
                objects.push(object);
                objects.len()
            };
            let mut entries = String::new();
            let content: String = (0..n).map(|k| format!("/S{k:04} sh ")).collect();
            for k in 0..n {
                let own = put(axial());
                entries += &format!("/S{k:04} {own} 0 R ");
            }
            let mut unnamed = String::new();
            for k in 0..m * 20 {
                let own = put(axial());
                let form = put(stream(
                    &format!(
                        "/Type /XObject /Subtype /Form /BBox [0 0 9 9] /Resources << /Shading << /A \
                         {own} 0 R >> >>"
                    ),
                    "/A sh",
                ));
                unnamed += &format!("/F{k} {form} 0 R ");
            }
            let mut kids = String::from("3 0 R ");
            for _ in 0..m {
                let page = put(format!(
                    "<< /Type /Page /Parent 2 0 R /Contents 5 0 R /Resources << /XObject << {unnamed} >> \
                     >> >>"
                ));
                kids += &format!("{page} 0 R ");
            }
            objects[0] = "<< /Type /Catalog /Pages 2 0 R >>".into();
            objects[1] = format!(
                "<< /Type /Pages /Count {} /MediaBox [0 0 99 99] /Kids [{kids}] >>",
                m + 1
            );
            objects[2] = format!(
                "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /Shading << {entries} >> >> >>"
            );
            objects[3] = stream("", &content);
            objects[4] = stream("", &"[".repeat(5000));
            objects[5] = "null".into();
            let (report, counts) = counted(&objects, n, (0, 10));
            let changed = |item: &Item| item.outcome == Outcome::Changed;
            assert!(report.items.iter().all(changed), "{:?}", report.items);
            counts.steps
        };
        let (one, two) = (steps(40, 2), steps(80, 4));
        assert!(two * 10 < one * 22, "{one} {two}");
    }

    /// T10: n chosen paths in colours of their own beside m settings that serve others, in a chain
    /// of `sc` behind one `cs`, and m forms with a setting each.
    #[test]
    fn the_steps_grow_with_the_settings() {
        let steps = |n: usize, m: usize| {
            let item = "1 0 0 rg 1 1 2 2 re f ";
            let chain = "0 1 0 sc 1 1 2 2 re f ".repeat(m);
            let content = format!("{}/DeviceRGB cs {chain}", item.repeat(n));
            let form = |own: &str| stream("/Type /XObject /Subtype /Form /BBox [0 0 9 9]", own);
            let names: String = (0..m).map(|k| format!("/F{k} {} 0 R ", 6 + k)).collect();
            let calls: String = (0..m).map(|k| format!("/F{k} Do ")).collect();
            let mut objects = vec![
                "<< /Type /Catalog /Pages 2 0 R >>".into(),
                "<< /Type /Pages /Count 1 /MediaBox [0 0 99 99] /Kids [3 0 R] >>".into(),
                format!(
                    "<< /Type /Page /Parent 2 0 R /Contents [4 0 R 5 0 R] /Resources << /XObject << \
                     {names} >> >> >>"
                ),
                stream("", &content),
                stream("", &calls),
            ];
            objects.extend((0..m).map(|_| form("0 0 1 rg 1 1 2 2 re f")));
            let (report, counts) = counted(&objects, n, (20, item.len()));
            let changed = |item: &Item| item.outcome == Outcome::Changed;
            assert!(report.items.iter().all(changed), "{:?}", report.items);
            counts.steps
        };
        let (one, two) = (steps(100, 100), steps(200, 200));
        assert!(two * 10 < one * 22, "{one} {two}");
    }

    /// T10: n chosen paths in one stream that m pages have, each with resources of its own: twice as
    /// many pages compare about twice as many dictionaries, where a search of all would be four times.
    #[test]
    fn the_dictionaries_of_a_stream_are_not_gone_over() {
        let compared = |m: usize| {
            let item = "1 0 0 rg 1 1 2 2 re f ";
            let kids: String = (0..m).map(|k| format!("{} 0 R ", 5 + k)).collect();
            let mut objects = vec![
                "<< /Type /Catalog /Pages 2 0 R >>".into(),
                format!("<< /Type /Pages /Count {m} /MediaBox [0 0 99 99] /Kids [{kids}] >>"),
                "null".into(),
                stream("", &item.repeat(4)),
            ];
            let page = "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << >> >>";
            objects.extend((0..m).map(|_| page.to_string()));
            let (report, counts) = counted(&objects, 4, (20, item.len()));
            let changed = |item: &Item| item.outcome == Outcome::Changed && item.pages.len() == m;
            assert!(report.items.iter().all(changed), "{:?}", report.items);
            counts.compared
        };
        let (one, two) = (compared(200), compared(400));
        assert!(one > 0 && two < one * 3, "{one} {two}");
    }

    /// T10: paths that can have no colour of their own have one text.
    #[test]
    fn a_refused_colour_has_one_text() {
        let item = "1 1 2 2 re 9 w f ";
        // The last one is not chosen, so the setting stays.
        let content = format!("1 0 0 rg {}1 1 2 2 re f", item.repeat(9));
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".into(),
            "<< /Type /Pages /Count 1 /MediaBox [0 0 99 99] /Kids [3 0 R] >>".into(),
            "<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".into(),
            stream("", &content),
        ];
        let mut only = Selection::default();
        for n in 0..9 {
            let at = ifpdf_content::Pos {
                stream: ifpdf_content::StreamRef::Object(ObjId::new(4, 0)),
                offset: (9 + n * item.len() + item.len() - 2) as u64,
            };
            only.add_operator(Span { from: at, to: at });
        }
        let (report, _) = counted_with(&objects, only, true);
        let mut texts = report.items.iter().map(|item| match &item.outcome {
            Outcome::Left { code, text } if *code == code::NOT_READY => text,
            other => panic!("{other:?}"),
        });
        let first = texts.next().unwrap();
        assert!(texts.all(|text| Arc::ptr_eq(text, first)));
    }
}
