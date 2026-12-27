//! The annotations step of `run`: the operation [`ifpdf_content::edit::annots`] is prepared on the
//! source `&Document` earlier than the other steps and written without `/LastModified`: the date
//! for the annotations and the steps of the next transaction is set by one `touch_contents`
//! ([`touch`]); a flattening after colours, black or inks dates its pages itself. By meaning
//! annotations come first (a stamped appearance is page content). Where a later step must see what
//! they write they are written first, in a transaction of their own, and the others are prepared on
//! the changed document; else last in the one transaction: `commit` rereads from it everything it
//! edits, except the `/Annots` of pages — it writes that per `prepare`.
//!
use ifpdf_content::edit::Rewritten;
use ifpdf_content::edit::annots::{self, Annotations, Report};
use ifpdf_model::{Document, EditOptions, PageEdit};

use crate::error::Error;
use crate::plan::Plan;

/// The prepared annotations step.
pub(crate) struct Step(annots::Prepared);

/// The annotations step before the write of the other steps.
pub(crate) enum Stage {
    /// To be written last in their transaction.
    Planned(Step),
    /// Written already, without the date: the outcome for [`touch`].
    Written(Report),
}

/// Whether the annotations are written before the other steps are prepared: flattening rewrites
/// `/Annots` and makes a raster of the page; colours, black and inks convert page content, and a
/// drawing of the engine's own, unlike an appearance of the document, is content only once
/// written. The order shows for `inks` in no drawing of today: they hold Device colours, and that
/// step changes Separation and DeviceN.
pub(crate) fn first(plan: &Plan, step: &Step) -> bool {
    !step.0.is_empty()
        && (plan.flatten.is_some()
            || (step.0.draws()
                && (plan.colors.is_some() || plan.black.is_some() || plan.inks.is_some())))
}

/// The glyph gauge of the annotations step: flattening lays out the text of own appearances with
/// the sink it makes for the document being read
/// ([`ifpdf_content::edit::annots::prepare_gauged`]). [`crate::run`] has none, so such text
/// refuses with `annots.own_view`; [`crate::run_gauged`] takes one.
pub trait GlyphGauge {
    /// The sink that answers [`ifpdf_content::Sink::marked`] and [`ifpdf_content::Sink::width`]
    /// for the fonts of `doc` as the render device does.
    fn sink<'d>(&'d self, doc: &'d Document) -> Box<dyn ifpdf_content::Sink + 'd>;
}

/// Preparation on the source document: selection, checks, refusals; the document does not change.
pub(crate) fn prepare(
    doc: &Document,
    plan: &Annotations,
    gauge: Option<&dyn GlyphGauge>,
) -> Result<Step, Error> {
    let mut sink = gauge.map(|gauge| gauge.sink(doc));
    let sink: Option<&mut dyn ifpdf_content::Sink> = match sink.as_mut() {
        Some(sink) => Some(sink.as_mut()),
        None => None,
    };
    annots::prepare_gauged(doc, plan, &EditOptions::default(), sink)
        .map(Step)
        .map_err(error)
}

impl Step {
    /// A write in a `run` transaction; the pages for the date are in
    /// [`Report::pages`].
    pub(crate) fn commit(self, edit: &mut PageEdit<'_>) -> Result<Report, ifpdf_model::Error> {
        self.0.commit_untouched(edit)
    }
}

/// One `touch_contents` for the pages and forms of the annotations and of the steps written with
/// them (`EditOptions::default()`). Its
/// warnings (`/PieceInfo`) go into the annotations report if the step exists; without the step
/// they, as before, are not reported.
///
/// The spot colourants step without an annotations step: the warnings of the shared `Rewrite`
/// and `touch_contents` — in `general` (`Some`).
pub(crate) fn touch(
    edit: &mut PageEdit<'_>,
    streams: Rewritten,
    annotations: Option<Report>,
    general: Option<&mut Vec<crate::report::Warning>>,
) -> Result<Option<Report>, ifpdf_model::Error> {
    let mut pages = streams.pages;
    if let Some(report) = &annotations {
        pages.extend(report.pages.iter().copied());
    }
    pages.sort_unstable();
    pages.dedup();
    let touched = edit.touch_contents(&pages, &streams.forms, &EditOptions::default())?;
    if let Some(general) = general {
        let warning = |code: &str, text: &str| crate::report::Warning {
            code: code.to_string(),
            message: text.to_string(),
            places: Vec::new(),
        };
        general.extend(streams.warnings.iter().map(|w| warning(w.code, &w.text)));
        if annotations.is_none() {
            general.extend(touched.warnings.iter().map(|w| warning(w.code, &w.text)));
        }
    }
    Ok(annotations.map(|mut report| {
        report.warnings.extend(touched.warnings);
        report
    }))
}

/// A model error → a `run` refusal (R2): the text `annots.<code>: …` — the code `annots.<code>` and
/// the rest of the text; otherwise — as [`From`]. The place is `obj N G`.
pub(crate) fn error(error: ifpdf_model::Error) -> Error {
    let split = error
        .message
        .strip_prefix("annots.")
        .and_then(|rest| rest.split_once(": "))
        .filter(|(code, _)| {
            !code.is_empty()
                && code
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        })
        .map(|(code, rest)| (format!("annots.{code}"), rest.to_string()));
    match split {
        Some((code, message)) => {
            let place = error
                .object
                .map(|id| format!("obj {} {}", id.num, id.r#gen));
            Error::new(&code, message).with_places(place)
        }
        None => Error::from(error),
    }
}
