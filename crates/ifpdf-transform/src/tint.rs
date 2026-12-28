//! The sizes of a new tint function: a table of two and more inputs gets a `/Size` for each
//! input (ISO 32000-2, 7.10.2), the least that keeps linear reading within [`BOUND`] of the
//! direct colour; at the node ceiling, the least that is not worse than the equal grid of
//! that ceiling. Errors are of a written component in units of 1/65,535.
use crate::mesh::de00;
use crate::spaces::Refused;
use crate::workers::pieces;

/// The written components of a colour (the model's first ones).
pub(crate) type Colour = [u16; 4];

/// The most nodes of a table.
pub(crate) const CEILING: usize = 1 << 20;
/// The largest error of a table that keeps the bound: half an 8-bit step.
const BOUND: f64 = 128.0;
/// Its part for the interpolation: [`rounded`] takes up to 16.
const INTERPOLATION: f64 = 112.0;
/// Lines along an input.
const LINES: usize = 48;
/// Points that check a table, up to 14 inputs.
const POINTS: usize = 4096;
/// Corner reads of all points together above that, and the fewest points.
const READS: usize = 1 << 26;
const FEWEST: usize = 256;
/// Steps of one search of the sizes.
const STEPS: usize = 1 << 20;
/// At the ceiling: the sum of errors allowed over the least reachable one.
const SLACK: f64 = 1.5;
/// Points of one piece of work of a thread.
const PIECE: usize = 64;
/// Reads of a node, and steps of a search, that cost as much as a colour.
const READS_PER_COLOUR: u64 = 64;
const STEPS_PER_COLOUR: u64 = 8;

/// The sizes an input can take: `1 + part`, where each part divides `steps`, so all of them lie on
/// one line of `steps + 1` points. The colour links are linear between nodes at multiples of 1/22
/// for a source of four components and 1/48 otherwise.
pub(crate) struct Lattice {
    steps: usize,
    parts: &'static [usize],
}

const FOUR: Lattice = Lattice {
    steps: 352,
    parts: &[1, 2, 4, 8, 11, 16, 22, 32, 44, 88, 176, 352],
};
const OTHER: Lattice = Lattice {
    steps: 384,
    parts: &[1, 2, 3, 4, 6, 8, 12, 16, 24, 32, 48, 64, 96, 128, 192, 384],
};

/// The lattice for an alternate of `components` components.
pub(crate) fn lattice(components: usize) -> &'static Lattice {
    match components {
        4 => &FOUR,
        _ => &OTHER,
    }
}

/// The place of a colour asked for: writes the inputs of colour `index`.
pub(crate) type At<'a> = &'a (dyn Fn(usize, &mut [f32]) + Sync);

/// The colours a table is made of.
pub(crate) trait Colours {
    /// The direct colours at `count` places.
    fn colours(&mut self, count: usize, at: At<'_>) -> Result<Vec<Colour>, Refused>;
    /// Lab of a colour read from a table.
    fn lab(&mut self, colour: [f64; 4]) -> Result<[f64; 3], Refused>;
    /// Counts work that is no colour, in colours, before it is done.
    fn charge(&mut self, colours: u64) -> Result<(), Refused>;
    fn threads(&self) -> usize {
        1
    }
}

/// A chosen table: the first input varies fastest.
#[derive(Debug)]
pub(crate) struct Table {
    pub size: Vec<u32>,
    pub data: Vec<Colour>,
    /// No sizes under the ceiling hold the bound, or the sizes were not checked
    /// (`transform.sampled`).
    pub ceiling: bool,
}

/// The nearest multiple of 32, a tie up; the 15 values beside 0 and beside 65,535 stay, so white
/// and a solid come only from themselves (D4).
pub(crate) fn rounded(v: u16) -> u16 {
    match v {
        16..=65519 => ((u32::from(v) + 16) / 32 * 32) as u16,
        _ => v,
    }
}

/// The generator of the lines and points (xorshift64): fixed, so that the choice is the same in
/// every run.
struct Random(u64);

impl Random {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }

    /// 0 (0.6), 1 (0.2) or random (0.2): the inks of a page are mostly absent or solid.
    fn ink(&mut self) -> f32 {
        let value = self.next();
        match self.next() {
            w if w < 0.6 => 0.0,
            w if w < 0.8 => 1.0,
            _ => value as f32,
        }
    }

    fn place(&mut self, inputs: usize, random: bool) -> Vec<f32> {
        (0..inputs)
            .map(|_| match random {
                true => self.next() as f32,
                false => self.ink(),
            })
            .collect()
    }
}

/// A grid whose nodes are computed when a point needs them.
struct Grid {
    size: Vec<usize>,
    strides: Vec<usize>,
    data: Vec<Colour>,
    known: Vec<bool>,
}

/// The inputs of the node `index` of a grid of `size`.
fn node(size: &[usize], index: usize, out: &mut [f32]) {
    let mut rest = index;
    for (slot, size) in out.iter_mut().zip(size) {
        *slot = ((rest % size) as f64 / size.saturating_sub(1).max(1) as f64) as f32;
        rest /= size;
    }
}

impl Grid {
    fn new(size: &[usize]) -> Grid {
        let mut nodes = 1usize;
        let strides = size
            .iter()
            .map(|size| {
                let stride = nodes;
                nodes = nodes.saturating_mul(*size);
                stride
            })
            .collect();
        Grid {
            size: size.to_vec(),
            strides,
            data: vec![[0; 4]; nodes],
            known: vec![false; nodes],
        }
    }

    /// The first corner of the cell of `place` and the stride and weight of each input.
    fn cell(&self, place: &[f32]) -> (usize, Vec<(usize, f64)>) {
        let mut base = 0;
        let steps = place
            .iter()
            .zip(self.size.iter().zip(&self.strides))
            .map(|(x, (size, stride))| {
                let u = f64::from(*x) * (size - 1) as f64;
                let cell = (u as usize).min(size.saturating_sub(2));
                base += cell * stride;
                (*stride, u - cell as f64)
            })
            .collect();
        (base, steps)
    }

    /// Every corner of a cell that has a weight.
    fn corners(at: usize, steps: &[(usize, f64)], note: &mut impl FnMut(usize)) {
        let Some(((stride, weight), rest)) = steps.split_last() else {
            return note(at);
        };
        if *weight < 1.0 {
            Self::corners(at, rest, note);
        }
        if *weight > 0.0 {
            Self::corners(at + stride, rest, note);
        }
    }

    /// Multilinear reading (`/Order 1`): linear along each input in turn.
    fn mixed(&self, at: usize, steps: &[(usize, f64)], node: fn(u16) -> u16) -> [f64; 4] {
        let Some(((stride, weight), rest)) = steps.split_last() else {
            let colour = self.data.get(at).copied().unwrap_or_default();
            return colour.map(|v| f64::from(node(v)));
        };
        if *weight <= 0.0 {
            return self.mixed(at, rest, node);
        }
        let high = self.mixed(at + stride, rest, node);
        if *weight >= 1.0 {
            return high;
        }
        let low = self.mixed(at, rest, node);
        std::array::from_fn(|i| {
            let (a, b) = (
                low.get(i).copied().unwrap_or(0.0),
                high.get(i).copied().unwrap_or(0.0),
            );
            a + (b - a) * weight
        })
    }

    /// Computes the nodes of `wanted` that are not known yet.
    fn compute(
        &mut self,
        source: &mut dyn Colours,
        wanted: impl Iterator<Item = usize>,
    ) -> Result<(), Refused> {
        let missing: Vec<usize> = wanted
            .filter(|at| self.known.get(*at) == Some(&false))
            .collect();
        let size = &self.size;
        let colours = source.colours(missing.len(), &|index, out| {
            node(size, missing.get(index).copied().unwrap_or(0), out);
        })?;
        for (at, colour) in missing.iter().zip(colours) {
            if let (Some(slot), Some(known)) = (self.data.get_mut(*at), self.known.get_mut(*at)) {
                *slot = colour;
                *known = true;
            }
        }
        Ok(())
    }

    /// The readings at `places`, nodes through `node` ([`rounded`] or as they are).
    fn read(
        &mut self,
        source: &mut dyn Colours,
        places: &[Vec<f32>],
        node: fn(u16) -> u16,
    ) -> Result<Vec<[f64; 4]>, Refused> {
        let corners = (places.len() as u64) << self.size.len();
        source.charge(corners / READS_PER_COLOUR)?;
        let threads = source.threads();
        let nodes = self.data.len();
        let mut wanted = vec![false; nodes];
        for place in places {
            let (base, steps) = self.cell(place);
            Self::corners(base, &steps, &mut |at| {
                if let Some(slot) = wanted.get_mut(at) {
                    *slot = true;
                }
            });
        }
        self.compute(
            source,
            (0..nodes).filter(|at| wanted.get(*at) == Some(&true)),
        )?;
        let grid = &*self;
        let read = pieces(
            threads,
            places.len(),
            PIECE,
            || (),
            |(), range| {
                places
                    .get(range)
                    .unwrap_or_default()
                    .iter()
                    .map(|place| {
                        let (base, steps) = grid.cell(place);
                        grid.mixed(base, &steps, node)
                    })
                    .collect::<Vec<_>>()
            },
        );
        Ok(read.into_iter().flatten().collect())
    }

    /// The whole grid, rounded, as the table.
    fn table(mut self, source: &mut dyn Colours, ceiling: bool) -> Result<Table, Refused> {
        self.compute(source, 0..self.data.len())?;
        for colour in &mut self.data {
            *colour = colour.map(rounded);
        }
        Ok(Table {
            size: self.size.iter().map(|size| *size as u32).collect(),
            data: self.data,
            ceiling,
        })
    }
}

/// Places with their direct colours.
struct Points {
    places: Vec<Vec<f32>>,
    colours: Vec<Colour>,
}

impl Points {
    fn new(source: &mut dyn Colours, places: Vec<Vec<f32>>) -> Result<Points, Refused> {
        let colours = source.colours(places.len(), &|index, out| {
            if let Some(place) = places.get(index) {
                out.copy_from_slice(place);
            }
        })?;
        Ok(Points { places, colours })
    }

    /// The largest component error of the readings.
    fn error(&self, read: &[[f64; 4]]) -> f64 {
        read.iter()
            .zip(&self.colours)
            .map(|(read, colour)| difference(read, &colour.map(f64::from)))
            .fold(0.0, f64::max)
    }

    /// The largest component error and the 99th percentile of ΔE00.
    fn judged(&self, source: &mut dyn Colours, read: &[[f64; 4]]) -> Result<(f64, f64), Refused> {
        source.charge(read.len() as u64 * 2)?;
        let mut far = Vec::with_capacity(read.len());
        for (read, colour) in read.iter().zip(&self.colours) {
            let want = source.lab(colour.map(f64::from))?;
            far.push(de00(source.lab(*read)?, want));
        }
        far.sort_by(f64::total_cmp);
        let at = (far.len().saturating_sub(1) as f64 * 0.99) as usize;
        Ok((self.error(read), far.get(at).copied().unwrap_or(0.0)))
    }
}

fn difference(a: &[f64; 4], b: &[f64; 4]) -> f64 {
    a.iter()
        .zip(b)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f64::max)
}

/// The errors of linear reading along each input at each size of the lattice (D2.2).
fn lines(
    source: &mut dyn Colours,
    inputs: usize,
    lattice: &Lattice,
    random: &mut Random,
) -> Result<Vec<Vec<f64>>, Refused> {
    let mut others = Vec::with_capacity(inputs * LINES);
    for _ in 0..inputs {
        for line in 0..LINES {
            let place = random.place(inputs, line % 3 == 0);
            others.push(match line {
                0 => vec![0.0; inputs],
                _ => place,
            });
        }
    }
    let points = lattice.steps + 1;
    let colours = source.colours(others.len() * points, &|index, out| {
        let line = index / points;
        if let Some(place) = others.get(line) {
            out.copy_from_slice(place);
        }
        if let Some(slot) = out.get_mut(line / LINES) {
            *slot = ((index % points) as f64 / lattice.steps as f64) as f32;
        }
    })?;
    let work = (colours.len() * lattice.parts.len()) as u64;
    source.charge(work / READS_PER_COLOUR)?;
    let mut errors = vec![vec![0f64; lattice.parts.len()]; inputs];
    for (line, colours) in colours.chunks(points).enumerate() {
        let Some(errors) = errors.get_mut(line / LINES) else {
            continue;
        };
        for (error, parts) in errors.iter_mut().zip(lattice.parts) {
            let width = lattice.steps / parts;
            for (at, colour) in colours.iter().enumerate() {
                let (low, weight) = (at / width * width, (at % width) as f64 / width as f64);
                if weight == 0.0 {
                    continue;
                }
                let (Some(a), Some(b)) = (colours.get(low), colours.get(low + width)) else {
                    continue;
                };
                for (channel, (a, b)) in colour.iter().zip(a.iter().zip(b)) {
                    let mixed = f64::from(*a) * (1.0 - weight) + f64::from(*b) * weight;
                    *error = error.max((mixed - f64::from(*channel)).abs());
                }
            }
        }
    }
    Ok(errors)
}

/// Sizes found by a search with their sum of errors.
#[derive(Clone, Debug, PartialEq)]
struct Sizes {
    sum: f64,
    nodes: usize,
    size: Vec<usize>,
}

/// The branch and bound over the sizes of the inputs (D2.3): with `limit`, the least product with
/// a sum of errors within it (of equal products the least sum); without, the least sum (of equal
/// sums the least product). At [`STEPS`] steps the best found so far stands.
struct Search<'a> {
    errors: &'a [Vec<f64>],
    parts: &'a [usize],
    ceiling: usize,
    /// The inputs, the widest range of errors first.
    order: Vec<usize>,
    /// The least sum of the inputs from a place of `order` on.
    rest: Vec<f64>,
    limit: Option<f64>,
    steps: usize,
    best: Option<Sizes>,
}

impl Search<'_> {
    fn run(
        source: &mut dyn Colours,
        errors: &[Vec<f64>],
        parts: &[usize],
        ceiling: usize,
        limit: Option<f64>,
    ) -> Result<Option<Sizes>, Refused> {
        let least = |i: usize| -> f64 {
            errors
                .get(i)
                .map_or(0.0, |e| e.iter().copied().fold(f64::MAX, f64::min))
        };
        let range = |i: usize| -> f64 {
            errors
                .get(i)
                .and_then(|e| e.first())
                .map_or(0.0, |first| first - least(i))
        };
        let mut order: Vec<usize> = (0..errors.len()).collect();
        order.sort_by(|a, b| range(*b).total_cmp(&range(*a)).then(a.cmp(b)));
        let mut rest = vec![0.0];
        let mut sum = 0.0;
        for input in order.iter().rev() {
            sum += least(*input);
            rest.push(sum);
        }
        rest.reverse();
        let mut search = Search {
            errors,
            parts,
            ceiling,
            order,
            rest,
            limit,
            steps: 0,
            best: None,
        };
        search.walk(0, 1, 0.0, &mut vec![0; errors.len()]);
        source.charge(search.steps as u64 / STEPS_PER_COLOUR)?;
        Ok(search.best)
    }

    fn better(&self, nodes: usize, sum: f64) -> bool {
        self.best.as_ref().is_none_or(|best| match self.limit {
            Some(_) => (nodes, sum) < (best.nodes, best.sum),
            None => (sum, nodes) < (best.sum, best.nodes),
        })
    }

    fn walk(&mut self, depth: usize, nodes: usize, sum: f64, pick: &mut Vec<usize>) {
        self.steps += 1;
        if self.steps > STEPS {
            return;
        }
        let Some(&input) = self.order.get(depth) else {
            if self.better(nodes, sum) {
                self.best = Some(Sizes {
                    sum,
                    nodes,
                    size: pick.clone(),
                });
            }
            return;
        };
        let left = self.order.len() - depth - 1;
        let least = self.rest.get(depth + 1).copied().unwrap_or(0.0);
        let (errors, parts) = (self.errors, self.parts);
        let errors = errors.get(input).map(Vec::as_slice).unwrap_or_default();
        for (parts, error) in parts.iter().zip(errors) {
            let here = nodes * (parts + 1);
            // Every input left takes two nodes at least.
            let all = here << left;
            if all > self.ceiling {
                break;
            }
            let sum = sum + error;
            let low = sum + least;
            let best = self.best.as_ref();
            match self.limit {
                Some(limit) => {
                    if best.is_some_and(|best| all > best.nodes) {
                        break;
                    }
                    if low > limit {
                        continue;
                    }
                }
                None if best.is_some_and(|best| low > best.sum) => continue,
                None => {}
            }
            if let Some(slot) = pick.get_mut(input) {
                *slot = parts + 1;
            }
            self.walk(depth + 1, here, sum, pick);
        }
    }
}

/// The largest number of nodes an input of an equal grid of `inputs` inputs under `ceiling` nodes.
pub(crate) fn equal(inputs: usize, ceiling: usize) -> usize {
    let fits = |m: usize| {
        (0..inputs)
            .try_fold(1usize, |all, _| all.checked_mul(m))
            .is_some_and(|all| all <= ceiling)
    };
    let mut m = 1;
    while m < ceiling && fits(m + 1) {
        m += 1;
    }
    m
}

/// The table of a function of two inputs or more with at most `ceiling` nodes (D2, D3).
pub(crate) fn choose(
    source: &mut dyn Colours,
    inputs: usize,
    lattice: &Lattice,
    ceiling: usize,
) -> Result<Table, Refused> {
    // Not even one input can take three nodes: nothing to choose.
    if (3usize << inputs.saturating_sub(1)) > ceiling {
        return Grid::new(&vec![2; inputs]).table(source, true);
    }
    // D2.1: small and nearly linear functions.
    if inputs <= 3 && 8usize.pow(inputs as u32) <= ceiling {
        let cells = 7usize.pow(inputs as u32);
        let middles = (0..cells)
            .map(|cell| {
                let mut rest = cell;
                (0..inputs)
                    .map(|_| {
                        let digit = rest % 7;
                        rest /= 7;
                        ((digit as f64 + 0.5) / 7.0) as f32
                    })
                    .collect()
            })
            .collect();
        let mut grid = Grid::new(&vec![8; inputs]);
        let middles = Points::new(source, middles)?;
        let read = grid.read(source, &middles.places, rounded)?;
        if middles.error(&read) <= BOUND {
            return grid.table(source, false);
        }
    }
    let mut random = Random(0x2545_f491_4f6c_dd1d);
    let errors = lines(source, inputs, lattice, &mut random)?;
    let count = (READS >> inputs).clamp(FEWEST, POINTS);
    let places = (0..count)
        .map(|point| random.place(inputs, point % 2 == 0))
        .collect();
    let points = Points::new(source, places)?;
    for limit in [INTERPOLATION, INTERPOLATION / 2.0, INTERPOLATION / 4.0] {
        let Some(found) = Search::run(source, &errors, lattice.parts, ceiling, Some(limit))? else {
            break;
        };
        let mut grid = Grid::new(&found.size);
        let read = grid.read(source, &points.places, rounded)?;
        if points.error(&read) <= BOUND {
            return grid.table(source, false);
        }
    }
    // D3: at the ceiling, the first candidate not worse than the equal grid.
    let least = Search::run(source, &errors, lattice.parts, ceiling, None)?;
    let near = match &least {
        Some(least) => {
            let limit = Some(least.sum * SLACK);
            Search::run(source, &errors, lattice.parts, ceiling, limit)?
        }
        None => None,
    };
    let mut today = Grid::new(&vec![equal(inputs, ceiling); inputs]);
    let read = today.read(source, &points.places, |v| v)?;
    let limit = points.judged(source, &read)?;
    for sizes in near.into_iter().chain(least) {
        let mut grid = Grid::new(&sizes.size);
        let read = grid.read(source, &points.places, rounded)?;
        let (error, far) = points.judged(source, &read)?;
        if error <= limit.0.max(BOUND) && far <= limit.1.max(0.1) {
            return grid.table(source, true);
        }
    }
    today.table(source, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Colours of a closure; `asked` counts them.
    struct Mock<F> {
        colour: F,
        asked: usize,
    }

    impl<F: Fn(&[f32]) -> f64> Colours for Mock<F> {
        fn colours(&mut self, count: usize, at: At<'_>) -> Result<Vec<Colour>, Refused> {
            self.asked += count;
            let mut place = vec![0f32; INPUTS.get()];
            Ok((0..count)
                .map(|index| {
                    at(index, &mut place);
                    [((self.colour)(&place) * 65535.0).round() as u16, 0, 0, 0]
                })
                .collect())
        }

        fn lab(&mut self, colour: [f64; 4]) -> Result<[f64; 3], Refused> {
            Ok([colour[0] / 655.35, 0.0, 0.0])
        }

        fn charge(&mut self, _: u64) -> Result<(), Refused> {
            Ok(())
        }
    }

    thread_local! {
        static INPUTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    fn chosen(
        inputs: usize,
        lattice: &Lattice,
        ceiling: usize,
        colour: impl Fn(&[f32]) -> f64,
    ) -> (Table, usize) {
        INPUTS.set(inputs);
        let mut mock = Mock { colour, asked: 0 };
        let table = choose(&mut mock, inputs, lattice, ceiling).expect("table");
        (table, mock.asked)
    }

    /// Up and down by one step of `knots` steps along each input: exact with nodes at the knots
    /// alone.
    fn zigzag(knots: f64) -> impl Fn(&[f32]) -> f64 {
        move |place| {
            let sum: f64 = place
                .iter()
                .map(|x| {
                    let step = f64::from(*x) * knots;
                    let part = step % 2.0;
                    if part > 1.0 { 2.0 - part } else { part }
                })
                .sum();
            sum / place.len() as f64
        }
    }

    /// D2.3: the branch and bound finds what a look at every combination finds.
    #[test]
    fn search_equals_every_combination() {
        let parts = FOUR.parts;
        let mut random = Random(7);
        let mut mock = Mock {
            colour: |_: &[f32]| 0.0,
            asked: 0,
        };
        for round in 0..200 {
            let inputs = 2 + round % 2;
            let ceiling = [1 << 10, 1 << 16][round / 2 % 2];
            let errors: Vec<Vec<f64>> = (0..inputs)
                .map(|_| {
                    let top = random.next() * 2000.0;
                    parts
                        .iter()
                        .map(|p| top * (0.5 + random.next()) / *p as f64)
                        .collect()
                })
                .collect();
            for limit in [Some(112.0), None] {
                let mut best: Option<(f64, f64)> = None;
                for pick in 0..parts.len().pow(inputs as u32) {
                    let mut rest = pick;
                    let (mut nodes, mut sum) = (1usize, 0.0);
                    for error in &errors {
                        nodes *= parts[rest % parts.len()] + 1;
                        sum += error[rest % parts.len()];
                        rest /= parts.len();
                    }
                    if nodes > ceiling || limit.is_some_and(|limit| sum > limit) {
                        continue;
                    }
                    let key = match limit {
                        Some(_) => (nodes as f64, sum),
                        None => (sum, nodes as f64),
                    };
                    if best.is_none_or(|best| key < best) {
                        best = Some(key);
                    }
                }
                let found = Search::run(&mut mock, &errors, parts, ceiling, limit)
                    .expect("search")
                    .map(|found| {
                        assert_eq!(found.size.iter().product::<usize>(), found.nodes);
                        match limit {
                            Some(_) => (found.nodes as f64, found.sum),
                            None => (found.sum, found.nodes as f64),
                        }
                    });
                // The sums are added in another order: equal but for the last bits.
                match (found, best) {
                    (None, None) => {}
                    (Some(a), Some(b)) => assert!(
                        (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6,
                        "{round} {limit:?}: {a:?} {b:?}"
                    ),
                    other => panic!("{round} {limit:?}: {other:?}"),
                }
            }
        }
    }

    /// D1: a source linear between multiples of 1/22 (four components) gets 23 nodes an input, one
    /// linear between multiples of 1/48 gets 49; each size is a divisor of the lattice plus one.
    #[test]
    fn sizes_are_of_the_lattice_of_the_source() {
        let (table, _) = chosen(4, lattice(4), CEILING, zigzag(22.0));
        assert_eq!((table.size, table.ceiling), (vec![23; 4], false));
        let (table, _) = chosen(3, lattice(3), CEILING, zigzag(48.0));
        assert_eq!((table.size, table.ceiling), (vec![49; 3], false));
        assert!(OTHER.parts.iter().all(|part| 384 % part == 0));
    }

    /// D3: sizes near the least sum of errors that read worse than the equal grid of the ceiling
    /// are not taken. The equal grid of 1,024 nodes has 10 an input, the knots of this function.
    #[test]
    fn ceiling_keeps_the_better_equal_grid() {
        let (table, _) = chosen(3, lattice(4), 1 << 10, zigzag(9.0));
        assert_eq!((table.size, table.ceiling), (vec![10; 3], true));
    }

    /// D2.1: a nearly linear function of two inputs is 8 × 8 after 64 nodes and 49 middles.
    #[test]
    fn nearly_linear_takes_113_colours() {
        let (table, asked) = chosen(2, lattice(4), CEILING, |x| {
            f64::from(x[0]) * 0.5 + f64::from(x[1]) * 0.25 + f64::from(x[0] * x[1]) * 0.01
        });
        assert_eq!((table.size, asked), (vec![8, 8], 113));
        assert!(!table.ceiling);
    }

    /// D4: nothing but 0 and 65,535 becomes 0 or 65,535, and no sample moves by more than 16.
    #[test]
    fn rounding_keeps_the_ends() {
        let values = [0, 1, 15, 16, 65519, 65520, 65534, 65535];
        let want = [0, 1, 15, 32, 65504, 65520, 65534, 65535];
        assert_eq!(values.map(rounded), want);
        for v in 0..=u16::MAX {
            assert!(rounded(v).abs_diff(v) <= 16, "{v}");
        }
    }
}
