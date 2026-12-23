//! The set `"pdfa"` of the `ifpdf-conform` mechanism.
use ifpdf_conform::{Claim, Collector, Date, Edit, Error, Limits, Part, Rule, RuleSet, Scope};
use ifpdf_model::{Batch, Document};

/// The set of ISO 19005 rules of level B.
#[derive(Debug)]
pub struct Pdfa;

/// The only instance of the set.
pub static SET: Pdfa = Pdfa;

impl RuleSet for Pdfa {
    fn set(&self) -> &'static str {
        "pdfa"
    }

    fn parts(&self) -> &'static [&'static Part] {
        &crate::parts::PARTS
    }

    fn rules(&self) -> Vec<&'static Rule> {
        crate::RULES.iter().map(|entry| &entry.rule).collect()
    }

    fn claims(&self, doc: &Document, _limits: &Limits) -> Result<Vec<Claim>, Error> {
        Ok(crate::claim::claims(doc))
    }

    fn run(
        &self,
        doc: &Document,
        part: &'static Part,
        scopes: &[Scope],
        limits: &Limits,
        out: &mut Collector,
    ) -> Result<(), Error> {
        crate::checks::run(doc, part, scopes, limits, out)
    }

    /// ISO 19005 does not require keeping dates; the guard catches a breakage by an edit (decision
    /// 36).
    fn maintain(
        &self,
        _batch: &mut Batch<'_>,
        _claim: &Claim,
        _edit: Edit,
        _date: &Date,
    ) -> Result<(), Error> {
        Ok(())
    }

    fn drop_claim(&self, batch: &mut Batch<'_>, claim: &Claim) -> Result<(), Error> {
        crate::claim::drop_pdfaid(batch, claim)
    }
}
