//! Conversion to PDF/X.
//!
//! [`convert`] judges every PDF/X claim present (and under [`Mode::X4`] the target) by its own
//! part (R0), refuses before any edit on the plan of rule classes ([`class`]) and on the census
//! of the lowering, then runs the steps, each in its own transaction: the output intent field,
//! transfer functions, the keys of halftones 6.13 forbids, the lowering of the mode through
//! `ifpdf_version::lower` (flattening below PDF 1.4, optional content below 1.5, the header),
//! under `X4` the default optional content configuration and `/Colorants`, boxes, `LZWDecode`
//! streams, fonts, the annotations of class `Remove`, the `X4` metadata; last R1 by every judged
//! part. It never writes a claim: [`write`](crate::write) does. A part is judged by what is written:
//! where an object nothing reaches breaks a rule, all such objects are freed first.
mod colorants;
mod halftone;
mod layers;
pub mod lzw;
mod plan;
mod steps;
mod xmp;

pub use halftone::halftone_incomplete;
pub use plan::{Class, Field, Item, class};
pub(crate) use xmp::claim;

use std::collections::BTreeSet;

use ifpdf_conform::{
    Claim, Date, Edit, Error, Finding, Level, Limits, Note, Options, Part, Report,
};
use ifpdf_cos::{ErrorKind, ObjId, Version};
use ifpdf_model::{Batch, Bytes, Document};

/// The input is PDF 2.0 (D2).
pub const VERSION: &str = "pdfx.version";
/// The file cannot conform under the policy.
pub const CANNOT_CONFORM: &str = "pdfx.cannot_conform";
/// Warning: a violation kept under `Keep`.
pub const KEPT: &str = "pdfx.kept";
/// Warning: an object removed under `Remove`.
pub const REMOVED: &str = "pdfx.removed";
/// Warning: a `Fix` step or a field ran, with its number of objects.
pub const FIXED: &str = "pdfx.fixed";
/// Warning: a claim is dropped, or the file is written without a PDF/X claim.
pub const NO_CLAIM: &str = "pdfx.no_claim";

/// The `-dPDFX` mode (D1, T301).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Mode {
    /// `-dPDFX=1`: PDF 1.3, TrimBox only, no claim of the engine's own.
    X1,
    /// `-dPDFX=3` (also bare, `true`, `false`, `2`): PDF 1.3, no claim of the engine's own.
    X3,
    /// `-dPDFX=4`: PDF 1.6, the PDF/X-4 claim when R1 allows it.
    X4,
}

impl Mode {
    /// The version the mode writes (D2, T302).
    pub fn version(self) -> Version {
        match self {
            Mode::X1 | Mode::X3 => Version { major: 1, minor: 3 },
            Mode::X4 => Version { major: 1, minor: 6 },
        }
    }

    /// The `-dPDFX` value of the mode.
    pub fn number(self) -> u8 {
        match self {
            Mode::X1 => 1,
            Mode::X3 => 3,
            Mode::X4 => 4,
        }
    }
}

/// What to do with what the conversion does not fix (D8, T310); the gs value of
/// `-dPDFACompatibilityPolicy` in brackets.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Policy {
    /// (0) `Fix` steps run; violations of classes `Remove` and `Cannot` stay (`pdfx.kept`);
    /// claims R1 does not allow are dropped (`pdfx.no_claim`).
    Keep,
    /// (1) Class `Remove` is removed (`pdfx.removed`); class `Cannot` refuses on the plan.
    Remove,
    /// (2) Classes `Remove` and `Cannot` refuse on the plan; a claim R1 does not allow
    /// refuses.
    Fail,
}

/// The `GTS_PDFX` output intent of the target (D9).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PdfxIntent {
    /// The ICC profile (`/DestOutputProfile`).
    pub profile: Bytes,
    /// `/OutputConditionIdentifier`; not empty.
    pub condition_identifier: String,
    /// `/OutputCondition`.
    pub condition: Option<String>,
    /// `/RegistryName`.
    pub registry_name: Option<String>,
    /// `/Info`.
    pub info: Option<String>,
}

/// The conversion target.
#[derive(Clone, Debug)]
pub struct PdfxTarget {
    pub mode: Mode,
    pub policy: Policy,
    /// Written where an output intent rule fails (D9); `None`: those rules are `Cannot`.
    pub output_intent: Option<PdfxIntent>,
    /// The date of the edit: `xmp:ModifyDate`, `xmp:MetadataDate`, `/ModDate` (T31), and
    /// `xmp:CreateDate` when the file has none (D6).
    pub date: Option<Date>,
    /// `dc:title` when neither `/Info` nor the packet has one (D6, `X4`).
    pub title: Option<String>,
    /// `pdf:Trapped` when neither `/Info` nor the packet has one (D6, `X4`); the engine never
    /// invents it.
    pub trapped: Option<bool>,
    /// Font embedding for `pdfx.font.embedded` (D9).
    pub fonts: Option<ifpdf_font::embed::Embed>,
    /// Transparency flattening of the lowering below PDF 1.4 (D9); `None` and transparency
    /// below 1.4: `version.lower`.
    pub flatten: Option<ifpdf_flatten::Flatten>,
}

/// A step that ran, with its number of objects.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Step {
    pub kind: &'static str,
    pub objects: usize,
}

/// A part judged by the conversion: a claim of the file, or the `X4` target.
#[derive(Clone, Debug)]
pub struct Judged {
    pub part: &'static Part,
    /// The file claims the part (else it is the target only).
    pub claimed: bool,
    /// R0.
    pub before: Report,
    /// R1.
    pub after: Report,
    /// R1 allows the claim.
    pub allowed: bool,
}

/// The outcome of [`convert`].
#[derive(Clone, Debug)]
pub struct Converted {
    pub mode: Mode,
    pub policy: Policy,
    pub judged: Vec<Judged>,
    /// Claims R1 does not allow, dropped under `Keep`.
    pub dropped: Vec<Claim>,
    /// `X4`: [`write`](crate::write) writes the PDF/X-4 claim.
    pub claimable: bool,
    /// The lowering of the mode.
    pub lowered: Option<ifpdf_version::Lowered>,
    pub fixed: Vec<Step>,
    pub removed: Vec<Step>,
    /// Violations kept under `Keep` and what else keeps R1 from a claim; none of a part whose R1 is
    /// clean.
    pub kept: Vec<Item>,
    pub warnings: Vec<Note>,
}

/// A step in its own transaction; a set error comes back as itself.
pub(crate) fn batch<T>(
    doc: &mut Document,
    f: impl FnOnce(&mut Batch<'_>) -> Result<T, Error>,
) -> Result<T, Error> {
    let mut failure = None;
    let result = doc.batch(|batch| match f(batch) {
        Ok(value) => Ok(Some(value)),
        Err(error) => {
            failure = Some(error);
            Err(ifpdf_model::Error::new(
                ErrorKind::Argument,
                "conversion step failed",
            ))
        }
    });
    match (result, failure) {
        (_, Some(error)) => Err(error),
        (Ok(Some(value)), None) => Ok(value),
        (Ok(None), None) => Err(Error::new(CANNOT_CONFORM, "conversion step gave no value")),
        (Err(error), None) => Err(error.into()),
    }
}

/// `1.3` of a version.
fn dotted(version: Version) -> String {
    format!("{}.{}", version.major, version.minor)
}

/// An error of `ifpdf-version` with its code (`version.lower`, `version.layers`).
fn version_error(error: ifpdf_version::Error) -> Error {
    let code = if error.code == ifpdf_version::LAYERS {
        ifpdf_version::LAYERS
    } else {
        ifpdf_version::LOWER
    };
    let text = match error.page {
        Some(page) => format!("{} (page {page})", error.text),
        None => error.text,
    };
    let out = Error::new(code, text);
    match error.object {
        Some(id) => out.at(id),
        None => out,
    }
}

/// The check of `doc` by `part`.
fn check(doc: &Document, part: &'static Part, limits: &Limits) -> Result<Report, Error> {
    let options = Options {
        part: Some(part),
        limits: *limits,
    };
    ifpdf_conform::check(doc, &crate::SET, &options)
}

/// Whether an object nothing reaches keeps `report` from `Conforms`: a blocking item names one of
/// `loose`, or there is one and an `unchecked` item, which names no object.
fn blamed(report: &Report, loose: &BTreeSet<ObjId>) -> bool {
    let errors = |finding: &&Finding| finding.level == Level::Error;
    let named = report.findings.iter().filter(errors).count();
    let mut items = plan::blocking(report, &[]).enumerate();
    items.any(|(at, (_, object, _))| match object {
        Some(id) => loose.contains(&id),
        None => at >= named && !loose.is_empty(),
    })
}

/// The reports of `reports` with those checked again that an object nothing reaches spoils: every
/// such object is freed, for [`write`](crate::write) never writes one. `None`: nothing was freed.
///
fn without_leftovers(
    doc: &mut Document,
    reports: &[(&'static Part, Report)],
    limits: &Limits,
) -> Result<Option<Vec<(&'static Part, Report)>>, Error> {
    let blocked = |(_, report): &(_, Report)| plan::blocking(report, &[]).next().is_some();
    if !reports.iter().any(blocked) {
        return Ok(None);
    }
    let loose = steps::unreachable(doc);
    if !reports.iter().any(|(_, report)| blamed(report, &loose)) {
        return Ok(None);
    }
    batch(doc, |batch| {
        for &id in &loose {
            batch.free(id)?;
        }
        Ok(())
    })?;
    let again = reports.iter().map(|(part, report)| {
        let report = match blamed(report, &loose) {
            true => check(doc, part, limits)?,
            false => report.clone(),
        };
        Ok((*part, report))
    });
    again.collect::<Result<_, Error>>().map(Some)
}

/// [`check`] of the document as it is written ([`without_leftovers`]).
fn check_written(
    doc: &mut Document,
    part: &'static Part,
    limits: &Limits,
) -> Result<Report, Error> {
    let report = check(doc, part, limits)?;
    let mut again = without_leftovers(doc, &[(part, report.clone())], limits)?;
    let again = again.as_mut().and_then(Vec::pop);
    Ok(again.map_or(report, |(_, report)| report))
}

/// How many different reasons [`Left`] names.
const REASONS: usize = 20;

/// What a step had to leave, by reason: the number of places and the first of them.
#[derive(Default)]
pub(crate) struct Left {
    reasons: Vec<(String, usize, Option<ObjId>)>,
    more: usize,
}

impl Left {
    pub(crate) fn add(&mut self, object: Option<ObjId>, reason: impl Into<String>) {
        let reason = reason.into();
        let known = self.reasons.iter().position(|(known, ..)| *known == reason);
        if let Some((_, count, _)) = known.and_then(|at| self.reasons.get_mut(at)) {
            *count += 1;
        } else if self.reasons.len() < REASONS {
            self.reasons.push((reason, 1, object));
        } else {
            self.more += 1;
        }
    }

    /// `left <n> (first: object 7 0): <reason>; …`; nothing left: `None`.
    fn text(&self) -> Option<String> {
        let mut text: Vec<String> = self
            .reasons
            .iter()
            .map(|(reason, count, object)| {
                let first = object
                    .map(|id| format!(" (first: object {} {})", id.num, id.r#gen))
                    .unwrap_or_default();
                format!("left {count}{first}: {reason}")
            })
            .collect();
        if self.more > 0 {
            text.push(format!("left {} more", self.more));
        }
        (!text.is_empty()).then(|| text.join("; "))
    }
}

/// The objects it wrote, what its note says beyond their number, and what it left.
///
#[derive(Default)]
pub(crate) struct Done {
    pub(crate) objects: usize,
    pub(crate) tail: String,
    pub(crate) left: Left,
}

impl Done {
    /// The step `kind` in `fixed` with the tail of its note in `tails`; with nothing changed, what
    /// it left as a `pdfx.kept` note in `kept`.
    fn record(
        self,
        kind: &'static str,
        fixed: &mut Vec<Step>,
        tails: &mut Vec<(&'static str, String)>,
        kept: &mut Vec<Note>,
    ) {
        let left = self.left.text();
        if self.objects > 0 {
            let left = left.map(|text| format!("; {text}")).unwrap_or_default();
            tails.push((kind, format!("{}{left}", self.tail)));
            fixed.push(Step {
                kind,
                objects: self.objects,
            });
        } else if let Some(text) = left {
            kept.push(Note {
                code: KEPT,
                text: format!("{kind}: {text}"),
            });
        }
    }
}

/// Whether a report of `reports` has a finding or an `unchecked` item of one of `rules`.
fn reported(reports: &[(&'static Part, Report)], rules: &[&str]) -> bool {
    reports.iter().any(|(_, report)| {
        let found = report.findings.iter().map(|finding| finding.rule);
        let unchecked = report.unchecked.iter().map(|item| item.rule);
        found.chain(unchecked).any(|rule| rules.contains(&rule))
    })
}

/// What only the author can state of what keeps the PDF/X-4 claim away, for the end of a message:
/// `/Trapped` by its rule, the date keys as [`xmp::undated`] gives them; nothing: empty.
fn asked(blockers: &[Item], dates: &[&'static str]) -> String {
    let trapped = blockers
        .iter()
        .any(|item| item.rule == "pdfx.trapped.value")
        .then_some("/Trapped");
    let keys: Vec<&str> = trapped.into_iter().chain(dates.iter().copied()).collect();
    if keys.is_empty() {
        return String::new();
    }
    format!(
        "; only the author can state this: {} in the /DOCINFO of a definition file after the input",
        keys.join(", ")
    )
}

/// The refusal of R1 of PDF/X-4 under `X4`, with what the author can do.
fn refused(blockers: &[Item], dates: &[&'static str]) -> Error {
    let mut error = plan::cannot_conform(blockers);
    error.message.push_str(&asked(blockers, dates));
    error
}

/// The refusal of the claim of another part under `X4`.
fn conflicting(part: &Part) -> Error {
    Error::new(
        CANNOT_CONFORM,
        format!(
            "the claim {} conflicts with the PDF/X-4 claim of -dPDFX=4 (ISO 15930-7, 6.10.2)",
            part.name
        ),
    )
}

/// `pdfx.kept` notes: one per rule with its number of places.
fn kept_notes(items: &[Item]) -> Vec<Note> {
    let mut counts: Vec<(&str, &str, usize)> = Vec::new();
    for item in items {
        match counts
            .iter_mut()
            .find(|(part, rule, _)| *part == item.part && *rule == item.rule)
        {
            Some(entry) => entry.2 += 1,
            None => counts.push((item.part, item.rule, 1)),
        }
    }
    counts
        .into_iter()
        .map(|(part, rule, count)| Note {
            code: KEPT,
            text: format!("{part} {rule}: {count} place(s) kept"),
        })
        .collect()
}

/// The refusal of a feature the lowering to `goal` cannot take out.
fn lowerable(
    census: &ifpdf_version::Census,
    goal: Version,
    target: &PdfxTarget,
) -> Result<(), Error> {
    for found in &census.features {
        if found.class == ifpdf_version::Class::Refuse {
            return Err(version_error(found.refusal(goal)));
        }
        if found.feature == ifpdf_version::Feature::Transparency && target.flatten.is_none() {
            let page = found
                .places
                .first()
                .and_then(|place| place.page)
                .unwrap_or(1);
            return Err(Error::new(
                ifpdf_version::LOWER,
                format!(
                    "lowering to PDF {}: flattening below PDF 1.4 needs a CMYK output profile (transparency on page {page})",
                    dotted(goal)
                ),
            ));
        }
    }
    Ok(())
}

/// Convert the document by `target` in memory. A refusal on the plan leaves the document as
/// it was; an error after the plan leaves it edited, and the caller does not write it.
///
/// # Examples
///
/// ```no_run
/// use ifpdf_model::{Bytes, Document, Limits};
/// use ifpdf_pdfx::{Mode, PdfxTarget, Policy};
///
/// let bytes = std::fs::read("input.pdf")?;
/// let mut doc = Document::open(Bytes::from(bytes), &Limits::default())?;
/// let target = PdfxTarget {
///     mode: Mode::X4,
///     policy: Policy::Keep,
///     output_intent: None,
///     date: None,
///     title: None,
///     trapped: None,
///     fonts: None,
///     flatten: None,
/// };
/// let converted = ifpdf_pdfx::convert(&mut doc, &target, &ifpdf_conform::Limits::default())?;
/// for note in &converted.warnings {
///     eprintln!("Warning: {}: {}", note.code, note.text);
/// }
/// println!("write adds the PDF/X-4 claim: {}", converted.claimable);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn convert(
    doc: &mut Document,
    target: &PdfxTarget,
    limits: &Limits,
) -> Result<Converted, Error> {
    let mode = target.mode;
    let goal = mode.version();
    if doc.version() >= (Version { major: 2, minor: 0 }) {
        return Err(Error::new(
            VERSION,
            format!(
                "the input is PDF {}: PDF/X is written from PDF 1.x only",
                dotted(doc.version())
            ),
        ));
    }
    // 1. The parts to judge (T307): every PDF/X claim present, under `X4` the target too.
    use ifpdf_conform::RuleSet;
    let claims = crate::SET.claims(doc, limits)?;
    // The claims the metadata step takes out of a packet that states several are not judged: they
    // conflict with the target from the start.
    let taken = match mode {
        Mode::X4 => xmp::taken(doc, limits),
        Mode::X1 | Mode::X3 => Default::default(),
    };
    let mut conflict: Vec<&str> = Vec::new();
    let mut parts: Vec<(&'static Part, bool)> = Vec::new();
    for claim in &claims {
        if taken.contains(&claim.value) {
            if target.policy == Policy::Fail {
                return Err(conflicting(claim.part));
            }
            conflict.push(claim.part.name);
        } else if !parts.iter().any(|(part, _)| **part == *claim.part) {
            parts.push((claim.part, true));
        }
    }
    if mode == Mode::X4 && !parts.iter().any(|(part, _)| **part == crate::X4) {
        parts.push((&crate::X4, false));
    }
    let mut before = Vec::new();
    let mut kept = Vec::new();
    for (part, _) in &parts {
        if part.supported {
            before.push((*part, check(doc, part, limits)?));
        } else {
            kept.push(Item {
                part: part.name,
                rule: "unsupported part",
                object: None,
                reason: "the engine has no rules of this part".into(),
            });
        }
    }
    // 2. Refusals before any edit but the freeing of what nothing reaches, which a refusal takes
    // back: the census of the lowering (T303), the plan (T309, T310).
    let ppi = target.flatten.as_ref().map_or(720, |flatten| flatten.ppi);
    let version_limits = ifpdf_version::Limits::for_ppi(ppi);
    let (planned, mut plan) = doc.all_or_nothing(|doc| {
        let again = without_leftovers(doc, &before, limits)?;
        let planned = again.unwrap_or_else(|| before.clone());
        let census = ifpdf_version::census(doc, goal, &version_limits).map_err(version_error)?;
        lowerable(&census, goal, target)?;
        let plan = plan::plan(doc, &planned, target, limits, &census);
        if let Some(error) = plan::refusal(&plan, target.policy) {
            return Err(error);
        }
        if target.policy != Policy::Keep && !kept.is_empty() {
            return Err(plan::cannot_conform(&kept));
        }
        Ok((planned, plan))
    })?;
    kept.extend(plan.cannot.iter().cloned());
    if target.policy == Policy::Keep {
        kept.extend(plan.remove.iter().cloned());
    }
    let mut warnings = Vec::new();
    let mut fixed = Vec::new();
    let mut removed = Vec::new();
    // The tails of the notes of `fixed`, and the notes of steps that only left something.
    let mut tails: Vec<(&'static str, String)> = Vec::new();
    let mut idle: Vec<Note> = Vec::new();
    // 3. Fields and steps.
    if plan.intent
        && let Some(intent) = &target.output_intent
        && steps::intent(doc, intent)?
    {
        fixed.push(Step {
            kind: "output_intent",
            objects: 1,
        });
    }
    // Before the lowering: the flattening renders pages, and `/TR` is removed, not applied
    // (D7).
    let objects = steps::transfer(doc, mode)?;
    if objects > 0 {
        fixed.push(Step {
            kind: "transfer",
            objects,
        });
    }
    // After the intent: the primary inks are those of its profile's space.
    let intent = fixed.iter().any(|step| step.kind == "output_intent");
    if intent || reported(&planned, &[crate::walk::HALFTONE]) {
        let judged: Vec<&'static Part> = before.iter().map(|(part, _)| *part).collect();
        halftone::run(doc, &judged, limits)?.record("halftones", &mut fixed, &mut tails, &mut idle);
    }
    let order = ifpdf_version::Lower {
        version: goal,
        flatten: target.flatten.clone(),
    };
    let listed = steps::listed(doc);
    let lowered = ifpdf_version::lower(doc, &order, &version_limits).map_err(version_error)?;
    if !lowered.flattened.is_empty() {
        // An annotation drawn into the image of its page is not kept.
        let left = steps::listed(doc);
        kept.retain(|item| {
            item.object
                .is_none_or(|id| !listed.contains(&id) || left.contains(&id))
        });
        fixed.push(Step {
            kind: "flatten",
            objects: lowered.flattened.len(),
        });
    }
    if mode == Mode::X4 && reported(&planned, &[crate::oc::NAME, crate::oc::ORDER]) {
        layers::run(doc, limits)?.record("layers", &mut fixed, &mut tails, &mut idle);
    }
    if mode == Mode::X4 && reported(&planned, &[crate::color::DEVICEN_COLORANTS]) {
        colorants::run(doc, limits)?.record("colorants", &mut fixed, &mut tails, &mut idle);
    }
    let objects = steps::boxes(doc, mode)?;
    if objects > 0 {
        fixed.push(Step {
            kind: "boxes",
            objects,
        });
        // Under `Remove` the annotations inside the BleedBox just written join the plan
        // (`Keep` and `Fail` meet them in R1).
        if target.policy == Policy::Remove {
            let mut reports = Vec::new();
            for (part, _) in &before {
                reports.push((*part, check_written(doc, part, limits)?));
            }
            plan::boxed(doc, &reports, mode, &mut plan);
            if let Some(error) = plan::refusal(&plan, target.policy) {
                return Err(error);
            }
        }
    }
    // A freed stream needs no other filter.
    plan.lzw.retain(|id| doc.store().live_gen(id.num).is_some());
    if !plan.lzw.is_empty() {
        let objects = batch(doc, |batch| lzw::run(batch, &plan.lzw, limits))?;
        fixed.push(Step {
            kind: "lzw",
            objects,
        });
    }
    if plan.fonts
        && let Some(embed) = &target.fonts
    {
        let limits = ifpdf_font::embed::Limits::default();
        let report = ifpdf_font::embed::run(doc, embed, &limits).map_err(|error| {
            Error::new(
                CANNOT_CONFORM,
                format!("fonts: {}: {}", error.code, error.text),
            )
        })?;
        warnings.extend(embed.whole_refused(&report, &limits).map(|text| Note {
            code: ifpdf_font::embed::LIMIT,
            text,
        }));
        fixed.push(Step {
            kind: "fonts",
            objects: report.embedded.len(),
        });
    }
    if target.policy == Policy::Remove && !plan.annots.is_empty() {
        let objects = steps::remove_annots(doc, &plan.annots)?;
        if objects > 0 {
            removed.push(Step {
                kind: "annotations",
                objects,
            });
            warnings.push(Note {
                code: REMOVED,
                text: format!(
                    "{objects} annotation(s) not entirely outside the BleedBox removed (ISO 15930-7, 6.17)"
                ),
            });
        }
    }
    // Without a date of the edit: the date keys the author has to give, before the metadata step
    // writes over what it reads.
    let mut dates = Vec::new();
    if mode == Mode::X4 {
        if target.date.is_none() {
            dates = batch(doc, |batch| xmp::undated(batch))?;
        }
        let fields = xmp::Fields {
            date: target.date.as_ref(),
            title: target.title.as_deref(),
            trapped: target.trapped,
        };
        let objects = batch(doc, |batch| xmp::metadata(batch, &fields))?;
        if objects > 0 {
            fixed.push(Step {
                kind: "metadata",
                objects,
            });
        }
        // What it took out goes from `/Info` too, before R1: the two have to agree (ISO 15930-7,
        // Table 3).
        for claim in claims.iter().filter(|claim| taken.contains(&claim.value)) {
            batch(doc, |batch| crate::keep::drop_claim(batch, claim))?;
        }
        let info = crate::facts::info_text(doc, b"GTS_PDFXVersion");
        if let Some(value) = info.filter(|value| taken.contains(value)) {
            batch(doc, |batch| crate::drop_unknown_claim(batch, &value))?;
        }
    }
    if let Some(date) = &target.date {
        for claim in claims.iter().filter(|claim| !taken.contains(&claim.value)) {
            batch(doc, |batch| {
                crate::keep::maintain(batch, claim, Edit::Content, date)
            })?;
        }
    }
    // Before R1, which judges the packet as it is written.
    if batch(doc, crate::keep::drop_pdfa)? {
        warnings.push(Note {
            code: NO_CLAIM,
            text: "the PDF/A claim is dropped: the conversion to PDF/X does not check PDF/A"
                .to_owned(),
        });
    }
    for step in &fixed {
        let tail = tails.iter().find(|(kind, _)| *kind == step.kind);
        let tail = tail.map(|(_, tail)| tail.as_str()).unwrap_or_default();
        warnings.push(Note {
            code: FIXED,
            text: format!("{}: {} object(s){tail}", step.kind, step.objects),
        });
    }
    // 4. R1: the claims of the file first; one R1 does not allow is dropped (`Keep`) or
    // refuses; then the `X4` target, after the drops.
    let mut judged = Vec::new();
    let mut dropped = Vec::new();
    for (part, report) in &before {
        let claimed = parts
            .iter()
            .any(|(own, claimed)| **own == **part && *claimed);
        if !claimed {
            continue;
        }
        let after = check_written(doc, part, limits)?;
        let blockers: Vec<Item> = plan::blocking(&after, &["pdfx.trailer.id"])
            .map(|(rule, object, reason)| Item {
                part: part.name,
                rule,
                object,
                reason,
            })
            .collect();
        let mut allowed = blockers.is_empty();
        if allowed {
            // R1 finds none of what R0 found.
            kept.retain(|item| item.part != part.name);
        }
        if !allowed {
            if target.policy != Policy::Keep {
                return Err(if mode == Mode::X4 && **part == crate::X4 {
                    refused(&blockers, &dates)
                } else {
                    plan::cannot_conform(&blockers)
                });
            }
            let mut known = plan::Known::of(part, &kept);
            kept.extend(blockers.into_iter().filter(|item| known.add(item)));
        } else if mode == Mode::X4 && **part != crate::X4 {
            // One `GTS_PDFXVersion` per file: `/Info` and the packet carry the same value
            // (ISO 15930-7, 6.10.2, Table 3), so a claim of another part conflicts with the
            // PDF/X-4 claim the mode writes.
            if target.policy == Policy::Fail {
                return Err(conflicting(part));
            }
            allowed = false;
            conflict.push(part.name);
        }
        judged.push(Judged {
            part,
            claimed: true,
            before: report.clone(),
            after,
            allowed,
        });
    }
    for claim in &claims {
        let allowed = judged
            .iter()
            .any(|judged| *judged.part == *claim.part && judged.allowed);
        if !allowed {
            batch(doc, |batch| crate::keep::drop_claim(batch, claim))?;
            let why = if conflict.contains(&claim.part.name) {
                "it conflicts with the PDF/X-4 claim (ISO 15930-7, 6.10.2)"
            } else {
                "the converted file does not conform to it"
            };
            warnings.push(Note {
                code: NO_CLAIM,
                text: format!("the claim {} is dropped: {why}", claim.part.name),
            });
            dropped.push(claim.clone());
        }
    }
    let mut claimable = false;
    let mut advice = String::new();
    if mode == Mode::X4 {
        let claimed = judged
            .iter()
            .any(|judged| *judged.part == crate::X4 && judged.allowed);
        let report = before
            .iter()
            .find(|(part, _)| **part == crate::X4)
            .map(|(_, report)| report.clone());
        let after = check_written(doc, &crate::X4, limits)?;
        let skip: &[&str] = if claimed {
            &["pdfx.trailer.id"]
        } else {
            &["pdfx.trailer.id", "pdfx.id.version"]
        };
        let blockers: Vec<Item> = plan::blocking(&after, skip)
            .map(|(rule, object, reason)| Item {
                part: crate::X4.name,
                rule,
                object,
                reason,
            })
            .collect();
        claimable = blockers.is_empty();
        if claimable {
            kept.retain(|item| item.part != crate::X4.name);
        }
        if !claimable {
            if target.policy != Policy::Keep {
                return Err(refused(&blockers, &dates));
            }
            advice = asked(&blockers, &dates);
            let mut known = plan::Known::of(&crate::X4, &kept);
            kept.extend(blockers.into_iter().filter(|item| known.add(item)));
        }
        judged.retain(|judged| *judged.part != crate::X4);
        if let Some(report) = report {
            judged.push(Judged {
                part: &crate::X4,
                claimed,
                before: report,
                after,
                allowed: claimable,
            });
        }
    }
    let mut first = kept_notes(&kept);
    first.append(&mut idle);
    warnings.splice(0..0, first);
    let any = claimable || judged.iter().any(|judged| judged.claimed && judged.allowed);
    if !any {
        warnings.push(Note {
            code: NO_CLAIM,
            text: match mode {
                Mode::X4 => format!("the file is written without the PDF/X-4 claim{advice}"),
                _ => format!(
                    "-dPDFX={} writes no GTS_PDFXVersion; a definition file's /DOCINFO gives it",
                    mode.number()
                ),
            },
        });
    }
    Ok(Converted {
        mode,
        policy: target.policy,
        judged,
        dropped,
        claimable,
        lowered: Some(lowered),
        fixed,
        removed,
        kept,
        warnings,
    })
}
