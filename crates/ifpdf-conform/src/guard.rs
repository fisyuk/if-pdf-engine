//! Keeping conformance: the claim guard on edit ([`Guard`]), writing with a re-check of the output
//! ([`write_checked`]), the kind of edit (T31) and metadata streams without a filter (T32).
//!
//!
//! The mechanism knows no standard: dates are maintained by [`RuleSet::maintain`], a claim is
//! dropped by [`RuleSet::drop_claim`]; here — the order of steps, the 'before' and 'after'
//! comparison (T34) and transactions.
use std::collections::BTreeSet;

use ifpdf_model::{
    Batch, Body, Bytes, Dict, Document, ErrorKind, ObjId, Object, Put, Repair, SaveOptions, Saved,
    Store, StreamData,
};

use crate::report::{carry, check_scopes, strength};
use crate::{
    Claim, Date, Edit, Error, Level, Limits, Note, Options, PART_RULE, Part, Report, Rule, RuleSet,
    Scope, Strength, Verdict, check, date,
};

/// A guard call error: `begin` on an edited document or without a source, `save` on another
/// document.
pub const GUARD: &str = "conform.guard";
/// The edit or the write breaks a claim (T34); the list is [`Error::broken`].
pub const BROKEN: &str = "conform.broken";
/// Warning: the claim was dropped (`OnBreak::Drop`).
pub const DROPPED: &str = "conform.dropped";
/// Our error: the output does not open, the claim is lost or not dropped, the output does not
/// conform to the part `Expect::Conforms`. No bytes are returned.
pub const WRITER: &str = "conform.writer";

/// Traversals of the output re-check at [`Expect::NoNew`] (T34): the write does not change the
/// decoded content of streams, but changes the layout of the file and the bytes of objects. The
/// results of the other traversals are taken by the output report from the check of the in-memory
/// document.
const WRITTEN: [Scope; 3] = [Scope::Document, Scope::Objects, Scope::Bytes];

/// How to keep conformance: the maintained date (with a zone) and the policy on a break. There are
/// no defaults.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Preserve {
    pub date: Date,
    pub on_break: OnBreak,
}

/// A claim break: `Refuse` is a `conform.broken` refusal without writing; `Drop` drops the claims
/// broken by the edit and writes. A break by the write (the repeated check of the output) is always
/// `conform.broken`, also with `Drop`: the output is not returned.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum OnBreak {
    Refuse,
    Drop,
}

/// The result of [`Guard::save`]: the written output, the output reports for the remaining claims
/// (as in [`Written`]), the dropped claims and the warnings (`conform.dropped`).
#[derive(Clone, Debug)]
pub struct Preserved {
    pub saved: Saved,
    pub reports: Vec<Report>,
    pub dropped: Vec<Claim>,
    pub warnings: Vec<Note>,
}

/// What to expect from the output of [`write_checked`]: `NoNew` is no new violations against the
/// reports (T34: the rules of `Document`, `Objects`, `Bytes` by the re-read output, the rest by the
/// document in memory); `Conforms` is every part `Conforms` by all rules.
#[derive(Clone, Copy, Debug)]
pub enum Expect<'a> {
    NoNew(&'a [Report]),
    Conforms(&'a [&'static Part]),
}

/// The result of [`write_checked`]: the written output and the output reports in the order of the
/// expectations. With `NoNew` the rules of `Document`, `Objects`, `Bytes` are checked on the
/// re-read output, the rest are carried over from the check of the document in memory, the verdict
/// is by all (R3); the notes are those of the output check.
#[derive(Clone, Debug)]
pub struct Written {
    pub saved: Saved,
    pub reports: Vec<Report>,
}

/// A guarded claim: the set, the claim and the full 'before' report.
#[derive(Clone)]
struct Watched {
    set: &'static dyn RuleSet,
    claim: Claim,
    before: Report,
}

/// The guard of the file claims during an edit (R5): [`Guard::begin`] before the edits,
/// [`Guard::save`] after them.
pub struct Guard {
    sets: Vec<&'static dyn RuleSet>,
    watched: Vec<Watched>,
    instance: u64,
    limits: Limits,
    /// Source bytes, open limits and repair set of the document of [`Guard::begin`]:
    /// [`Guard::reuse`] binds only a document with the same ones.
    source: Bytes,
    open: ifpdf_model::Limits,
    repair: Repair,
}

impl Guard {
    /// The 'before' reports: the claims of each set ([`RuleSet::identify`]), each checked in full
    /// as its own part. The document is unedited and has a source, otherwise [`GUARD`].
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use ifpdf_conform::{Date, Guard, Limits, OnBreak, Preserve, RuleSet};
    /// use ifpdf_model::{Bytes, Document, SaveOptions};
    ///
    /// /// `sets`: the rule sets whose claims are kept, e.g. `[&ifpdf_pdfx::SET, &ifpdf_pdfa::SET]`.
    /// fn edit(sets: &[&'static dyn RuleSet]) -> Result<(), Box<dyn std::error::Error>> {
    ///     let bytes = std::fs::read("input.pdf")?;
    ///     let mut doc = Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default())?;
    ///     // Before the first edit: `begin` refuses an edited document.
    ///     let guard = Guard::begin(&doc, sets, &Limits::default())?;
    ///     // ... edit `doc` here ...
    ///     let preserve = Preserve {
    ///         date: Date::new(2026, 12, 7, 12, 0, 0, Some(0))?,
    ///         on_break: OnBreak::Refuse,
    ///     };
    ///     let preserved = guard.save(&mut doc, &preserve, &SaveOptions::default())?;
    ///     std::fs::write("output.pdf", &*preserved.saved.bytes)?;
    ///     Ok(())
    /// }
    /// ```
    pub fn begin(
        doc: &Document,
        sets: &[&'static dyn RuleSet],
        limits: &Limits,
    ) -> Result<Guard, Error> {
        let source = unedited(doc)?;
        let mut watched = Vec::new();
        for &set in sets {
            for claim in set.identify(doc, limits)?.claims {
                let options = Options {
                    part: Some(claim.part),
                    limits: *limits,
                };
                let before = check(doc, set, &options)?;
                watched.push(Watched { set, claim, before });
            }
        }
        Ok(Guard {
            sets: sets.to_vec(),
            watched,
            instance: doc.instance(),
            limits: *limits,
            source,
            open: *doc.store().limits(),
            repair: doc.repair(),
        })
    }

    /// The same guard for `doc`, another unedited document opened from the same source bytes
    /// with the same limits, without the full "before" check again (`pdfwrite` with `%d`
    /// opens the input once per page). The reports of [`Guard::begin`] depend only on the
    /// document read from the source, so [`Guard::save`] gives the same outcome as with a
    /// new `begin`. A document without a source, edited, or of other bytes, limits or repair
    /// set gives [`GUARD`].
    pub fn reuse(&self, doc: &Document) -> Result<Guard, Error> {
        let source = unedited(doc)?;
        if source != self.source
            || *doc.store().limits() != self.open
            || doc.repair() != self.repair
        {
            return Err(Error::new(
                GUARD,
                "reuse on a document of another source than begin",
            ));
        }
        Ok(Guard {
            sets: self.sets.clone(),
            watched: self.watched.clone(),
            instance: doc.instance(),
            limits: self.limits,
            source,
            open: self.open,
            repair: self.repair,
        })
    }

    /// Maintenance, the in-memory check, dropping by policy and the write with a repeated check
    /// (R5, steps 1–5). A refusal (`conform.broken`, `conform.writer`) does not roll the
    /// maintenance back: the document is edited and not written; a repeat uses the same guard.
    /// `OnBreak::Drop` drops the claims broken by the edit; a break by the write is
    /// `conform.broken` under any policy.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use ifpdf_conform::{Date, Guard, Limits, OnBreak, Preserve, RuleSet};
    /// use ifpdf_model::{Bytes, Document, SaveOptions};
    ///
    /// /// `sets`: the rule sets whose claims are kept, e.g. `[&ifpdf_pdfx::SET, &ifpdf_pdfa::SET]`.
    /// fn edit(sets: &[&'static dyn RuleSet]) -> Result<(), Box<dyn std::error::Error>> {
    ///     let bytes = std::fs::read("input.pdf")?;
    ///     let mut doc = Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default())?;
    ///     // Before the first edit: `begin` refuses an edited document.
    ///     let guard = Guard::begin(&doc, sets, &Limits::default())?;
    ///     // ... edit `doc` here ...
    ///     let preserve = Preserve {
    ///         date: Date::new(2026, 12, 7, 12, 0, 0, Some(0))?,
    ///         on_break: OnBreak::Drop,
    ///     };
    ///     let preserved = guard.save(&mut doc, &preserve, &SaveOptions::default())?;
    ///     println!("{} claims dropped by the edit", preserved.dropped.len());
    ///     std::fs::write("output.pdf", &*preserved.saved.bytes)?;
    ///     Ok(())
    /// }
    /// ```
    pub fn save(
        &self,
        doc: &mut Document,
        preserve: &Preserve,
        options: &SaveOptions,
    ) -> Result<Preserved, Error> {
        if doc.instance() != self.instance {
            return Err(Error::new(GUARD, "save is on another document than begin"));
        }
        if preserve.date.zone.is_none() {
            return Err(Error::new(
                date::CODE,
                "maintained date without a time zone",
            ));
        }
        preserve.date.pdf()?;
        preserve.date.xmp()?;
        if self.watched.is_empty() {
            return self.write(doc, &[], &[], Vec::new(), Vec::new(), options);
        }
        // Step 1: no edits — dates are not touched; the in-memory document — as 'before'.
        let Some(edit) = edit_kind(doc.store())? else {
            let all = self.all();
            return self.write(doc, &all, &all, Vec::new(), Vec::new(), options);
        };
        // Step 2: maintenance by one batch.
        batch(doc, |batch| {
            for watched in &self.watched {
                watched
                    .set
                    .maintain(batch, &watched.claim, edit, &preserve.date)?;
            }
            Ok(())
        })?;
        // Step 3: in-memory check and comparison with 'before'.
        let mut broken: Vec<(&Watched, Vec<&'static str>)> = Vec::new();
        let mut afters = Vec::new();
        for watched in &self.watched {
            let options = Options {
                part: Some(watched.claim.part),
                limits: self.limits,
            };
            let after = check(doc, watched.set, &options)?;
            let rules = broken_rules(&watched.before, &after, &watched.set.rules());
            if !rules.is_empty() {
                broken.push((watched, rules));
            }
            afters.push(after);
        }
        if broken.is_empty() {
            return self.write(doc, &self.all(), &afters, Vec::new(), Vec::new(), options);
        }
        // Step 4: breakage.
        let pairs: Vec<(&'static str, &'static str)> = broken
            .iter()
            .flat_map(|(watched, rules)| rules.iter().map(|rule| (watched.claim.part.name, *rule)))
            .collect();
        if preserve.on_break == OnBreak::Refuse {
            return Err(broken_error(pairs, "by the edit"));
        }
        batch(doc, |batch| {
            for (watched, _) in &broken {
                watched.set.drop_claim(batch, &watched.claim)?;
            }
            Ok(())
        })?;
        let mut dropped = Vec::new();
        let mut warnings = Vec::new();
        for (watched, rules) in &broken {
            let left = watched.set.identify(doc, &self.limits)?.claims;
            if left.iter().any(|claim| same_claim(claim, &watched.claim)) {
                return Err(Error::new(
                    WRITER,
                    format!(
                        "claim {} is not dropped: {} remained after drop_claim",
                        watched.claim.part.name, watched.claim.value
                    ),
                ));
            }
            warnings.push(Note {
                code: DROPPED,
                text: format!(
                    "claim {} is dropped: the edit breaks {}",
                    watched.claim.part.name,
                    rules.join(", ")
                ),
            });
            dropped.push(watched.claim.clone());
        }
        // Step 5: write; the 'before' and step 3 reports — of the remaining claims only. A drop
        // touches only metadata objects (T31), the step 3 report of the traversals outside
        // `WRITTEN` is valid.
        let mut left = Vec::new();
        let mut memory = Vec::new();
        for (watched, after) in self.watched.iter().zip(afters) {
            if !broken.iter().any(|(gone, _)| std::ptr::eq(*gone, watched)) {
                left.push(watched.before.clone());
                memory.push(after);
            }
        }
        self.write(doc, &left, &memory, dropped, warnings, options)
    }

    /// The 'before' reports of all claims.
    fn all(&self) -> Vec<Report> {
        self.watched
            .iter()
            .map(|watched| watched.before.clone())
            .collect()
    }

    /// Step 5: [`write_checked`] with `NoNew(before)`; `memory` is the in-memory document reports
    /// of the same claims, the walks outside `WRITTEN` are taken from them.
    fn write(
        &self,
        doc: &Document,
        before: &[Report],
        memory: &[Report],
        dropped: Vec<Claim>,
        warnings: Vec<Note>,
        options: &SaveOptions,
    ) -> Result<Preserved, Error> {
        let sets: Vec<&dyn RuleSet> = self.sets.iter().map(|&set| set as &dyn RuleSet).collect();
        let expect = Expect::NoNew(before);
        let written = write_expected(doc, &sets, &expect, Some(memory), options, &self.limits)?;
        Ok(Preserved {
            saved: written.saved,
            reports: written.reports,
            dropped,
            warnings,
        })
    }
}

/// Writes the document and checks the re-read output (R5): `Document::open` of its own bytes with
/// the limits of the source, then the check with `limits` by the expectation. `NoNew`: a new
/// violation by T34 gives [`BROKEN`] 'by the write', a lost claim gives [`WRITER`]; `Conforms`: a
/// verdict other than `Conforms` gives [`WRITER`]. The set of a report or part is found among
/// `sets` by name, otherwise [`PART_RULE`]. With `NoNew` the walks outside `Document`, `Objects`,
/// `Bytes` go by `doc` (T34: the write does not change the decompressed content).
///
/// A linearized write ([`SaveOptions::linearized`]) gives the objects new numbers, and one with
/// [`SaveOptions::dense`] may. A finding that
/// comes from such a walk of `doc` then names an object by its number in the source, a finding of
/// the re-read output by its number in the output.
pub fn write_checked(
    doc: &Document,
    sets: &[&dyn RuleSet],
    expect: &Expect<'_>,
    options: &SaveOptions,
    limits: &Limits,
) -> Result<Written, Error> {
    write_expected(doc, sets, expect, None, options, limits)
}

/// [`write_checked`]; `memory` — the ready reports of `doc` for the `NoNew` claims in the same
/// order, otherwise the traversals outside `WRITTEN` are checked against `doc` anew.
fn write_expected(
    doc: &Document,
    sets: &[&dyn RuleSet],
    expect: &Expect<'_>,
    memory: Option<&[Report]>,
    options: &SaveOptions,
    limits: &Limits,
) -> Result<Written, Error> {
    let saved = doc.save(options)?;
    // The limits as given: the value of `file_bytes` in force for the source may be below its output.
    let out = Document::open(saved.bytes.clone(), &doc.store().limits_given())
        .map_err(|error| Error::new(WRITER, format!("output does not open: {error}")))?;
    let mut reports = Vec::new();
    match *expect {
        Expect::NoNew(before) => {
            let mut broken = Vec::new();
            let rest: Vec<Scope> = Scope::ALL
                .into_iter()
                .filter(|scope| !WRITTEN.contains(scope))
                .collect();
            for (index, report) in before.iter().enumerate() {
                let set = find_set(sets, report.set)?;
                let mut after = check_scopes(&out, set, report.part, &WRITTEN, limits)?;
                for claim in report
                    .claims
                    .iter()
                    .filter(|claim| Some(claim.part) == report.part)
                {
                    if !after.claims.iter().any(|left| same_claim(left, claim)) {
                        return Err(Error::new(
                            WRITER,
                            format!(
                                "claim {} was lost in the output: {}",
                                claim.part.name, claim.value
                            ),
                        ));
                    }
                }
                match memory.and_then(|memory| memory.get(index)) {
                    Some(memory) => carry(&mut after, memory, set, &WRITTEN),
                    None => {
                        let memory = check_scopes(doc, set, report.part, &rest, limits)?;
                        carry(&mut after, &memory, set, &WRITTEN);
                    }
                }
                let name = report.part.map_or(report.set, |part| part.name);
                broken.extend(
                    broken_rules(report, &after, &set.rules())
                        .into_iter()
                        .map(|rule| (name, rule)),
                );
                reports.push(after);
            }
            if !broken.is_empty() {
                return Err(broken_error(broken, "by the write"));
            }
        }
        Expect::Conforms(parts) => {
            for &part in parts {
                let set = find_set(sets, part.set)?;
                let options = Options {
                    part: Some(part),
                    limits: *limits,
                };
                let after = check(&out, set, &options)?;
                if after.verdict != Verdict::Conforms {
                    return Err(Error::new(
                        WRITER,
                        format!(
                            "output does not conform to {}: verdict {:?}{}",
                            part.name,
                            after.verdict,
                            obstacle(&after, &set.rules())
                        ),
                    ));
                }
                reports.push(after);
            }
        }
    }
    Ok(Written { saved, reports })
}

/// The first item that keeps `report` from `Conforms`, for a message: its rule and text, or the rule
/// that is unchecked and why.
fn obstacle(report: &Report, rules: &[&'static Rule]) -> String {
    let mut findings = report.findings.iter();
    if let Some(finding) = findings.find(|finding| finding.level == Level::Error) {
        return format!(": {}: {}", finding.rule, finding.text);
    }
    let mut unchecked = report.unchecked.iter();
    unchecked
        .find(|item| strength(rules, item.rule) == Strength::Shall)
        .map(|item| format!(": {} is not checked: {}", item.rule, item.reason))
        .unwrap_or_default()
}

/// A set by name among `sets`.
fn find_set<'a>(sets: &[&'a dyn RuleSet], name: &str) -> Result<&'a dyn RuleSet, Error> {
    sets.iter()
        .copied()
        .find(|set| set.set() == name)
        .ok_or_else(|| Error::new(PART_RULE, format!("set {name} was not passed")))
}

/// Whether `a` and `b` are the same claim: the same part in the same carrier. The value as in the
/// file is not compared, so a claim written again in another spelling stays the same one.
pub fn same_claim(a: &Claim, b: &Claim) -> bool {
    a.part == b.part && a.carrier == b.carrier
}

/// The rules an edit broke: the judgement of [`Guard::save`] and [`write_checked`] (T34) for a
/// caller who writes the file by other means and has both reports.
///
/// `before` and `after` are reports on one part ([`crate::Options::part`] names it), `rules` are the
/// rules of its set ([`RuleSet::rules`]). The answer holds the ids, sorted, each once:
///
/// - rules with an `error` in `after` and none in `before`;
/// - rules of strength `Shall` that are `unchecked` in `after` and were neither `unchecked` nor an
///   `error` in `before`; an id that is not in `rules` counts as `Shall`.
///
/// Rules are compared, not findings: one more place that breaks a rule broken before is not named.
/// An empty answer says that nothing got worse, not that the file conforms: that is
/// [`Report::verdict`]. A claim that is gone from `after` is not seen here either, and a report
/// without a part has run no rules, so it breaks none: compare the claims by [`same_claim`].
pub fn broken_rules(before: &Report, after: &Report, rules: &[&'static Rule]) -> Vec<&'static str> {
    let errors = |report: &Report| -> BTreeSet<&'static str> {
        report
            .findings
            .iter()
            .filter(|finding| finding.level == Level::Error)
            .map(|finding| finding.rule)
            .collect()
    };
    let failed = errors(before);
    let unchecked: BTreeSet<&'static str> = before.unchecked.iter().map(|u| u.rule).collect();
    let mut broken: BTreeSet<&'static str> = errors(after).difference(&failed).copied().collect();
    for rule in after.unchecked.iter().map(|u| u.rule) {
        let shall = strength(rules, rule) == Strength::Shall;
        if shall && !unchecked.contains(rule) && !failed.contains(rule) {
            broken.insert(rule);
        }
    }
    broken.into_iter().collect()
}

/// Source bytes of the unedited document `doc`; no source or an edit gives [`GUARD`].
fn unedited(doc: &Document) -> Result<Bytes, Error> {
    let store = doc.store();
    let Some(file) = store.file() else {
        return Err(Error::new(
            GUARD,
            "document without a source: nothing to guard",
        ));
    };
    if edit_kind(store)?.is_some() {
        return Err(Error::new(
            GUARD,
            "document is already edited: begin comes before edits",
        ));
    }
    Ok(file.bytes().clone())
}

/// [`BROKEN`] with the list: 'part: rules' by claims.
fn broken_error(pairs: Vec<(&'static str, &'static str)>, how: &str) -> Error {
    let mut text = String::new();
    for (index, (part, rule)) in pairs.iter().enumerate() {
        let first = index == 0 || pairs.get(index - 1).is_none_or(|(prev, _)| prev != part);
        if first {
            if index > 0 {
                text.push_str("; ");
            }
            text.push_str(part);
            text.push_str(": ");
        } else {
            text.push_str(", ");
        }
        text.push_str(rule);
    }
    Error::new(BROKEN, format!("new violations {how}: {text}")).with_broken(pairs)
}

/// A mechanism transaction: `f`, then T32 as the last step. An error of `f` rolls back the
/// transaction and is surfaced as is.
fn batch(
    doc: &mut Document,
    f: impl FnOnce(&mut Batch<'_>) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut failure = None;
    let result = doc.batch(|batch| {
        if let Err(error) = f(batch) {
            failure = Some(error);
            return Err(ifpdf_model::Error::new(ErrorKind::Argument, "set refusal"));
        }
        plain_metadata(batch)
    });
    match (result, failure) {
        (Ok(()), _) => Ok(()),
        (Err(_), Some(error)) => Err(error),
        (Err(error), None) => Err(error.into()),
    }
}

/// `/Type /Metadata` in the dictionary.
fn is_metadata(dict: &Dict) -> bool {
    matches!(dict.get(b"Type"), Some(Object::Name(name)) if name.as_bytes() == b"Metadata")
}

/// T32: every edited `/Type /Metadata` stream with `StreamData::Plain` — into `StreamData::Encoded`
/// with the same bytes, without `/Filter` and `/DecodeParms`: the write puts it as is, without
/// compression. `Encoded` is not touched.
fn plain_metadata(batch: &mut Batch<'_>) -> Result<(), ifpdf_model::Error> {
    let ids: Vec<ObjId> = batch.store().changed().collect();
    for id in ids {
        let metadata = matches!(
            batch.get(id)?.as_deref().map(|parsed| &parsed.body),
            Some(Body::Stream(stream)) if is_metadata(&stream.dict)
        );
        if !metadata {
            continue;
        }
        batch.edit(id, |put| {
            if let Put::Stream { dict, data } = put
                && let StreamData::Plain(bytes) = data
            {
                let encoded = StreamData::Encoded(bytes.slice(0..bytes.len()));
                *data = encoded;
                dict.remove(b"Filter");
                dict.remove(b"DecodeParms");
            }
            Ok(())
        })?;
    }
    Ok(())
}

/// The numbers of the objects of the trailer's `/Info`: the reference and, past a reference chain,
/// the dictionary at its end, which an edit writes. `get` reads an object.
fn info_numbers(
    trailer: &Dict,
    get: impl Fn(ObjId) -> Option<std::sync::Arc<ifpdf_model::Parsed>>,
) -> BTreeSet<u32> {
    let mut numbers = BTreeSet::new();
    let mut next = trailer.get(b"Info").and_then(Object::as_ref_id);
    while let Some(id) = next
        && numbers.insert(id.num)
    {
        next = match get(id).as_deref().map(|parsed| &parsed.body) {
            Some(Body::Object(Object::Ref(id))) => Some(*id),
            _ => None,
        };
    }
    numbers
}

/// Reference number of `/Metadata` of the catalog dictionary `catalog`.
fn metadata_number(catalog: Option<&ifpdf_model::Parsed>) -> Option<u32> {
    match catalog.map(|parsed| &parsed.body) {
        Some(Body::Object(Object::Dict(catalog))) => catalog
            .get(b"Metadata")
            .and_then(Object::as_ref_id)
            .map(|id| id.num),
        _ => None,
    }
}

/// Dictionaries are equal without key `key`.
fn same_except(a: &Dict, b: &Dict, key: &[u8]) -> bool {
    let rest = |dict: &Dict| {
        dict.iter()
            .filter(|(name, _)| name.as_bytes() != key)
            .count()
    };
    rest(a) == rest(b)
        && a.iter()
            .filter(|(name, _)| name.as_bytes() != key)
            .all(|(name, value)| b.get(name.as_bytes()) == Some(value))
}

/// Kind of edit (T31) by `changed()` and the trailer: `None` — no edits; `MetadataOnly` — the
/// trailer differs from the file's trailer only in `/Info`, and every edited object is the
/// trailer's `/Info` (of the output or the file), a `/Type /Metadata` stream or the catalog's
/// `/Metadata` stream of the output or the file (for a freed one — in the file) or a catalog that
/// differs from the file's catalog only in `/Metadata`; otherwise `Content`. A document without a
/// source — `Content`.
pub(crate) fn edit_kind(store: &Store) -> Result<Option<Edit>, Error> {
    let Some(file) = store.file() else {
        return Ok(Some(Edit::Content));
    };
    let trailer = store.trailer();
    let source = file.trailer();
    if store.changed().next().is_none() && trailer == source {
        return Ok(None);
    }
    if !same_except(trailer, source, b"Info") {
        return Ok(Some(Edit::Content));
    }
    let mut infos = info_numbers(trailer, |id| store.get(id).ok().flatten());
    infos.extend(info_numbers(source, |id| file.get(id).ok().flatten()));
    let root = store.root();
    // The catalog's `/Metadata` streams (of the output and the file) are metadata even without
    // `/Type` (T31).
    let catalog_metadata = [
        root.and_then(|root| store.get(root).ok().flatten()),
        file.get(file.root()).ok().flatten(),
    ]
    .map(|catalog| metadata_number(catalog.as_deref()));
    for id in store.changed() {
        if infos.contains(&id.num) {
            continue;
        }
        let now = store.get(id)?;
        // The source body is not read — we assume there is none: the new value decides.
        let was = file.get(id).ok().flatten();
        let metadata = |parsed: &Option<std::sync::Arc<ifpdf_model::Parsed>>| {
            matches!(
                parsed.as_deref().map(|parsed| &parsed.body),
                Some(Body::Stream(stream)) if is_metadata(&stream.dict)
            )
        };
        let of_catalog = |parsed: &Option<std::sync::Arc<ifpdf_model::Parsed>>| {
            catalog_metadata.contains(&Some(id.num))
                && matches!(
                    parsed.as_deref().map(|parsed| &parsed.body),
                    Some(Body::Stream(_))
                )
        };
        let stream = match &now {
            Some(_) => metadata(&now) || of_catalog(&now),
            None => metadata(&was) || of_catalog(&was),
        };
        if stream {
            continue;
        }
        let catalog = root.is_some_and(|root| root.num == id.num)
            && matches!(
                (
                    now.as_deref().map(|parsed| &parsed.body),
                    was.as_deref().map(|parsed| &parsed.body),
                ),
                (Some(Body::Object(Object::Dict(now))), Some(Body::Object(Object::Dict(was))))
                    if same_except(now, was, b"Metadata")
            );
        if !catalog {
            return Ok(Some(Edit::Content));
        }
    }
    Ok(Some(Edit::MetadataOnly))
}
