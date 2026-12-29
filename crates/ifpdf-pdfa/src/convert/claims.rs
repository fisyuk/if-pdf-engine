//! The PDF/X claims of a converted file. One file may conform to several standards (ISO 19005-2,
//! 6.6.3, NOTE), so a claim that the output still earns stays and every other one leaves with a
//! warning `conform.dropped`; no policy refuses for a claim that leaves.
use ifpdf_conform::{
    Claim, DROPPED, Date, Edit, Error, Level, Limits, Note, Options, Report, RuleSet, Verdict,
    WRITER,
};
use ifpdf_cos::ErrorKind;
use ifpdf_model::Document;
use ifpdf_xmp::Value;

use super::{batch, plan, xmp};

/// URI of the `pdfxid` namespace (ISO 15930-7, 6.11), the carrier of PDF/X-4 and later.
const PDFXID: &str = "http://www.npes.org/pdfx/ns/id/";

/// Rounds of [`Claims::settle`], as of the guard of `pdfwrite`: each reads the packet anew, so a
/// packet full of different claims must not set their number.
const ROUNDS: usize = 16;

/// The value of the claim `pdfxid:GTS_PDFXVersion` that `finding` calls undescribed. PDF/A wants a
/// description of the property (6.6.2.3.1-1; part 1 6.7.9-2): the finding goes with the claim, not
/// with the properties the plan removes. The mirror `pdfx:GTS_PDFXVersion` is no carrier.
pub(crate) fn carrier<'s>(
    state: &'s xmp::State,
    finding: &ifpdf_conform::Finding,
) -> Option<&'s str> {
    let (xmp::State::Within { id, packet }, Some(span)) = (state, finding.place.span.as_ref())
    else {
        return None;
    };
    let property = packet.properties().iter().find(|property| {
        finding.place.object == Some(*id)
            && property.whole == *span
            && property.uri == PDFXID
            && property.name == "GTS_PDFXVersion"
    })?;
    match &property.value {
        Value::Text(text) => Some(text),
        _ => None,
    }
}

/// The claims of a document while it is converted.
pub(crate) struct Claims {
    /// The date of the edit, or why the data of the file give none.
    date: Result<Date, String>,
    /// The claims that stay, each with its report.
    kept: Vec<(Claim, Report)>,
    /// The names of the claims that left.
    gone: Vec<String>,
    pub(crate) notes: Vec<Note>,
}

impl Claims {
    /// Before the first edit: the date is `date`, else the one after the data of the file.
    pub(crate) fn of(doc: &Document, date: Option<Date>) -> Self {
        let date = date.map_or_else(
            || ifpdf_conform::date::after_data(doc).map_err(|error| error.message),
            Ok,
        );
        Self {
            date,
            kept: Vec::new(),
            gone: Vec::new(),
            notes: Vec::new(),
        }
    }

    /// The reports of the claims that stay.
    pub(crate) fn reports(self) -> Vec<Report> {
        self.kept.into_iter().map(|(_, report)| report).collect()
    }

    /// The claims of a file that conforms to PDF/A as it is. Whether all of them stay on a document
    /// without edits: then nothing changes. Otherwise the failing ones have left and the rest have
    /// their dates.
    pub(crate) fn untouched(&mut self, doc: &mut Document, limits: &Limits) -> Result<bool, Error> {
        let known = ifpdf_pdfx::SET.claims(doc, limits)?;
        let unknown = ifpdf_pdfx::unknown_claims(doc, limits);
        let mut doomed = Vec::new();
        for claim in known {
            match judge(doc, &claim, limits)? {
                Ok(report) => self.kept.push((claim, report)),
                Err(reason) => doomed.push((claim, reason)),
            }
        }
        let edited = doc.store().changed().next().is_some();
        if doomed.is_empty() && unknown.is_empty() && (self.kept.is_empty() || !edited) {
            return Ok(true);
        }
        self.kept.clear();
        self.drop(doc, &doomed, &unknown)?;
        self.settle(doc, limits)?;
        Ok(false)
    }

    /// Date and judge the claims until each one left has been judged: a carrier gives its first
    /// value only, so a claim that leaves may show another.
    pub(crate) fn settle(&mut self, doc: &mut Document, limits: &Limits) -> Result<(), Error> {
        for _ in 0..=ROUNDS {
            let mut known = ifpdf_pdfx::SET.claims(doc, limits)?;
            known.retain(|claim| !self.kept.iter().any(|(kept, _)| kept == claim));
            let unknown = ifpdf_pdfx::unknown_claims(doc, limits);
            if known.is_empty() && unknown.is_empty() {
                return Ok(());
            }
            let mut doomed = Vec::new();
            let mut dated = Vec::new();
            for claim in known {
                let done = match &self.date {
                    Ok(date) => batch(doc, |batch| {
                        ifpdf_pdfx::SET.maintain(batch, &claim, Edit::Content, date)
                    })
                    .map_err(|error| error.message),
                    Err(reason) => Err(reason.clone()),
                };
                match done {
                    Ok(()) => dated.push(claim),
                    Err(reason) => {
                        doomed.push((claim, format!("its dates cannot be updated: {reason}")));
                    }
                }
            }
            for claim in dated {
                match judge(doc, &claim, limits)? {
                    Ok(report) => self.kept.push((claim, report)),
                    Err(reason) => doomed.push((claim, reason)),
                }
            }
            self.drop(doc, &doomed, &unknown)?;
        }
        Err(Error::new(
            ErrorKind::Limit.code(),
            format!("over {ROUNDS} different PDF/X claims in one carrier"),
        ))
    }

    /// The claim whose property the packet does not describe leaves when nothing else keeps the
    /// file from PDF/A by the report `after`: whether one left.
    pub(crate) fn yielded(
        &mut self,
        doc: &mut Document,
        after: &Report,
        number: u8,
        limits: &Limits,
    ) -> Result<bool, Error> {
        let state = xmp::state(doc);
        let mut rest = after.clone();
        let mut value = None;
        rest.findings.retain(|finding| {
            let found = plan::is_described(number, finding.rule)
                .then(|| carrier(&state, finding))
                .flatten();
            value = value.or(found);
            found.is_none()
        });
        let Some(value) = value else {
            return Ok(false);
        };
        let Some(at) = self.kept.iter().position(|(kept, _)| kept.value == value) else {
            return Ok(false);
        };
        if !plan::blockers(doc, &rest, number).is_empty() {
            return Ok(false);
        }
        let (claim, _) = self.kept.remove(at);
        let reason = "PDF/A wants a description of its property pdfxid:GTS_PDFXVersion, which the \
                      XMP packet does not have";
        self.drop(doc, &[(claim, reason.to_owned())], &[])?;
        self.settle(doc, limits)?;
        Ok(true)
    }

    /// Remove the claims, each with its warning. One noted before came back after its removal.
    fn drop(
        &mut self,
        doc: &mut Document,
        known: &[(Claim, String)],
        unknown: &[String],
    ) -> Result<(), Error> {
        let known_notes = known
            .iter()
            .map(|(claim, reason)| (claim.part.name.to_owned(), reason.as_str()));
        let unknown_notes = unknown.iter().map(|value| {
            let reason = "its conformance cannot be checked: the value names no part";
            (format!("PDF/X {value:?}"), reason)
        });
        for (name, reason) in known_notes.chain(unknown_notes) {
            if self.gone.contains(&name) {
                return Err(Error::new(
                    WRITER,
                    format!("the claim {name} is not dropped"),
                ));
            }
            self.notes.push(Note {
                code: DROPPED,
                text: format!("the claim {name} is dropped: {reason}"),
            });
            self.gone.push(name);
        }
        batch(doc, |batch| {
            for (claim, _) in known {
                ifpdf_pdfx::SET.drop_claim(batch, claim)?;
            }
            for value in unknown {
                ifpdf_pdfx::drop_unknown_claim(batch, value)?;
            }
            Ok(())
        })
    }
}

/// The report of a claim the document earns, else why it does not.
fn judge(doc: &Document, claim: &Claim, limits: &Limits) -> Result<Result<Report, String>, Error> {
    let options = Options {
        part: Some(claim.part),
        limits: *limits,
    };
    let report = ifpdf_conform::check(doc, &ifpdf_pdfx::SET, &options)?;
    if report.verdict == Verdict::Conforms {
        return Ok(Ok(report));
    }
    let error = report
        .findings
        .iter()
        .find(|finding| finding.level == Level::Error);
    Ok(Err(match (error, report.unchecked.first()) {
        (Some(finding), _) => format!(
            "the converted file does not conform to it: {}: {}",
            finding.rule, finding.text
        ),
        (None, Some(item)) => format!(
            "its conformance cannot be checked: {}: {}",
            item.rule, item.reason
        ),
        (None, None) => "its conformance cannot be checked".to_owned(),
    }))
}
