//! Warnings and repairs of colour conversion: without repeats, not more than the limit of records
//! (beyond it — a count by code), without file strings.
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_model::Warning;

/// The code 'by the standard, gs differs', class C of `ifpdf-content`
/// ([`ifpdf_content::BY_STANDARD`]).
pub use ifpdf_content::BY_STANDARD;

/// The result of the page colour conversion.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Notes {
    /// `pdf.gs_reading`, `pdf.content`, `pdf.gs_limit`, [`BY_STANDARD`], `render.draft`,
    /// `render.profile`: a damaged profile of the options, once for each converter.
    pub warnings: Vec<Warning>,
    /// `pdf.gs_repair`: gs complaints (R11), the kind of a page refusal.
    pub repairs: Vec<Warning>,
    /// `pdf.gs_repair`: gs complaints drawn as gs draws them: never the kind of a page refusal.
    ///
    pub drawn: Vec<Warning>,
    /// Kinds that are not ready (`R5+`): drawing is skipped, the page is not ready.
    pub skipped: Vec<Warning>,
    /// Entries beyond the limit, by the code.
    pub dropped: BTreeMap<&'static str, u64>,
}

/// Where a record goes.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Bucket {
    Warning,
    Repair,
    Drawn,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Collector {
    notes: Notes,
    /// Already recorded: the text literal is not copied until the record is new (no allocations on
    /// a repeat).
    seen: BTreeSet<(Bucket, &'static str, Cow<'static, str>)>,
    limit: usize,
    /// The last note offered, repeats included, and the count of notes offered so far
    /// ([`crate::Converter::last_note`]).
    last: Option<(u64, &'static str, Cow<'static, str>)>,
}

impl Collector {
    pub(crate) fn new(limit: usize) -> Collector {
        Collector {
            notes: Notes::default(),
            seen: BTreeSet::new(),
            limit,
            last: None,
        }
    }

    pub(crate) fn last(&self) -> Option<(u64, &'static str, &str)> {
        self.last
            .as_ref()
            .map(|(count, code, text)| (*count, *code, text.as_ref()))
    }

    pub(crate) fn push(
        &mut self,
        bucket: Bucket,
        code: &'static str,
        text: impl Into<Cow<'static, str>>,
    ) {
        let key = (bucket, code, text.into());
        let count = self.last.as_ref().map_or(0, |(count, ..)| *count) + 1;
        // A repeat of the last note keeps its text: only the count moves.
        match &mut self.last {
            Some((last, last_code, last_text)) if *last_code == code && *last_text == key.2 => {
                *last = count;
            }
            last => *last = Some((count, code, key.2.clone())),
        }
        if self.seen.contains(&key) {
            return;
        }
        if self.seen.len() >= self.limit {
            *self.notes.dropped.entry(code).or_insert(0) += 1;
            return;
        }
        let warning = Warning {
            code,
            text: key.2.to_string(),
            object: None,
            offset: None,
        };
        self.seen.insert(key);
        match bucket {
            Bucket::Warning => self.notes.warnings.push(warning),
            Bucket::Repair => self.notes.repairs.push(warning),
            Bucket::Drawn => self.notes.drawn.push(warning),
        }
    }

    pub(crate) fn finish(self) -> Notes {
        self.notes
    }
}

#[cfg(test)]
mod tests {
    use super::{Bucket, Collector};

    /// A repeat of the last note counts without a new copy of its text; another text is kept.
    #[test]
    fn last_note_repeat_keeps_its_text() {
        let mut collector = Collector::new(8);
        collector.push(Bucket::Warning, "pdf.color", String::from("a note"));
        let first = collector.last().map(|(_, _, text)| text.as_ptr());
        collector.push(Bucket::Warning, "pdf.color", String::from("a note"));
        let (count, _, text) = collector.last().expect("the last note");
        assert_eq!(count, 2);
        assert_eq!(Some(text.as_ptr()), first, "the repeat copied the text");
        collector.push(Bucket::Warning, "pdf.color", String::from("another"));
        assert_eq!(collector.last(), Some((3, "pdf.color", "another")));
    }
}
