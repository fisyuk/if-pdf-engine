//! A row of the rule table: the mechanism rule, the conversion class, the landing, the row of
//! `requirements.md`. The rows themselves are [`crate::RULES`] (`table.rs`).
use ifpdf_conform::Rule;

/// The `PdfaTarget` field that fixes the violation (class `P:<field>`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Field {
    OutputIntent,
    DeviceDefaults,
    Flatten,
    Colors,
    Fonts,
}

/// The conversion class (the 'Conversion' column of `requirements.md`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Class {
    /// `V·z` — fixed by `write` itself (header, `/ID`, `%%EOF`, xref layout).
    Writer,
    /// `V` — always fixed; the kind and the meaning do not change.
    Fix,
    /// `U` — removed with `Remove`.
    Remove,
    /// `P:<field>` — fixed only by the given field.
    Field(Field),
    /// `N` — not fixed.
    Cannot,
    /// Identification rules: closed by the claim of `write` (Principle (e)).
    Claim,
}

/// A row of the table of rules.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Entry {
    pub rule: Rule,
    pub class: Class,
    /// The task part that checks the rule (`P1`, `P3a`, …; for stubs, an open item).
    pub landing: &'static str,
    /// The row number of the table in `requirements.md`; 0 is a level stub.
    pub row: u8,
    /// An own rule with no pair in the veraPDF profile.
    pub own: bool,
}

/// Where the reason of each not-checked rule is tracked, by rule id: the row (T-line) of the
/// design of the task that set it. Never printed: the reason is a report text and names no
/// internal label, so the link lives here and `tests/pdfa_rules.rs` checks it.
#[doc(hidden)]
pub const NOT_CHECKED_LINKS: [(&str, &str); 10] = [
    ("pdfa2:6.4.3-2", "T16"),
    ("pdfa2:6.4.3-3", "T16"),
    ("pdfa3:6.4.3-2", "T16"),
    ("pdfa3:6.4.3-3", "T16"),
    ("pdfa1:6.8.2.1-1", "T138"),
    ("pdfa2:6.7.2.1-1", "T138"),
    ("pdfa3:6.7.2.1-1", "T138"),
    ("pdfa1:6.8.3.2-1", "T139"),
    ("pdfa2:6.7.3.2-1", "T139"),
    ("pdfa3:6.7.3.2-1", "T139"),
];

/// The table row by rule id.
pub fn entry(id: &str) -> Option<&'static Entry> {
    crate::RULES.iter().find(|entry| entry.rule.id == id)
}
