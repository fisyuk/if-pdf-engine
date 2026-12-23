//! The contour of the stroke pieces: the equivalent gs input for a thin non-zero stroke: shared by
//! `tests/stroke.rs` and `tests/stroke_corpus.rs`.

use ifpdf_raster::stroke::record::{Element, Mark, recorded};
use ifpdf_render::{Error, Options, Rendered};

/// A render with a record, and the PDF of the contour: the own result and the contour of the pieces
/// of its own stroke (`ifpdf_raster::stroke::record`) as fills `0 g … f`, one piece per fill, and
/// the thin segments of zero thickness as strokes `0 w`, in device pixels: a page `W × H` pt at 72
/// ppi has in gs the same grid as the case at its resolution; the numbers are integer `fixed` under
/// `cm` 1/256 (gs reads integers exactly). In gs the fill is 'any part of the pixel', as with the
/// pieces (ISO 32000-1 §10.6.4). It is equivalent to the case if the case has only strokes in one
/// colourant K without a clip and the tolerance `i`: the caller checks this by comparing its own
/// contour result with its own result of the case.
pub fn contour(
    pdf: &[u8],
    page: usize,
    options: &Options,
) -> (Result<Rendered, Error>, Option<Vec<u8>>) {
    let (r, marks) = recorded(|| {
        let doc = super::common::open(pdf);
        let page = doc.page(page).unwrap().unwrap();
        ifpdf_render::render(&doc, &page, options)
    });
    let Ok(rendered) = &r else {
        return (r, None);
    };
    let side = super::common::to_gsref(&rendered.plates);
    let (w, h) = (side.width as i64, side.height as i64);
    let y = |v: i64| h * 256 - v;
    let mut c = String::from("0 g 0 G 0 w 1 J 0.00390625 0 0 0.00390625 0 0 cm");
    for mark in &marks {
        let piece = match mark {
            Mark::Piece(piece) => piece,
            // A thin segment of zero thickness is the same stroke `0 w` in `fixed` (§4.2: in gs the
            // drawing depends only on the ends; a point is drawn by a round cap, §4.3).
            Mark::Thin(a, b) => {
                c.push_str(&format!(" {} {} m {} {} l S", a.0, y(a.1), b.0, y(b.1)));
                continue;
            }
        };
        for sub in piece {
            c.push_str(&format!(" {} {} m", sub.start.0, y(sub.start.1)));
            for item in &sub.items {
                match *item {
                    Element::Line(p) => c.push_str(&format!(" {} {} l", p.0, y(p.1))),
                    Element::Curve(a, b, d) => c.push_str(&format!(
                        " {} {} {} {} {} {} c",
                        a.0,
                        y(a.1),
                        b.0,
                        y(b.1),
                        d.0,
                        y(d.1)
                    )),
                }
            }
            c.push_str(" h");
        }
        c.push_str(" f");
    }
    (
        r,
        Some(super::common::Pdf::new(&format!("0 0 {w} {h}"), &c).bytes()),
    )
}
