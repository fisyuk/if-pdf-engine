//! Report notes: warnings of the model and of the census as they are, and own ones (`info.value`,
//! `info.limit`); for a page — 'page N: …'; without repeats (code and text), a repair the
//! document's notes tell included, at most [`MAX`], then one `info.messages` — as `Notes` of
//! `separate`. The note of the call limit (one per call) stays beyond [`MAX`] too, and so do the
//! first note of a code and up to [`MAX`] notes of lost content ([`LOST`]).
use std::borrow::Cow;
use std::collections::BTreeSet;

use crate::Note;

/// At most this many notes in a report.
pub const MAX: usize = 100;

/// Content of the page is lost or cannot be read.
pub const LOST: &str = "info.content_lost";

#[derive(Default)]
pub struct Notes {
    kept: Vec<Note>,
    /// The codes of `kept`: harmless notes do not push out the first note of another code.
    codes: BTreeSet<&'static str>,
    /// The notes [`LOST`] of `kept`, which have a room of their own.
    lost: usize,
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
        let room = match code {
            crate::pages::LIMIT => true,
            LOST => self.lost < MAX,
            _ => self.kept.len() - self.lost < MAX || !self.codes.contains(code),
        };
        if room {
            self.codes.insert(code);
            self.lost += usize::from(code == LOST);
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
