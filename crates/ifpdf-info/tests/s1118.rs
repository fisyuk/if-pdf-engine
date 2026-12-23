//! The Helvetica drawn for a `Tf` whose name is not found is a repair of the rendering, no font
//! of the document; `info` lists no entry for it.
//!

mod common;

use common::*;

/// A page shows `(Ham)` with the document font `/F` (Courier, object 100) and then with the name
/// `/Nope` that its resources do not hold: the fonts listed equal those of the twin without the
/// second show. Catches the substitute listed as a font (with or without an object number).
#[test]
fn name_not_found_lists_no_font() {
    let courier = b"<</Type /Font /Subtype /Type1 /BaseFont /Courier>>";
    let file = |content: &[u8]| {
        Doc::one(content, "<</Font <</F 100 0 R>>>>")
            .obj(100, courier)
            .bytes()
    };
    let case = data(&file(b"BT /F 24 Tf (Ham) Tj /Nope 24 Tf (Ham) Tj ET"));
    let twin = data(&file(b"BT /F 24 Tf (Ham) Tj ET"));
    assert_eq!(twin.fonts.len(), 1, "{:?}", twin.fonts);
    assert_eq!(case.fonts, twin.fonts);
}
