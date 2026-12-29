//! PDF checking against a standard and keeping conformance: the common mechanism of the PDF/X
//! (`ifpdf-pdfx`) and PDF/A (`ifpdf-pdfa`) sets.
//!
//! The mechanism does not know the parts of a particular standard: a set is plugged in by an
//! implementation of [`RuleSet`], that is parts, rules with clauses, file claims and walks. Here
//! are the choice of the part, the rule statuses, the report and the verdict ([`check`]), PDF and
//! XMP dates ([`date`]), keeping conformance during an edit ([`Guard`]) and the write with an
//! output check ([`write_checked`]), a check that a flag stops ([`check_cancellable`]), the veraPDF wiring and a toy set for tests (`testing`, feature
//! `testing`). The check writes nothing; the same input and parameters give the same report
//! (principle 5).
//!
//! # Examples
//!
//! ```no_run
//! use ifpdf_conform::{Options, RuleSet, check};
//! use ifpdf_model::{Bytes, Document, Limits};
//!
//! /// `set` is the rule set of a standard, such as `ifpdf_pdfx::SET` or `ifpdf_pdfa::SET`.
//! fn verdict(set: &dyn RuleSet) -> Result<(), Box<dyn std::error::Error>> {
//!     let bytes = std::fs::read("input.pdf")?;
//!     let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
//!     let report = check(&doc, set, &Options::default())?;
//!     println!("{:?}", report.verdict);
//!     Ok(())
//! }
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

pub mod date;
mod error;
mod guard;
mod report;
#[cfg(feature = "testing")]
pub mod testing;

use ifpdf_model::{Batch, Document};
use schemars::JsonSchema;
use serde::Serialize;

pub use date::Date;
pub use error::Error;
pub use guard::{
    BROKEN, DROPPED, Expect, GUARD, Guard, OnBreak, Preserve, Preserved, WRITER, Written,
    broken_rules, same_claim, write_checked,
};
pub use report::{
    Cause, Collector, Finding, Level, NULL_ITEM, NotChecked, Note, Options, PAGE_TREE_RULE,
    PART_RULE, Place, REPAIRED, RULE_RULE, Report, SCHEMA, Unchecked, Verdict, check,
    check_cancellable,
};

/// The call limits: the walk budgets of `ifpdf-content` and the work cap (`ifpdf_info::Limits`).
pub type Limits = ifpdf_info::Limits;

/// The standard part a file is checked against.
///
/// `set` is `"pdfx"` | `"pdfa"`; `name` is the value of the claim (`"PDF/X-4"`, `"PDF/A-2b"`);
/// `standard` is `"ISO 15930-7:2010"`. `supported: false` means the part is recognized but has no
/// rules: the verdict is `Undetermined`. The report writes the part by its name.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct Part {
    pub set: &'static str,
    pub name: &'static str,
    pub standard: &'static str,
    pub supported: bool,
}

/// The strength of a requirement: `Shall` gives findings of level `Error`, `Should` only `Warning`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Strength {
    Shall,
    Should,
}

/// Which walk feeds the rule. `Bytes` is the object bodies as they lie in the file, and the file
/// structure (xref, object streams).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Document,
    Objects,
    Bytes,
    Content,
    Fonts,
}

impl Scope {
    /// All walks: a full check.
    pub const ALL: [Scope; 5] = [
        Scope::Document,
        Scope::Objects,
        Scope::Bytes,
        Scope::Content,
        Scope::Fonts,
    ];
}

/// The status of a rule (one for all parts of the set): `Checked` means the function exists;
/// `NotImplemented` means the rule is in the table, the function does not exist yet (part
/// `landing`); `NotChecked` means 'not checked' with a reason.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Status {
    Checked,
    NotImplemented { landing: &'static str },
    NotChecked { reason: &'static str },
}

/// A rule of the set: id, clauses by parts, strength, walk, status.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rule {
    pub id: &'static str,
    pub clauses: &'static [(&'static Part, &'static str)],
    pub strength: Strength,
    pub scope: Scope,
    pub status: Status,
}

impl Rule {
    /// The clause of the rule for the part `part`; `None` if the rule does not belong to the part.
    pub fn clause(&self, part: &Part) -> Option<&'static str> {
        self.clauses
            .iter()
            .find(|(of, _)| **of == *part)
            .map(|(_, clause)| *clause)
    }
}

/// Where the claim is written: XMP or `/Info`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Carrier {
    Xmp,
    Info,
}

/// A file claim: the part, the carrier and the value as in the file.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]
pub struct Claim {
    #[serde(serialize_with = "report::part_name")]
    #[schemars(with = "String")]
    pub part: &'static Part,
    pub carrier: Carrier,
    pub value: String,
}

/// The result of [`RuleSet::identify`]: the claims by seniority and the identification notes.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Identified {
    pub claims: Vec<Claim>,
    pub notes: Vec<Note>,
}

/// The kind of an edit for date maintenance (T31): metadata only (`/Info`, `/Type /Metadata`
/// streams, the catalog `/Metadata`, the trailer `/Info`) or content.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Edit {
    Content,
    MetadataOnly,
}

/// A set of standard rules on top of the mechanism.
pub trait RuleSet: Sync {
    /// `"pdfx"` | `"pdfa"`.
    fn set(&self) -> &'static str;
    fn parts(&self) -> &'static [&'static Part];
    /// The metadata of the rules; the check functions are in the crate of the set.
    fn rules(&self) -> Vec<&'static Rule>;
    /// The file claims by seniority (the first is the default part for [`check`]).
    fn claims(&self, doc: &Document, limits: &Limits) -> Result<Vec<Claim>, Error>;
    /// Identification: the file claims ([`RuleSet::claims`]) and the identification notes (for
    /// example, an unfamiliar value) in one read. [`check`] calls it once and always puts the notes
    /// in the report, before the notes of the walks. By default [`RuleSet::claims`] without notes.
    fn identify(&self, doc: &Document, limits: &Limits) -> Result<Identified, Error> {
        Ok(Identified {
            claims: self.claims(doc, limits)?,
            notes: Vec::new(),
        })
    }
    /// The rules of the part `part` with status `Checked` by the walks `scopes`; the findings,
    /// `unchecked` and the notes go to `out`.
    fn run(
        &self,
        doc: &Document,
        part: &'static Part,
        scopes: &[Scope],
        limits: &Limits,
        out: &mut Collector,
    ) -> Result<(), Error>;
    /// Maintains the claim during an edit (dates, T31) in the transaction `batch`.
    fn maintain(
        &self,
        batch: &mut Batch<'_>,
        claim: &Claim,
        edit: Edit,
        date: &Date,
    ) -> Result<(), Error>;
    /// Drops the claim (T35) in the transaction `batch`.
    fn drop_claim(&self, batch: &mut Batch<'_>, claim: &Claim) -> Result<(), Error>;
}
