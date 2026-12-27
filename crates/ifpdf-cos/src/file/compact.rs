//! The collections of one open: sorted vectors reserved by a count already charged. A map node
//! or a vector per object would cost several times the entry itself.
use std::ops::Range;

use super::{Found, Kind, Located};

/// An entry of the section `section` of the chain, 0 the newest.
#[derive(Clone, Copy, Debug)]
pub(super) struct Line {
    pub(super) number: u32,
    pub(super) section: u32,
    pub(super) kind: Kind,
}

/// The entries of all sections by number, those of a number from the newest section.
///
/// One vector and not one per section: a dead stream asks for its `/Length` as its own section sees
/// it, and a search in each of many sections would make that a product of the two counts.
pub(super) struct History(Vec<Line>);

impl History {
    /// Of sections whose rows are already by number.
    pub(super) fn of(sections: impl Iterator<Item = Vec<Line>>) -> Self {
        let mut rows: Vec<Line> = Vec::new();
        for section in sections {
            if rows.is_empty() {
                rows = section;
            } else {
                rows.extend(section);
            }
        }
        let key = |row: &Line| (row.number, row.section);
        // A stable sort merges the sorted runs of the sections.
        if !rows.is_sorted_by_key(key) {
            rows.sort_by_key(key);
        }
        Self(rows)
    }

    pub(super) fn rows(&self) -> &[Line] {
        &self.0
    }

    /// The newest entry of each number, by ascending number.
    pub(super) fn newest(&self) -> impl Iterator<Item = (u32, Kind)> {
        self.0
            .chunk_by(|a, b| a.number == b.number)
            .filter_map(|versions| versions.first())
            .map(|row| (row.number, row.kind))
    }

    /// The entry of a number as the section `view` sees it together with the older ones.
    pub(super) fn lookup(&self, view: u32, number: u32) -> Option<Kind> {
        let at = self
            .0
            .partition_point(|row| (row.number, row.section) < (number, view));
        self.0
            .get(at)
            .filter(|row| row.number == number)
            .map(|row| row.kind)
    }

    /// The rows by section, those of a section by number.
    pub(super) fn into_sections(self) -> Vec<Line> {
        let mut rows = self.0;
        let key = |row: &Line| (row.section, row.number);
        if !rows.is_sorted_by_key(key) {
            rows.sort_unstable_by_key(key);
        }
        rows
    }
}

/// The bodies of an open by offset.
pub(super) struct FoundBodies(Vec<Found>);

impl FoundBodies {
    pub(super) fn of(mut bodies: Vec<Found>) -> Self {
        if !bodies.is_sorted_by_key(|body| body.offset) {
            bodies.sort_unstable_by_key(|body| body.offset);
        }
        Self(bodies)
    }

    fn place(&self, offset: usize) -> Option<usize> {
        self.0
            .binary_search_by_key(&offset, |body| body.offset)
            .ok()
    }

    pub(super) fn get(&self, offset: usize) -> Option<&Found> {
        self.0.get(self.place(offset)?).filter(|body| !body.gone)
    }

    pub(super) fn get_mut(&mut self, offset: usize) -> Option<&mut Found> {
        let place = self.place(offset)?;
        self.0.get_mut(place).filter(|body| !body.gone)
    }

    /// The body is no more: a removal would move all the later ones.
    pub(super) fn remove(&mut self, offset: usize) {
        if let Some(body) = self.get_mut(offset) {
            body.gone = true;
        }
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &Found> {
        self.0.iter().filter(|body| !body.gone)
    }

    /// The bodies `keep` names.
    pub(super) fn located(self, keep: impl Fn(&Found) -> bool) -> Places {
        let mut places = self
            .0
            .into_iter()
            .filter(|body| !body.gone && keep(body))
            .map(|body| Located {
                head: body.head,
                data: body.data,
            })
            .collect::<Vec<_>>();
        places.shrink_to_fit();
        if !places.is_sorted_by_key(|body| body.head.id.num) {
            places.sort_unstable_by_key(|body| body.head.id.num);
        }
        Places(places)
    }
}

/// The live direct bodies of an open file by number.
#[derive(Debug)]
pub(super) struct Places(Vec<Located>);

impl Places {
    pub(super) fn get(&self, number: u32) -> Option<&Located> {
        // The numbers differ, so a number is not after the place it has when none is missing
        // before it, and in most files it is there.
        let first = self.0.first()?.head.id.num;
        let last = number.checked_sub(first)? as usize;
        if let Some(body) = self.0.get(last)
            && body.head.id.num == number
        {
            return Some(body);
        }
        let before: Range<usize> = 0..last.min(self.0.len());
        let bodies = self.0.get(before)?;
        let place = bodies.binary_search_by_key(&number, |body| body.head.id.num);
        bodies.get(place.ok()?)
    }
}
