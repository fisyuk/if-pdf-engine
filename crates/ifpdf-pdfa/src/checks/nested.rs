//! Nested PDF (part 2, 6.8-5): an embedded PDF that claims `pdfaid:part` 1 or 2 is checked
//! by this crate's own rules at level B of that part.
//!
//! The nested check runs through a wrapper set that carries the depth and the counter of opened
//! nested files, so no global state is involved: the outer document is depth 0, a file at depth 1
//! to [`DEPTH`] is judged, a deeper one is "unchecked" (`Engine`).
//!
//! Budget (T137): the outer document spends its own `Limits`; all nested checks of all depths draw
//! from one more copy of them, [`Left`], so one `check` works within twice the limits whatever the
//! nest is. The verdict on a nested file does not depend on what the outer file spent on its own
//! rules. The counter is one for all depths too: at most [`OPENED`] nested files are opened per
//! outer `check`.
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use ifpdf_conform::{
    Claim, Collector, Date, Edit, Error, Limits, Options, Part, Report, Rule, RuleSet, Scope,
    Verdict,
};
use ifpdf_cos::filter::Work;
use ifpdf_host::Cancel;
use ifpdf_model::{Batch, Document};

use super::Ctx;

/// Deepest nested file that is judged (the outer file is depth 0).
pub(crate) const DEPTH: u8 = 3;

/// Nested PDFs opened per outer `check`, over all depths.
pub(crate) const OPENED: usize = 64;

/// Rule ids of a failed nested file named in the text of the outer finding.
const NAMED: usize = 8;

/// What the nested checks of one outer `check` may still spend, over all depths: steps
/// (`Limits::ceiling.items`) and decoded bytes (`Limits::ceiling.decoded`).
///
/// A running nested check holds the whole remainder in its own `Ctx` and returns what it
/// did not spend; before it checks a file nested in its own document it lends its
/// remainder the same way ([`check`]).
#[derive(Debug)]
pub(crate) struct Left {
    steps: AtomicU64,
    decoded: AtomicUsize,
}

/// Where the running check stands among nested checks.
#[derive(Clone, Debug)]
pub(crate) struct Nest {
    /// Depth of the document being checked: 0 for the outer file.
    pub depth: u8,
    /// Nested files opened so far by the outer `check`, shared by all depths.
    pub opened: Arc<AtomicUsize>,
    /// The budget of the nested checks, shared by all depths.
    pub left: Arc<Left>,
    /// The limits of the outer call: its page limits and ceilings hold at every depth.
    pub limits: Limits,
}

impl Nest {
    /// The outer document.
    pub fn outer(limits: &Limits) -> Self {
        Self {
            depth: 0,
            opened: Arc::new(AtomicUsize::new(0)),
            left: Arc::new(Left {
                steps: AtomicU64::new(limits.ceiling.items),
                decoded: AtomicUsize::new(
                    usize::try_from(limits.ceiling.decoded).unwrap_or(usize::MAX),
                ),
            }),
            limits: *limits,
        }
    }

    /// The budget of the nested checks: steps and decoded bytes.
    pub fn left(&self) -> (u64, usize) {
        (
            self.left.steps.load(Ordering::Relaxed),
            self.left.decoded.load(Ordering::Relaxed),
        )
    }

    /// Takes the whole budget of the nested checks: a nested check starts with it.
    pub fn take(&self) -> (u64, usize) {
        (
            self.left.steps.swap(0, Ordering::Relaxed),
            self.left.decoded.swap(0, Ordering::Relaxed),
        )
    }

    /// Returns the unspent budget.
    pub fn put(&self, steps: u64, decoded: usize) {
        self.left.steps.store(steps, Ordering::Relaxed);
        self.left.decoded.store(decoded, Ordering::Relaxed);
    }

    /// Takes one of the [`OPENED`] openings; `false` when none is left.
    pub fn open(&self) -> bool {
        self.opened
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
                (count < OPENED).then_some(count + 1)
            })
            .is_ok()
    }

    /// Whether a file nested in the document being checked is too deep to judge.
    pub fn too_deep(&self) -> bool {
        self.depth >= DEPTH
    }

    /// Checks `doc`, nested in the document being checked, by level B of part `number` (1 or 2;
    /// T19: the rules of B are a subset of those of A and U), within the budget [`Left`]: the
    /// ceilings of the call are the lesser of the outer ones and of it. The flag `cancel` of the outer
    /// check stops it.
    fn check(&self, doc: &Document, number: u8, cancel: &Cancel) -> Result<Report, Error> {
        let part: &'static Part = if number == 1 {
            &crate::parts::A1B
        } else {
            &crate::parts::A2B
        };
        let set = Inner(Nest {
            depth: self.depth.saturating_add(1),
            opened: Arc::clone(&self.opened),
            left: Arc::clone(&self.left),
            limits: self.limits,
        });
        let (steps, decoded) = self.left();
        let mut limits = self.limits;
        limits.ceiling.items = limits.ceiling.items.min(steps);
        limits.ceiling.decoded = limits.ceiling.decoded.min(decoded as u64);
        let options = Options {
            part: Some(part),
            limits,
        };
        ifpdf_conform::check_cancellable(doc, &set, &options, cancel)
    }
}

/// What a nested file of the document of `cx` may spend: the budget [`Left`] for the
/// outer document, the remainder of `cx` for a nested one (it holds that budget).
pub(crate) fn left(cx: &Ctx<'_>) -> (u64, usize) {
    if cx.nest.depth == 0 {
        cx.nest.left()
    } else {
        (cx.budget, cx.work.left())
    }
}

/// Checks `doc`, nested in the document of `cx`, by level B of part `number`. A nested
/// `cx` lends its remainder for the time of the check and takes back what is left; the
/// outer one keeps its own budget.
pub(crate) fn check(cx: &mut Ctx<'_>, doc: &Document, number: u8) -> Result<Report, Error> {
    let lends = cx.nest.depth > 0;
    if lends {
        cx.nest.put(cx.budget, cx.work.left());
    }
    let report = cx.nest.check(doc, number, &cx.cancel);
    if lends {
        let (steps, decoded) = cx.nest.take();
        cx.budget = steps;
        cx.work = Work::new(decoded);
    }
    report
}

/// What the nested report means for 6.8-5 of the outer file.
pub(crate) enum Outcome {
    Conforms,
    /// Violated: the text names the rules of the nested file.
    Fails(String),
    /// Not decided: the text names the first undecided rule and its reason.
    Undetermined(String),
}

pub(crate) fn outcome(report: &Report) -> Outcome {
    match report.verdict {
        Verdict::Conforms => Outcome::Conforms,
        Verdict::Fails => {
            let mut rules: Vec<&str> = report
                .findings
                .iter()
                .filter(|finding| finding.level == ifpdf_conform::Level::Error)
                .map(|finding| finding.rule)
                .collect();
            rules.sort_unstable();
            rules.dedup();
            let more = rules.len().saturating_sub(NAMED);
            rules.truncate(NAMED);
            let mut text = rules.join(", ");
            if more > 0 {
                text.push_str(&format!(" and {more} more"));
            }
            Outcome::Fails(text)
        }
        Verdict::Undetermined | Verdict::NotClaimed => {
            Outcome::Undetermined(report.unchecked.first().map_or_else(String::new, |item| {
                format!("{}: {}", item.rule, item.reason)
            }))
        }
    }
}

/// The set `pdfa` for a nested file: [`crate::SET`] with the depth and the counter.
struct Inner(Nest);

impl RuleSet for Inner {
    fn set(&self) -> &'static str {
        crate::SET.set()
    }

    fn parts(&self) -> &'static [&'static Part] {
        crate::SET.parts()
    }

    fn rules(&self) -> Vec<&'static Rule> {
        crate::SET.rules()
    }

    fn claims(&self, doc: &Document, limits: &Limits) -> Result<Vec<Claim>, Error> {
        crate::SET.claims(doc, limits)
    }

    fn run(
        &self,
        doc: &Document,
        part: &'static Part,
        scopes: &[Scope],
        limits: &Limits,
        out: &mut Collector,
    ) -> Result<(), Error> {
        super::run_at(doc, part, scopes, limits, out, self.0.clone())
    }

    fn maintain(
        &self,
        batch: &mut Batch<'_>,
        claim: &Claim,
        edit: Edit,
        date: &Date,
    ) -> Result<(), Error> {
        crate::SET.maintain(batch, claim, edit, date)
    }

    fn drop_claim(&self, batch: &mut Batch<'_>, claim: &Claim) -> Result<(), Error> {
        crate::SET.drop_claim(batch, claim)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The counter is one for all depths: clones of a `Nest` (the nested checks) share
    /// the [`OPENED`] openings.
    #[test]
    fn openings_are_counted_across_depths() {
        let outer = Nest::outer(&Limits::default());
        let inner = Nest {
            depth: 1,
            ..outer.clone()
        };
        let taken = (0..2 * OPENED)
            .filter(|index| {
                if index % 2 == 0 {
                    outer.open()
                } else {
                    inner.open()
                }
            })
            .count();
        assert_eq!(taken, OPENED);
        assert!(!outer.too_deep());
        let deepest = Nest {
            depth: DEPTH,
            ..outer
        };
        assert!(deepest.too_deep());
    }
}
