//! What a paint paints in: the inks of its parts (ISO 32000-2, 8.6.6.4, 8.6.6.5), by the rule of
//! `ifpdf-info`'s `inks` and [`ColorSpace::process_plane`], the interned lists and the records of
//! the coloured pattern cells. For the walks of this crate and of `ifpdf-text` only: nothing here
//! is documented.
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, LazyLock, Weak};

use ifpdf_content::{
    Color, ColorSpace, FontKind, PROCESS_NAMES, Paint as Painted, PaintKind, Src, no_ink,
};
use ifpdf_model::{Name, ObjId, Object, Value};

use crate::{Ink, Paint, PatternKind};

/// The names of the process inks and `All`, one copy each: a name made at a paint would be one
/// more address of [`Names`].
static PROCESS: LazyLock<[Name; 4]> = LazyLock::new(|| PROCESS_NAMES.map(Name::new));
static ALL: LazyLock<Name> = LazyLock::new(|| Name::new(&b"All"[..]));

/// Names, which share the bytes of the colour space, and tints; a tint `None`: it varies.
type Tinted = Vec<(Name, Option<f32>)>;

/// The inks of a part before interning.
#[derive(Clone, Debug, Default, PartialEq)]
struct Found {
    inks: Tinted,
    converted: bool,
    /// The space, or the base of an Indexed space or an uncoloured tiling pattern, is a
    /// Separation.
    separation: bool,
    /// The part paints nothing (a Separation `None`).
    nothing: bool,
}

impl Found {
    fn process(tints: [Option<f32>; 4], converted: bool) -> Found {
        Found {
            inks: PROCESS.iter().cloned().zip(tints).collect(),
            converted,
            ..Found::default()
        }
    }

    /// Every tint `None`.
    fn varying(mut self) -> Found {
        for ink in &mut self.inks {
            ink.1 = None;
        }
        self
    }
}

fn tint(value: Option<&f64>) -> Option<f32> {
    value.map(|v| v.clamp(0.0, 1.0) as f32)
}

/// The inks of `space` at `components` (`None`: the tints vary).
fn of_space(space: &ColorSpace, components: Option<&[f64]>) -> Found {
    let at = |index: usize| match components {
        Some(values) => tint(values.get(index)),
        None => None,
    };
    match space {
        ColorSpace::Separation { .. } | ColorSpace::DeviceN { .. } if space.is_all() => Found {
            inks: vec![(ALL.clone(), at(0))],
            separation: matches!(space, ColorSpace::Separation { .. }),
            ..Found::default()
        },
        ColorSpace::Separation { name, cut, .. } => {
            if no_ink(name.as_bytes()) {
                if *cut {
                    // Drawn through its alternate with no plate of its own.
                    return Found::process([None; 4], true);
                }
                return Found {
                    nothing: true,
                    ..Found::default()
                };
            }
            Found {
                inks: vec![(name.clone(), at(0))],
                separation: true,
                ..Found::default()
            }
        }
        ColorSpace::DeviceN { names, .. } => {
            let mut inks = Vec::with_capacity(names.len());
            for (index, name) in names.iter().enumerate() {
                if no_ink(name.as_bytes()) && !space.cut_name(index) {
                    continue;
                }
                let process = space
                    .process_plane(index)
                    .and_then(|plane| PROCESS.get(plane));
                inks.push((process.unwrap_or(name).clone(), at(index)));
            }
            Found {
                inks,
                ..Found::default()
            }
        }
        ColorSpace::DeviceCMYK | ColorSpace::CalCMYK(_) => {
            Found::process([at(0), at(1), at(2), at(3)], false)
        }
        ColorSpace::DeviceGray => {
            let black = components
                .and_then(|values| values.first())
                .map(|g| 1.0 - g);
            Found::process(
                [Some(0.0), Some(0.0), Some(0.0), tint(black.as_ref())],
                false,
            )
            .only_black()
        }
        ColorSpace::Indexed {
            base,
            hival,
            lookup,
        } => {
            let looked = components
                .and_then(|values| values.first())
                .and_then(|index| looked_up(base, *hival, lookup, *index));
            of_space(base, looked.as_deref())
        }
        ColorSpace::Pattern { base: Some(base) } => of_space(base, components),
        ColorSpace::Pattern { base: None } => Found::default(),
        _ => Found::process([None; 4], true),
    }
}

impl Found {
    /// DeviceGray paints only `Black`.
    fn only_black(mut self) -> Found {
        self.inks.retain(|(name, _)| name.as_bytes() == b"Black");
        self
    }
}

/// The base components of entry `index` of an Indexed table given as a string; a stream table
/// gives `None` (the tints vary): the walk does not decode it.
fn looked_up(base: &ColorSpace, hival: u8, lookup: &Src, index: f64) -> Option<Vec<f64>> {
    let bytes = match lookup.object()? {
        Object::Str(bytes) => bytes.as_slice(),
        _ => return None,
    };
    let m = base.components();
    let at = (index.round().clamp(0.0, f64::from(hival)) as usize).checked_mul(m)?;
    // A short table reads its missing bytes as 0.
    Some(
        (0..m)
            .map(|k| {
                let byte = at.checked_add(k).and_then(|i| bytes.get(i)).copied();
                f64::from(byte.unwrap_or(0)) / 255.0
            })
            .collect(),
    )
}

/// The inks of a colour that is not a pattern, or of an uncoloured tiling pattern's base.
fn of_color(color: &Color<'_>) -> Found {
    of_space(&color.space, Some(&color.components))
}

/// The inks `space` names.
fn size(space: &ColorSpace) -> u64 {
    match space {
        ColorSpace::Separation { .. } => 1,
        ColorSpace::DeviceN { names, .. } => names.len() as u64,
        ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => size(base),
        ColorSpace::Pattern { base: None } => 0,
        _ => PROCESS_NAMES.len() as u64,
    }
}

/// The work of so many inks whose names are shared, not read.
fn shared(inks: u64) -> Keep {
    Keep::Read { inks, names: 0 }
}

/// The work of reading the inks of `color`: to charge before [`Part::of`], which shares their
/// names.
pub fn read(color: &Color<'_>) -> Keep {
    shared(match &color.pattern {
        Some(pattern) if !pattern.tiling => {
            pattern.shading.as_ref().map_or(0, |(space, _)| size(space))
        }
        Some(pattern) if !pattern.uncolored => 0,
        _ => size(&color.space),
    })
}

/// A colour that is not a pattern, to know it again.
#[derive(Clone, Debug)]
pub struct Colour {
    space: Arc<ColorSpace>,
    components: Arc<[f64]>,
}

impl Colour {
    /// `None`: a pattern.
    pub fn of(color: &Color<'_>) -> Option<Colour> {
        color.pattern.is_none().then(|| Colour {
            space: Arc::clone(&color.space),
            components: Arc::clone(&color.components),
        })
    }

    pub(crate) fn space(&self) -> &Arc<ColorSpace> {
        &self.space
    }

    pub(crate) fn components(&self) -> &[f64] {
        &self.components
    }

    /// `color` is the same colour: no pattern, equal components in the same space.
    pub fn is(&self, color: &Color<'_>) -> bool {
        // `g`, `rg` and `k` make a new space each time.
        let space = Arc::ptr_eq(&self.space, &color.space)
            || matches!(
                (&*self.space, &*color.space),
                (ColorSpace::DeviceGray, ColorSpace::DeviceGray)
                    | (ColorSpace::DeviceRGB, ColorSpace::DeviceRGB)
                    | (ColorSpace::DeviceCMYK, ColorSpace::DeviceCMYK)
            );
        color.pattern.is_none() && space && self.components == color.components
    }
}

/// What a side of a paint takes its inks from.
enum Source<'a, 'd> {
    Color(&'a Color<'d>),
    /// The space of an image or a shading: the tints vary.
    Space(&'a ColorSpace),
}

impl<'a, 'd> Source<'a, 'd> {
    /// The sides of a paint, fill and stroke. Text in a Type 3 font gives none: its glyph
    /// procedures paint (D11).
    fn of_paint(paint: &'a Painted<'d>) -> [Option<Source<'a, 'd>>; 2] {
        let state = paint.state;
        let (fill, stroke) = (Source::Color(&state.fill), Source::Color(&state.stroke));
        match &paint.kind {
            PaintKind::Path {
                fill: rule,
                stroke: stroked,
                ..
            } => [rule.map(|_| fill), stroked.then_some(stroke)],
            PaintKind::Text { font, glyphs } => {
                if font.kind == FontKind::Type3 || glyphs.is_empty() {
                    return [None, None];
                }
                let mode = state.text.render;
                [fills(mode).then_some(fill), strokes(mode).then_some(stroke)]
            }
            PaintKind::Image(image) if image.masks.stencil => [Some(fill), None],
            PaintKind::Image(image) => {
                let space = image.space.as_deref().unwrap_or(&ColorSpace::DeviceRGB);
                [Some(Source::Space(space)), None]
            }
            PaintKind::Shading { space, .. } => [Some(Source::Space(space)), None],
        }
    }

    fn read(&self) -> Keep {
        match self {
            Source::Color(color) => read(color),
            Source::Space(space) => shared(size(space)),
        }
    }

    fn part(&self) -> Option<Part> {
        match self {
            Source::Color(color) => Part::of(color),
            Source::Space(space) => Some(Part::plain(of_space(space, None).varying())),
        }
    }
}

/// What a part (fill or stroke) paints before interning.
#[derive(Debug)]
pub struct Part {
    found: Found,
    pattern: Option<PatternKind>,
    cell: Option<ObjId>,
    inherits: bool,
}

impl Part {
    fn plain(found: Found) -> Part {
        Part {
            found,
            pattern: None,
            cell: None,
            inherits: false,
        }
    }

    /// What a colour paints (D4, D15); `None`: nothing.
    pub fn of(color: &Color<'_>) -> Option<Part> {
        let part = match (&color.pattern, color.space.as_ref()) {
            (Some(pattern), space) if pattern.tiling && pattern.uncolored => Part {
                pattern: Some(PatternKind::Uncoloured),
                inherits: !matches!(space, ColorSpace::Pattern { base: Some(_) }),
                ..Part::plain(of_color(color))
            },
            (Some(pattern), _) if pattern.tiling => Part {
                pattern: Some(PatternKind::Coloured),
                cell: Some(pattern_key(&pattern.pattern)),
                ..Part::plain(Found::default())
            },
            (Some(pattern), _) => Part {
                pattern: Some(PatternKind::Shading),
                ..Part::plain(
                    pattern
                        .shading
                        .as_ref()
                        .map(|(space, _)| of_space(space, None).varying())
                        .unwrap_or_default(),
                )
            },
            (None, ColorSpace::Pattern { .. }) => return None,
            (None, _) => Part::plain(of_color(color)),
        };
        (!part.found.nothing).then_some(part)
    }

    /// The parts of a paint, fill and stroke ([`Source::of_paint`]).
    pub(crate) fn of_paint(paint: &Painted<'_>) -> [Option<Part>; 2] {
        Source::of_paint(paint).map(|source| source.and_then(|source| source.part()))
    }

    /// The key of the coloured tiling pattern that paints the part: its inks come from the cell,
    /// after the walk ([`Paints::union`]).
    pub fn cell(&self) -> Option<ObjId> {
        self.cell
    }

    /// An uncoloured pattern without an underlying space paints the part: the cell paints in the
    /// colours of the parent stream, and the part names no ink for it.
    pub fn inherits(&self) -> bool {
        self.inherits
    }

    pub(crate) fn separation(&self) -> bool {
        self.found.separation
    }
}

/// The rendering mode `mode` fills (ISO 32000-2, Table 104).
pub fn fills(mode: u8) -> bool {
    matches!(mode, 0 | 2 | 4 | 6)
}

/// The rendering mode `mode` strokes (ISO 32000-2, Table 104).
pub fn strokes(mode: u8) -> bool {
    matches!(mode, 1 | 2 | 5 | 6)
}

/// The key of a pattern or a pattern cell.
pub fn pattern_key(pattern: &Value) -> ObjId {
    pattern.id().unwrap_or_else(|| pattern.holder())
}

/// What is about to be kept, or done; the holder charges its own limit for it.
#[derive(Clone, Copy, Debug)]
pub enum Keep {
    /// A new interned list of so many inks, its names of so many 16 bytes together.
    List { inks: u64, names: u64 },
    /// A new ink of a cell's record.
    Ink { names: u64 },
    /// A new link of a cell's record to a coloured pattern.
    Link,
    /// Work alone: the inks of a colour or of a list are read, whatever is kept of them; `names`
    /// weighs the names whose bytes are read.
    Read { inks: u64, names: u64 },
    /// A union reads the record of a cell.
    Visit { inks: u64, names: u64, links: u64 },
}

/// A paint without a pattern.
pub fn plain(inks: Arc<[Ink]>, converted: bool) -> Paint {
    Paint {
        inks,
        converted,
        pattern: None,
    }
}

/// The units of 16 bytes in a name.
pub fn weight(name: &[u8]) -> u64 {
    name.len() as u64 / 16
}

/// The weight of the addresses of [`Names`] that is no reason to look for dead ones.
const ADDRESSES: u64 = 1 << 16;

/// The distinct names a walk met, each held once, with its number. A name is found by the address
/// of its shared bytes without reading it, so a paint costs the same at any length of a name; the
/// bytes are read once at each new address.
#[derive(Debug, Default)]
struct Names {
    /// The names by their numbers.
    names: Vec<Arc<[u8]>>,
    numbers: HashMap<Arc<[u8]>, u32>,
    /// The addresses met. The [`Weak`] keeps an address from being given to other bytes while it
    /// is here, and tells when the run has let the name go.
    addresses: HashMap<usize, (Weak<[u8]>, u32)>,
    /// The weight of `addresses`, 1 and the [`weight`] of the name for each, now and after the
    /// last drop of the dead ones.
    weight: u64,
    dropped: u64,
    /// The place of each number in the order of the names' bytes, as of the last union.
    ranks: Vec<u32>,
}

impl Names {
    fn name(&self, number: u32) -> &[u8] {
        self.names.get(number as usize).map_or(&[], |name| name)
    }

    /// The number of the name `bytes`, read whole.
    fn read(&mut self, bytes: &[u8], shared: impl FnOnce() -> Arc<[u8]>) -> u32 {
        if let Some(number) = self.numbers.get(bytes) {
            return *number;
        }
        let number = u32::try_from(self.names.len()).unwrap_or(u32::MAX);
        let held = shared();
        self.names.push(Arc::clone(&held));
        self.numbers.insert(held, number);
        number
    }

    /// The [`weight`] of `name` where [`Names::number`] reads its bytes, 0 at a known address.
    fn unread(&self, name: &Name) -> u64 {
        let bytes = name.as_bytes();
        match self.addresses.contains_key(&(bytes.as_ptr() as usize)) {
            true => 0,
            false => weight(bytes),
        }
    }

    /// The number of `name`, by its address.
    fn number(&mut self, name: &Name) -> u32 {
        let address = name.as_bytes().as_ptr() as usize;
        if let Some((_, number)) = self.addresses.get(&address) {
            return *number;
        }
        let number = self.read(name.as_bytes(), || name.shared());
        self.addresses
            .insert(address, (Arc::downgrade(&name.shared()), number));
        self.weight = self.weight.saturating_add(1 + weight(name.as_bytes()));
        // Not every space is kept by the run: that of an inline image's own dictionary is new at
        // every `BI`. A drop at the double weight costs no more than the insertions before it.
        if self.weight > self.dropped.saturating_mul(2).saturating_add(ADDRESSES) {
            self.drop_dead();
        }
        number
    }

    /// Lets go the addresses whose names the run has let go.
    fn drop_dead(&mut self) {
        let mut kept = 0u64;
        let names = &self.names;
        self.addresses.retain(|_, (held, number)| {
            let lives = held.strong_count() > 0;
            if lives {
                let name = names.get(*number as usize);
                kept = kept.saturating_add(1 + name.map_or(0, |name| weight(name)));
            }
            lives
        });
        self.weight = kept;
        self.dropped = kept;
    }

    /// Ranks the names by their bytes, if one was added since the last time.
    fn rank(&mut self) {
        if self.ranks.len() == self.names.len() {
            return;
        }
        let mut order: Vec<usize> = (0..self.names.len()).collect();
        order.sort_unstable_by_key(|number| self.names.get(*number));
        self.ranks = vec![0; order.len()];
        for (rank, number) in order.into_iter().enumerate() {
            if let Some(place) = self.ranks.get_mut(number) {
                *place = u32::try_from(rank).unwrap_or(u32::MAX);
            }
        }
    }
}

/// The inks the paints of a pattern cell give, and the coloured patterns they paint with. What a
/// cell inside it paints is in the record of that cell alone, which a link reaches.
#[derive(Debug, Default)]
struct Cell {
    /// The numbers of their names in [`Paints::names`].
    inks: BTreeSet<u32>,
    /// The [`weight`] of `inks`.
    names: u64,
    converted: bool,
    links: BTreeSet<ObjId>,
    /// A paint of the cell has inks its holder does not know.
    unknown: bool,
    /// The last colour of each side: what it paints is in the record.
    last: [Option<Colour>; 2],
}

impl Cell {
    fn record<E>(
        &mut self,
        part: &Part,
        known: &mut Names,
        keep: &mut dyn FnMut(Keep) -> Result<(), E>,
    ) -> Result<(), E> {
        for (name, _) in &part.found.inks {
            let names = known.unread(name);
            if names > 0 {
                keep(Keep::Read { inks: 0, names })?;
            }
            let number = known.number(name);
            if !self.inks.contains(&number) {
                let names = weight(name.as_bytes());
                keep(Keep::Ink { names })?;
                self.names = self.names.saturating_add(names);
                self.inks.insert(number);
            }
        }
        self.converted |= part.found.converted;
        if let Some(inner) = part.cell
            && !self.links.contains(&inner)
        {
            keep(Keep::Link)?;
            self.links.insert(inner);
        }
        Ok(())
    }
}

/// The key of an interned ink list: the numbers of its names and the tint bits.
type InkKey = Vec<(u32, Option<u32>)>;

/// The inks of a coloured pattern and whether one of its paints is converted.
pub type Union = (Arc<[Ink]>, bool);

/// The interned ink lists of a walk and the records of its coloured pattern cells.
#[derive(Debug, Default)]
pub struct Paints {
    names: Names,
    lists: BTreeMap<InkKey, Arc<[Ink]>>,
    cells: BTreeMap<ObjId, Cell>,
}

impl Paints {
    /// The interned list of `found`.
    pub fn list<E>(
        &mut self,
        found: &[(Vec<u8>, Option<f32>)],
        keep: &mut dyn FnMut(Keep) -> Result<(), E>,
    ) -> Result<Arc<[Ink]>, E> {
        let inks = found.len() as u64;
        let names = found.iter().map(|(name, _)| weight(name)).sum();
        keep(Keep::Read { inks, names })?;
        let key = found
            .iter()
            .map(|(name, tint)| {
                let number = self.names.read(name, || Arc::from(name.as_slice()));
                (number, tint.map(f32::to_bits))
            })
            .collect();
        self.interned(key, names, keep)
    }

    /// The interned list of `key`, whose names have the [`weight`] `names`.
    fn interned<E>(
        &mut self,
        key: InkKey,
        names: u64,
        keep: &mut dyn FnMut(Keep) -> Result<(), E>,
    ) -> Result<Arc<[Ink]>, E> {
        if let Some(list) = self.lists.get(&key) {
            return Ok(Arc::clone(list));
        }
        let inks = key.len() as u64;
        keep(Keep::List { inks, names })?;
        let list: Arc<[Ink]> = key
            .iter()
            .map(|(number, tint)| Ink {
                name: self.names.name(*number).to_vec(),
                tint: tint.map(f32::from_bits),
            })
            .collect();
        self.lists.insert(key, Arc::clone(&list));
        Ok(list)
    }

    /// The public paint of `part`.
    pub fn paint<E>(
        &mut self,
        part: &Part,
        keep: &mut dyn FnMut(Keep) -> Result<(), E>,
    ) -> Result<Paint, E> {
        let found = &part.found.inks;
        let inks = found.len() as u64;
        let names = found.iter().map(|(name, _)| self.names.unread(name)).sum();
        keep(Keep::Read { inks, names })?;
        let key = found
            .iter()
            .map(|(name, tint)| (self.names.number(name), tint.map(f32::to_bits)))
            .collect();
        let names = found.iter().map(|(name, _)| weight(name.as_bytes())).sum();
        Ok(Paint {
            inks: self.interned(key, names, keep)?,
            converted: part.found.converted,
            pattern: part.pattern,
        })
    }

    /// The record of the coloured cell `key`, which runs inside the coloured cell `around`;
    /// `false`: it was there. For a holder that runs a cell once: the link holds what the run
    /// paints, also where no part of a paint names the cell ([`Part::cell`]).
    pub(crate) fn enter(&mut self, key: ObjId, around: Option<ObjId>) -> bool {
        if self.cells.contains_key(&key) {
            return false;
        }
        self.cells.insert(key, Cell::default());
        if let Some(around) = around {
            self.cells.entry(around).or_default().links.insert(key);
        }
        true
    }

    /// A visible paint inside the coloured cell `key`, the innermost one: its inks go to the
    /// record of that cell. The cells around it reach them by their links: a coloured cell runs
    /// for a paint, and a visible paint puts its pattern into the record of the cell it is in.
    /// `true`: the inks of a side are not known here ([`Part::inherits`], text in a Type 3 font).
    pub fn paint_in<E>(
        &mut self,
        key: ObjId,
        paint: &Painted<'_>,
        keep: &mut dyn FnMut(Keep) -> Result<(), E>,
    ) -> Result<bool, E> {
        let mut unknown = matches!(&paint.kind, PaintKind::Text { font, glyphs }
            if font.kind == FontKind::Type3 && !glyphs.is_empty());
        let cell = self.cells.entry(key).or_default();
        for (at, source) in Source::of_paint(paint).iter().enumerate() {
            let Some(source) = source else { continue };
            let colour = match source {
                Source::Color(color) => Some(*color),
                Source::Space(_) => None,
            };
            let last = cell.last.get(at).and_then(Option::as_ref);
            if colour.is_some_and(|colour| last.is_some_and(|last| last.is(colour))) {
                continue;
            }
            keep(source.read())?;
            if let Some(part) = source.part() {
                unknown |= part.inherits;
                cell.record(&part, &mut self.names, keep)?;
            }
            if let Some(colour) = colour.and_then(Colour::of)
                && let Some(last) = cell.last.get_mut(at)
            {
                *last = Some(colour);
            }
        }
        Ok(unknown)
    }

    /// The cell `key` has a paint whose inks are not known.
    pub fn mark(&mut self, key: ObjId) {
        self.cells.entry(key).or_default().unknown = true;
    }

    /// The inks of the coloured pattern `key`: those of its cell, nested patterns included, in the
    /// order of the bytes of their names; `None`: one of the cells is marked.
    pub fn union<E>(
        &mut self,
        key: ObjId,
        keep: &mut dyn FnMut(Keep) -> Result<(), E>,
    ) -> Result<Option<Union>, E> {
        let mut inks: BTreeSet<u32> = BTreeSet::new();
        let mut converted = false;
        let mut seen = BTreeSet::from([key]);
        let mut next = vec![key];
        while let Some(at) = next.pop() {
            let Some(cell) = self.cells.get(&at) else {
                continue;
            };
            keep(Keep::Visit {
                inks: cell.inks.len() as u64,
                names: cell.names,
                links: cell.links.len() as u64,
            })?;
            if cell.unknown {
                return Ok(None);
            }
            inks.extend(&cell.inks);
            converted |= cell.converted;
            next.extend(cell.links.iter().filter(|link| seen.insert(**link)));
        }
        self.names.rank();
        let mut inks: Vec<u32> = inks.into_iter().collect();
        inks.sort_unstable_by_key(|number| self.names.ranks.get(*number as usize));
        let names = inks
            .iter()
            .map(|number| weight(self.names.name(*number)))
            .sum();
        // Sorted by rank: no name is read.
        keep(shared(inks.len() as u64))?;
        let key = inks.into_iter().map(|number| (number, None)).collect();
        Ok(Some((self.interned(key, names, keep)?, converted)))
    }
}

#[cfg(test)]
mod tests {
    use ifpdf_content::{Flow, Interpreter, Sink};
    use ifpdf_model::{Bytes, Document, Limits};

    use super::*;

    /// The names of the page, of one length.
    const LONG: usize = 60_000;

    fn long(last: char) -> String {
        format!("{}{last}", "n".repeat(LONG - 1))
    }

    /// One [`Paints`] over the paints of a page, with what it holds after each of them.
    #[derive(Default)]
    struct Holder {
        paints: Paints,
        /// The numbers and the addresses.
        held: Vec<(usize, usize)>,
        /// The addresses of the name `a` at the last paint of the page's own content.
        twice: usize,
    }

    impl Sink for Holder {
        fn paint(&mut self, paint: &Painted<'_>) -> Flow {
            let space = match &paint.kind {
                PaintKind::Image(image) => image.space.as_deref(),
                _ => Some(&*paint.state.fill.space),
            };
            let [part, _] = Part::of_paint(paint);
            let part = part.expect("a painted part");
            if let Some(ColorSpace::Separation { name, .. }) = space {
                let shared = part.found.inks.iter().all(|(ink, _)| ink.shares(name));
                assert!(shared, "a copy of the name of a space");
            }
            let made = self
                .paints
                .paint(&part, &mut |_| Ok::<(), ()>(()))
                .expect("no refusal");
            let names = &mut self.paints.names;
            for ((name, _), ink) in part.found.inks.iter().zip(&*made.inks) {
                assert!(ink.name == name.as_bytes(), "the name of another ink");
                let number = names.number(name);
                assert!(names.name(number) == name.as_bytes(), "another number");
            }
            self.held.push((names.names.len(), names.addresses.len()));
            if !matches!(paint.kind, PaintKind::Image(_)) {
                let number = names.numbers.get(long('a').as_bytes());
                let same = |at: &&(Weak<[u8]>, u32)| Some(&at.1) == number;
                self.twice = names.addresses.values().filter(same).count();
            }
            Flow::Continue
        }

        fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    }

    /// 100 rounds of six fills: `g`, `k`, `rg`, a DeviceN of `Cyan` and `X`, two Separation objects
    /// with the name `a`. Then a form 100 times: two inline images, each in a Separation of its own
    /// dictionary, of the name `a` and of another as long.
    fn page() -> Document {
        let stream = |dict: &str, content: &str| {
            let length = content.len();
            format!("<< {dict} /Length {length} >>\nstream\n{content}\nendstream").into_bytes()
        };
        let tint = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>";
        let space = |last: char| format!("[/Separation /{} /DeviceCMYK {tint}]", long(last));
        let fill = "0 0 9 9 re f";
        let round = format!(
            "0 g {fill} 0 0 0 1 k {fill} 1 0 0 rg {fill} /N cs 1 1 scn {fill} \
             /A cs 1 scn {fill} /B cs 1 scn {fill}\n"
        );
        let content = format!("{}{}", round.repeat(100), "/I Do\n".repeat(100));
        let image = |last: char| {
            let space = space(last);
            format!("q 9 0 0 9 0 0 cm BI /W 1 /H 1 /BPC 8 /CS {space} ID x EI Q\n")
        };
        let objects = [
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 99 99] /Contents 4 0 R /Resources << \
              /ColorSpace << /N [/DeviceN [/Cyan /X] /DeviceCMYK 5 0 R] /A 6 0 R /B 7 0 R >> \
              /XObject << /I 8 0 R >> >> >>"
                .to_vec(),
            stream("", &content),
            stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                "{ 0 0 }",
            ),
            space('a').into_bytes(),
            space('a').into_bytes(),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 99 99]",
                &format!("{}{}", image('a'), image('b')),
            ),
        ];
        let bytes = ifpdf_cos::testing::document(&objects);
        Document::open(Bytes::from(bytes), &Limits::default()).expect("a document")
    }

    /// A name has one number, found at an address met before without a copy or a reading, and the
    /// addresses of names the run has let go do not add up.
    #[test]
    fn names_are_found_by_their_addresses() {
        let doc = page();
        let page = doc.page(1).expect("page 1").expect("page");
        let mut interpreter = Interpreter::with_layers(
            &doc,
            doc.layers_ignored(),
            ifpdf_content::Options::default(),
        );
        interpreter.set_gs_reading(true);
        interpreter.set_viewer_appearances(true);
        let mut holder = Holder::default();
        interpreter.run(&page, &mut holder).expect("a run");
        let held = &holder.held;
        assert_eq!(held.len(), 6 * 100 + 2 * 100);
        // Four process names, `X` and `a`, which has two addresses.
        assert_eq!(held[5], (6, 7), "after round 1");
        assert_eq!(held[599], held[5], "after round 100");
        assert_eq!(holder.twice, 2, "the addresses of one name");
        // The other name of the images is the one new number.
        assert_eq!(held[799].0, 7);
        let most = held.iter().map(|(_, addresses)| *addresses).max();
        assert!(most < Some(40), "{most:?} addresses");
    }
}
