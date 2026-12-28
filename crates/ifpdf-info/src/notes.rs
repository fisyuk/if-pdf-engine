//! Report notes: warnings of the model and of the census as they are, and own ones (`info.value`,
//! `info.limit`); for a page — 'page N: …'; without repeats (code and text), a repair the
//! document's notes tell included, at most [`MAX`], then one `info.messages` — as `Notes` of
//! `separate`. The note of the call limit (one per call) stays beyond [`MAX`] too.
use std::borrow::Cow;
use std::collections::BTreeSet;

use crate::Note;

/// At most this many notes in a report.
pub const MAX: usize = 100;

#[derive(Default)]
pub struct Notes {
    kept: Vec<Note>,
    more: usize,
    seen: BTreeSet<(Option<u32>, &'static str, String)>,
    /// Repair codes `pdf.repair_*` — before the selection of repeats and the limit.
    repairs: BTreeSet<&'static str>,
}

impl Notes {
    pub fn add(&mut self, page: Option<u32>, code: &'static str, text: &str) {
        if code.starts_with("pdf.repair_") {
            self.repairs.insert(code);
            // The text names no object, so a page's equal note tells nothing new.
            if page.is_some() && self.seen.contains(&(None, code, text.to_string())) {
                return;
            }
        }
        let text = match page {
            Some(number) => format!("page {number}: {text}"),
            None => text.to_string(),
        };
        if !self.seen.insert((page, code, text.clone())) {
            return;
        }
        // The call limit — one note per call: notes of pages before it do not push it out.
        if self.kept.len() < MAX || code == crate::pages::LIMIT {
            self.kept.push(Note {
                page,
                code: Cow::Borrowed(code),
                text,
            });
        } else {
            self.more += 1;
        }
    }

    /// Distinct repair codes in ascending order (`FileData::repairs`).
    pub fn repairs(&self) -> Vec<String> {
        self.repairs
            .iter()
            .map(|code| String::from(*code))
            .collect()
    }

    /// The notes of the page are over: a repeat is possible only inside the page.
    pub fn next_page(&mut self) {
        self.seen.retain(|(page, ..)| page.is_none());
    }

    pub fn finish(mut self) -> Vec<Note> {
        if self.more > 0 {
            self.kept.push(Note {
                page: None,
                code: Cow::Borrowed("info.messages"),
                text: format!("{} more notes are not shown", self.more),
            });
        }
        self.kept
    }
}
