//! The render's compositor decision for placing a page as a form, the same as in [`crate::render`]:
//! the gs sign by the page resources (and by every `/Annots` entry with any `annotations` but
//! [`AnnotationChoice::None`]), a `/BM` array in what is painted, a transparency that an
//! annotation's appearance or the rest of the content paints (`annotation_composes`,
//! `content_composes`), or a page group colour space not equal to the output: a page placed on a
//! sheet keeps its `/Group` then.
use ifpdf_content::Interpreter;
use ifpdf_host::Cancel;
use ifpdf_model::{AnnotationChoice, Document, Page};

use crate::{Error, compositor_enabled_with};

/// One interpreter per document: the layers are read once (R8).
#[derive(Debug)]
pub struct Composes<'d> {
    doc: &'d Document,
    interpreter: Interpreter<'d>,
    annotations: AnnotationChoice,
}

impl<'d> Composes<'d> {
    /// The interpreter with `ifpdf_content::Options { annotations, ..Default::default() }`;
    /// an error of `doc.layers()` is an error of `new`. The choices but [`AnnotationChoice::None`]
    /// answer alike, unless the drawing of an annotation brings the transparency.
    pub fn new(doc: &'d Document, annotations: AnnotationChoice) -> Result<Composes<'d>, Error> {
        let mut interpreter = Interpreter::new(
            doc,
            ifpdf_content::Options {
                annotations,
                ..Default::default()
            },
        )?
        .value;
        // The page is drawn: the gs reading of what gs draws.
        interpreter.set_gs_reading(true);
        // The page the render draws, whatever the render's `Options::viewer_appearances`: the
        // border of a `Link`, and the nothing of its D4 shapes, changes neither the page colour
        // space nor the compositor signs, so the answer is the same with the switch on or off.
        //
        //
        //
        //
        //
        //
        interpreter.set_viewer_appearances(true);
        Ok(Composes {
            doc,
            interpreter,
            annotations,
        })
    }

    /// Whether the compositor is on for the page by itself: the signs come from an
    /// `Interpreter::inks` run of this page, then [`crate::compositor_enabled`] (with the page
    /// group colour space of that run). An error of the run (interpreter limits, a model error)
    /// is an error of the call. A page of many operators runs long and cannot be stopped: a
    /// caller that opens files it does not trust takes [`Composes::page_cancellable`].
    pub fn page(&self, page: &Page<'d>) -> Result<bool, Error> {
        self.page_cancellable(page, &Cancel::new())
    }

    /// [`Composes::page`] that a flag stops: the caller keeps a clone of `cancel` and sets it from
    /// any thread. The run of the page content polls it at every 4,096 units of the
    /// interpreter's work and between the colour spaces it reads ahead of the operators. A flag set by the time the call returns gives
    /// [`Error::Cancelled`] (`render.cancelled`), whatever the run found.
    ///
    /// Not polled: the decoding of one content stream and the walk over the page's resources that
    /// looks for the compositor's signs. Both end by the limits of the page: 256 MiB of decoded
    /// data and 4,000,000 items.
    ///
    /// The limits hold for one page, and nothing is kept between the calls but the headers of the
    /// ICC profiles, each charged to every page that asks for it as if that page had read it: pages
    /// that share one content run it once each. The sum over the pages is the caller's to bound, by
    /// the same flag for all of them, set by its own timer or by the user.
    pub fn page_cancellable(&self, page: &Page<'d>, cancel: &Cancel) -> Result<bool, Error> {
        Error::cancel_wins(cancel, self.composes(page, cancel))
    }

    fn composes(&self, page: &Page<'d>, cancel: &Cancel) -> Result<bool, Error> {
        let outcome = self.interpreter.inks_cancellable(page, cancel)?;
        compositor_enabled_with(
            self.doc,
            page,
            self.annotations,
            &outcome.features,
            Some(outcome.page_cs.as_deref()),
            cancel,
        )
    }
}

#[cfg(test)]
mod tests {
    use ifpdf_model::{Bytes, ErrorKind, Limits};

    use super::*;

    /// A page of `operators` operators `q Q`.
    fn document(operators: usize) -> Document {
        let content = "q Q ".repeat(operators / 2);
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for object in [
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Resources << >> /Contents 4 0 R >>"
                .to_owned(),
            format!(
                "<< /Length {} >>\nstream\n{content}\nendstream",
                content.len()
            ),
        ] {
            offsets.push(out.len());
            out.extend(format!("{} 0 obj\n{object}\nendobj\n", offsets.len()).bytes());
        }
        let xref = out.len();
        out.extend(b"xref\n0 5\n0000000000 65535 f\r\n");
        for offset in offsets {
            out.extend(format!("{offset:010} 00000 n\r\n").bytes());
        }
        out.extend(format!("trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF").bytes());
        Document::open(Bytes::from(out), &Limits::default()).unwrap()
    }

    /// A set flag ends the call with `render.cancelled` also on a page too short for a poll,
    /// and stops the run of a long one.
    #[test]
    fn a_set_flag_cancels_a_short_page_and_stops_a_long_one() {
        let cancel = Cancel::new();
        cancel.cancel();

        let short = document(10);
        let composes = Composes::new(&short, AnnotationChoice::Print).unwrap();
        let page = short.page(1).unwrap().unwrap();
        assert!(!composes.page(&page).unwrap());
        let error = composes.page_cancellable(&page, &cancel).unwrap_err();
        assert_eq!(error.code(), "render.cancelled");

        let long = document(5_000);
        let composes = Composes::new(&long, AnnotationChoice::Print).unwrap();
        let page = long.page(1).unwrap().unwrap();
        // Before `cancel_wins`: the error is that of the run, so the run has got the flag.
        let Error::Pdf(error) = composes.composes(&page, &cancel).unwrap_err() else {
            panic!("not an error of the run");
        };
        assert_eq!(error.kind, ErrorKind::Limit);
        assert!(error.message.contains("cancelled"), "{error}");
    }
}
