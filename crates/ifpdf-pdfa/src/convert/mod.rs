//! Conversion to PDF/A level B.
//!
//! [`convert`] edits the document in memory and never writes a claim: R0 checks the input by the
//! target part, the plan refuses before any edit, then the steps run, each in its own
//! `Document::batch`, the PDF/X claims of the file are judged on the result (`claims`), and R1
//! checks it. [`write`](crate::write) writes the file, with the claim when R1 allows it.
//!
//! Steps: the direct annotations the plan edits become objects, the earlier `pdfaid` is dropped,
//! the XMP packet is written anew from its model (T105; a packet from `/Info` when there is
//! none), the `date` field, the other `Fix` steps (embedded files, key edits of one object, LZW
//! streams, actions of unknown type, part 1 `CIDSet`, one profile stream, optional content), the
//! fields `output_intent` and `device_defaults`, and last the rewrite by value of live objects
//! with byte violations. Under `Policy::Remove` the steps of class `Remove` run among them:
//! annotations, actions, keys, XMP properties. What no step can edit stays class `Cannot`.
//!
mod absent;
mod actions;
mod annotations;
mod cidset;
mod claims;
mod direct;
mod fields;
mod files;
mod halftones;
mod intents;
mod keys;
mod layers;
mod lzw;
mod plan;
mod removals;
mod schemas;
mod shadings;
pub(crate) mod xmp;

use ifpdf_conform::{Date, Error, Limits, Note, Options, Part, Report, Verdict, WRITER};
use ifpdf_cos::ErrorKind;
use ifpdf_model::{Batch, Document};

use crate::checks::objects::text as cut;

pub use fields::{DeviceDefaults, FIELD, PdfaIntent};
pub use plan::Item;
pub use xmp::{info_into_packet, packet_keys};

/// The target is not a part of PDF/A-1, -2 or -3 (part 4 is not a target).
pub const TARGET: &str = "pdfa.target";
/// The input is PDF 2.0.
pub const VERSION: &str = "pdfa.version";
/// The input is signed.
pub const SIGNED: &str = "pdfa.signed";
/// The file cannot conform under the policy.
pub const CANNOT_CONFORM: &str = "pdfa.cannot_conform";
/// Warning: a violation kept under `Keep`, or a rule that could not be checked.
pub const KEPT: &str = "pdfa.kept";
/// Warning: an object removed under `Remove`.
pub const REMOVED: &str = "pdfa.removed";
/// Warning: a `Fix` step ran, by kind with its number of objects.
pub const FIXED: &str = "pdfa.fixed";
/// Warning: the converted file gets no claim.
pub const NO_CLAIM: &str = "pdfa.no_claim";
/// Warning: the earlier claim named another part.
pub const PART_CHANGED: &str = "pdfa.part_changed";
/// Warning: the earlier claim named another conformance level.
pub const LEVEL_CHANGED: &str = "pdfa.level_changed";

/// What to do with what is not always fixed; the gs value of `-dPDFACompatibilityPolicy`
/// in brackets.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Policy {
    /// (0) Violations of classes `Remove` and `Cannot` stay (`pdfa.kept`); the file gets the
    /// claim only if R1 allows it, else `pdfa.no_claim`.
    Keep,
    /// (1) Class `Remove` is removed (`pdfa.removed`); class `Cannot` refuses on the plan.
    Remove,
    /// (2) Classes `Remove` and `Cannot` refuse on the plan.
    Fail,
}

/// The last version of the PDF 1 series (ISO 32000-1).
const LAST: ifpdf_cos::Version = ifpdf_cos::Version { major: 1, minor: 7 };

/// The conversion target.
#[derive(Clone, Debug)]
pub struct PdfaTarget {
    /// A part of PDF/A-1, -2 or -3 at any level ([`A1B`](crate::A1B), [`A2A`](crate::A2A),
    /// [`A2U`](crate::A2U), …); else `pdfa.target`. A level A or U target converts what level
    /// B converts and claims the level only where R1 has no level finding.
    pub part: &'static Part,
    /// Required: there is no default.
    pub policy: Policy,
    /// The PDF/A output intent written where the file has none or a broken one and a rule
    /// of class `P:output_intent` needs it.
    pub output_intent: Option<PdfaIntent>,
    /// `/DefaultGray`, `/DefaultRGB`, `/DefaultCMYK` for streams painting with device
    /// colour no output intent allows.
    pub device_defaults: Option<DeviceDefaults>,
    /// `/ModDate`, `xmp:ModifyDate`, `xmp:MetadataDate`; `None` leaves the dates as they are.
    pub date: Option<Date>,
    /// Transparency flattening for the part 1 rules of class `P:flatten`: `max_channels` is
    /// taken down to the part limit (8 for part 1, 32 for parts 2 and 3) and `force` gets
    /// the part 1 pages with a `/S /Transparency` group. The raster is DeviceCMYK or
    /// DeviceN: without a fitting output intent R1 keeps the claim back.
    ///
    pub flatten: Option<ifpdf_flatten::Flatten>,
    /// Embedding of the fonts the engine substitutes for the rules of class
    /// `P:fonts`, as the caller gives it.
    pub fonts: Option<ifpdf_font::embed::Embed>,
}

/// A step that ran, with its number of objects.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Step {
    pub kind: &'static str,
    pub objects: usize,
}

/// The outcome of [`convert`].
#[derive(Clone, Debug)]
pub struct Converted {
    pub part: &'static Part,
    pub policy: Policy,
    /// R0: the input by the target part, without the references that loop.
    pub before: Report,
    /// R1: the document after the steps (R0 when nothing changed).
    pub after: Report,
    /// The input already conforms and claims the part, and earns every PDF/X claim it makes: the
    /// document is not changed.
    pub unchanged: bool,
    pub fixed: Vec<Step>,
    pub removed: Vec<Step>,
    /// Pages (from 1) whose content was replaced by a raster.
    pub flattened: Vec<usize>,
    /// Violations kept under `Keep` and what else keeps R1 from the claim.
    pub kept: Vec<Item>,
    /// R1 allows the claim.
    pub claimable: bool,
    /// The PDF/X claims that stay, each as the report of its part on the converted document.
    pub pdfx: Vec<Report>,
    pub warnings: Vec<Note>,
}

/// Number of a target part.
fn target(part: &'static Part) -> Result<u8, Error> {
    let targets = [
        &crate::A1A,
        &crate::A1B,
        &crate::A2A,
        &crate::A2B,
        &crate::A2U,
        &crate::A3A,
        &crate::A3B,
        &crate::A3U,
    ];
    if !targets.iter().any(|target| **target == *part) {
        return Err(Error::new(
            TARGET,
            format!(
                "{} is not a target: PDF/A-1a, -1b, -2a, -2b, -2u, -3a, -3b, -3u",
                part.name
            ),
        ));
    }
    crate::parts::number(part).ok_or_else(|| Error::new(TARGET, part.name))
}

/// `claim` counts as claiming the target `part`. Level A or U target: the same part number
/// and a level the target's identification rule accepts (D2: `A` under a U target).
///
///
pub(crate) fn claims_target(part: &Part, claim: &Part) -> bool {
    let level = crate::parts::conformance(part);
    if level == crate::parts::Conformance::B {
        return claim == part;
    }
    crate::parts::number(claim) == crate::parts::number(part)
        && crate::parts::accepts(level, crate::parts::conformance(claim))
}

/// Level letter of a part name: `PDF/A-2b` → `b`.
fn level(part: &Part) -> Option<char> {
    part.name.chars().last()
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

/// A page with a `/S /Transparency` group, read as the check reads it: at the end of the
/// references.
fn grouped(doc: &Document, page: &ifpdf_cos::Dict) -> bool {
    let group = page.get(b"Group");
    let group = group.and_then(|group| crate::chain::read(doc, group));
    let Some(group) = group.as_ref().and_then(crate::checks::Got::dict) else {
        return false;
    };
    group
        .get(b"S")
        .and_then(|kind| crate::chain::read(doc, kind))
        .is_some_and(|kind| kind.name() == Some(b"Transparency".as_slice()))
}

/// What the `flatten` field changed.
#[derive(Default)]
struct Flattened {
    /// Pages (from 1) that became images, ascending.
    pages: Vec<usize>,
    /// The page objects among them, the objects with a key neutralized, the annotations dropped.
    objects: std::collections::BTreeSet<ifpdf_cos::ObjId>,
    /// Direct annotations dropped, counted by their place.
    direct: usize,
    warnings: Vec<Note>,
}

/// The `flatten` field (T109) with the part limit on channels. Under part 1 a page that is opaque
/// but has a transparency group becomes an image too: a run of its own with the group forced,
/// where an annotation stays, for nothing on an opaque page asks to draw it.
fn flatten_field(
    doc: &mut Document,
    flatten: &ifpdf_flatten::Flatten,
    number: u8,
) -> Result<Flattened, Error> {
    let mut order = flatten.clone();
    order.max_channels = order.max_channels.min(if number == 1 { 8 } else { 32 });
    let mut done = Flattened::default();
    flatten_run(doc, &order, &mut done)?;
    if number == 1 {
        let groups = (1..=doc.page_count()).filter(|&page| match doc.page(page) {
            Some(Ok(read)) => grouped(doc, read.dict()),
            _ => false,
        });
        order.force = groups
            .filter_map(|page| u32::try_from(page - 1).ok())
            .collect();
        order.annotations = ifpdf_flatten::Annotations::Keep;
        if !order.force.is_empty() {
            flatten_run(doc, &order, &mut done)?;
        }
    }
    done.pages.sort_unstable();
    Ok(done)
}

/// One run of `order`, its result added to `done`.
fn flatten_run(
    doc: &mut Document,
    order: &ifpdf_flatten::Flatten,
    done: &mut Flattened,
) -> Result<(), Error> {
    let limits = ifpdf_flatten::Limits::for_ppi(order.ppi);
    let report = ifpdf_flatten::flatten(doc, order, &limits).map_err(|error| {
        Error::new(
            fields::FIELD,
            format!("flatten: {}: {}", error.code, error.text),
        )
    })?;
    // Page numbers from 0.
    let numbers = report.pages.iter();
    let numbers = numbers.filter_map(|page| Some(usize::try_from(page.page).ok()? + 1));
    done.pages.extend(numbers.clone());
    done.objects
        .extend(numbers.filter_map(|number| doc.page(number)?.ok()?.id()));
    done.objects
        .extend(report.neutralized.iter().map(|(id, _)| *id));
    for dropped in &report.dropped_annotations {
        match dropped.id {
            Some(id) => _ = done.objects.insert(id),
            None => done.direct += 1,
        }
    }
    done.warnings
        .extend(report.warnings.into_iter().map(|warning| Note {
            code: warning.code,
            text: warning.text,
        }));
    Ok(())
}

/// Convert the document to `target.part` in memory. A refusal on the plan leaves the document as it
/// was but for the references that loop, which had no value and are taken out before the check; an
/// error after the plan leaves it edited, and the caller does not write it. The claim is written
/// only by [`write`](crate::write).
///
/// # Examples
///
/// ```no_run
/// use ifpdf_model::{Bytes, Document, Limits};
/// use ifpdf_pdfa::{PdfaTarget, Policy};
///
/// let bytes = std::fs::read("input.pdf")?;
/// let mut doc = Document::open(Bytes::from(bytes), &Limits::default())?;
/// let target = PdfaTarget {
///     part: &ifpdf_pdfa::A2B,
///     policy: Policy::Keep,
///     output_intent: None,
///     device_defaults: None,
///     date: None,
///     flatten: None,
///     fonts: None,
/// };
/// let converted = ifpdf_pdfa::convert(&mut doc, &target, &ifpdf_conform::Limits::default())?;
/// for note in &converted.warnings {
///     eprintln!("Warning: {}: {}", note.code, note.text);
/// }
/// println!("write adds the claim: {}", converted.claimable);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn convert(
    doc: &mut Document,
    target: &PdfaTarget,
    limits: &Limits,
) -> Result<Converted, Error> {
    let part = target.part;
    let number = self::target(part)?;
    let options = Options {
        part: Some(part),
        limits: *limits,
    };
    // 1. The entries without a value; the references that loop leave before R0, so that it and the
    //    plan see what is left. R0.
    let absent = absent::Absent::of(doc, number);
    let mut loops = Vec::new();
    if absent.has_loops() {
        plan::refusals(doc)?;
        loops = batch(doc, |batch| absent.take_loops(batch))?;
    }
    let null_keys = absent.null_keys(doc);
    let before = crate::check(doc, &options)?;
    let claimed = before
        .claims
        .iter()
        .any(|claim| claims_target(part, claim.part));
    let mut claims = claims::Claims::of(doc, target.date);
    // The writer keeps the version, and ISO 19005-2 and -3, 6.1.2, allow no digit above 7.
    let late = doc.version() > LAST && doc.version().major == LAST.major && number != 1;
    let plain = loops.is_empty() && null_keys.is_empty() && !late;
    if before.verdict == Verdict::Conforms && claimed && plain {
        // A signed input is refused also when there is nothing to change.
        plan::signed(doc)?;
        let unchanged = claims.untouched(doc, limits)?;
        let after = if unchanged {
            before.clone()
        } else {
            crate::check(doc, &options)?
        };
        // The PDF/A claim is in the packet already.
        if let Some(item) = plan::blockers(doc, &after, number).first() {
            return Err(Error::new(
                WRITER,
                format!(
                    "the PDF/X claims of the file changed and it conforms to {} no more: {}: {}",
                    part.name, item.rule, item.reason
                ),
            ));
        }
        return Ok(Converted {
            part,
            policy: target.policy,
            before,
            after,
            unchanged,
            fixed: Vec::new(),
            removed: Vec::new(),
            flattened: Vec::new(),
            kept: Vec::new(),
            claimable: true,
            warnings: std::mem::take(&mut claims.notes),
            pdfx: claims.reports(),
        });
    }
    // 2. The plan: refusals before any edit.
    plan::refusals(doc)?;
    let checked = fields::check(target, number)?;
    let mut plan = plan::plan(doc, &before, number, target, &checked, limits)?;
    let mut warnings = Vec::new();
    let mut fixed = Vec::new();
    let mut removed = Vec::new();
    let mut flattened = Vec::new();
    if !loops.is_empty() {
        for taken in &loops {
            warnings.push(Note {
                code: FIXED,
                text: format!(
                    "references that loop taken out of object {} {}: {}",
                    taken.object.num,
                    taken.object.r#gen,
                    taken.list()
                ),
            });
        }
        fixed.push(Step {
            kind: "loops",
            objects: loops.len(),
        });
    }
    if late {
        doc.set_version(LAST)?;
        fixed.push(Step {
            kind: "version",
            objects: 1,
        });
    }
    let mut nulls = batch(doc, |batch| absent::run(batch, &null_keys))?;
    // The direct annotations the plan edits or removes become objects: the steps work by object.
    let lifted = plan.lift(doc)?;
    if lifted > 0 {
        fixed.push(Step {
            kind: "direct_annotations",
            objects: lifted,
        });
    }
    // 3. The earlier claim is dropped.
    for claim in &before.claims {
        batch(doc, |batch| crate::claim::drop_pdfaid(batch, claim))?;
        if crate::parts::number(claim.part) != Some(number) {
            warnings.push(Note {
                code: PART_CHANGED,
                text: format!("the claim {} is dropped for {}", claim.part.name, part.name),
            });
        } else if level(claim.part) != level(part) {
            warnings.push(Note {
                code: LEVEL_CHANGED,
                text: format!("the claim {} is dropped for {}", claim.part.name, part.name),
            });
        }
    }
    // 4. Fields of neighbour tasks: flattening first, embedding last.
    //
    if plan.flatten
        && let Some(flatten) = &target.flatten
    {
        let listed = annotations::listed(doc);
        let outcome = flatten_field(doc, flatten, number)?;
        flattened = outcome.pages;
        if !flattened.is_empty() {
            let left = annotations::listed(doc);
            plan.forget(|id| listed.contains_key(&id) && !left.contains_key(&id));
        }
        warnings.extend(outcome.warnings);
        fixed.push(Step {
            kind: "flatten",
            objects: outcome.objects.len() + outcome.direct,
        });
    }
    warnings.splice(0..0, std::mem::take(&mut plan.kept));
    if plan.fonts
        && let Some(embed) = &target.fonts
    {
        let limits = ifpdf_font::embed::Limits::default();
        // The check judges what is not shown as well.
        let embed = &embed.clone().with_unshown(true);
        let report = ifpdf_font::embed::run(doc, embed, &limits).map_err(|error| {
            Error::new(
                fields::FIELD,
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
    // 7. `Fix` steps: XMP, the byte rewrite last. The state is read again: dropping the
    // claim changed the packet.
    let state = if before.claims.is_empty() || matches!(plan.state, xmp::State::Outside { .. }) {
        plan.state.clone()
    } else {
        xmp::state(doc)
    };
    let writable = !matches!(state, xmp::State::Outside { .. })
        && (target.policy == Policy::Remove || !matches!(state, xmp::State::Broken { .. }));
    let dated = target.date.is_some() && writable;
    if (plan.catalog || dated) && writable {
        let gone: Vec<schemas::Description> = plan
            .schemas
            .iter()
            .map(|(description, _)| *description)
            .collect();
        let edits = xmp::Edits {
            reconcile: plan.reconcile || matches!(state, xmp::State::Missing),
            date: target.date.as_ref(),
            claim: None,
            apart: false,
            drop: &plan.drop,
            schemas: &gone,
        };
        let info = batch(doc, |batch| {
            xmp::rewrite_catalog(batch, &state, number == 1, &edits)
        })?;
        if let xmp::State::Broken { reason, .. } = &state {
            removed.push(Step {
                kind: "xmp",
                objects: 1,
            });
            warnings.push(Note {
                code: REMOVED,
                text: format!("the catalog XMP packet is written anew from /Info: {reason}"),
            });
        } else {
            fixed.push(Step {
                kind: "xmp",
                objects: 1,
            });
        }
        if info {
            fixed.push(Step {
                kind: "info",
                objects: 1,
            });
        }
        if !plan.schemas.is_empty() {
            for (_, text) in &plan.schemas {
                warnings.push(Note {
                    code: REMOVED,
                    text: text.clone(),
                });
            }
            removed.push(Step {
                kind: "xmp_descriptions",
                objects: plan.schemas.len(),
            });
        }
        if !plan.drop.is_empty() {
            for (uri, name) in &plan.drop {
                let (uri, name) = (cut(uri.as_bytes()), cut(name.as_bytes()));
                warnings.push(Note {
                    code: REMOVED,
                    text: format!(
                        "XMP property {name} ({uri}) removed: no description, or a value \
                         outside its type"
                    ),
                });
            }
            removed.push(Step {
                kind: "xmp_properties",
                objects: plan.drop.len(),
            });
        }
    }
    if !plan.other.is_empty() {
        let mut count = 0;
        for &id in &plan.other {
            if let xmp::State::Within { packet, .. } = xmp::other_state(doc, id) {
                batch(doc, |batch| xmp::rewrite_other(batch, id, &packet))?;
                count += 1;
            }
        }
        fixed.push(Step {
            kind: "xmp_other",
            objects: count,
        });
    }
    if !plan.files.is_empty() {
        let objects = batch(doc, |batch| files::run(batch, &plan.files))?;
        fixed.push(Step {
            kind: "files",
            objects,
        });
    }
    // Fields: the intent first, then one profile stream for every intent; `/Default*`
    // before the step that copies an inherited `/Resources` into its page.
    let mut profile = plan.profile;
    if let Some(intent) = target.output_intent.as_ref().filter(|_| plan.intent) {
        if fields::run_intent(doc, intent)? {
            fixed.push(Step {
                kind: "output_intent",
                objects: 1,
            });
        }
        profile = intents::shared(doc, limits).ok();
    }
    if let Some(defaults) = target.device_defaults.as_ref()
        && !plan.defaults.is_empty()
    {
        let objects = batch(doc, |batch| {
            fields::run_defaults(batch, &plan.defaults, defaults)
        })?;
        fixed.push(Step {
            kind: "device_defaults",
            objects,
        });
    }
    if !plan.keys.is_empty() {
        batch(doc, |batch| keys::run(batch, &plan.keys))?;
    }
    let idle = batch(doc, |batch| removals::run(batch, &plan.tones))?;
    for (id, keys) in &idle {
        warnings.push(Note {
            code: FIXED,
            text: format!(
                "without effect, taken out of object {} {}: {}",
                id.num,
                id.r#gen,
                absent::capped(keys)
            ),
        });
    }
    // With the pages `keys::resources` edits below.
    let mut edited: std::collections::BTreeSet<_> = plan.keys.keys().collect();
    edited.extend(idle.iter().map(|(id, _)| id));
    if !edited.is_empty() {
        fixed.push(Step {
            kind: "keys",
            objects: edited.len(),
        });
    }
    if !plan.lzw.is_empty() {
        let objects = batch(doc, |batch| lzw::run(batch, &plan.lzw, limits))?;
        fixed.push(Step {
            kind: "lzw",
            objects,
        });
    }
    // Annotations of class `Remove` (rows 36–39, 48; T107), before the walk of the actions.
    if target.policy == Policy::Remove && !plan.annots.is_empty() {
        let annotations::Removed { gone, links, keys } = annotations::run(doc, &plan.annots)?;
        let mut note = |text: String| {
            warnings.push(Note {
                code: REMOVED,
                text,
            });
        };
        for id in &gone {
            note(format!("annotation {} {} removed", id.num, id.r#gen));
        }
        let left: std::collections::BTreeSet<_> = gone.iter().collect();
        for id in links.fields.iter().filter(|id| !left.contains(id)) {
            note(format!(
                "form field {} {} removed: every widget of it is removed",
                id.num, id.r#gen
            ));
        }
        for id in &links.popup_keys {
            note(format!(
                "/Popup removed from object {} {}",
                id.num, id.r#gen
            ));
        }
        for (id, keys) in &keys {
            note(format!(
                "{} removed from object {} {}: a removed annotation",
                keys.join(", "),
                id.num,
                id.r#gen
            ));
        }
        if links.acroform_removed {
            note("/AcroForm removed: no form field is left".to_owned());
        }
        for warning in &links.warnings {
            note(format!("{}: {}", warning.code, warning.text));
        }
        if !gone.is_empty() {
            removed.push(Step {
                kind: "annotations",
                objects: gone.len(),
            });
        }
    }
    // Actions of a type ISO 32000-1 does not define (T23): on every converted file.
    let pages: Vec<_> = (1..=doc.page_count())
        .filter_map(|number| doc.page(number)?.ok()?.id())
        .collect();
    // Under `Remove` also the actions ISO 19005 bans (class `Remove`, row 42).
    let banned = (target.policy == Policy::Remove && plan.banned).then_some(number);
    let objects = batch(doc, |batch| actions::run(batch, &pages, banned))?;
    if !objects.is_empty() {
        let step = Step {
            kind: "actions",
            objects: objects.len(),
        };
        if banned.is_some() {
            for id in &objects {
                warnings.push(Note {
                    code: REMOVED,
                    text: format!("actions removed from object {} {}", id.num, id.r#gen),
                });
            }
            removed.push(step);
        } else {
            fixed.push(step);
        }
    }
    if !plan.nulls.is_empty() {
        let cut = batch(doc, |batch| removals::run(batch, &plan.nulls))?;
        nulls.extend(cut.into_iter().map(|(id, _)| id));
    }
    if !nulls.is_empty() {
        fixed.push(Step {
            kind: "null_keys",
            objects: nulls.len(),
        });
    }
    if !plan.halftones.is_empty() {
        let objects = batch(doc, |batch| halftones::run(batch, &plan.halftones))?;
        fixed.push(Step {
            kind: "halftones",
            objects,
        });
    }
    // Keys of class `Remove` (rows 9, 40, 43, 49, 50, 51).
    if target.policy == Policy::Remove && !plan.cuts.is_empty() {
        let cut = batch(doc, |batch| removals::run(batch, &plan.cuts))?;
        for (id, keys) in &cut {
            warnings.push(Note {
                code: REMOVED,
                text: format!(
                    "{} removed from object {} {}",
                    keys.join(", "),
                    id.num,
                    id.r#gen
                ),
            });
        }
        removed.push(Step {
            kind: "keys",
            objects: cut.len(),
        });
    }
    if !plan.cid_sets.is_empty() {
        let objects = batch(doc, |batch| cidset::run(batch, &plan.cid_sets))?;
        fixed.push(Step {
            kind: "cid_set",
            objects,
        });
    }
    if let Some(profile) = profile {
        let objects = batch(doc, |batch| intents::run(batch, profile))?;
        if objects > 0 || plan.profile.is_some() {
            fixed.push(Step {
                kind: "profile",
                objects,
            });
        }
    }
    let states = target.policy == Policy::Remove && plan.layer_states;
    if plan.layers || states {
        // The check that could not walk `/Order` (6.9-3 unchecked) names no OCG to add.
        let what = layers::Order {
            names: plan.layers,
            order: !before
                .unchecked
                .iter()
                .any(|item| item.rule.ends_with(":6.9-3")),
            states,
        };
        let (objects, cut) = batch(doc, |batch| layers::run(batch, what, limits))?;
        if plan.layers {
            fixed.push(Step {
                kind: "layers",
                objects,
            });
        }
        if states {
            warnings.push(Note {
                code: REMOVED,
                text: format!("/AS removed from {cut} direct optional content configurations"),
            });
            removed.push(Step {
                kind: "layer_states",
                objects: cut,
            });
        }
    }
    // The inherited `/Resources` of a page, once every edit of a value in it is made.
    if !plan.keys.is_empty() {
        batch(doc, |batch| keys::resources(batch, &plan.keys))?;
    }
    // Shadings of shading patterns under a `/Default*` (T132): on every converted file.
    let (objects, shading_blocked) = shadings::run(doc, number)?;
    if objects > 0 {
        fixed.push(Step {
            kind: "shadings",
            objects,
        });
    }
    let changed: std::collections::BTreeSet<_> = doc.store().changed().collect();
    let bytes: Vec<_> = plan
        .bytes
        .iter()
        .copied()
        .filter(|id| !changed.contains(id))
        .collect();
    if !bytes.is_empty() {
        batch(doc, |batch| {
            for &id in &bytes {
                batch.edit(id, |_| Ok(()))?;
            }
            Ok(())
        })?;
        fixed.push(Step {
            kind: "bytes",
            objects: bytes.len(),
        });
    }
    for step in &fixed {
        warnings.push(Note {
            code: FIXED,
            text: format!("{}: {} object(s)", step.kind, step.objects),
        });
    }
    // 8. The PDF/X claims, R1 and claimability.
    claims.settle(doc, limits)?;
    let mut after = crate::check(doc, &options)?;
    while shading_blocked.is_empty() && claims.yielded(doc, &after, number, limits)? {
        after = crate::check(doc, &options)?;
    }
    warnings.append(&mut claims.notes);
    let mut blockers = plan::blockers(doc, &after, number);
    blockers.extend(shading_blocked);
    if xmp::taken(&state)
        && let xmp::State::Within { id, packet } = xmp::state(doc)
        && let Err(error) = xmp::claimable(&packet)
    {
        blockers.push(plan::prefix(number, id, &error));
    }
    let claimable = blockers.is_empty() && !matches!(state, xmp::State::Outside { .. });
    let mut kept = plan.cannot.clone();
    if target.policy == Policy::Keep {
        kept.extend(plan.remove.iter().cloned());
    }
    let unnamed = plan.unnamed(&blockers);
    let fresh: Vec<Item> = {
        let known = kept
            .iter()
            .map(|item| (item.rule, item.object, &*item.reason));
        let mut known: std::collections::BTreeSet<_> = known.collect();
        let fresh = blockers.iter();
        let fresh = fresh.filter(|item| known.insert((item.rule, item.object, &*item.reason)));
        fresh.cloned().collect()
    };
    kept.extend(fresh);
    if !claimable {
        if target.policy != Policy::Keep {
            return Err(plan::cannot_conform(&kept));
        }
        warnings.extend(unnamed);
        warnings.push(Note {
            code: NO_CLAIM,
            text: format!("the file is written without the {} claim", part.name),
        });
    }
    Ok(Converted {
        part,
        policy: target.policy,
        before,
        after,
        unchanged: false,
        fixed,
        removed,
        flattened,
        kept,
        claimable,
        pdfx: claims.reports(),
        warnings,
    })
}
