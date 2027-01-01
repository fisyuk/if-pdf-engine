//! Errors, warnings and parse limits.
use std::fmt;

use crate::object::ObjId;

/// A parse failure. For errors of [`crate::File::get`] and [`crate::File::decode`] `object` and
/// `offset` are always filled: a late failure points to the place.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Error {
    pub kind: ErrorKind,
    pub message: String,
    pub object: Option<ObjId>,
    pub offset: Option<usize>,
}

/// Kind of failure. `Limit` is only for the [`Limits`] limits and budgets; a file defect is
/// `Malformed`; an error in the call of an edit (page number out of range, a repeat, NaN, a bad
/// overlay) is `Argument`: the file is not to blame. `Output`: the place a save writes to failed or
/// stopped it ([`crate::Spool`]); the message is the system's, and the document is not to blame
/// either.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum ErrorKind {
    Malformed,
    Unsupported,
    Limit,
    Encrypted,
    Argument,
    Output,
}

impl ErrorKind {
    pub fn code(self) -> &'static str {
        match self {
            Self::Malformed => "pdf.malformed",
            Self::Unsupported => "pdf.unsupported",
            Self::Limit => "pdf.limit",
            Self::Encrypted => "pdf.encrypted",
            Self::Argument => "edit.argument",
            Self::Output => "output.write",
        }
    }
}

impl Error {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            object: None,
            offset: None,
        }
    }

    pub fn code(&self) -> &'static str {
        self.kind.code()
    }

    /// The refusal of a compressed object of an `/ObjStm` whose value is a single reference
    /// (§7.3.10 NOTE: only an object outside an object stream can consist solely of a reference).
    /// A reader that follows Ghostscript reads a key whose value is such an object as absent.
    pub fn is_single_reference(&self) -> bool {
        self.kind == ErrorKind::Malformed
            && self.message.starts_with(crate::objstm::SINGLE_REFERENCE)
    }

    pub(crate) fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// An error with a place: the object and the offset, if they are not set yet.
    pub(crate) fn at(mut self, object: Option<ObjId>, offset: usize) -> Self {
        if self.object.is_none() {
            self.object = object;
        }
        if self.offset.is_none() {
            self.offset = Some(offset);
        }
        self
    }

    pub(crate) fn offset(mut self, offset: usize) -> Self {
        if self.offset.is_none() {
            self.offset = Some(offset);
        }
        self
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code(), self.message)?;
        if let Some(object) = self.object {
            write!(formatter, " (object {} {})", object.num, object.r#gen)?;
        }
        if let Some(offset) = self.offset {
            write!(formatter, " (offset {offset})")?;
        }
        Ok(())
    }
}

impl std::error::Error for Error {}

pub(crate) fn malformed(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Malformed, message)
}

pub(crate) fn unsupported(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Unsupported, message)
}

pub(crate) fn limit(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Limit, message)
}

/// The longest quote of file bytes in the text of an error or warning.
const QUOTE: usize = 64;

/// File bytes for the text of an error or warning: up to 64 bytes as they are, longer — the first
/// 64 bytes, '…' and the full length. The text is copied at every lazy step of the model, and a
/// quote without a limit would multiply a name as long as the file by the number of calls. All
/// quotes of the file in texts go through this function. A control character is written byte by
/// byte as `#` and two hexadecimal digits ([`visible`]). A path has its sibling, [`quote_path`].
///
pub fn quote(bytes: &[u8]) -> String {
    quote_within(bytes, QUOTE)
}

/// The longest path in the text of an error or warning.
const PATH: usize = 1024;

/// A path or a URL for the text of an error or warning, as [`quote`], but up to 1,024 bytes: cut
/// at 64 it would not say which file is meant.
pub(crate) fn quote_path(bytes: &[u8]) -> String {
    quote_within(bytes, PATH)
}

/// `bytes` for a text, the first `longest` of them at most.
fn quote_within(bytes: &[u8], longest: usize) -> String {
    if bytes.len() <= longest {
        return visible(bytes);
    }
    // Do not cut in the middle of a UTF-8 character: back by at most 3 continuation bytes.
    let mut cut = longest;
    while cut > longest.saturating_sub(3) && bytes.get(cut).is_some_and(|byte| byte & 0xC0 == 0x80)
    {
        cut -= 1;
    }
    format!(
        "{}… ({} bytes)",
        visible(bytes.get(..cut).unwrap_or_default()),
        bytes.len()
    )
}

/// `bytes` as text on one line: a control character and the line ends U+2028, U+2029 are written
/// as names write their bytes, `#` and two hexadecimal digits a byte (ISO 32000-2 7.3.5).
fn visible(bytes: &[u8]) -> String {
    let hidden = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
    let text = String::from_utf8_lossy(bytes);
    if !text.contains(hidden) {
        return text.into_owned();
    }
    let mut out = String::with_capacity(text.len() + 8);
    for c in text.chars() {
        if hidden(c) {
            for byte in c.encode_utf8(&mut [0; 4]).bytes() {
                out.push_str(&format!("#{byte:02X}"));
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Case 2 of the four-case rule: the standard is violated, Ghostscript reads silently.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Warning {
    pub code: &'static str,
    pub text: String,
    pub object: Option<ObjId>,
    pub offset: Option<usize>,
}

impl Warning {
    pub(crate) fn new(code: &'static str, text: impl Into<String>) -> Self {
        Self {
            code,
            text: text.into(),
            object: None,
            offset: None,
        }
    }

    pub(crate) fn at(mut self, object: Option<ObjId>, offset: usize) -> Self {
        if self.object.is_none() {
            self.object = object;
        }
        if self.offset.is_none() {
            self.offset = Some(offset);
        }
        self
    }
}

impl fmt::Display for Warning {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code, self.text)?;
        if let Some(object) = self.object {
            write!(formatter, " (object {} {})", object.num, object.r#gen)?;
        }
        if let Some(offset) = self.offset {
            write!(formatter, " (offset {offset})")?;
        }
        Ok(())
    }
}

/// Parse limits. Defaults: a file up to 2 GiB (what the engine makes for an opened file is bounded
/// by 256 MiB and the length of the file, [`Limits::file_bytes`]), 8 388 607 entries in a section and in use,
/// 33 554 428 in a chain, 2 GiB for the index of them, 256 sections, nesting 64, 1 000 000 items of
/// an array or dictionary and as many in the whole value, structural decompression 1 GiB (the
/// index, the decompression and what is made are bounded by the length of the file too unless
/// [`Limits::by_length`] is off), a value cache of 4 000 000 items, the build of the model's
/// document view — 16 000 000 items of the objects read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    /// The largest file size, 2 GiB by default: of an input and of an output. Callers clamp to it: a
    /// larger default is a breaking change.
    ///
    /// The same field bounds what the engine makes for a document. An opened file has the lesser of
    /// this and 256 MiB + the length of the file there, so that a small file is not given 2 GiB; a
    /// caller that raises the field for an opened file and makes more than that sets
    /// [`Limits::by_length`] to `false`. A document made by the caller, without a file, has the
    /// value as given. Held against it are the edits: 64 bytes for each array item and dictionary
    /// pair of the changed objects with the data that is not the source's, and, apart from that, the
    /// strings, names and dictionary keys of the changed objects, which may take as much again as
    /// the source and the documents transferred from can hold; and the copied names and strings, the
    /// rewritten content, the converted images and the external stream files.
    ///
    /// A transfer raises the bound of the target, up to the value as given, by the room of each
    /// source ([`crate::Store::text_room`]): its length, its decompressed cross-reference and object
    /// streams (with `by_length` at most 64 MiB + 16 bytes per byte of it) and the text of its
    /// changes.
    ///
    /// The items that the changed objects may hold: [`Limits::edit_items`].
    pub file_bytes: usize,
    /// The largest number of entries in one section and of entries in use in the file.
    pub entries: usize,
    /// The largest number of entries of all sections of the chain.
    pub chain_entries: usize,
    /// The largest memory the cross-reference index may take on opening, as the engine reckons it.
    /// With [`Limits::by_length`] one open has the lesser of this and 128 MiB + 64 bytes per byte
    /// of the file, so a small file that claims millions of entries is refused before they are
    /// allocated; without it, this alone.
    pub index_bytes: usize,
    /// The largest number of sections — tables and streams, `/XRefStm` included.
    pub sections: usize,
    /// The largest nesting of arrays and dictionaries.
    pub depth: usize,
    /// The largest number of items of one array or pairs of one dictionary.
    pub items: usize,
    /// The largest sum of array items and dictionary pairs, inclusive: in one value of
    /// [`crate::File::get`] together with the stream dictionary, and in all values that
    /// [`crate::File::open`] parses whole (trailers, dictionaries of xref streams and `/ObjStm`,
    /// indirect `/Length`).
    pub value_items: usize,
    /// The sum of `value_items` of the values in the cache of [`crate::File::get`]; an error and a
    /// value without items weigh 1. Beyond it old entries are evicted in insertion order; 0 means
    /// no cache. 4 000 000 is about 130–300 MB: `Object` is 32 bytes, a dictionary pair 56 bytes, a
    /// name on the heap, and 4 bytes of index in a dictionary of 32 pairs or more.
    pub cache_items: usize,
    /// The sum of decompression of xref streams and `/ObjStm` on opening. With
    /// [`Limits::by_length`] one open has the lesser of this and 64 MiB + 16 bytes per byte of the
    /// file; without it, this alone.
    pub structural: usize,
    /// Whether one open is bounded by the length of the file too (default `true`): the
    /// cross-reference index by 128 MiB + 64 bytes per byte of the file, the decompression of xref
    /// streams and `/ObjStm` by 64 MiB + 16 bytes per byte, and what the engine makes for the file
    /// ([`Limits::file_bytes`]) by 256 MiB + its length. `false` lifts these three bounds, for a
    /// file the user has chosen to trust: they are then [`Limits::index_bytes`],
    /// [`Limits::structural`] and [`Limits::file_bytes`] only, so a file of a few kilobytes may
    /// take all of them. Every other limit stays. A save of the opened file is held to the same: a
    /// file saved this way may exceed the first two bounds itself and then opens only with `by_length`
    /// set to `false`.
    pub by_length: bool,
    /// The sum of `Parsed::items` of the logical reads of the model's document-view build
    /// (`ifpdf_model::Document::open`, `Document::new`, the view rebuild after an edit): the
    /// catalog, `/Info`, catalog values by reference, page tree nodes together with the direct
    /// pages and direct `/Resources` lying in them, values of the tree and of the boxes by
    /// reference. Every read counts, a repeat of one object included — from the cache, from the
    /// build's memory or with parsing — so the count does not depend on `cache_items`. Objects of
    /// leaf pages are not counted: the build parses each once and does not keep it. A string and a
    /// name weigh 1 item at any length.
    ///
    /// The limit bounds memory: the build keeps the objects read, except leaves, until its end, and
    /// the holders of direct values of the tree stay while the document lives, outside
    /// `cache_items`. The worst retained case at the default is about 16 million items (≈ 0.8 GB):
    /// 16 nodes of 990 000 items, each with its own direct `/Resources`. Items of `/Kids` and
    /// direct pages in `/Kids` grow with `entries`: raising `entries` may require raising
    /// `open_items` too.
    pub open_items: usize,
    /// The header window: `%PDF-` starts within the first `header_window` bytes of the file,
    /// otherwise the file is not a PDF. The standard does not limit the bytes before `%PDF-`
    /// (§7.5.2, note 1); the default 1 024 is the window of Acrobat (PDF Reference 1.6, Annex H.3,
    /// note 13).
    pub header_window: usize,
}

/// The structural decompression a file of any length has.
pub(crate) const STRUCTURAL_BASE: usize = 64 * 1024 * 1024;

/// What the engine may make for an opened file of any length.
pub(crate) const MADE_BASE: usize = 256 * 1024 * 1024;

impl Limits {
    /// The structural decompression of a file of `length` bytes: `base` and 16 bytes per byte, at
    /// most `structural`; without `by_length`, `structural`.
    pub(crate) fn structural_of(&self, base: usize, length: usize) -> usize {
        if !self.by_length {
            return self.structural;
        }
        let allowance = length.saturating_mul(16).saturating_add(base);
        allowance.min(self.structural)
    }

    /// The limits in force for an opened file of `length` bytes: `file_bytes` is at most
    /// [`MADE_BASE`] and the length; without `by_length`, as given.
    pub(crate) fn in_force(&self, length: usize) -> Limits {
        let mut limits = *self;
        if self.by_length {
            limits.file_bytes = self.file_bytes.min(MADE_BASE.saturating_add(length));
        }
        limits
    }
}

impl Limits {
    /// The array items and dictionary pairs that all changed objects of a document may hold: a
    /// 64th of [`Limits::file_bytes`].
    pub fn edit_items(&self) -> usize {
        self.file_bytes / crate::store::ITEM_BYTES
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            // ISO 32000-2, C.4 (informative) puts a file with a cross-reference table at no more than
            // 10^10 bytes, so the standard leaves the number open.
            file_bytes: 2 << 30,
            // Table C.1 of ISO 32000-1 names 8 388 607 indirect objects. The standard forbids no
            // more: the number is a choice.
            entries: 8_388_607,
            chain_entries: 33_554_428,
            index_bytes: 1 << 31,
            sections: 256,
            depth: 64,
            items: 1_000_000,
            value_items: 1_000_000,
            cache_items: 4_000_000,
            structural: 1 << 30,
            by_length: true,
            open_items: 16_000_000,
            header_window: 1024,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ErrorKind, Limits, quote};

    /// What may be made for an opened file follows its length, stays under the value as given and
    /// is lifted with `by_length`; nothing else changes.
    #[test]
    fn limits_in_force_follow_the_length() {
        let (kib, mib) = (1 << 10, 1 << 20);
        let given = |file_bytes: usize, by_length: bool| Limits {
            file_bytes,
            by_length,
            ..Limits::default()
        };
        let given_2_gib = 2 << 30;
        for (limits, length, made) in [
            (given(given_2_gib, true), kib, 256 * mib + kib),
            (given(given_2_gib, true), 600 * mib, 856 * mib),
            (given(given_2_gib, false), kib, given_2_gib),
            (given(100 * mib, true), kib, 100 * mib),
            (given(100 * mib, false), kib, 100 * mib),
        ] {
            let want = Limits {
                file_bytes: made,
                ..limits
            };
            assert_eq!(limits.in_force(length), want, "{length}");
        }
    }

    /// A message is one line whatever bytes the file has, and a text without control characters
    /// stays as it is. The digits are the UTF-8 bytes of the characters.
    #[test]
    fn a_quote_has_no_control_characters() {
        let shown = |text: &str| quote(text.as_bytes());
        assert_eq!(shown("a\nb\u{1b}[31m\u{7f}"), "a#0Ab#1B[31m#7F");
        assert_eq!(
            shown("a\u{85}b\u{2028}\u{2029}"),
            "a#C2#85b#E2#80#A8#E2#80#A9"
        );
        assert_eq!(shown("Краска #0A"), "Краска #0A");
        let long = format!("\n{}\u{1b}", "x".repeat(70));
        assert_eq!(shown(&long), format!("#0A{}… (72 bytes)", "x".repeat(63)));
    }

    /// An edit-call error has its own code; the former codes did not change.
    #[test]
    fn codes_of_error_kinds() {
        assert_eq!(ErrorKind::Argument.code(), "edit.argument");
        assert_eq!(ErrorKind::Malformed.code(), "pdf.malformed");
        assert_eq!(ErrorKind::Unsupported.code(), "pdf.unsupported");
        assert_eq!(ErrorKind::Limit.code(), "pdf.limit");
        assert_eq!(ErrorKind::Encrypted.code(), "pdf.encrypted");
        assert_eq!(ErrorKind::Output.code(), "output.write");
    }
}
