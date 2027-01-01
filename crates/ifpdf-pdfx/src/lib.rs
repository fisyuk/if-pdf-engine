//! The PDF/X check by ISO 15930: the set of rules of parts 1, 3, 4, 6, 7 over the shared mechanism
//! of `ifpdf-conform`.
//!
//! The parts are constants ([`X4`], [`X4p`], [`X1a2001`] …); the claims of a file are by T1
//! ([`SET`]`.claims`); the table of rules is [`RULES`]: all identifiers of
//! the requirements with the clauses by part, the force, the walk and the status. A rule without a
//! function is `NotImplemented` (task part), a 'not checked' row is `NotChecked` (a reason). The
//! check writes nothing; the same input gives the same report (principle 5). No rule needs the
//! render (principle 2).
//!
//! The conversion ([`convert()`], then [`write()`]) is `-dPDFX` of the command line: PDF/X-1a and
//! PDF/X-3 modes write PDF 1.3, PDF/X-4 writes PDF 1.6 and its claim when the file conforms.
//!
//! # Examples
//!
//! ```no_run
//! use ifpdf_model::{Bytes, Document, Limits};
//! use ifpdf_pdfx::{Mode, PdfxTarget, Policy};
//!
//! let bytes = std::fs::read("input.pdf")?;
//! let mut doc = Document::open(Bytes::from(bytes), &Limits::default())?;
//! let target = PdfxTarget {
//!     mode: Mode::X4,
//!     policy: Policy::Keep,
//!     output_intent: None,
//!     date: None,
//!     title: None,
//!     trapped: None,
//!     fonts: None,
//!     flatten: None,
//! };
//! let limits = ifpdf_conform::Limits::default();
//! let converted = ifpdf_pdfx::convert(&mut doc, &target, &limits)?;
//! let written = ifpdf_pdfx::write(&mut doc, &converted, &limits)?;
//! std::fs::write("output.pdf", &*written.saved.bytes)?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
#![deny(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing,
        clippy::unreachable,
        clippy::todo,
        clippy::unimplemented
    )
)]

mod base;
mod boxes;
mod claims;
mod color;
mod content;
mod convert;
mod facts;
mod fonts;
mod gstate;
mod intent;
mod interactive;
mod jpx;
mod keep;
mod meta;
mod names;
mod oc;
mod ops;
pub mod output_intents;
mod registry;
mod rules;
mod streams;
mod tally;
mod transparency;
mod unknown;
mod walk;
mod write;

use ifpdf_conform::{
    Cause, Claim, Collector, Date, Edit, Error, Finding, Identified, Level, Limits, NotChecked,
    Note, Options, Part, Place, Report, Rule, RuleSet, Scope, Status, Unchecked, Verdict,
};
use ifpdf_host::Cancel;
use ifpdf_model::{Batch, Bytes, Document};

pub use convert::{
    CANNOT_CONFORM, Class, Converted, FIXED, Field, Item, Judged, KEPT, Mode, NO_CLAIM, PdfxIntent,
    PdfxTarget, Policy, REMOVED, Step, VERSION, class, convert, halftone_incomplete, lzw,
};
pub use registry::{registry_date, registry_names};
pub use rules::RULES;
pub use unknown::{drop_unknown_claim, unknown_claims};
pub use write::write;

/// A PDF/X set.
pub const SET_NAME: &str = "pdfx";

const fn part(name: &'static str, standard: &'static str, supported: bool) -> Part {
    Part {
        set: SET_NAME,
        name,
        standard,
        supported,
    }
}

/// PDF/X-1:2001 (ISO 15930-1:2001, the level without OPI; the OPI level is in the queue).
pub static X1_2001: Part = part("PDF/X-1:2001", "ISO 15930-1:2001", true);
/// PDF/X-1a:2001 (ISO 15930-1:2001).
#[allow(non_upper_case_globals)] //
pub static X1a2001: Part = part("PDF/X-1a:2001", "ISO 15930-1:2001", true);
/// PDF/X-3:2002 (ISO 15930-3:2002).
pub static X3_2002: Part = part("PDF/X-3:2002", "ISO 15930-3:2002", true);
/// PDF/X-1a:2003 (ISO 15930-4:2003).
#[allow(non_upper_case_globals)] //
pub static X1a2003: Part = part("PDF/X-1a:2003", "ISO 15930-4:2003", true);
/// PDF/X-3:2003 (ISO 15930-6:2003).
pub static X3_2003: Part = part("PDF/X-3:2003", "ISO 15930-6:2003", true);
/// PDF/X-4 (ISO 15930-7:2010).
pub static X4: Part = part("PDF/X-4", "ISO 15930-7:2010", true);
/// PDF/X-4p (ISO 15930-7:2010, Annex A).
#[allow(non_upper_case_globals)] //
pub static X4p: Part = part("PDF/X-4p", "ISO 15930-7:2010", true);
/// PDF/X-2:2003 (ISO 15930-5:2003): recognized, there are no rules (in the queue).
pub static X2_2003: Part = part("PDF/X-2:2003", "ISO 15930-5:2003", false);
/// PDF/X-5g (ISO 15930-8:2010): recognized, there are no rules (in the queue).
#[allow(non_upper_case_globals)] //
pub static X5g: Part = part("PDF/X-5g", "ISO 15930-8:2010", false);
/// PDF/X-5pg (ISO 15930-8:2010): recognized, there are no rules (in the queue).
#[allow(non_upper_case_globals)] //
pub static X5pg: Part = part("PDF/X-5pg", "ISO 15930-8:2010", false);
/// PDF/X-5n (ISO 15930-8:2010): recognized, there are no rules (in the queue).
#[allow(non_upper_case_globals)] //
pub static X5n: Part = part("PDF/X-5n", "ISO 15930-8:2010", false);

static PARTS: [&Part; 11] = [
    &X4, &X4p, &X5g, &X5pg, &X5n, &X1_2001, &X1a2001, &X3_2002, &X1a2003, &X3_2003, &X2_2003,
];

/// Parts based on PDF Reference 1.3 and 1.4 (15930-1, -3, -4, -6): their rule variants — landing
/// P6.
pub(crate) fn old(part: &Part) -> bool {
    [&X1_2001, &X1a2001, &X3_2002, &X1a2003, &X3_2003]
        .iter()
        .any(|old| **old == *part)
}

/// Parts on PDF Reference 1.3 (15930-1:2001, 15930-3:2002): boxes nest by pairs of the part
/// only, and PrinterMark is not singled out (`requirements.md` sections 2 and 4, T14).
pub(crate) fn base13(part: &Part) -> bool {
    [&X1_2001, &X1a2001, &X3_2002]
        .iter()
        .any(|old| **old == *part)
}

/// Rules whose old-part variant is written (the gate was lifted rule by rule). Since stage D the
/// list holds every rule with an old-part clause; the gate in `run` stays as a guard: a future
/// rule with an old-part clause and no entry here gives `unchecked` "landing P6" under that
/// part, which `no_rule_not_implemented` (all five old parts) catches.
const OLD_READY: [&str; 55] = [
    color::DEVICE_SPACE,
    color::COLORIMETRIC_FORBIDDEN,
    color::ALT_SPACE,
    color::DEFAULT_FORBIDDEN,
    color::DEFAULT_COLORIMETRIC,
    walk::T_SMASK,
    walk::T_GROUP,
    walk::T_BLEND,
    walk::T_ALPHA,
    "pdfx.color.separation_consistent",
    "pdfx.color.spot_name_confusing",
    "pdfx.font.embeddable",
    "pdfx.oi.profile_atob1",
    "pdfx.oi.profile_embedded",
    "pdfx.oi.info",
    "pdfx.external.filespec_none",
    "pdfx.filter.image_only",
    "pdfx.intent.forbidden",
    "pdfx.base.beyond",
    "pdfx.viewer_prefs",
    "pdfx.boxes.trim_xor_art",
    "pdfx.boxes.nesting",
    "pdfx.annot.outside",
    "pdfx.info.required",
    "pdfx.info.recommended",
    "pdfx.oi.registry_required",
    ops::UNKNOWN_OPERATOR,
    ops::BX,
    "pdfx.font.embedded",
    walk::OPI,
    walk::ACTION,
    walk::REF,
    walk::STREAM_F,
    walk::PS,
    walk::FILTER,
    walk::TRANSFER,
    walk::HALFTONE,
    walk::ALTERNATES,
    "pdfx.oi.count",
    "pdfx.oi.identifier",
    "pdfx.oi.registry_name",
    "pdfx.oi.registry_entry",
    "pdfx.oi.registry_url",
    "pdfx.oi.profile_class",
    "pdfx.oi.profile_version",
    "pdfx.oi.channels",
    "pdfx.oi.condition",
    "pdfx.trailer.id",
    ENCRYPT,
    "pdfx.id.version",
    "pdfx.id.conformance_key",
    "pdfx.trapped.value",
    "pdfx.trapped.trapnet",
    "pdfx.trapped.trapnet_keys",
    "pdfx.boxes.prefer_trim",
];

/// The rule `id` runs under the old parts (X-1:2001, X-1a:2001, X-3:2002, X-1a:2003,
/// X-3:2003): its variant by part is written. Since stage D every rule with an old-part
/// clause has it; a rule without one is gated (see `OLD_READY`).
pub fn old_variant(id: &str) -> bool {
    OLD_READY.contains(&id)
}

/// The function of a rule over the facts of a file: the findings, `unchecked` and the notes go to
/// the `Collector`.
pub type CheckFn = fn(&facts::Facts<'_>, &mut Collector);

/// What checks a rule: a function over the facts or nothing (`NotImplemented`, `NotChecked`).
#[derive(Clone, Copy)]
pub enum Check {
    None,
    Fn(CheckFn),
}

/// The PDF/X set for the mechanism (`RuleSet`).
pub struct PdfX;

/// The PDF/X set: `conform::check(doc, &SET, options)`.
pub static SET: PdfX = PdfX;

impl RuleSet for PdfX {
    fn set(&self) -> &'static str {
        SET_NAME
    }

    fn parts(&self) -> &'static [&'static Part] {
        &PARTS
    }

    fn rules(&self) -> Vec<&'static Rule> {
        RULES.iter().map(|(rule, _)| rule).collect()
    }

    fn claims(&self, doc: &Document, limits: &Limits) -> Result<Vec<Claim>, Error> {
        Ok(claims::read(doc, limits).claims)
    }

    /// The claims and the notes of the identification in one read ([`claims::read`]); `run` does
    /// not read the claims.
    fn identify(&self, doc: &Document, limits: &Limits) -> Result<Identified, Error> {
        let read = claims::read(doc, limits);
        Ok(Identified {
            claims: read.claims,
            notes: read
                .notes
                .into_iter()
                .map(|(code, text)| Note { code, text })
                .collect(),
        })
    }

    fn run(
        &self,
        doc: &Document,
        part: &'static Part,
        scopes: &[Scope],
        limits: &Limits,
        out: &mut Collector,
    ) -> Result<(), Error> {
        let old = old(part);
        let facts = facts::Facts::read_until(doc, part, limits, out.cancel());
        for (rule, check) in RULES {
            if out.cancel().is_cancelled() {
                break;
            }
            if old && !old_variant(rule.id) {
                // The old-part variant is not written yet (R3): `unchecked`, not a check by X-4.
                if rule.status == Status::Checked
                    && rule.clause(part).is_some()
                    && scopes.contains(&rule.scope)
                {
                    out.unchecked(rule.id, "not implemented: part P6", Cause::Engine);
                }
                continue;
            }
            if let Check::Fn(function) = check
                && out.wants(rule.id)
            {
                function(&facts, out);
            }
        }
        Ok(())
    }

    /// The keeping of dates (T31): the columns are by the part of the claim and the kind of edit
    /// ([`keep`]).
    fn maintain(
        &self,
        batch: &mut Batch<'_>,
        claim: &Claim,
        edit: Edit,
        date: &Date,
    ) -> Result<(), Error> {
        keep::maintain(batch, claim, edit, date)
    }

    /// The removal of a claim (T35): the carriers with the value of the claim ([`keep`]).
    fn drop_claim(&self, batch: &mut Batch<'_>, claim: &Claim) -> Result<(), Error> {
        keep::drop_claim(batch, claim)
    }
}

/// Checks a document: `conform::check(doc, &SET, options)`.
pub fn check(doc: &Document, options: &Options) -> Result<Report, Error> {
    check_cancellable(doc, options, &Cancel::new())
}

/// [`check`] that a flag stops: the caller keeps a clone of `cancel` and sets it from any thread. A
/// flag set by the time the call returns gives an error of the code `conform.cancelled`, whatever
/// the check found.
///
/// Not interrupted: the decompression of one stream, the parse of one object, of the XMP packet (at
/// most 16 MiB), of one font program or of one ICC profile, the pass over the numbers of the live
/// objects, and the sort of the findings.
pub fn check_cancellable(
    doc: &Document,
    options: &Options,
    cancel: &Cancel,
) -> Result<Report, Error> {
    ifpdf_conform::check_cancellable(doc, &SET, options, cancel)
}

/// Checks bytes (R4, T13): opens and checks. An encrypted input: if the part is given and it is not
/// X-1, one finding `pdfx.encrypt`, the verdict `Fails`; the part X-1 gives `unchecked` 'the file
/// is encrypted'; if the part is not given, the open error as it is. Any other open error is `Err`.
pub fn check_bytes(bytes: Bytes, options: &Options) -> Result<Report, Error> {
    check_bytes_cancellable(bytes, options, &Cancel::new())
}

/// [`check_bytes`] that a flag stops, as [`check_cancellable`]. A flag set before the call opens
/// nothing. `Document::open`, a repair included, is not interrupted: a caller who needs it apart
/// opens the document and calls [`check_cancellable`].
pub fn check_bytes_cancellable(
    bytes: Bytes,
    options: &Options,
    cancel: &Cancel,
) -> Result<Report, Error> {
    if cancel.is_cancelled() {
        return Err(Error::cancelled());
    }
    let found = open_and_check(bytes, options, cancel);
    // The one place that decides, for the ways out without a run too.
    match cancel.is_cancelled() {
        true => Err(Error::cancelled()),
        false => found,
    }
}

fn open_and_check(bytes: Bytes, options: &Options, cancel: &Cancel) -> Result<Report, Error> {
    match Document::open(bytes, &ifpdf_model::Limits::default()) {
        Ok(doc) => check_cancellable(&doc, options, cancel),
        Err(error) if error.code() == "pdf.encrypted" => match options.part {
            Some(part) => Ok(encrypted(part)),
            None => Err(error.into()),
        },
        Err(error) => Err(error.into()),
    }
}

const ENCRYPT: &str = "pdfx.encrypt";

/// The report on an encrypted file (T13): the other rules do not run.
fn encrypted(part: &'static Part) -> Report {
    let mut report = Report {
        schema: ifpdf_conform::SCHEMA,
        set: SET_NAME,
        claims: Vec::new(),
        part: Some(part),
        verdict: Verdict::Undetermined,
        findings: Vec::new(),
        unchecked: Vec::new(),
        not_checked: Vec::new(),
        notes: Vec::new(),
    };
    if !part.supported {
        report.unchecked.push(Unchecked {
            rule: ifpdf_conform::PART_RULE,
            reason: format!("part {} is not supported", part.name),
            cause: Cause::Engine,
        });
        return report;
    }
    for (rule, _) in RULES {
        if let (Status::NotChecked { reason }, Some(clause)) = (rule.status, rule.clause(part)) {
            report.not_checked.push(NotChecked {
                rule: rule.id,
                clause,
                reason,
            });
        }
    }
    let clause = RULES
        .iter()
        .find(|(rule, _)| rule.id == ENCRYPT)
        .and_then(|(rule, _)| rule.clause(part));
    match clause {
        Some(clause) if *part != X1_2001 => {
            report.findings.push(Finding {
                rule: ENCRYPT,
                clause,
                level: Level::Error,
                place: Place {
                    key: Some("Encrypt".to_string()),
                    ..Place::default()
                },
                text: "the file is encrypted (/Encrypt in the trailer)".to_string(),
            });
            report.verdict = Verdict::Fails;
        }
        _ => report.unchecked.push(Unchecked {
            rule: ENCRYPT,
            reason: "the file is encrypted".to_string(),
            cause: Cause::Engine,
        }),
    }
    report
}
