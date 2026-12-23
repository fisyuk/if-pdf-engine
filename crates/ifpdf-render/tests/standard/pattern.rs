//! Pages of the `pat.` rows (brief S1-263 P3-1): a shading pattern's `/ExtGState` (ISO 32000-2
//! §11.6.7). The object is the square [`SQUARE`] painted with an axial pattern whose shading
//! space is the Separation `/Spot` over a CMYK alternate, over a magenta square
//! (`pb_op_sep` of `docs/tasks/S1-263/method/p3_pages.py`). `pat.unc.sh*` (brief S1-309, D): a
//! letter shown with an uncoloured tiling pattern whose cell holds `sh` alone.

use crate::common::stream;
use crate::standard::colour::form;
use crate::{Objs, Page, SQUARE, page};

/// The Separation axial shading pattern with the `/ExtGState` keys `ext` (empty: without it).
fn separation_pattern(ext: &str) -> String {
    let ext = if ext.is_empty() {
        String::new()
    } else {
        format!(" /ExtGState << {ext} >>")
    };
    format!(
        "/Pattern << /P << /PatternType 2 /Shading << /ShadingType 2 /ColorSpace [/Separation \
         /Spot /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 1 0] /N 1 >>] \
         /Coords [2 0 14 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> \
         /Extend [true true] >>{ext} >> >>"
    )
}

/// `pat.ext.op`: `/op true /OPM 1` in the pattern's `/ExtGState` (not used, §11.6.7; 8.6.7: the
/// page's overprint at the fill governs); `pat.twin.op`: the same without `/ExtGState`.
/// `pat.unc.sh`, `pat.unc.sh_form`: `sh` in an uncoloured cell and in a form the cell invokes is
/// ignored (§8.6.8), so the page is the one of the cell without it, the blank one.
pub fn pages() -> Vec<Page> {
    let content = format!("0 1 0 0 k {SQUARE} f /Pattern cs /P scn {SQUARE} f");
    let mut out: Vec<Page> = [("pat.ext.op", "/op true /OPM 1"), ("pat.twin.op", "")]
        .into_iter()
        .map(|(cell, ext)| {
            page(
                cell.into(),
                &separation_pattern(ext),
                content.as_bytes(),
                Objs::default(),
                "",
            )
        })
        .collect();
    out.extend([
        uncoloured_sh("pat.unc.sh", false),
        uncoloured_sh("pat.unc.sh_form", true),
    ]);
    out
}

/// A letter in cyan through an uncoloured cell that paints a magenta axial shading over itself,
/// in a form it invokes where `in_form`. The record is the show's, drawn in part: what a cell
/// leaves out folds onto the outer paint.
fn uncoloured_sh(cell: &str, in_form: bool) -> Page {
    let shading = "/Shading << /S << /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 0 4 0] \
                   /Function << /FunctionType 2 /Domain [0 1] /C0 [0 1 0 0] /C1 [0 1 0 0] /N 1 >> \
                   /Extend [true true] >> >>";
    let mut objs = Objs::default();
    let (resources, proc) = if in_form {
        let form = objs.add(form("", shading, "/S sh"));
        (format!("/XObject << /F {form} >>"), "/F Do")
    } else {
        (shading.to_string(), "/S sh")
    };
    let pattern = objs.add(stream(
        &format!(
            "/Type /Pattern /PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 4 4] /XStep 4 \
             /YStep 4 /Resources << {resources} >>"
        ),
        proc.as_bytes(),
    ));
    page(
        cell.into(),
        &format!(
            "/Font << /H << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> \
             /ColorSpace << /CS [/Pattern /DeviceCMYK] >> /Pattern << /P {pattern} >>"
        ),
        b"/CS cs 1 0 0 0 /P scn BT /H 16 Tf 2 2 Td (H) Tj ET",
        objs,
        "",
    )
}
