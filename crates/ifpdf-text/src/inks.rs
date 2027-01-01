//! What the runs paint in: the paints of a show from the graphics state of its operator, the
//! records of the pattern cells and the count of what is kept.
use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_content::{Color, ColorSpace, Font, FontKind, GState, Paint as Painted};
use ifpdf_geometry::Paint;
use ifpdf_geometry::paints::{Colour, Keep, Paints, Part, fills, plain, read, strokes, weight};
use ifpdf_model::{ObjId, Warning};

use crate::Run;

/// The units of an ink, of a link and of the kept start of a cell.
const ENTRY: u64 = 4;

/// The limit of the work, in limits of what is kept: 2^28 units at the default, about a second.
/// A million one-glyph shows, each in another colour of 32 inks, stay under it.
const WORK: u64 = 16;

/// A count of the paints passed its limit.
struct Over;

/// What the paints cost, in units: 4 for an ink or a link, 1 for each 16 bytes of a name.
struct Count {
    /// The units kept, against `limit`.
    units: u64,
    /// `Limits::geometry.points`.
    limit: u64,
    /// The units read, whatever is kept of them, against [`WORK`] times `limit`.
    work: u64,
}

impl Count {
    fn add(&mut self, units: u64) -> Result<(), Over> {
        self.units = self.units.saturating_add(units);
        if self.units > self.limit {
            return Err(Over);
        }
        Ok(())
    }

    fn work(&mut self, units: u64) -> Result<(), Over> {
        self.work = self.work.saturating_add(units);
        if self.worked() { Err(Over) } else { Ok(()) }
    }

    /// The work passed its limit.
    fn worked(&self) -> bool {
        self.work > self.limit.saturating_mul(WORK)
    }

    fn keep(&mut self, keep: Keep) -> Result<(), Over> {
        let units = |inks: u64, names: u64| inks.saturating_mul(ENTRY).saturating_add(names);
        self.add(match keep {
            Keep::List { inks, names } => units(inks, names),
            Keep::Ink { names } => units(1, names),
            Keep::Link => ENTRY,
            Keep::Read { inks, names } => {
                return self.work(units(inks, names).saturating_add(1));
            }
            // The inks and the links it reads as well: a record is read once per union.
            Keep::Visit { inks, names, links } => {
                units(inks.saturating_add(links), names).saturating_add(1)
            }
        })
    }
}

/// What a colour paints.
#[derive(Clone)]
struct Side {
    paint: Option<Paint>,
    /// The coloured pattern whose cell gives the inks after the walk.
    cell: Option<ObjId>,
    /// `false`: a `None` stands for inks not known.
    known: bool,
}

const UNKNOWN: Side = Side {
    paint: None,
    cell: None,
    known: false,
};

/// Two paints of interned lists are the same.
fn same(a: Option<&Paint>, b: Option<&Paint>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => {
            Arc::ptr_eq(&a.inks, &b.inks) && a.converted == b.converted && a.pattern == b.pattern
        }
        (None, None) => true,
        _ => false,
    }
}

impl Side {
    fn is(&self, other: &Side) -> bool {
        self.known == other.known
            && self.cell == other.cell
            && same(self.paint.as_ref(), other.paint.as_ref())
    }
}

/// The last colour of a side and what it paints (D6).
struct Last {
    colour: Colour,
    side: Side,
}

/// The colours a memo keeps: of the runs and of the starts of the cells, fill and stroke.
const RUN: usize = 0;
const START: usize = 2;

/// What of the state at the start of a cell its inks depend on (D5).
#[derive(Clone)]
struct Start {
    /// `None`: the colours are the painting's.
    sides: Option<[Side; 2]>,
    render: u8,
    font: Option<Arc<Font>>,
}

impl Start {
    fn is(&self, other: &Start) -> bool {
        let font = match (&self.font, &other.font) {
            (Some(a), Some(b)) => {
                Arc::ptr_eq(a, b) || a.object().is_some_and(|id| b.object() == Some(id))
            }
            (None, None) => true,
            _ => false,
        };
        let sides = match (&self.sides, &other.sides) {
            (Some([a, b]), Some([c, d])) => a.is(c) && b.is(d),
            (None, None) => true,
            _ => false,
        };
        font && sides && self.render == other.render
    }
}

/// A side of a paint event that a tiling pattern paints: what its cell starts with.
pub(crate) struct Painting {
    /// The colour of an uncoloured cell with an underlying space.
    colour: Option<Side>,
    start: Start,
}

/// The colours an uncoloured cell was painted in, united.
#[derive(Default)]
struct Merged {
    inks: Vec<(Vec<u8>, Option<f32>)>,
    at: BTreeMap<Vec<u8>, usize>,
    /// The inks with a tint: each has it in every colour so far.
    tinted: Vec<usize>,
    converted: bool,
}

impl Merged {
    fn add(&mut self, paint: Option<&Paint>, first: bool, count: &mut Count) -> Result<(), Over> {
        let inks = paint.map_or(&[][..], |paint| &paint.inks);
        count.keep(Keep::Read {
            inks: inks.len() as u64,
            names: inks.iter().map(|ink| weight(&ink.name)).sum(),
        })?;
        let mut tints: BTreeMap<&[u8], Option<f32>> = BTreeMap::new();
        for ink in paint.iter().flat_map(|paint| paint.inks.iter()) {
            let tint = tints.entry(&ink.name).or_insert(ink.tint);
            if *tint != ink.tint {
                *tint = None;
            }
        }
        let inks = &mut self.inks;
        self.tinted.retain(|at| {
            let Some((name, tint)) = inks.get_mut(*at) else {
                return false;
            };
            let stays = tints
                .get(name.as_slice())
                .is_some_and(|other| other == tint);
            if !stays {
                *tint = None;
            }
            stays
        });
        for ink in paint.iter().flat_map(|paint| paint.inks.iter()) {
            if self.at.contains_key(&ink.name) {
                continue;
            }
            count.keep(Keep::Ink {
                names: weight(&ink.name),
            })?;
            let tint = tints.get(ink.name.as_slice()).copied().flatten();
            let tint = tint.filter(|_| first);
            if tint.is_some() {
                self.tinted.push(self.inks.len());
            }
            self.at.insert(ink.name.clone(), self.inks.len());
            self.inks.push((ink.name.clone(), tint));
        }
        self.converted |= paint.is_some_and(|paint| paint.converted);
        Ok(())
    }
}

/// A pattern cell that ran.
struct Cell {
    /// `None`: it ran after the inks were given up.
    start: Option<Start>,
    /// The last colour of an uncoloured cell.
    colour: Option<Side>,
    /// Its colours, once there are two.
    merged: Option<Merged>,
}

/// The bytes of the record of a run of a cell.
pub(crate) const CELL: usize = size_of::<Cell>();

/// The paints of a page's runs.
pub(crate) struct Inks {
    paints: Paints,
    count: Count,
    /// The count passed its limit: no paint is computed from there.
    over: bool,
    /// The page mark (D5): nothing in a pattern cell and no coloured pattern is known.
    page: bool,
    /// A cell was painted once more and did not run, or ran under other streams.
    repeated: bool,
    /// The names of a coloured cell depend on the streams that paint it.
    borrowed: bool,
    last: [Option<Last>; 4],
    /// The parts a coloured pattern paints: the run, the stroke, the pattern.
    pending: Vec<(usize, bool, ObjId)>,
    /// The cells that ran, by [`Inks::cell`].
    cells: Vec<Cell>,
    /// The runs inside a cell: the run, the innermost cell.
    inside: Vec<(usize, usize)>,
}

/// The fill, the stroke and [`Run::paints_known`] of a run.
pub(crate) type Parts = (Option<Paint>, Option<Paint>, bool);

impl Inks {
    pub(crate) fn new(limit: u64) -> Inks {
        Inks {
            paints: Paints::default(),
            count: Count {
                units: 0,
                limit,
                work: 0,
            },
            over: false,
            page: false,
            repeated: false,
            borrowed: false,
            last: [const { None }; 4],
            pending: Vec::new(),
            cells: Vec::new(),
            inside: Vec::new(),
        }
    }

    /// The page mark: a cell runs where its inks are not those of its other paintings.
    pub(crate) fn doubt(&mut self) {
        self.page = true;
    }

    /// A coloured cell asked for a name its own resources and the page's do not have: another
    /// stream that paints it can give another one.
    pub(crate) fn borrow(&mut self) {
        self.borrowed = true;
    }

    fn give_up(&mut self) {
        self.over = true;
        self.page = true;
    }

    /// What `color` paints; the last one of its `slot` is given again while the colour is the same.
    fn side(&mut self, slot: usize, color: &Color<'_>) -> Result<Side, Over> {
        if let Some(Some(last)) = self.last.get(slot)
            && last.colour.is(color)
        {
            return Ok(last.side.clone());
        }
        let count = &mut self.count;
        count.keep(read(color))?;
        let side = match Part::of(color) {
            None => Side {
                known: true,
                ..UNKNOWN
            },
            Some(part) if part.inherits() => UNKNOWN,
            Some(part) => Side {
                paint: Some(self.paints.paint(&part, &mut |keep| count.keep(keep))?),
                cell: part.cell(),
                known: true,
            },
        };
        if let Some(colour) = Colour::of(color)
            && let Some(last) = self.last.get_mut(slot)
        {
            let side = side.clone();
            *last = Some(Last { colour, side });
        }
        Ok(side)
    }

    /// The parts of the run `run` of a show in `font` whose operator has the state `state`; `cell`
    /// is the innermost pattern cell around it.
    pub(crate) fn run(
        &mut self,
        run: usize,
        font: &Font,
        state: &GState<'_>,
        cell: Option<usize>,
    ) -> Parts {
        if self.over || font.kind == FontKind::Type3 {
            return (None, None, false);
        }
        self.inside.extend(cell.map(|cell| (run, cell)));
        let mode = state.text.render;
        let mut parts = [None, None];
        let mut known = true;
        let colours = [
            fills(mode).then_some(&state.fill),
            strokes(mode).then_some(&state.stroke),
        ];
        for (at, (part, colour)) in parts.iter_mut().zip(colours).enumerate() {
            let Some(colour) = colour else { continue };
            let Ok(side) = self.side(RUN + at, colour) else {
                self.give_up();
                return (None, None, false);
            };
            known &= side.known;
            self.pending
                .extend(side.cell.map(|cell| (run, at == 1, cell)));
            *part = side.paint;
        }
        let [fill, stroke] = parts;
        (fill, stroke, known)
    }

    /// A visible paint inside the coloured cell `cell`, the innermost one.
    pub(crate) fn in_cell(&mut self, paint: &Painted<'_>, cell: ObjId) {
        if self.page {
            return;
        }
        let count = &mut self.count;
        match self
            .paints
            .paint_in(cell, paint, &mut |keep| count.keep(keep))
        {
            Ok(true) => self.paints.mark(cell),
            Ok(false) => {}
            Err(Over) => self.give_up(),
        }
    }

    /// What the cell of `color` starts with; `None`: no tiling pattern, or nothing is computed any
    /// more.
    pub(crate) fn painting(&mut self, color: &Color<'_>) -> Option<Painting> {
        let pattern = color.pattern.as_ref().filter(|pattern| pattern.tiling)?;
        if self.page {
            return None;
        }
        let painted =
            pattern.uncolored && matches!(&*color.space, ColorSpace::Pattern { base: Some(_) });
        let state = &pattern.start;
        let mut found = || {
            let colour = painted.then(|| self.side(RUN, color)).transpose()?;
            let sides = match painted {
                true => None,
                false => Some([
                    self.side(START, &state.fill)?,
                    self.side(START + 1, &state.stroke)?,
                ]),
            };
            Ok::<_, Over>(Painting {
                colour,
                start: Start {
                    sides,
                    render: state.text.render,
                    font: state.text.font.clone(),
                },
            })
        };
        let found = found().ok();
        if found.is_none() {
            self.give_up();
        }
        found
    }

    /// The pattern `pattern` runs a cell for the first time: its index.
    pub(crate) fn cell(&mut self, painting: Option<&Painting>) -> usize {
        if !self.page {
            if painting.is_none() {
                // Without its start no later painting can be told from this one.
                self.page = true;
            } else if self.count.add(ENTRY).is_err() {
                self.give_up();
            }
        }
        let painting = painting.filter(|_| !self.page);
        self.cells.push(Cell {
            start: painting.map(|painting| painting.start.clone()),
            colour: painting.and_then(|painting| painting.colour.clone()),
            merged: None,
        });
        self.cells.len() - 1
    }

    /// A cell that ran is painted from other streams, which its names come from, and runs once more.
    /// The record of a cell is kept by its pattern, not by the run.
    pub(crate) fn rerun(&mut self) {
        self.repeated = true;
    }

    /// The cell `at` is painted once more and does not run (D5).
    pub(crate) fn again(&mut self, at: usize, painting: Option<&Painting>) {
        self.repeated = true;
        if self.page {
            return;
        }
        let Some(cell) = self.cells.get_mut(at) else {
            return;
        };
        let (Some(painting), Some(start)) = (painting, &cell.start) else {
            self.page = true;
            return;
        };
        if !start.is(&painting.start) {
            self.page = true;
            return;
        }
        let (Some(colour), Some(last)) = (&painting.colour, &mut cell.colour) else {
            return;
        };
        if last.is(colour) {
            return;
        }
        let count = &mut self.count;
        let merged = match &mut cell.merged {
            Some(merged) => Ok(merged),
            none => {
                let merged = none.insert(Merged::default());
                merged
                    .add(last.paint.as_ref(), true, count)
                    .map(|()| merged)
            }
        };
        let done = merged.and_then(|merged| merged.add(colour.paint.as_ref(), false, count));
        *last = colour.clone();
        if done.is_err() {
            self.give_up();
        }
    }

    /// After the walk, before a run moves: the inks of the coloured patterns, the united colours
    /// and the page mark into `runs`. `loops`: the page skipped a form or a cell inside itself, so
    /// a cell can have run without a part that a later painting has. One warning where the count
    /// passed its limit.
    pub(crate) fn finish(mut self, runs: &mut [Run], loops: bool) -> Option<Warning> {
        self.page |= self.repeated && (self.borrowed || loops);
        if !self.page && self.unions(runs).and_then(|()| self.merge(runs)).is_err() {
            self.give_up();
        }
        if self.page {
            for (run, stroke, _) in &self.pending {
                if let Some(run) = runs.get_mut(*run) {
                    *part(run, *stroke) = None;
                    run.paints_known = false;
                }
            }
            for (run, _) in &self.inside {
                if let Some(run) = runs.get_mut(*run) {
                    (run.fill, run.stroke, run.paints_known) = (None, None, false);
                }
            }
        }
        let limit = self.count.limit;
        let limit = match self.count.worked() {
            true => format!("the limit of their work, {WORK} times geometry.points of {limit}"),
            false => format!("the limit geometry.points of {limit}"),
        };
        self.over.then(|| Warning {
            code: "text.paints",
            text: format!(
                "the inks of the runs stopped at {limit}: runs after it, in pattern cells and in \
                 coloured patterns are without inks"
            ),
            object: None,
            offset: None,
        })
    }

    fn unions(&mut self, runs: &mut [Run]) -> Result<(), Over> {
        let mut resolved = BTreeMap::new();
        for (run, stroke, key) in &self.pending {
            let found = match resolved.get(key) {
                Some(found) => Option::clone(found),
                None => {
                    let count = &mut self.count;
                    let found = self.paints.union(*key, &mut |keep| count.keep(keep))?;
                    resolved.insert(*key, found.clone());
                    found
                }
            };
            let Some(run) = runs.get_mut(*run) else {
                continue;
            };
            let known = found.is_some();
            let part = part(run, *stroke);
            match (part.as_mut(), found) {
                (Some(paint), Some((inks, converted))) => {
                    paint.inks = inks;
                    paint.converted = converted;
                }
                _ => *part = None,
            }
            run.paints_known &= known;
        }
        Ok(())
    }

    fn merge(&mut self, runs: &mut [Run]) -> Result<(), Over> {
        let mut united = Vec::with_capacity(self.cells.len());
        for cell in &self.cells {
            let count = &mut self.count;
            united.push(match &cell.merged {
                Some(merged) => Some((
                    self.paints
                        .list(&merged.inks, &mut |keep| count.keep(keep))?,
                    merged.converted,
                )),
                None => None,
            });
        }
        for (run, cell) in &self.inside {
            let (Some(run), Some(Some((inks, converted)))) =
                (runs.get_mut(*run), united.get(*cell))
            else {
                continue;
            };
            let paint = plain(Arc::clone(inks), *converted);
            run.fill = fills(run.mode).then(|| paint.clone());
            run.stroke = strokes(run.mode).then_some(paint);
        }
        Ok(())
    }
}

fn part(run: &mut Run, stroke: bool) -> &mut Option<Paint> {
    if stroke {
        &mut run.stroke
    } else {
        &mut run.fill
    }
}
