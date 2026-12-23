//! Input repair: a set of kinds that open repairs the way gs reads them.
//!
//! [`Repair::off`] is the empty set: the standard and the four-case rule (broken — a refusal).
//! [`Repair::gs`] is all kinds. A kind without a measurement or without a derived rule is a refusal
//! with any set. Each repair leaves a warning with its own code [`RepairKind::code`].
//! [`RepairKind::by_default`] marks the kinds the gs-mode CLI and `info` repair without `--repair`.
//!

/// A repair kind. The order of variants is the order of the table.
///
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum RepairKind {
    /// Rebuilding the table by scanning tokens (R3).
    Xref,
    /// When rebuilding, a number with different bodies — the last one; a compressed object beats a
    /// direct body.
    Duplicate,
    /// Trailers with `/Root` at different objects — the last one.
    Trailer,
    /// The catalog by search, one candidate.
    Catalog,
    /// Several catalogs — the largest number.
    CatalogChoice,
    /// A number with offset 0 — the body by scan (R3a).
    XrefZero,
    /// An entry of 19 bytes; object 0 is `n`.
    XrefEntry,
    /// The entry number equals `/Size`.
    Size,
    /// A single CR after `stream`.
    StreamKeyword,
    /// The entry and the body header have different generations.
    Generation,
    /// The stream boundary by the first `endstream` (R4).
    Length,
    /// A stream cut off by the end of the file is empty (R4).
    Truncated,
    /// No `endobj` after a dictionary or stream.
    Endobj,
    /// A number in exponent form (`5e1`) in an object: the real of its value.
    Number,
    /// A body at a correct entry that cannot be read: the number is unreadable, open goes
    /// on.
    Body,
    /// An `/ObjStm` with a filter outside Table 6: the stream gives no objects. An `/ObjStm`
    /// whose FlateDecode data breaks with a compressed object lost: the objects that read whole
    /// from the data before the break are read, the others are undefined objects. A break that
    /// loses no object asks for no kind (`pdf.flate_broken`).
    ///
    Objstm,
    /// FlateDecode data whose adler32 differs from the data (RFC 1950 §2.3): the data is read whole,
    /// the four bytes after the end of the deflate data are taken as the wrong sum.
    Adler32,
    /// A `%PDF-` header whose version has no digits before the point, or no point (ISO 32000-2
    /// §7.5.2: `%PDF-1.n` or `%PDF-2.n`): read as 1.0, the lowest.
    Header,
}

// The set is a `u32` bit set.
const _: () = assert!(RepairKind::ALL.len() <= 32);

impl RepairKind {
    /// All kinds in order.
    pub const ALL: [RepairKind; 18] = [
        RepairKind::Xref,
        RepairKind::Duplicate,
        RepairKind::Trailer,
        RepairKind::Catalog,
        RepairKind::CatalogChoice,
        RepairKind::XrefZero,
        RepairKind::XrefEntry,
        RepairKind::Size,
        RepairKind::StreamKeyword,
        RepairKind::Generation,
        RepairKind::Length,
        RepairKind::Truncated,
        RepairKind::Endobj,
        RepairKind::Number,
        RepairKind::Body,
        RepairKind::Objstm,
        RepairKind::Adler32,
        RepairKind::Header,
    ];

    /// The kind name: `xref`, `catalog_choice`, …
    pub const fn name(self) -> &'static str {
        match self {
            RepairKind::Xref => "xref",
            RepairKind::Duplicate => "duplicate",
            RepairKind::Trailer => "trailer",
            RepairKind::Catalog => "catalog",
            RepairKind::CatalogChoice => "catalog_choice",
            RepairKind::XrefZero => "xref_zero",
            RepairKind::XrefEntry => "xref_entry",
            RepairKind::Size => "size",
            RepairKind::StreamKeyword => "stream_keyword",
            RepairKind::Generation => "generation",
            RepairKind::Length => "length",
            RepairKind::Truncated => "truncated",
            RepairKind::Endobj => "endobj",
            RepairKind::Number => "number",
            RepairKind::Body => "body",
            RepairKind::Objstm => "objstm",
            RepairKind::Adler32 => "adler32",
            RepairKind::Header => "header",
        }
    }

    /// The warning code: `pdf.repair_<kind>`.
    pub const fn code(self) -> &'static str {
        match self {
            RepairKind::Xref => "pdf.repair_xref",
            RepairKind::Duplicate => "pdf.repair_duplicate",
            RepairKind::Trailer => "pdf.repair_trailer",
            RepairKind::Catalog => "pdf.repair_catalog",
            RepairKind::CatalogChoice => "pdf.repair_catalog_choice",
            RepairKind::XrefZero => "pdf.repair_xref_zero",
            RepairKind::XrefEntry => "pdf.repair_xref_entry",
            RepairKind::Size => "pdf.repair_size",
            RepairKind::StreamKeyword => "pdf.repair_stream_keyword",
            RepairKind::Generation => "pdf.repair_generation",
            RepairKind::Length => "pdf.repair_length",
            RepairKind::Truncated => "pdf.repair_truncated",
            RepairKind::Endobj => "pdf.repair_endobj",
            RepairKind::Number => "pdf.repair_number",
            RepairKind::Body => "pdf.repair_body",
            RepairKind::Objstm => "pdf.repair_objstm",
            RepairKind::Adler32 => "pdf.repair_adler32",
            RepairKind::Header => "pdf.repair_header",
        }
    }

    /// The 'Choice' column: gs chooses between different candidates, the result may be a different
    /// document.
    pub const fn choice(self) -> bool {
        matches!(
            self,
            RepairKind::Duplicate | RepairKind::Trailer | RepairKind::CatalogChoice
        )
    }

    /// The 'STOP' column: the kind belongs to the set under `-dPDFSTOPONERROR` (gs gives exit code
    /// 0 and the pages).
    pub const fn stop(self) -> bool {
        matches!(
            self,
            RepairKind::XrefEntry
                | RepairKind::Size
                | RepairKind::StreamKeyword
                | RepairKind::Generation
                | RepairKind::Number
                | RepairKind::Objstm
                | RepairKind::Adler32
        )
    }

    /// The 'Default' column: the gs-mode CLI and `info` repair the kind without `--repair`. Not the
    /// 'Choice' kinds (a different document may result) and not `body` and `objstm` (they drop
    /// objects).
    pub const fn by_default(self) -> bool {
        !self.choice() && !matches!(self, RepairKind::Body | RepairKind::Objstm)
    }

    const fn bit(self) -> u32 {
        1 << self as u32
    }
}

/// The words of [`REPAIRED_COPY`], as a literal for `concat!`.
macro_rules! repaired_copy {
    () => {
        "-sDEVICE=pdfwrite can then write a repaired copy: ifpdf --repair -sDEVICE=pdfwrite -o \
         <copy.pdf> <file>"
    };
}

/// The end of every repair hint: the command that writes a repaired copy. The hints of [`hint`]
/// and the hint of the command line on a malformed input end with it.
pub const REPAIRED_COPY: &str = repaired_copy!();

/// The suffix of a text that names a missing repair kind: how the command line reads the file and
/// writes a repaired copy. A kind of the `-dPDFSTOPONERROR` set ([`RepairKind::stop`]) is kept
/// under that switch, so the words about it are left out.
pub(crate) const fn hint(kind: RepairKind) -> &'static str {
    if kind.stop() {
        concat!(
            "; the command line reads it with --repair, and ",
            repaired_copy!()
        )
    } else {
        concat!(
            "; the command line reads it with --repair and without -dPDFSTOPONERROR, and ",
            repaired_copy!()
        )
    }
}

/// A set of repair kinds.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct Repair {
    bits: u32,
}

impl Repair {
    /// The empty set: reading by the standard, a broken file is a failure.
    pub const fn off() -> Self {
        Self { bits: 0 }
    }

    /// All kinds of the 'Kinds' table.
    pub fn gs() -> Self {
        Self::only(RepairKind::ALL)
    }

    /// Only the given kinds.
    pub fn only(kinds: impl IntoIterator<Item = RepairKind>) -> Self {
        Self {
            bits: kinds.into_iter().fold(0, |bits, kind| bits | kind.bit()),
        }
    }

    pub const fn contains(self, kind: RepairKind) -> bool {
        self.bits & kind.bit() != 0
    }

    /// The kinds of the set in the order of [`RepairKind`].
    pub fn kinds(self) -> impl Iterator<Item = RepairKind> {
        RepairKind::ALL
            .into_iter()
            .filter(move |kind| self.contains(*kind))
    }

    /// Whether the set is empty.
    pub const fn is_off(self) -> bool {
        self.bits == 0
    }
}

/// The warning code of a repair.
pub(crate) fn is_repair_code(code: &str) -> bool {
    code.starts_with("pdf.repair_")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_follow_names() {
        for kind in RepairKind::ALL {
            assert_eq!(kind.code(), format!("pdf.repair_{}", kind.name()));
            assert!(is_repair_code(kind.code()));
        }
    }

    #[test]
    fn sets() {
        assert_eq!(Repair::off().kinds().count(), 0);
        assert!(Repair::off().is_off());
        assert_eq!(Repair::gs().kinds().collect::<Vec<_>>(), RepairKind::ALL);
        let only = Repair::only([RepairKind::Length, RepairKind::Xref, RepairKind::Length]);
        assert_eq!(
            only.kinds().collect::<Vec<_>>(),
            [RepairKind::Xref, RepairKind::Length]
        );
        assert!(only.contains(RepairKind::Xref) && !only.contains(RepairKind::Duplicate));
        let default = Repair::only(RepairKind::ALL.into_iter().filter(|kind| kind.by_default()));
        assert_eq!(
            default.kinds().map(RepairKind::name).collect::<Vec<_>>(),
            [
                "xref",
                "catalog",
                "xref_zero",
                "xref_entry",
                "size",
                "stream_keyword",
                "generation",
                "length",
                "truncated",
                "endobj",
                "number",
                "adler32",
                "header"
            ]
        );
        let stop = Repair::only(RepairKind::ALL.into_iter().filter(|kind| kind.stop()));
        assert_eq!(
            stop.kinds().map(RepairKind::name).collect::<Vec<_>>(),
            [
                "xref_entry",
                "size",
                "stream_keyword",
                "generation",
                "number",
                "objstm",
                "adler32"
            ]
        );
    }
}
