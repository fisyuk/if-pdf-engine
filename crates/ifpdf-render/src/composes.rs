//! The render's compositor decision for placing a page as a form, the same as in [`crate::render`]:
//! the gs sign by the page resources (and by every `/Annots` entry with `annotations`), a `/BM`
//! array in what is painted, a transparency that an annotation's appearance or a state after a
//! missing `/ExtGState` entry brings (`annotation_composes`, `state_after_missing`), or a page
//! group colour space not equal to the output: a page placed on a sheet keeps its `/Group` then.
//!
use ifpdf_content::Interpreter;
use ifpdf_model::{Document, Page};

use crate::{Error, compositor_enabled_with};

/// One interpreter per document: the layers are read once (R8).
#[derive(Debug)]
pub struct Composes<'d> {
    doc: &'d Document,
    interpreter: Interpreter<'d>,
    annotations: bool,
}

impl<'d> Composes<'d> {
    /// The interpreter with `ifpdf_content::Options { annotations, ..Default::default() }`;
    /// an error of `doc.layers()` is an error of `new`.
    pub fn new(doc: &'d Document, annotations: bool) -> Result<Composes<'d>, Error> {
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
    /// group colour space of that run). An error of the run (interpreter limits, a model
    /// error) is an error of the call.
    pub fn page(&self, page: &Page<'d>) -> Result<bool, Error> {
        let outcome = self.interpreter.inks(page)?;
        compositor_enabled_with(
            self.doc,
            page,
            self.annotations,
            &outcome.features,
            Some(outcome.page_cs.as_deref()),
            &ifpdf_host::Cancel::new(),
        )
    }
}
