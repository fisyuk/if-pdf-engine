//! Whether the gs compositor is on: the walk over the page resources lives in
//! [`ifpdf_content::compositor`], shared with `ifpdf-transform`. Here: the limit of the walk as
//! the render's error.

use ifpdf_model::{AnnotationChoice, Document, Page, Value};

use crate::Error;

pub(crate) use ifpdf_content::compositor::Walked;

/// [`enabled`] and whether gs finds a sign too
/// ([`ifpdf_content::compositor::signs_and_gs`]): `false` beside a found one, the page composes by the standard alone.
pub(crate) fn enabled_and_gs(
    doc: &Document,
    page: &Page<'_>,
    annotations: AnnotationChoice,
    array_sign: bool,
    opaque: bool,
    limits: &ifpdf_content::Limits,
) -> Result<(Walked, bool), Error> {
    if opaque {
        return Ok((Walked::default(), false));
    }
    ifpdf_content::compositor::signs_and_gs(doc, page, annotations, array_sign, limits).map_err(
        |e| Error::Limit {
            what: e.what,
            need: e.need,
            limit: e.limit,
        },
    )
}

/// The transparency sign in the resources of the page `page` (§1).
pub(crate) fn enabled(
    doc: &Document,
    page: &Page<'_>,
    annotations: AnnotationChoice,
    array_sign: bool,
    opaque: bool,
    limits: &ifpdf_content::Limits,
) -> Result<Walked, Error> {
    // `opaque`: `/BM`, `/SMask`, `/CA`, `/ca` of ExtGState and of annotations, form `/Group`,
    // image `/SMask` and `/SMaskInData` are not applied, so none of them is a sign; the
    // resources are not walked.
    if opaque {
        return Ok(Walked::default());
    }
    ifpdf_content::compositor::signs(doc, page, annotations, array_sign, limits).map_err(|e| {
        Error::Limit {
            what: e.what,
            need: e.need,
            limit: e.limit,
        }
    })
}

/// Whether the resources of the tiling pattern cell `cell` hold a sign, with `blend` a blend mode
/// among the signs, and the elements read. A walk over a limit finds no sign: the cell is placed
/// as an opaque one.
pub(crate) fn cell(
    doc: &Document,
    cell: &Value,
    blend: bool,
    limits: &ifpdf_content::Limits,
) -> (bool, usize) {
    ifpdf_content::compositor::cell_sign(doc, cell, blend, limits)
}
