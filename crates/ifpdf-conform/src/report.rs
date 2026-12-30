//! Report and verdict: choice of part, rule statuses, collecting findings, order, verdict.
//!
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use ifpdf_host::Cancel;
use ifpdf_model::{Document, ObjId};
use schemars::JsonSchema;
use serde::{Serialize, Serializer};

use crate::{Claim, Error, Identified, Limits, Part, Rule, RuleSet, Scope, Status, Strength};

/// The report schema number.
pub const SCHEMA: u32 = 1;

/// The mechanism `unchecked` rule: the part is not supported (strength `Shall`). The same code is
/// used by the refusal of [`check`] on a part not from the set.
pub const PART_RULE: &str = "conform.part";

/// The mechanism `unchecked` rule: the page tree is one `Document::drop_null_kids` would mend
/// (`Document::mends_page_tree`: skipped `/Kids` items, a `/Count`, `/Kids` or `/Type` that does
/// not fit; strength `Shall`, cause `File`). The rules read the pages the document model finds,
/// where gs may print pages the check never saw, so the verdict is never `Conforms`.
pub const PAGE_TREE_RULE: &str = "conform.page_tree";

/// The mechanism note: the input was opened with repair (`Document::repaired`). The set
/// judges it: PDF/A has a rule for it.
pub const REPAIRED: &str = "conform.repaired";

/// The note of a set: null items of an array of the document were passed over (ISO 32000-1, 7.3.10);
/// it names the page and the count and does not change the verdict.
pub const NULL_ITEM: &str = "conform.null_item";

/// The mechanism `unchecked` rule: the set submitted a finding or an `unchecked` with an id not
/// from its rules (strength `Shall`: a typo in the id does not give a false `Conforms`).
pub const RULE_RULE: &str = "conform.rule";

/// The check parameters: the part (`None` is the first claim of the file) and the limits.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Options {
    pub part: Option<&'static Part>,
    pub limits: Limits,
}

/// The verdict: `Fails` if there is an `error` finding; otherwise `Undetermined` if there is an
/// `unchecked` of a rule of strength `Shall`; otherwise `Conforms`. `NotClaimed`: there is no part,
/// the rules did not run.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Conforms,
    Fails,
    Undetermined,
    NotClaimed,
}

/// The level of a finding: `error` is a `shall` violation, `warning` is `should` and tolerances.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Error,
    Warning,
}

/// Why the rule was not checked on this file: the file (an object is unreadable) or the engine.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
    File,
    Engine,
}

/// The object number in the report.
#[derive(Serialize, JsonSchema)]
struct ObjRef {
    num: u32,
    r#gen: u16,
}

fn object_ref<S: Serializer>(object: &Option<ObjId>, serializer: S) -> Result<S::Ok, S::Error> {
    object
        .map(|id| ObjRef {
            num: id.num,
            r#gen: id.r#gen,
        })
        .serialize(serializer)
}

pub(crate) fn part_name<S: Serializer>(
    part: &&'static Part,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(part.name)
}

fn part_option<S: Serializer>(
    part: &Option<&'static Part>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    part.map(|part| part.name).serialize(serializer)
}

/// The place of a finding: page (from 1), object, bytes, key.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, JsonSchema)]
pub struct Place {
    pub page: Option<u32>,
    #[serde(serialize_with = "object_ref")]
    #[schemars(with = "Option<ObjRef>")]
    pub object: Option<ObjId>,
    pub span: Option<Range<usize>>,
    pub key: Option<String>,
}

/// A rule violation: the rule, the clause of the part, the level, the place, the text.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]
pub struct Finding {
    pub rule: &'static str,
    pub clause: &'static str,
    pub level: Level,
    pub place: Place,
    pub text: String,
}

/// The rule was not checked on this file.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]
pub struct Unchecked {
    pub rule: &'static str,
    pub reason: String,
    pub cause: Cause,
}

/// A 'not checked' rule of the part: the clause and the reason; it does not affect the verdict.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]
pub struct NotChecked {
    pub rule: &'static str,
    pub clause: &'static str,
    pub reason: &'static str,
}

/// A note: code and text (flags, copies equal to the claim and other things without a violation).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]
pub struct Note {
    pub code: &'static str,
    pub text: String,
}

/// The check report.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]
pub struct Report {
    pub schema: u32,
    pub set: &'static str,
    pub claims: Vec<Claim>,
    #[serde(serialize_with = "part_option")]
    #[schemars(with = "Option<String>")]
    pub part: Option<&'static Part>,
    pub verdict: Verdict,
    pub findings: Vec<Finding>,
    pub unchecked: Vec<Unchecked>,
    pub not_checked: Vec<NotChecked>,
    pub notes: Vec<Note>,
}

/// The sink of the set walks: findings and `unchecked` only for the rules that run in this check
/// (status `Checked`, the rule belongs to the part, the walk is in `scopes`); for the other rules
/// of the set they are dropped. An id not from the rules of the set is an `unchecked`
/// [`RULE_RULE`].
#[derive(Debug)]
pub struct Collector {
    part: &'static Part,
    known: BTreeSet<&'static str>,
    active: BTreeMap<&'static str, (Strength, &'static str)>,
    findings: Vec<Finding>,
    unchecked: Vec<Unchecked>,
    notes: Vec<Note>,
    cancel: Cancel,
}

impl Collector {
    /// The cancel flag of the check ([`check_cancellable`]), for the loops of [`RuleSet::run`] to
    /// poll: once it is set the report is thrown away, so a walk may end where it stands. Under
    /// [`check`] it is never set.
    pub fn cancel(&self) -> &Cancel {
        &self.cancel
    }

    /// The part being checked.
    pub fn part(&self) -> &'static Part {
        self.part
    }

    /// Whether the rule `rule` runs in this check.
    pub fn wants(&self, rule: &str) -> bool {
        self.active.contains_key(rule)
    }

    /// An id not from the rules of the set is an `unchecked` [`RULE_RULE`] (`Engine`); otherwise
    /// `false`.
    fn unknown(&mut self, rule: &'static str) -> bool {
        if self.known.contains(rule) {
            return false;
        }
        self.unchecked.push(Unchecked {
            rule: RULE_RULE,
            reason: format!("rule {rule} is not from the set"),
            cause: Cause::Engine,
        });
        true
    }

    /// A violation of the rule `rule`. The level of a rule of strength `Should` is always
    /// `Warning`. Nothing is taken once the check is cancelled.
    pub fn finding(
        &mut self,
        rule: &'static str,
        level: Level,
        place: Place,
        text: impl Into<String>,
    ) {
        if self.cancel.is_cancelled() || self.unknown(rule) {
            return;
        }
        let Some(&(strength, clause)) = self.active.get(rule) else {
            return;
        };
        let level = match strength {
            Strength::Shall => level,
            Strength::Should => Level::Warning,
        };
        self.findings.push(Finding {
            rule,
            clause,
            level,
            place,
            text: text.into(),
        });
    }

    /// The rule `rule` was not checked on this file. Nothing is taken once the check is cancelled.
    pub fn unchecked(&mut self, rule: &'static str, reason: impl Into<String>, cause: Cause) {
        if !self.cancel.is_cancelled() && !self.unknown(rule) && self.wants(rule) {
            self.unchecked.push(Unchecked {
                rule,
                reason: reason.into(),
                cause,
            });
        }
    }

    /// A note without a violation.
    pub fn note(&mut self, code: &'static str, text: impl Into<String>) {
        self.notes.push(Note {
            code,
            text: text.into(),
        });
    }
}

/// Checks the document `doc` (the source or edited in memory) with the set `set`.
///
/// Identification ([`RuleSet::identify`]) runs once; its notes always go to the report, before the
/// notes of the walks. An input opened with repair gets [`REPAIRED`] as the first note. The part is
/// `options.part`, otherwise the first claim of the file. No part is `NotClaimed`; a part not from
/// [`RuleSet::parts`] of the set is the refusal [`PART_RULE`]; a part with `supported: false` is
/// `Undetermined` with an `unchecked` [`PART_RULE`]. For the rules of the part: `Checked` runs by
/// the walk of the set, `NotImplemented` is an `unchecked` 'not implemented' (`Engine`),
/// `NotChecked` goes to `not_checked`. A page tree `Document::drop_null_kids` would mend
/// (`Document::mends_page_tree`) adds an `unchecked` [`PAGE_TREE_RULE`] (`File`) to the rules run on the
/// pages found. `Err` is a refusal of the set or a part not from the set.
///
/// # Examples
///
/// ```no_run
/// use ifpdf_conform::{Options, RuleSet, check};
/// use ifpdf_model::{Bytes, Document, Limits};
///
/// /// `set` is the rule set of a standard, such as `ifpdf_pdfx::SET` or `ifpdf_pdfa::SET`.
/// fn verdict(set: &dyn RuleSet) -> Result<(), Box<dyn std::error::Error>> {
///     let bytes = std::fs::read("input.pdf")?;
///     let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
///     let report = check(&doc, set, &Options::default())?;
///     println!("{:?}", report.verdict);
///     for finding in &report.findings {
///         println!("{} ({}): {}", finding.rule, finding.clause, finding.text);
///     }
///     Ok(())
/// }
/// ```
pub fn check(doc: &Document, set: &dyn RuleSet, options: &Options) -> Result<Report, Error> {
    check_cancellable(doc, set, options, &Cancel::new())
}

/// [`check`] that a flag stops: the caller keeps a clone of `cancel` and sets it from any thread.
///
/// A flag set by the time the call returns gives an error of the code `conform.cancelled`, whatever
/// the check found; the report of an unset flag is that of [`check`]. The walks of the rule sets of
/// this engine poll the flag; what is not interrupted: the decompression of one stream, the parse
/// of one object, of one XMP packet (at most 16 MiB), of one font program or of one ICC profile,
/// the opening of one embedded PDF, the pass over the numbers of the live objects, and the sort of
/// the findings.
pub fn check_cancellable(
    doc: &Document,
    set: &dyn RuleSet,
    options: &Options,
    cancel: &Cancel,
) -> Result<Report, Error> {
    let scopes = &Scope::ALL;
    let found = check_polled(doc, set, options.part, scopes, &options.limits, cancel);
    // The one place that decides: the polls below only end the work early.
    match cancel.is_cancelled() {
        true => Err(Error::cancelled()),
        false => found,
    }
}

/// `Err` once `cancel` is set.
fn poll(cancel: &Cancel) -> Result<(), Error> {
    match cancel.is_cancelled() {
        true => Err(Error::cancelled()),
        false => Ok(()),
    }
}

/// [`check`] by the traversals `scopes`: the part — `part`, otherwise the file's first claim.
pub(crate) fn check_scopes(
    doc: &Document,
    set: &dyn RuleSet,
    part: Option<&'static Part>,
    scopes: &[Scope],
    limits: &Limits,
) -> Result<Report, Error> {
    check_polled(doc, set, part, scopes, limits, &Cancel::new())
}

/// [`check_scopes`] that ends early once `cancel` is set.
fn check_polled(
    doc: &Document,
    set: &dyn RuleSet,
    part: Option<&'static Part>,
    scopes: &[Scope],
    limits: &Limits,
    cancel: &Cancel,
) -> Result<Report, Error> {
    poll(cancel)?;
    let mut identified = set.identify(doc, limits)?;
    poll(cancel)?;
    if doc.repaired() {
        identified.notes.insert(
            0,
            Note {
                code: REPAIRED,
                text: "input was opened with repair".to_owned(),
            },
        );
    }
    let part = part.or_else(|| identified.claims.first().map(|claim| claim.part));
    let mut report = evaluate(doc, set, identified, part, scopes, limits, cancel)?;
    // The rules ran on the pages found in a page tree with skipped `/Kids` items, where gs may
    // print pages the check never saw: a rule that cannot decide is never a pass. The same for
    // every tree `Document::drop_null_kids` would mend.
    //
    if let Some((node, defect)) = doc.mends_page_tree()
        && report.part.is_some_and(|part| part.supported)
    {
        report.unchecked.push(Unchecked {
            rule: PAGE_TREE_RULE,
            reason: format!(
                "page tree: node {} {} {defect}: the rules read the pages found",
                node.num, node.r#gen
            ),
            cause: Cause::File,
        });
        finish(&mut report, &set.rules());
    }
    Ok(report)
}

/// Check of part `part` by the traversals `scopes` ([`check`] takes all).
fn evaluate(
    doc: &Document,
    set: &dyn RuleSet,
    identified: Identified,
    part: Option<&'static Part>,
    scopes: &[Scope],
    limits: &Limits,
    cancel: &Cancel,
) -> Result<Report, Error> {
    let mut report = Report {
        schema: SCHEMA,
        set: set.set(),
        claims: identified.claims,
        part,
        verdict: Verdict::NotClaimed,
        findings: Vec::new(),
        unchecked: Vec::new(),
        not_checked: Vec::new(),
        notes: identified.notes,
    };
    let Some(part) = part else {
        return Ok(report);
    };
    if !set.parts().iter().any(|known| **known == *part) {
        return Err(Error::new(
            PART_RULE,
            format!(
                "part {} ({}) is not from set {}",
                part.name,
                part.set,
                set.set()
            ),
        ));
    }
    if !part.supported {
        report.unchecked.push(Unchecked {
            rule: PART_RULE,
            reason: format!("part {} is not supported", part.name),
            cause: Cause::Engine,
        });
        report.verdict = Verdict::Undetermined;
        return Ok(report);
    }
    let rules: Vec<&'static Rule> = set.rules();
    let mut out = Collector {
        part,
        known: rules.iter().map(|rule| rule.id).collect(),
        active: BTreeMap::new(),
        findings: Vec::new(),
        unchecked: Vec::new(),
        notes: Vec::new(),
        cancel: cancel.clone(),
    };
    for rule in &rules {
        let Some(clause) = rule.clause(part) else {
            continue;
        };
        match rule.status {
            Status::NotChecked { reason } => report.not_checked.push(NotChecked {
                rule: rule.id,
                clause,
                reason,
            }),
            _ if !scopes.contains(&rule.scope) => {}
            Status::Checked => {
                out.active.insert(rule.id, (rule.strength, clause));
            }
            Status::NotImplemented { landing } => report.unchecked.push(Unchecked {
                rule: rule.id,
                reason: format!("not implemented: part {landing}"),
                cause: Cause::Engine,
            }),
        }
    }
    set.run(doc, part, scopes, limits, &mut out)?;
    poll(cancel)?;
    report.findings = out.findings;
    report.unchecked.extend(out.unchecked);
    report.notes.extend(out.notes);
    finish(&mut report, &rules);
    Ok(report)
}

/// Strength of rule `id` among `rules`; an id not from the rules — `Shall`.
pub(crate) fn strength(rules: &[&'static Rule], id: &str) -> Strength {
    rules
        .iter()
        .find(|known| known.id == id)
        .map_or(Strength::Shall, |known| known.strength)
}

/// The place of a finding in the report. By reference: nothing caps the number of the findings,
/// and the sort runs after the last poll of a cancel.
fn order(finding: &Finding) -> impl Ord + '_ {
    let place = &finding.place;
    (
        place.page,
        place.object,
        finding.rule,
        place.span.as_ref().map(|span| (span.start, span.end)),
        place.key.as_deref(),
        finding.level,
        finding.text.as_str(),
    )
}

/// Order of findings and `unchecked` and the verdict (R3) by the rules of the set `rules`.
fn finish(report: &mut Report, rules: &[&'static Rule]) {
    report.findings.sort_by(|a, b| order(a).cmp(&order(b)));
    report
        .unchecked
        .sort_by(|a, b| (a.rule, a.cause, &a.reason).cmp(&(b.rule, b.cause, &b.reason)));
    report.unchecked.dedup();
    report.not_checked.sort_by(|a, b| a.rule.cmp(b.rule));
    report.verdict = if report.findings.iter().any(|f| f.level == Level::Error) {
        Verdict::Fails
    } else if report
        .unchecked
        .iter()
        .any(|unchecked| strength(rules, unchecked.rule) == Strength::Shall)
    {
        Verdict::Undetermined
    } else {
        Verdict::Conforms
    };
}

/// Transfer into report `report` the results of the set's rules whose traversal is not in `scopes`,
/// from report `from` of the same part — findings and `unchecked`, then the order and the verdict
/// anew (R3). If the parts differ or there is none, nothing is transferred.
pub(crate) fn carry(report: &mut Report, from: &Report, set: &dyn RuleSet, scopes: &[Scope]) {
    if report.part.is_none() || report.part != from.part {
        return;
    }
    let rules = set.rules();
    let skipped = |id: &str| {
        rules
            .iter()
            .any(|rule| rule.id == id && !scopes.contains(&rule.scope))
    };
    report.findings.extend(
        from.findings
            .iter()
            .filter(|finding| skipped(finding.rule))
            .cloned(),
    );
    report.unchecked.extend(
        from.unchecked
            .iter()
            .filter(|unchecked| skipped(unchecked.rule))
            .cloned(),
    );
    finish(report, &rules);
}
