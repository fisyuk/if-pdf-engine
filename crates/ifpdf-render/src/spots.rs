//! The spot colours of a page without a render, for `ifpdf-preview`: the page's planes from the run
//! for its inks, or from the record a render left of it, then the colour of each spot.
use ifpdf_color::SpotNodes;
use ifpdf_model::{Document, Name, Page};

use crate::{Error, Options, check_options, color_options, device_planes, fresh_head, kept};

/// The spot planes a render with `options` has, by name in its order, each with the colour of its
/// ink at 256 tones or `None` where the file gives none.
///
/// The page's content is read by [`fresh_head`], so the store of `options` serves the run or takes
/// its record as in a render. The converter is one of its own: neither its notes nor its counts
/// reach a render. `options.cancel` is polled by the interpreter and between the inks.
#[doc(hidden)]
pub fn spot_nodes(
    doc: &Document,
    page: &Page<'_>,
    options: &Options,
) -> Result<Vec<(Name, Option<SpotNodes>)>, Error> {
    check_options(options)?;
    let kept = kept::of(doc, options);
    let mut color = color_options(options);
    let planes = fresh_head(
        doc,
        page,
        options,
        device_planes(options),
        &color,
        &mut ifpdf_content::Spent::default(),
        kept.as_ref(),
    )?
    .head
    .planes;
    color.bpc = true;
    let mut converter = ifpdf_color::Converter::new(doc, &planes, &color)?;
    let mut nodes = Vec::with_capacity(planes.spots().len());
    for (spot, name) in planes.spots().iter().enumerate() {
        if options.cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        nodes.push((name.clone(), converter.spot_nodes(4 + spot)?));
    }
    Ok(nodes)
}
