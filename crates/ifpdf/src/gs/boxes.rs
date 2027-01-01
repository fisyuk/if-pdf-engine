//! The page box by the keys `-dUse<Box>Box` (measurements B, E, Zh). ISO 32000-2 §14.11.2 gives
//! the meaning of the boxes, the choice among several is a rule of the gs command line:
//!
//!
//!
//! - the named keys are a set ([`super::plan::InputKeys::boxes`]), the order plays no role
//!   (B);
//! - on every page, also inside one input (Z), the first by precedence [`ORDER`] of the named ones
//!   that the page has and whose declared area is not zero (before clamping to MediaBox, E) is
//!   taken; a box
//!   whose reading gives an error is also chosen — its error is given by the path of one key (Zh,
//!   `bad`); if none
//!   is chosen — MediaBox;
//! - the lower ones after the chosen one are not read (Zh, `art3`); the chosen one does not
//!   yield to the next (Zh, `far`, `edge`).
//!
//! The predicate 'present and not zero' is the same as in the path of one key on this output:
//! raster and
//! proof — [`drawn`] (as `ifpdf-render/src/geometry.rs`), `pdfwrite` — [`declared`]
//! (as `base()`).

use ifpdf_model::{BoxKind, Page};
use ifpdf_render::Media;

use crate::CliError;

/// The precedence of the boxes with several keys (measurement B): Bleed, Trim, Art, Crop.
pub const ORDER: [(&str, BoxKind); 4] = [
    ("UseBleedBox", BoxKind::Bleed),
    ("UseTrimBox", BoxKind::Trim),
    ("UseArtBox", BoxKind::Art),
    ("UseCropBox", BoxKind::Crop),
];

/// The chosen page box: the first by [`ORDER`] of the named `boxes` for which `has`
/// is true; `None` — MediaBox. `has` is called by precedence up to the first chosen.
pub fn select(
    boxes: &[String],
    mut has: impl FnMut(BoxKind) -> bool,
) -> Option<(&'static str, BoxKind)> {
    ORDER
        .into_iter()
        .filter(|(name, _)| boxes.iter().any(|b| b == name))
        .find(|&(_, kind)| has(kind))
}

/// The box for rendering the page and the key that chose it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Chosen {
    pub kind: BoxKind,
    /// The key of the chosen box without `-d`; `None` — the page by MediaBox.
    pub name: Option<&'static str>,
}

/// The render box of a page. One named key — the path is as before: the box goes to the render also
/// when it is not chosen (the render takes MediaBox itself), and `name` — by the same predicate.
pub fn choose(boxes: &[String], has: impl FnMut(BoxKind) -> bool) -> Chosen {
    match (select(boxes, has), boxes) {
        (Some((name, kind)), _) => Chosen {
            kind,
            name: Some(name),
        },
        (None, [one]) => Chosen {
            kind: ORDER
                .into_iter()
                .find_map(|(name, kind)| (name == one).then_some(kind))
                .unwrap_or(BoxKind::Media),
            name: None,
        },
        (None, _) => Chosen {
            kind: BoxKind::Media,
            name: None,
        },
    }
}

/// The predicate of the raster and the proof — as in the render (`ifpdf-render/src/geometry.rs`):
/// the box
/// is present by gs reading and x1 ≠ x2, y1 ≠ y2 after `/UserUnit`; a read error — chosen.
pub fn drawn(page: &Page<'_>, kind: BoxKind) -> bool {
    page.gs_box(kind).map_or(true, |read| {
        read.value.is_some_and(|b| {
            let [x1, y1, x2, y2] = b.corners.map(|v| v * b.user_unit);
            x1 != x2 && y1 != y2
        })
    })
}

/// The predicate of `pdfwrite` — as `base()`: the given box is present and x1 ≠ x2, y1 ≠ y2; a read
/// error — chosen.
pub fn declared(page: &Page<'_>, kind: BoxKind) -> bool {
    page.declared(kind).map_or(true, |read| {
        read.value
            .is_some_and(|c| c.0[0] != c.0[2] && c.0[1] != c.0[3])
    })
}

/// The chosen box has an area inside MediaBox: a side of 0 pt of the page box of
/// `ifpdf_render::geometry` is `switch.unsupported` with the key name, as on `pdfwrite`; gs stops
/// there too. A box with an area under a pixel is no refusal: a raster device leaves the page out
/// (`raster::leave_out_tiny`), `txtwrite` reads it. A page that is fitted to a canvas is measured
/// as without one, for the fit needs the size of its box. On a fixed canvas the sides are those of
/// the canvas: nothing is refused and the page is white, as in gs. An error of `geometry` — the
/// path is as before (the render gives it), warnings are not printed.
///
pub fn side(
    page: &Page<'_>,
    options: &ifpdf_render::Options,
    name: &str,
    label: &str,
) -> Result<(), CliError> {
    let mut options = options.clone();
    if matches!(options.media, Media::Fit { .. }) {
        options.media = Media::Page;
    }
    let media = ifpdf_render::geometry(page, &options).map(|read| read.value.media);
    match media {
        Ok(Some(media)) if media.size.contains(&0.0) => Err(CliError::new(
            "switch.unsupported",
            format!("-d{name}: {label}: the box has no area inside MediaBox"),
        )),
        _ => Ok(()),
    }
}
