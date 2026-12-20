//! Pages of the `pat.` rows (brief S1-263 P3-1): a shading pattern's `/ExtGState` (ISO 32000-2
//! §11.6.7). The object is the square [`SQUARE`] painted with an axial pattern whose shading
//! space is the Separation `/Spot` over a CMYK alternate, over a magenta square
//! (`pb_op_sep` of `docs/tasks/S1-263/method/p3_pages.py`).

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
pub fn pages() -> Vec<Page> {
    let content = format!("0 1 0 0 k {SQUARE} f /Pattern cs /P scn {SQUARE} f");
    [("pat.ext.op", "/op true /OPM 1"), ("pat.twin.op", "")]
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
        .collect()
}
