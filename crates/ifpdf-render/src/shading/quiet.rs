//! A fill by a shading pattern whose drawing leaves nothing beside its pixels. [`Device::cull`]
//! leaves such a fill out where its box misses the window; any other one there is processed for
//! its records. The verdict reads the dictionary, evaluates no function and builds no area.
//!

use std::sync::Arc;

use ifpdf_content::{ColorSpace, GState, Paint, PatternRef};

use super::{Geometry, axial, num, number_key, parse, pattern_matrix, radial, resolve, shifted};
use crate::Error;
use crate::device::Device;

/// Whether the shading pattern of the fill colour of `paint` would leave no omission record,
/// repair, refusal, note or colour count but the note of a type 3 function met on a bound
/// ([`ifpdf_color::function::Quirks::BOUNDARY`]). The converter is set for the paint. What the
/// reading mends and notes here is noted once per page, so the paint of a fill that is not quiet
/// adds none; an error is not quiet, the paint meets it again and reports it.
pub(crate) fn quiet(dev: &mut Device<'_>, paint: &Paint<'_>, pattern: &PatternRef<'_>) -> bool {
    dev.shading.at = Some(paint.omitted(dev.media, "", "", String::new()));
    dev.shading.born = None;
    dev.shading.mended.clear();
    let proved = proved(dev, paint.state, pattern).unwrap_or(false);
    dev.shading.at = None;
    let born = dev.shading.born.take();
    let mended = std::mem::take(&mut dev.shading.mended);
    proved && born.is_none() && mended.is_empty()
}

/// The conditions 5 to 11 but the repairs of [`parse`], which [`quiet`] reads.
fn proved(
    dev: &mut Device<'_>,
    state: &GState<'_>,
    pattern: &PatternRef<'_>,
) -> Result<bool, Error> {
    let doc = dev.doc;
    let Some((space, _)) = pattern.shading.as_ref() else {
        return Ok(false);
    };
    let space: Arc<ColorSpace> = dev.read_space(Arc::clone(space))?;
    let Some(shading) = resolve(doc, pattern.pattern.key(b"Shading"))? else {
        return Ok(false);
    };
    // 5: before `parse`, which notes a mesh's data and what a type 1 lacks.
    let kind = number_key(doc, &shading, b"ShadingType")?.map(|kind| kind as u8);
    let Some(kind @ 2..=3) = kind else {
        return Ok(false);
    };
    // 6.
    if resolve(doc, pattern.pattern.key(b"ExtGState"))?.is_some() {
        return Ok(false);
    }
    // 7. An Indexed space, which `parse` takes by its base, is refused by 9.
    let Ok(parsed) = parse(dev, &shading, kind, space.components(), false)? else {
        return Ok(false);
    };
    if !matches!(parsed.background, Ok(None)) {
        return Ok(false);
    }
    // 8.
    let unit = |domain: [f32; 2]| domain.iter().all(|t| (0.0..=1.0).contains(t));
    if !parsed.funcs.list().iter().all(|f| f.quiet_unit()) {
        return Ok(false);
    }
    // 10, 11.
    let shape = match &parsed.geometry {
        Geometry::Axial(a) => {
            let matrix = pattern_matrix(doc, &pattern.pattern)?.then(&pattern.base);
            let matrix = shifted(&matrix, dev.offset()).gs;
            // The drawing rectangle lies in the page's.
            let page = num::Inverse::of(&matrix)
                .map(|inverse| inverse.rect(0.0, 0.0, f64::from(dev.width), f64::from(dev.height)));
            unit(a.domain) && page.is_some_and(|page| axial::within_fixed(a, &matrix, page))
        }
        Geometry::Radial(r) => unit(r.domain) && r.extend == [true, true] && radial::apart(r),
        Geometry::Functional(_) | Geometry::Mesh(_) => false,
    };
    if !shape {
        return Ok(false);
    }
    // 9.
    match dev.converter.as_mut() {
        Some(converter) => {
            let marked = pattern.default_for_mask();
            Ok(converter.with_default_mark(marked, |converter| {
                converter.shade_quiet(&space, state.overprint.fill)
            })?)
        }
        None => Ok(false),
    }
}
