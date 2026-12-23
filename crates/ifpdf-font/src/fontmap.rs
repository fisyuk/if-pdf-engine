//! The map of non-embedded fonts: `/BaseFont` → a Liberation 2.1.5 TTF from `fonts/`. The table
//! `ifpdf-content/data/fontmap.txt` is one for the engine and `gsref`; the names and the choice of
//! the substitution are read by `ifpdf_content::substitute` (one function for the render and the
//! information), here are the bytes of the files.
//!

macro_rules! file {
    ($name:literal) => {
        (
            $name,
            include_bytes!(concat!("../fonts/liberation-2.1.5/", $name)),
        )
    };
}

/// The map files built into the binary.
pub const FILES: [(&str, &[u8]); 12] = [
    file!("LiberationSans-Regular.ttf"),
    file!("LiberationSans-Bold.ttf"),
    file!("LiberationSans-Italic.ttf"),
    file!("LiberationSans-BoldItalic.ttf"),
    file!("LiberationSerif-Regular.ttf"),
    file!("LiberationSerif-Bold.ttf"),
    file!("LiberationSerif-Italic.ttf"),
    file!("LiberationSerif-BoldItalic.ttf"),
    file!("LiberationMono-Regular.ttf"),
    file!("LiberationMono-Bold.ttf"),
    file!("LiberationMono-Italic.ttf"),
    file!("LiberationMono-BoldItalic.ttf"),
];

/// The substitution fonts of non-embedded Symbol and ZapfDingbats: Type 1 from `fonts/symbol/`, the
/// file names are `ifpdf_content::substitute::SYMBOLIC`. They are not map rows.
pub const SYMBOLIC_FILES: [(&str, &[u8]); 2] = [
    (
        "PDFESymbol-Regular.pfa",
        include_bytes!("../fonts/symbol/PDFESymbol-Regular.pfa"),
    ),
    (
        "PDFEDingbats-Regular.pfa",
        include_bytes!("../fonts/symbol/PDFEDingbats-Regular.pfa"),
    ),
];

/// The map rows: (name, file).
pub fn entries() -> impl Iterator<Item = (&'static str, &'static str)> {
    ifpdf_content::substitute::map_entries()
}

/// The bytes of a map file or of a symbolic substitution.
pub(crate) fn bytes(file: &str) -> Option<(&'static str, &'static [u8])> {
    FILES
        .iter()
        .chain(&SYMBOLIC_FILES)
        .find(|(f, _)| *f == file)
        .copied()
}

/// The map file for a `/BaseFont`: an exact match; otherwise `None`.
#[cfg(test)]
pub(crate) fn lookup(name: &[u8]) -> Option<(&'static str, &'static [u8])> {
    bytes(ifpdf_content::substitute::mapped(name)?)
}
