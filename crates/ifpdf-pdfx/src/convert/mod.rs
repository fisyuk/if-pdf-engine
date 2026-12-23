//! Conversion to PDF/X.
//!
//! [`convert`] judges every PDF/X claim present (and under [`Mode::X4`] the target) by its own
//! part (R0), refuses before any edit on the plan of rule classes ([`class`]) and on the census
//! of the lowering, then runs the steps, each in its own transaction: the output intent field,
//! the lowering of the mode through `ifpdf_version::lower` (flattening below PDF 1.4, optional
//! content below 1.5, the header), boxes, transfer functions, `LZWDecode` streams, fonts, the
//! annotations of class `Remove`, the `X4` metadata; last R1 by every judged part. It never
//! writes a claim: [`write`](crate::write) does.
pub mod lzw;
mod plan;
mod steps;
mod xmp;

pub use plan::{Class, Field, Item, class};
pub(crate) use xmp::claim;

use ifpdf_conform::{Claim, Date, Edit, Error, Limits, Note, Options, Part, Report};
use ifpdf_cos::{ErrorKind, Version};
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
    /// Violations kept under `Keep` and what else keeps R1 from a claim.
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
    let mut parts: Vec<(&'static Part, bool)> = Vec::new();
    for claim in &claims {
        if !parts.iter().any(|(part, _)| **part == *claim.part) {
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
    // 2. Refusals before any edit: the census of the lowering (T303), the plan (T309, T310).
    let ppi = target.flatten.as_ref().map_or(720, |flatten| flatten.ppi);
    let version_limits = ifpdf_version::Limits::for_ppi(ppi);
    let census = ifpdf_version::census(doc, goal, &version_limits).map_err(version_error)?;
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
    let mut plan = plan::plan(doc, &before, target, limits);
    if let Some(error) = plan::refusal(&plan, target.policy) {
        return Err(error);
    }
    if target.policy != Policy::Keep && !kept.is_empty() {
        return Err(plan::cannot_conform(&kept));
    }
    kept.extend(plan.cannot.iter().cloned());
    if target.policy == Policy::Keep {
        kept.extend(plan.remove.iter().cloned());
    }
    let mut warnings = Vec::new();
    let mut fixed = Vec::new();
    let mut removed = Vec::new();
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
    let order = ifpdf_version::Lower {
        version: goal,
        flatten: target.flatten.clone(),
    };
    let lowered = ifpdf_version::lower(doc, &order, &version_limits).map_err(version_error)?;
    if !lowered.flattened.is_empty() {
        fixed.push(Step {
            kind: "flatten",
            objects: lowered.flattened.len(),
        });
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
                reports.push((*part, check(doc, part, limits)?));
            }
            plan::boxed(doc, &reports, mode, &mut plan);
            if let Some(error) = plan::refusal(&plan, target.policy) {
                return Err(error);
            }
        }
    }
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
        let report = ifpdf_font::embed::run(doc, embed, &ifpdf_font::embed::Limits::default())
            .map_err(|error| {
                Error::new(
                    CANNOT_CONFORM,
                    format!("fonts: {}: {}", error.code, error.text),
                )
            })?;
        fixed.push(Step {
            kind: "fonts",
            objects: report.embedded.len(),
        });
    }
    if target.policy == Policy::Remove && !plan.annots.is_empty() {
        let objects = steps::remove_annots(doc, &plan.annots)?;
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
    if mode == Mode::X4 {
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
    }
    if let Some(date) = &target.date {
        for claim in &claims {
            batch(doc, |batch| {
                crate::keep::maintain(batch, claim, Edit::Content, date)
            })?;
        }
    }
    for step in &fixed {
        warnings.push(Note {
            code: FIXED,
            text: format!("{}: {} object(s)", step.kind, step.objects),
        });
    }
    // 4. R1: the claims of the file first; one R1 does not allow is dropped (`Keep`) or
    // refuses; then the `X4` target, after the drops.
    let mut judged = Vec::new();
    let mut dropped = Vec::new();
    let mut conflict: Vec<&str> = Vec::new();
    for (part, report) in &before {
        let claimed = parts
            .iter()
            .any(|(own, claimed)| **own == **part && *claimed);
        if !claimed {
            continue;
        }
        let after = check(doc, part, limits)?;
        let blockers: Vec<Item> = plan::blocking(&after, &["pdfx.trailer.id"])
            .map(|(rule, object, reason)| Item {
                part: part.name,
                rule,
                object,
                reason,
            })
            .collect();
        let mut allowed = blockers.is_empty();
        if !allowed {
            if target.policy != Policy::Keep {
                return Err(plan::cannot_conform(&blockers));
            }
            for item in blockers {
                if !kept.contains(&item) {
                    kept.push(item);
                }
            }
        } else if mode == Mode::X4 && **part != crate::X4 {
            // One `GTS_PDFXVersion` per file: `/Info` and the packet carry the same value
            // (ISO 15930-7, 6.10.2, Table 3), so a claim of another part conflicts with the
            // PDF/X-4 claim the mode writes.
            if target.policy == Policy::Fail {
                return Err(Error::new(
                    CANNOT_CONFORM,
                    format!(
                        "the claim {} conflicts with the PDF/X-4 claim of -dPDFX=4 (ISO 15930-7, 6.10.2)",
                        part.name
                    ),
                ));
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
    if mode == Mode::X4 {
        let claimed = judged
            .iter()
            .any(|judged| *judged.part == crate::X4 && judged.allowed);
        let report = before
            .iter()
            .find(|(part, _)| **part == crate::X4)
            .map(|(_, report)| report.clone());
        let after = check(doc, &crate::X4, limits)?;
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
        if !claimable {
            if target.policy != Policy::Keep {
                return Err(plan::cannot_conform(&blockers));
            }
            for item in blockers {
                if !kept.contains(&item) {
                    kept.push(item);
                }
            }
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
    warnings.splice(0..0, kept_notes(&kept));
    let any = claimable || judged.iter().any(|judged| judged.claimed && judged.allowed);
    if !any {
        warnings.push(Note {
            code: NO_CLAIM,
            text: match mode {
                Mode::X4 => "the file is written without the PDF/X-4 claim".to_owned(),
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
