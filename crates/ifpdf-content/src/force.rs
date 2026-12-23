//! Forced painting rules of a run: printer's options outside ISO 32000-2, all off by default.
//!

/// What a run paints differently from the document. The default changes nothing.
///
/// Object kinds go by painting operator, wherever it runs (page, form, annotation
/// appearance, soft mask group, Type 3 glyph procedure): text — glyphs of the
/// text-showing operators; image — image XObjects and inline images, stencil masks
/// included; vector — path fill and stroke, `sh`. Inside a tiling pattern cell nothing
/// is dropped; the operator painted with the pattern goes by its own kind.
///
/// [`crate::Interpreter::inks`] and [`crate::Interpreter::census`] apply `overprint_off`
/// and `opaque` and ignore the three `drop_*`: the inks of dropped objects stay.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Force {
    /// Path fill and stroke and `sh` paint nothing; the clip of a path (`W`, `W*`)
    /// stays. Text shown with a stroke (`Tr` 1, 2, 5, 6; not a Type 3 font) paints
    /// nothing either; its clip (`Tr` 5, 6) stays.
    pub drop_vector: bool,
    /// Images, inline images and stencil masks paint nothing.
    pub drop_image: bool,
    /// No glyph is painted and no Type 3 glyph procedure runs; the text position
    /// moves as usual. A text object that shows a glyph in a clipping mode (`Tr` 4–7)
    /// leaves an empty clip at `ET`: nothing is painted under it.
    pub drop_text: bool,
    /// `/OP`, `/op`, `/OPM` of ExtGState are not applied: every object paints as with
    /// `/OP false`, `/op false`.
    pub overprint_off: bool,
    /// No transparency: ExtGState `/CA`, `/ca`, `/BM`, `/SMask` are not applied, image
    /// `/SMask` and `/SMaskInData` are not announced ([`crate::Masks::soft`] is false),
    /// `/Group` of the page and of a form is not announced (the form paints as a plain
    /// form). Overprint and `/Mask` are unchanged.
    pub opaque: bool,
}

impl Force {
    /// The rules of the passes that only count (`inks`, `census`): nothing is dropped.
    pub(crate) fn counting(self) -> Force {
        Force {
            drop_vector: false,
            drop_image: false,
            drop_text: false,
            ..self
        }
    }
}

/// A painting operator as the drop rules of [`Force`] see it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Dropped {
    /// Path fill or stroke, `sh`.
    Vector,
    /// Image, inline image, stencil mask.
    Image,
    /// Glyphs of a show in the text mode of the current state; `type3` — the font is
    /// a Type 3 font (also asked before its glyph procedure runs).
    Text { type3: bool },
    /// The clip a text object leaves at `ET`.
    TextClip,
}
