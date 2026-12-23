//! The Helvetica drawn for a `Tf` whose name is not found is a repair of the rendering, no font of
//! the document; the font scan of embedding (`-dEmbedAllFonts`) skips it.
//!

mod embed;

use embed::*;
use ifpdf_font::embed::Unavailable;

/// A page shows `(Ham)` with the document font `/F1` (Courier, not embedded, object 5) and then
/// with the name `/Nope` that its resources do not hold: embedding every font gives the report of
/// the twin without the second show. Catches the substitute embedded or kept as a font of the
/// document.
#[test]
fn name_not_found_is_not_embedded() {
    let courier = "<< /Type /Font /Subtype /Type1 /BaseFont /Courier >>".to_string();
    let report = |content: &str| {
        let input = pdf_with(std::slice::from_ref(&courier), &[], content, "", "");
        embed(&input, &all(Unavailable::Keep)).1
    };
    let case = report("BT /F1 24 Tf (Ham) Tj /Nope 24 Tf (Ham) Tj ET");
    let twin = report("BT /F1 24 Tf (Ham) Tj ET");
    assert_eq!(twin.embedded.len(), 1, "{twin:?}");
    assert_eq!(case, twin);
}
