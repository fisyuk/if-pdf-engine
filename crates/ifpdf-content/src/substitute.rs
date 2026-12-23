//! Substitution of a non-embedded simple font: the file of the engine map (Liberation 2.1.5,
//! decision 2026-11-28) by the `/BaseFont` and `/Flags` of the descriptor. One function for the
//! renderer (`ifpdf-font`) and for the information (`ifpdf-info`): the choice is made without
//! rendering (principle 2).
//!
//! The rule follows the gs 10.08.0 grid with the reference map (500 cases; ISO 32000-1 §9.6.1, NOTE
//! 3: the substitution is set by the implementation):
//!
//! 1. The exact `Symbol`, `ZapfDingbats` have their own Type 1 substitute font with the built-in
//!    encoding D.5, D.6, and for ZapfDingbats also the AFM codes 128–141 ([`SYMBOLIC`], not the map
//!    rows). With a subset prefix (`ABCDEF+Symbol`) the choice is by flags, like other prefixed
//!    names (decision 2026-12-01; gs does the same with the symbolic map rows).
//!
//! 2. An exact name in the map: the map file.
//! 3. The alias `Helv` is `Helvetica` (the gs alias table; other names of the grid are not reduced
//!    by aliases).
//! 4. Otherwise by flags (§15.1 item 5): FixedPitch gives Courier, else Serif gives Times, else
//!    Helvetica; Italic gives oblique; bold only by ForceBold. A subset prefix is not reduced by
//!    the map: a prefixed name is also by flags. No descriptor means flags 0.

/// The map text: the same table as in `ifpdf-font` and `gsref` (`include_str!`).
const FONTMAP: &str = include_str!("../data/fontmap.txt");

/// FixedPitch, Serif, Italic, ForceBold (ISO 32000-1 Table 123).
const FIXED_PITCH: i64 = 1;
const SERIF: i64 = 2;
const ITALIC: i64 = 0x40;
const FORCE_BOLD: i64 = 0x40000;

/// The gs aliases measured on grid 1.1: a name to a map name.
const ALIASES: [(&[u8], &[u8]); 1] = [(b"Helv", b"Helvetica")];

/// The substitute file of a non-embedded CID font: PDFE CJK Sans, the bytes are in `ifpdf-font`
/// (`fonts/cjk/`).
pub const CJK_FILE: &str = "PDFECJKSans-Regular.ttf";

/// The substitute fonts of non-embedded Symbol and ZapfDingbats: the exact `/BaseFont` gives a
/// Type 1 file of `ifpdf-font` (`fonts/symbol/`). The Liberation map does not hold them.
///
pub const SYMBOLIC: [(&[u8], &str); 2] = [
    (b"Symbol", "PDFESymbol-Regular.pfa"),
    (b"ZapfDingbats", "PDFEDingbats-Regular.pfa"),
];

/// The substitution of a non-embedded font.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Substitute {
    /// An exact name in the map: the map file.
    Named(&'static str),
    /// A gs alias (`Helv`): the map file of the name it reduces to.
    Alias(&'static str),
    /// By the descriptor flags: a map file; the renderer fits the width (§15.1 item 6).
    Flags(&'static str),
    /// The exact `Symbol`, `ZapfDingbats`: a Type 1 file of [`SYMBOLIC`].
    Symbolic(&'static str),
    /// No substitution: a map without the names for substitution by flags.
    Refused,
    /// A non-embedded CID font: [`CJK_FILE`].
    Cjk,
}

impl Substitute {
    /// The substitute file; for a refusal, `None`.
    pub fn file(self) -> Option<&'static str> {
        match self {
            Substitute::Named(file)
            | Substitute::Alias(file)
            | Substitute::Flags(file)
            | Substitute::Symbolic(file) => Some(file),
            Substitute::Cjk => Some(CJK_FILE),
            Substitute::Refused => None,
        }
    }
}

/// The map rows: (name, file).
pub fn map_entries() -> impl Iterator<Item = (&'static str, &'static str)> {
    FONTMAP
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split_once(' '))
        .map(|(n, f)| (n.trim(), f.trim()))
}

/// The map file by the exact name.
pub fn mapped(name: &[u8]) -> Option<&'static str> {
    map_entries()
        .find(|(n, _)| n.as_bytes() == name)
        .map(|(_, file)| file)
}

/// A name with a subset prefix: six capital Latin letters and `+`.
pub fn subset_prefix(name: &[u8]) -> bool {
    name.len() > 7
        && name
            .get(..6)
            .is_some_and(|p| p.iter().all(u8::is_ascii_uppercase))
        && name.get(6) == Some(&b'+')
}

/// The substitution by `/BaseFont` and `/Flags` (flags 0 without a descriptor).
pub fn choose(base_font: &[u8], flags: i64) -> Substitute {
    choose_with(base_font, flags, false)
}

/// [`choose`] with the rollback A6 'ForceBold removed' (`no_force_bold`): only for tests.
#[doc(hidden)]
pub fn choose_with(base_font: &[u8], flags: i64, no_force_bold: bool) -> Substitute {
    if let Some((_, file)) = SYMBOLIC.iter().find(|(name, _)| *name == base_font) {
        return Substitute::Symbolic(file);
    }
    if let Some(file) = mapped(base_font) {
        return Substitute::Named(file);
    }
    if let Some(file) = ALIASES
        .iter()
        .find(|(alias, _)| *alias == base_font)
        .and_then(|(_, name)| mapped(name))
    {
        return Substitute::Alias(file);
    }
    let family = if flags & FIXED_PITCH != 0 {
        [
            "Courier",
            "Courier-Bold",
            "Courier-Oblique",
            "Courier-BoldOblique",
        ]
    } else if flags & SERIF != 0 {
        [
            "Times-Roman",
            "Times-Bold",
            "Times-Italic",
            "Times-BoldItalic",
        ]
    } else {
        [
            "Helvetica",
            "Helvetica-Bold",
            "Helvetica-Oblique",
            "Helvetica-BoldOblique",
        ]
    };
    let bold = flags & FORCE_BOLD != 0 && !no_force_bold;
    let italic = flags & ITALIC != 0;
    let [regular, bold_name, oblique, bold_oblique] = family;
    let name = match (bold, italic) {
        (false, false) => regular,
        (true, false) => bold_name,
        (false, true) => oblique,
        (true, true) => bold_oblique,
    };
    match mapped(name.as_bytes()) {
        Some(file) => Substitute::Flags(file),
        // A map without substitution names is a refusal, not a panic (the map is a repository
        // file).
        None => Substitute::Refused,
    }
}
