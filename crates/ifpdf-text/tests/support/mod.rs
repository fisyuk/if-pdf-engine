//
//
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_geometry::{Kind, Object};
use ifpdf_text::{FontKind, PageText, Paint, PatternKind};

/// A side of an entry.
#[derive(Clone, Debug, PartialEq)]
enum Side {
    Nothing,
    Known(Paint),
    /// A run whose inks are not known.
    Unknown,
}

/// The fill and the stroke of an object or of a run. A fill apart from its stroke, as a tiling
/// pattern paints it in modes 2 and 6, is followed by the entry of the stroke.
type Entry = [Side; 2];

/// The differences of D2, by what they look like in the answer.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Differences {
    /// A coloured pattern with fewer inks: a layer hides a paint of the cell.
    pub fewer: usize,
    /// A coloured pattern with more inks: the cell repeats under another colour.
    pub more: usize,
    /// A coloured pattern not known.
    pub coloured: usize,
    /// An uncoloured pattern not known: no underlying space.
    pub uncoloured: usize,
}

fn tiling(side: &Side) -> bool {
    matches!(side, Side::Known(paint)
        if matches!(paint.pattern, Some(PatternKind::Coloured | PatternKind::Uncoloured)))
}

fn push(list: &mut Vec<Entry>, entry: Entry) {
    if entry == [Side::Nothing, Side::Nothing] || list.last() == Some(&entry) {
        return;
    }
    list.push(entry);
    // The pair of a show of several batches.
    if let [.., a, b, c, d] = list.as_slice()
        && a == c
        && b == d
        && a[1] == Side::Nothing
        && b[0] == Side::Nothing
        && (tiling(&a[0]) || a[0] == Side::Unknown)
    {
        list.truncate(list.len() - 2);
    }
}

fn of_objects(objects: &[Object]) -> Vec<Entry> {
    let mut list = Vec::new();
    for object in objects {
        if object.kind == Kind::Text && object.visible && !object.in_glyph {
            let side = |paint: &Option<Paint>| paint.clone().map_or(Side::Nothing, Side::Known);
            push(&mut list, [side(&object.fill), side(&object.stroke)]);
        }
    }
    list
}

fn of_runs(text: &PageText) -> Vec<Entry> {
    let mut list = Vec::new();
    for run in &text.runs {
        if run.pattern.is_some() || text.fonts[run.font].kind == FontKind::Type3 {
            continue;
        }
        let side = |paint: &Option<Paint>, modes: [u8; 4]| match paint {
            Some(paint) => Side::Known(paint.clone()),
            None if !run.paints_known && modes.contains(&run.mode) => Side::Unknown,
            None => Side::Nothing,
        };
        let [fill, stroke] = [
            side(&run.fill, [0, 2, 4, 6]),
            side(&run.stroke, [1, 2, 5, 6]),
        ];
        if matches!(run.mode, 2 | 6) && (tiling(&fill) || fill == Side::Unknown) {
            push(&mut list, [fill, Side::Nothing]);
            push(&mut list, [Side::Nothing, stroke]);
        } else {
            push(&mut list, [fill, stroke]);
        }
    }
    list
}

/// A side of a run against that of an object: `None`: a difference that is none of D2.
fn meets(run: &Side, object: &Side) -> Option<Differences> {
    let mut found = Differences::default();
    match (run, object) {
        (Side::Unknown, Side::Known(paint)) => match paint.pattern {
            Some(PatternKind::Coloured) => found.coloured = 1,
            Some(PatternKind::Uncoloured) => found.uncoloured = 1,
            _ => return None,
        },
        (Side::Known(a), Side::Known(b)) if a != b => {
            let coloured = Some(PatternKind::Coloured);
            if a.pattern != coloured || b.pattern != coloured {
                return None;
            }
            let names = |paint: &Paint| -> BTreeSet<Vec<u8>> {
                paint.inks.iter().map(|ink| ink.name.clone()).collect()
            };
            let (mine, theirs) = (names(a), names(b));
            if mine.is_subset(&theirs) && a.converted <= b.converted {
                found.fewer = 1;
            } else if theirs.is_subset(&mine) && b.converted <= a.converted {
                found.more = 1;
            } else {
                return None;
            }
        }
        _ if run != object => return None,
        _ => {}
    }
    Some(found)
}

impl Differences {
    fn and(self, other: Differences) -> Differences {
        Differences {
            fewer: self.fewer + other.fewer,
            more: self.more + other.more,
            coloured: self.coloured + other.coloured,
            uncoloured: self.uncoloured + other.uncoloured,
        }
    }
}

/// The runs outside pattern cells and Type 3 fonts against the text objects that show, both in
/// order; `Err`: a difference that is none of D2.
pub fn compare(text: &PageText, objects: &[Object]) -> Result<Differences, String> {
    let (runs, objects) = (of_runs(text), of_objects(objects));
    let one = |run: &Entry, at: usize| -> Option<Differences> {
        let object = objects.get(at)?;
        Some(meets(&run[0], &object[0])?.and(meets(&run[1], &object[1])?))
    };
    // The objects the runs so far can stand for: a part not known is one entry or more, so there
    // can be several ways.
    let mut ways = BTreeMap::from([(0, Differences::default())]);
    let mut left = runs.as_slice();
    while let [run, rest @ ..] = left {
        // The stroke apart from a fill not known repeats with it.
        let pair = rest
            .first()
            .filter(|next| run[0] == Side::Unknown && next[0] == Side::Nothing);
        let mut next = BTreeMap::new();
        for (at, found) in &ways {
            let (mut at, mut found) = (*at, *found);
            while let Some(more) = one(run, at) {
                (at, found) = (at + 1, found.and(more));
                if let Some(pair) = pair {
                    let Some(more) = one(pair, at) else { break };
                    (at, found) = (at + 1, found.and(more));
                }
                next.entry(at).or_insert(found);
                if !run.contains(&Side::Unknown) {
                    break;
                }
            }
        }
        left = if pair.is_some() { &rest[1..] } else { rest };
        if next.is_empty() {
            let at = ways.keys().next_back().copied().unwrap_or_default();
            return Err(format!(
                "entry {at} of {} objects: {run:?} against {:?}",
                objects.len(),
                objects.get(at)
            ));
        }
        ways = next;
    }
    ways.get(&objects.len())
        .copied()
        .ok_or_else(|| format!("{} objects: the last ones without a run", objects.len()))
}
