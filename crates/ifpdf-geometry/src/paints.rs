//! What a paint paints in: the inks of its parts (ISO 32000-2, 8.6.6.4, 8.6.6.5), by the rule of
//! `ifpdf-info`'s `inks` and [`ColorSpace::process_plane`], the interned lists and the records of
//! the coloured pattern cells. For the walks of this crate and of `ifpdf-text` only: nothing here
//! is documented.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_content::{
    Color, ColorSpace, FontKind, PROCESS_NAMES, Paint as Painted, PaintKind, Src, no_ink,
};
use ifpdf_model::{ObjId, Object, Value};

use crate::{Ink, Paint, PatternKind};

/// Names and tints; a tint `None`: it varies.
type Tinted = Vec<(Vec<u8>, Option<f32>)>;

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
            inks: PROCESS_NAMES
                .iter()
                .zip(tints)
                .map(|(name, tint)| (name.to_vec(), tint))
                .collect(),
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
            inks: vec![(b"All".to_vec(), at(0))],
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
                inks: vec![(name.as_bytes().to_vec(), at(0))],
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
                let ink = match space.process_plane(index) {
                    Some(plane) => PROCESS_NAMES
                        .get(plane)
                        .copied()
                        .unwrap_or_default()
                        .to_vec(),
                    None => name.as_bytes().to_vec(),
                };
                inks.push((ink, at(index)));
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
        self.inks.retain(|(name, _)| name == b"Black");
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

/// The inks `space` names and the [`weight`] of their names, before any is copied.
fn size(space: &ColorSpace) -> (u64, u64) {
    match space {
        ColorSpace::Separation { name, .. } => (1, weight(name.as_bytes())),
        ColorSpace::DeviceN { names, .. } => (
            names.len() as u64,
            names.iter().map(|name| weight(name.as_bytes())).sum(),
        ),
        ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => size(base),
        ColorSpace::Pattern { base: None } => (0, 0),
        _ => (PROCESS_NAMES.len() as u64, 0),
    }
}

/// The work of reading the inks of `color`: to charge before [`Part::of`].
pub fn read(color: &Color<'_>) -> Keep {
    let (inks, names) = match &color.pattern {
        Some(pattern) if !pattern.tiling => pattern
            .shading
            .as_ref()
            .map_or((0, 0), |(space, _)| size(space)),
        Some(pattern) if !pattern.uncolored => (0, 0),
        _ => size(&color.space),
    };
    Keep::Read { inks, names }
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
            Source::Space(space) => {
                let (inks, names) = size(space);
                Keep::Read { inks, names }
            }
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
    /// Work alone: the inks of a colour or of a list are read, whatever is kept of them.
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

/// The inks the paints of a pattern cell give, and the coloured patterns they paint with. What a
/// cell inside it paints is in the record of that cell alone, which a link reaches.
#[derive(Debug, Default)]
struct Cell {
    inks: BTreeSet<Vec<u8>>,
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
        keep: &mut dyn FnMut(Keep) -> Result<(), E>,
    ) -> Result<(), E> {
        for (name, _) in &part.found.inks {
            if !self.inks.contains(name) {
                let names = weight(name);
                keep(Keep::Ink { names })?;
                self.names = self.names.saturating_add(names);
                self.inks.insert(name.clone());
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

/// The key of an interned ink list: names and tint bits.
type InkKey = Vec<(Vec<u8>, Option<u32>)>;

/// The inks of a coloured pattern and whether one of its paints is converted.
pub type Union = (Arc<[Ink]>, bool);

/// The interned ink lists of a walk and the records of its coloured pattern cells.
#[derive(Debug, Default)]
pub struct Paints {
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
        let key: InkKey = found
            .iter()
            .map(|(name, tint)| (name.clone(), tint.map(f32::to_bits)))
            .collect();
        if let Some(list) = self.lists.get(&key) {
            return Ok(Arc::clone(list));
        }
        keep(Keep::List { inks, names })?;
        let list: Arc<[Ink]> = found
            .iter()
            .map(|(name, tint)| Ink {
                name: name.clone(),
                tint: *tint,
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
        Ok(Paint {
            inks: self.list(&part.found.inks, keep)?,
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
                cell.record(&part, keep)?;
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

    /// The inks of the coloured pattern `key`: those of its cell, nested patterns included;
    /// `None`: one of the cells is marked.
    pub fn union<E>(
        &mut self,
        key: ObjId,
        keep: &mut dyn FnMut(Keep) -> Result<(), E>,
    ) -> Result<Option<Union>, E> {
        let mut inks: BTreeSet<&[u8]> = BTreeSet::new();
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
            inks.extend(cell.inks.iter().map(Vec::as_slice));
            converted |= cell.converted;
            next.extend(cell.links.iter().filter(|link| seen.insert(**link)));
        }
        let found: Tinted = inks.into_iter().map(|name| (name.to_vec(), None)).collect();
        Ok(Some((self.list(&found, keep)?, converted)))
    }
}
