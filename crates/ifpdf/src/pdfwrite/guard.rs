//! The guard of PDF/X and PDF/A claims in `pdfwrite`: the claims of a file are maintained
//! (dates, T31) or dropped (T35) with the warning `conform.dropped`.
//!
//!
//!
//! [`begin`] — on the document of the first part right after opening, before the edits; [`save`] —
//! the write
//! instead of `Document::save`. The branches:
//! - no claims — [`Watch::Plain`], written as without a guard;
//! - there are claims, a maintenance date and [`Guard::begin`] is `Ok`: [`Watch::Guarded`], written
//!   through
//!   [`Guard::save`] with the policy [`ON_BREAK`];
//! - the guard broke, not the writing of the document (the date, the full check 'before', the
//!   maintenance or
//!   the check by writing): the claims are dropped, the document is written without them, one
//!   `conform.dropped` line
//!   per claim with the original error.
//!
//! On colour conversion [`converted`] is used instead of [`begin`]: the PDF/X and PDF/A claims,
//! those of an unknown part too, are dropped before the edits, the guard does not start.
//!
//!
//! Code 1 — only `conform.guard` (the order of calls), `Err` of `identify`, of `drop_claim`
//! or its transaction, a claim after dropping, `conform.writer`, `pdf.limit` of [`converted`], a
//! document write error and `output.write` (the place of the output failed).
//! The maintenance date is 1 s later than the latest date of the input data (`date::after_data`,
//! decision
//! 2026-11-30); the system time is not read (principle 5).

use ifpdf_conform::{
    Claim, DROPPED, Date, Error, GUARD, Guard, Limits, OnBreak, Preserve, RuleSet, WRITER,
};
use ifpdf_model::{Batch, Document, ErrorKind, SaveOptions, Saved};

use crate::CliError;

/// Guarded rule sets: PDF/X, then PDF/A (claims are identified in this order).
pub const SETS: [&'static dyn RuleSet; 2] = [&ifpdf_pdfx::SET, &ifpdf_pdfa::SET];

/// Rule sets whose claims colour conversion drops; the same sets as [`SETS`].
///
const CONVERTED: [&'static dyn RuleSet; 2] = [&ifpdf_pdfx::SET, &ifpdf_pdfa::SET];

/// The policy on a broken claim: drop and write, as gs without `-dPDFX`, `-dPDFA`. There is no
/// key of its own.
pub const ON_BREAK: OnBreak = OnBreak::Drop;

/// What the guard does with the document: the result of [`begin`], the input of [`save`].
pub enum Watch {
    /// No claims: written as without a guard.
    Plain,
    /// The claims are maintained.
    Guarded(Box<Guarded>),
    /// The claims are dropped at `begin` or `converted`; the `conform.dropped` lines are at the
    /// write.
    Dropped(Vec<String>),
}

/// Guard starts by input: the date and the full "before" check of [`begin`] run once per
/// input; another piece of the same input (`%d`: one document per page) takes the guard
/// through [`Guard::reuse`] and the same date, or the same error. The key is the input
/// index (the same bytes, limits and repair set, which `reuse` checks) and the names of the
/// rule sets.
#[derive(Default)]
pub struct Starts(Vec<(usize, Vec<&'static str>, Started)>);

/// Outcome of the date and [`Guard::begin`] on the first piece of an input.
type Started = Result<(Guard, Date), Error>;

/// The guarded claims: the guard, the maintenance date and the claims 'before'.
pub struct Guarded {
    guard: Guard,
    date: Date,
    sets: Vec<&'static dyn RuleSet>,
    claims: Vec<Claim>,
}

/// A guard error is a CLI error with the original code.
fn cli(label: &str, error: &Error) -> CliError {
    CliError::new(error.code, format!("{label}: {}", error.message))
}

/// A `conform.dropped` line about a dropped claim.
fn line(label: &str, text: &str) -> String {
    format!("Warning: {DROPPED}: {label}: {text}")
}

/// Lines about the claims `claims` dropped because of `cause`.
fn lines(label: &str, claims: &[Claim], cause: &Error) -> Vec<String> {
    claims
        .iter()
        .map(|claim| {
            line(
                label,
                &format!("claim {} dropped: {cause}", claim.part.name),
            )
        })
        .collect()
}

/// Claims of the document by the sets `sets`; `Err` of `identify` is code 1: the claims are
/// unknown.
fn claims(
    doc: &Document,
    sets: &[&'static dyn RuleSet],
    limits: &Limits,
    label: &str,
) -> Result<Vec<(&'static dyn RuleSet, Claim)>, CliError> {
    let mut all = Vec::new();
    for &set in sets {
        let identified = set.identify(doc, limits).map_err(|e| cli(label, &e))?;
        all.extend(identified.claims.into_iter().map(|claim| (set, claim)));
    }
    Ok(all)
}

/// One transaction of claim removal; its error keeps the code of `edit`.
fn transaction(
    doc: &mut Document,
    label: &str,
    edit: impl FnOnce(&mut Batch<'_>) -> Result<(), Error>,
) -> Result<(), CliError> {
    let mut failure = None;
    let result = doc.batch(|batch| {
        edit(batch).map_err(|error| {
            failure = Some(error);
            ifpdf_model::Error::new(ErrorKind::Argument, "drop_claim")
        })
    });
    match (result, failure) {
        (Ok(()), _) => Ok(()),
        (Err(_), Some(error)) => Err(cli(label, &error)),
        (Err(error), None) => Err(cli(label, &Error::from(error))),
    }
}

/// Drop the claims `doomed` in one transaction; afterwards there are no claims, otherwise
/// `conform.writer`.
fn drop_all(
    doc: &mut Document,
    doomed: &[(&'static dyn RuleSet, Claim)],
    sets: &[&'static dyn RuleSet],
    limits: &Limits,
    label: &str,
) -> Result<(), CliError> {
    transaction(doc, label, |batch| {
        doomed
            .iter()
            .try_for_each(|(set, claim)| set.drop_claim(batch, claim))
    })?;
    if let Some((_, claim)) = claims(doc, sets, limits, label)?.first() {
        return Err(CliError::new(
            WRITER,
            format!(
                "{label}: claim {} not dropped: {} remained after drop_claim",
                claim.part.name, claim.value
            ),
        ));
    }
    Ok(())
}

/// Begin the guard on the unedited document `doc`: the claims by `sets`, the maintenance date, the
/// reports 'before'. If the guard broke, the claims are dropped at once, before the edits.
///
///
pub fn begin(
    doc: &mut Document,
    sets: &[&'static dyn RuleSet],
    label: &str,
) -> Result<Watch, CliError> {
    start(doc, sets, label, 0, &mut Starts::default())
}

/// [`begin`] for the piece of input `input`: the date and the "before" reports are computed
/// at the first piece of the input with these `sets` and reused for the next ones
/// ([`Starts`]).
pub fn start(
    doc: &mut Document,
    sets: &[&'static dyn RuleSet],
    label: &str,
    input: usize,
    starts: &mut Starts,
) -> Result<Watch, CliError> {
    let limits = Limits::default();
    let found = claims(doc, sets, &limits, label)?;
    if found.is_empty() {
        return Ok(Watch::Plain);
    }
    let names: Vec<&'static str> = sets.iter().map(|set| set.set()).collect();
    let at = match starts
        .0
        .iter()
        .position(|(index, of, _)| *index == input && *of == names)
    {
        Some(at) => at,
        None => {
            let started = ifpdf_conform::date::after_data(doc)
                .and_then(|date| Guard::begin(doc, sets, &limits).map(|guard| (guard, date)));
            starts.0.push((input, names, started));
            starts.0.len() - 1
        }
    };
    let started = match &starts.0[at].2 {
        Ok((guard, date)) => guard.reuse(doc).map(|guard| (guard, *date)),
        Err(error) => Err(error.clone()),
    };
    match started {
        Ok((guard, date)) => Ok(Watch::Guarded(Box::new(Guarded {
            guard,
            date,
            sets: sets.to_vec(),
            claims: found.into_iter().map(|(_, claim)| claim).collect(),
        }))),
        Err(error) if error.code == GUARD => Err(cli(label, &error)),
        Err(cause) => {
            drop_all(doc, &found, sets, &limits, label)?;
            let claims: Vec<Claim> = found.into_iter().map(|(_, claim)| claim).collect();
            Ok(Watch::Dropped(lines(label, &claims, &cause)))
        }
    }
}

/// Drop the claims of the unedited document `doc` before the colour conversion. The conversion of
/// the gs mode drops the catalog intents, and without an intent the claim is false: PDF/X — ISO
/// 15930-1 §6.3.2, 15930-3, -4, -6 §6.2.2, X-2 — 15930-5 §6.1, X-4 — 15930-7 §6.4.2.1, X-5 — the
/// requirements of X-4 (15930-8); PDF/A with Device colour — ISO 19005-2 §6.2.4.3, 19005-1
/// §6.2.3.3. A claim whose value names no part of the sets goes too, as in gs: the engine cannot
/// check such a part. A carrier gives its first value only, and a broken packet can hold several,
/// so the claims [`CONVERTED`] identifies (`Limits::default()`) and the unknown ones are read and
/// dropped in rounds until none is left. The result is [`Watch::Dropped`] with a line per claim,
/// the known ones first, each kind in the order of identification (PDF/X, then PDF/A); no claims —
/// [`Watch::Plain`]. A claim that comes back after its removal — `conform.writer`; more than
/// [`ROUNDS`] — `pdf.limit`.
///
///
///
pub fn converted(doc: &mut Document, label: &str) -> Result<Watch, CliError> {
    let (known, unknown) = rounds(doc, label, &CONVERTED)?;
    let lines: Vec<String> = known
        .iter()
        .chain(&unknown)
        .map(|name| {
            line(
                label,
                &format!("claim {name} dropped: colour conversion drops output intents"),
            )
        })
        .collect();
    Ok(match lines.is_empty() {
        true => Watch::Plain,
        false => Watch::Dropped(lines),
    })
}

/// Drop the claims of parts the engine does not know, where a colour conversion keeps the output
/// intent and the known claims go through the guard: what the conversion did to such a claim cannot
/// be checked. After [`start`], which wants an unedited document. The result is a line per claim.
///
pub fn unknown(doc: &mut Document, label: &str) -> Result<Vec<String>, CliError> {
    let (_, unknown) = rounds(doc, label, &[])?;
    let text = "dropped: the engine does not know this part and cannot check it after the colour \
                conversion";
    Ok(unknown
        .iter()
        .map(|name| line(label, &format!("claim {name} {text}")))
        .collect())
}

/// The names of the claims of `sets` and of those of unknown parts, all dropped.
fn rounds(
    doc: &mut Document,
    label: &str,
    sets: &[&'static dyn RuleSet],
) -> Result<(Vec<String>, Vec<String>), CliError> {
    let limits = Limits::default();
    let (mut known, mut unknown) = (Vec::new(), Vec::new());
    for _ in 0..=ROUNDS {
        let found = claims(doc, sets, &limits, label)?;
        let pdfx = ifpdf_pdfx::unknown_claims(doc, &limits);
        let pdfa = ifpdf_pdfa::unknown_claim(doc);
        if found.is_empty() && pdfx.is_empty() && pdfa.is_none() {
            return Ok((known, unknown));
        }
        for (_, claim) in &found {
            once(&mut known, claim.part.name.to_owned(), label)?;
        }
        for value in &pdfx {
            once(&mut unknown, format!("PDF/X {value:?}"), label)?;
        }
        if let Some(claim) = &pdfa {
            once(&mut unknown, format!("PDF/A {claim}"), label)?;
        }
        transaction(doc, label, |batch| {
            for (set, claim) in &found {
                set.drop_claim(batch, claim)?;
            }
            for value in &pdfx {
                ifpdf_pdfx::drop_unknown_claim(batch, value)?;
            }
            if pdfa.is_some() {
                ifpdf_pdfa::drop_unknown_claim(batch)?;
            }
            Ok(())
        })?;
    }
    Err(CliError::new(
        ErrorKind::Limit.code(),
        format!("{label}: over {ROUNDS} different PDF/X or PDF/A claims in one carrier"),
    ))
}

/// Rounds of [`rounds`]: each reads the packet anew, so a packet full of different claims must
/// not set their number. The sets know ten PDF/X values; a sound file needs one round.
const ROUNDS: usize = 16;

/// Note the claim `name` as dropped; noted before — its removal left it in the document.
fn once(names: &mut Vec<String>, name: String, label: &str) -> Result<(), CliError> {
    if names.contains(&name) {
        return Err(CliError::new(
            WRITER,
            format!("{label}: claim {name} not dropped"),
        ));
    }
    names.push(name);
    Ok(())
}

/// Write the document by the result of [`begin`]: the write and the `conform.dropped` lines.
///
///
pub fn save(
    watch: Watch,
    doc: &mut Document,
    options: &SaveOptions,
    label: &str,
) -> Result<(Saved, Vec<String>), CliError> {
    let plain = |doc: &mut Document| {
        doc.save(options)
            .map_err(|e| CliError::new(e.kind.code(), format!("{label}: {}", e.message)))
    };
    match watch {
        Watch::Plain => Ok((plain(doc)?, Vec::new())),
        Watch::Dropped(lines) => Ok((plain(doc)?, lines)),
        Watch::Guarded(guarded) => {
            let preserve = Preserve {
                date: guarded.date,
                on_break: ON_BREAK,
            };
            match guarded.guard.save(doc, &preserve, options) {
                Ok(preserved) => {
                    let lines = preserved
                        .warnings
                        .iter()
                        .map(|note| format!("Warning: {}: {label}: {}", note.code, note.text))
                        .collect();
                    Ok((preserved.saved, lines))
                }
                // A failed or cancelled output is no broken claim either: no second save.
                //
                Err(error) if [WRITER, GUARD, ErrorKind::Output.code()].contains(&error.code) => {
                    Err(cli(label, &error))
                }
                // The guard broke, not the write (s′): drop what is left in the document and
                // write; the lines are by the claims of `begin`.
                Err(cause) => {
                    let limits = Limits::default();
                    let left = claims(doc, &guarded.sets, &limits, label)?;
                    drop_all(doc, &left, &guarded.sets, &limits, label)?;
                    Ok((plain(doc)?, lines(label, &guarded.claims, &cause)))
                }
            }
        }
    }
}
