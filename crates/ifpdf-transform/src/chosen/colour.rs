//! Colours that an operator sets in the stream, for the paths, shows and image masks of a list: a
//! setting is converted in place if all that it paints is to change, and all in one colour.
//!
use std::collections::{BTreeMap, BTreeSet, btree_map};
use std::sync::Arc;

use ifpdf_content::{Color, ColorSpace, GState, Operator, Pos, Scope, Span};
use ifpdf_model::{Document, Name, ObjId, Object, Resources, Value};

use super::shading::{Defaults, Fate, MASKED, Verdict, written_in};
use super::write::{names_in, place_of};
use super::{Chosen, Outcomes, Reason, Target, room, store, target, work};
use crate::error::{Error, code};
use crate::numbers;
use crate::pass::{
    EntryDict, Frame, Held, KeepList, KeepMap, KeepSet, Kind, ResDict, SetName, Way, at_end,
    decode_cost, decoded, fill_operator, name_token, takes_space,
};
use crate::plan::{Model, Overprint};

const TWO_COLOURS: &str = "one operator sets the colour of paints that need different ones";
const INHERITED: &str = "not supported yet: in a glyph or a cell that paints in the colour of the operator that runs it: \
     name that operator";
pub(super) const NO_NAME: &str =
    "not supported yet: no resource dictionary of its own takes the name of a new space";
const INITIAL: &str =
    "not supported yet: painted in the initial colour, which no operator sets: set it before";
const UNKNOWN: &str = "not supported yet: the operator that sets the colour is not known";
/// The families of the Device spaces, as [`Defaults`] has them: the names and the operators.
const FAMILIES: [(&[u8], &str, &str); 3] = [
    (b"DeviceGray", "g", "G"),
    (b"DeviceRGB", "rg", "RG"),
    (b"DeviceCMYK", "k", "K"),
];

/// What set a colour: an operator, or nothing. Then it is the initial colour of a page, of the fill
/// where `true`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Key {
    Set(Target),
    Initial(usize, bool),
}

/// The resources in force at a place.
#[derive(Clone, Default)]
pub(super) struct Ground {
    defaults: Defaults,
    /// The dictionary, where an edit reaches it.
    dict: Option<ResDict>,
}

/// The resources in force at an operator over its runs.
#[derive(Default)]
pub(super) struct Grounds {
    /// The first obstacle of each family.
    pub defaults: Defaults,
    pub dicts: BTreeSet<Dict>,
}

/// The dictionary of a [`Ground`]. One stream can run on many pages, each with its own.
#[derive(Clone, Copy, Eq)]
pub(super) struct Dict(Option<ResDict>);

impl PartialEq for Dict {
    fn eq(&self, other: &Dict) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Ord for Dict {
    fn cmp(&self, other: &Dict) -> std::cmp::Ordering {
        #[cfg(test)]
        super::tests::count(|counts| counts.compared += 1);
        self.0.cmp(&other.0)
    }
}

impl PartialOrd for Dict {
    fn partial_cmp(&self, other: &Dict) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// A colour setting over its runs.
pub(super) struct Setting {
    key: Key,
    pub span: Option<Span>,
    name: SetName,
    /// The space of `cs`, the pattern of `scn`.
    operand: Option<Name>,
    /// With `copy_shared`: the operands that it takes, and how many, and the operator, without what
    /// stands between them.
    text: Option<Box<[u8]>>,
    taken: usize,
    fill: bool,
    /// The operator that set its space, where it is `sc` or `scn`: the first, and whether another
    /// did so in another run.
    base: Option<Target>,
    bases: bool,
    /// The settings that it goes on from.
    before: BTreeSet<Target>,
    /// The first unnamed paint it serves.
    foreign: Option<Target>,
    grounds: Grounds,
    judged: Vec<Judged>,
    /// What its chosen paints need, each once.
    tones: Vec<Tone>,
    items: BTreeSet<Target>,
    /// A chosen paint of it is under overprint mode 1.
    rule: bool,
    /// It is converted in place.
    pub converts: bool,
}

/// A colour judged once: what decides about it, and the number of what it needs.
struct Judged {
    way: Way,
    space: Arc<ColorSpace>,
    components: Arc<[f64]>,
    group: (bool, bool),
    tone: usize,
}

/// What a paint needs of its setting.
#[derive(Clone, PartialEq)]
pub(super) enum Tone {
    Stays,
    Refused(Reason),
    Text(Arc<Made>),
}

/// A converted colour.
#[derive(PartialEq)]
pub(super) struct Made {
    pub family: usize,
    numbers: String,
    /// The uncoloured pattern painted in it.
    pub pattern: Option<Name>,
    /// Under overprint mode 1 it would leave a plate that the source paints.
    zero: bool,
}

/// How an item is written.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Shape {
    Path,
    Show,
    Mask,
}

/// A chosen path, show or image mask that paints in a colour of the state.
pub(super) struct Painter {
    pub span: Span,
    /// Where it begins: for a path the first operator of it.
    pub begin: Pos,
    pub shape: Shape,
    /// It begins elsewhere in another run.
    pub split: bool,
    /// For a path of its own operators alone: whether it clips.
    pub clips: Option<bool>,
    /// It stands inside an open path.
    pub inside: bool,
    /// The settings, the side, what it needs of them.
    pub links: BTreeSet<(usize, bool, usize)>,
    pub grounds: Grounds,
    /// By side: under overprint mode 1 with a zero.
    rule: [bool; 2],
    /// Paints under the rule that are written in DeviceCMYK all the same.
    zeros: usize,
}

/// How a pattern has its colours.
#[derive(Clone)]
enum Cell {
    None,
    /// By itself: a coloured cell, a shading.
    Own(Option<ObjId>),
    /// From the setting.
    Bare,
}

/// A colour that a paint uses.
#[derive(Clone)]
struct Use {
    /// The paint is in a soft mask.
    masked: bool,
    fill: bool,
    set: Option<Span>,
    space: Arc<ColorSpace>,
    components: Arc<[f64]>,
    cell: Cell,
    way: Way,
    group: (bool, bool),
    /// Overprint is on, with mode 1.
    overprint: bool,
}

/// How a stream starts.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Start {
    /// With the initial colours: a page, a coloured cell, an appearance.
    Fresh,
    /// With those of its caller: a form, a mask.
    Caller,
    Glyph,
    /// An uncoloured cell.
    Cell,
}

/// A stream that runs.
struct Level {
    start: Start,
    /// What set the colours at its start, and after its last operator.
    first: [Option<Span>; 2],
    last: [Option<Span>; 2],
    /// What may have resources of its own.
    holder: Option<Value>,
    ground: Option<Arc<Ground>>,
    /// A path is open.
    open: bool,
    /// The colours of this level that the glyphs of the show now running paint in, and those of a mask
    /// in them or in the cell of the paint now running.
    owed: Vec<Use>,
    /// The last paint in an uncoloured cell, which runs behind it.
    cell: Option<Span>,
}

/// What is known of the colours.
#[derive(Default)]
pub(super) struct Colours {
    pub settings: Vec<Setting>,
    at: BTreeMap<Key, usize>,
    pub painters: BTreeMap<Target, Painter>,
    levels: Vec<Level>,
    page: Arc<Ground>,
    grounds: BTreeMap<ObjId, Arc<Ground>>,
    /// The stream decoded last.
    source: Option<(ObjId, Option<Vec<u8>>)>,
    /// The streams that take no edit.
    pub bad: BTreeMap<ObjId, Reason>,
}

impl Held for Key {}
impl Held for Dict {}
impl Held for Reason {
    fn held(&self) -> usize {
        self.1.len()
    }
}
impl Held for Setting {
    fn held(&self) -> usize {
        self.operand.held()
    }
}
impl Held for Painter {}
impl Held for Arc<Ground> {
    fn held(&self) -> usize {
        size_of::<Ground>()
    }
}
impl Held for Tone {
    fn held(&self) -> usize {
        match self {
            Tone::Text(made) => size_of::<Made>() + made.numbers.capacity() + made.pattern.held(),
            Tone::Stays | Tone::Refused(_) => 0,
        }
    }
}

impl Grounds {
    fn add(&mut self, ground: &Ground, stored: &mut usize) {
        for (own, new) in self.defaults.iter_mut().zip(&ground.defaults) {
            if own.is_none() {
                own.clone_from(new);
            }
        }
        self.dicts.keep_inside(Dict(ground.dict), stored);
    }

    /// Every dictionary takes a name.
    pub(super) fn named(&self) -> bool {
        // What has no dictionary is the first in order.
        self.dicts.first().is_some_and(|first| first.0.is_some())
    }
}

impl Use {
    fn same(&self, other: &Use) -> bool {
        self.fill == other.fill
            && self.set == other.set
            && self.way == other.way
            && self.group == other.group
            && self.overprint == other.overprint
            && self.masked == other.masked
            && self.components == other.components
            && self.space.same(&other.space)
    }
}

fn of<T>(sides: &[T; 2], fill: bool) -> &T {
    let [own, stroke] = sides;
    if fill { own } else { stroke }
}

/// The number of a component as it was read: the shortest text that reads the same.
fn number(value: f64) -> String {
    match value as f32 {
        short if f64::from(short) == value => format!("{short}"),
        _ => numbers::operand(value),
    }
}

/// The last `taken` operands of `op` and the operator: each number as its token, without what stands
/// between them. `None`: one of them is no number and no name.
fn set_again(op: &Operator<'_>, taken: usize) -> Option<Box<[u8]>> {
    let from = op.operands.len().saturating_sub(taken);
    let mut text = Vec::new();
    for operand in op.operands.get(from..)? {
        match operand {
            Object::Int(number) => text.extend(number.to_string().as_bytes()),
            Object::Real(number) => text.extend(number.lexeme()),
            Object::Name(name) => text.extend(name_token(name.as_bytes()).as_bytes()),
            _ => return None,
        }
        text.push(b' ');
    }
    text.extend(op.name);
    Some(text.into())
}

impl Made {
    /// How long its long parts are.
    pub(super) fn length(&self) -> usize {
        let pattern = self.pattern.as_ref();
        self.numbers.len() + pattern.map_or(0, |name| name.as_bytes().len())
    }

    /// The colour as an operator that sets space and numbers. `name`: of the space `[/Pattern …]`,
    /// or of the DeviceN of the process inks.
    pub(super) fn text(&self, fill: bool, name: Option<&Name>) -> String {
        let (cs, scn) = if fill { ("cs", "scn") } else { ("CS", "SCN") };
        let space = name.map(|name| format!("{} {cs} ", name_token(name.as_bytes())));
        match (&self.pattern, space) {
            (Some(pattern), space) => format!(
                "{}{} {} {scn}",
                space.unwrap_or_default(),
                self.numbers,
                name_token(pattern.as_bytes())
            ),
            (None, Some(space)) => format!("{space}{} {scn}", self.numbers),
            (None, None) => {
                let set = FAMILIES.get(self.family).copied().unwrap_or(FAMILIES[2]);
                let op = if fill { set.1 } else { set.2 };
                format!("{} {op}", self.numbers)
            }
        }
    }
}

/// `[/Pattern /Device…]` of the family.
pub(super) fn pattern_space(family: usize) -> Object {
    let device = FAMILIES.get(family).map_or(FAMILIES[2].0, |own| own.0);
    Object::Array(vec![
        Object::Name(Name::new(&b"Pattern"[..])),
        Object::Name(Name::new(device)),
    ])
}

impl Setting {
    pub(super) fn tone(&self, number: usize) -> Option<&Arc<Made>> {
        match self.tones.get(number) {
            Some(Tone::Text(made)) => Some(made),
            _ => None,
        }
    }

    /// How many colours its paints need; one that is refused needs none of its own.
    fn colours(&self) -> usize {
        let refused = |tone: &&Tone| matches!(tone, Tone::Refused(_));
        self.tones.len() - self.tones.iter().filter(refused).count()
    }

    /// What it is converted to.
    pub(super) fn made(&self) -> Option<&Arc<Made>> {
        self.tones.iter().find_map(|tone| match tone {
            Tone::Text(made) => Some(made),
            _ => None,
        })
    }

    pub(super) fn fill(&self) -> bool {
        self.fill
    }

    pub(super) fn takes_space(&self) -> bool {
        takes_space(self.name.as_slice())
    }

    /// The name that [`Made::text`] needs.
    pub(super) fn in_devicen(&self, made: &Made, visible: bool) -> bool {
        visible && self.rule && made.zero
    }
}

impl Painter {
    /// A colour of its own is set back by an operator: what it does to the clip or to the place of
    /// the text has to last.
    pub(super) fn lasts(&self) -> bool {
        match self.shape {
            Shape::Path => self.clips == Some(true),
            Shape::Show => true,
            Shape::Mask => false,
        }
    }

    pub(super) fn ruled(&self, fill: bool) -> bool {
        *of(&self.rule, fill)
    }

    /// What one side needs: `Err` where the runs do not agree, `Ok(None)` for no change.
    pub(super) fn side<'s>(
        &self,
        settings: &'s [Setting],
        fill: bool,
    ) -> Result<Option<&'s Arc<Made>>, ()> {
        let mut found: Option<Option<&Arc<Made>>> = None;
        for (number, _, tone) in self.links.iter().filter(|link| link.1 == fill) {
            let made = settings.get(*number).and_then(|own| own.tone(*tone));
            if *found.get_or_insert(made) != made {
                return Err(());
            }
        }
        Ok(found.flatten())
    }
}

impl Chosen<'_, '_, '_> {
    /// The resources of a page that begins.
    pub(super) fn colours_begin(&mut self, resources: &Resources<'_>) {
        self.colours.levels.clear();
        if self.operators {
            self.colours.page = Arc::new(self.ground_in(resources));
        }
    }

    fn ground_in(&mut self, resources: &Resources<'_>) -> Ground {
        let defaults = self.defaults_in(resources);
        let places = &self.pass.colors.places;
        let dict = places.of(resources).filter(|_| written_in(resources));
        Ground { defaults, dict }
    }

    pub(super) fn colours_enter(&mut self, scope: &Scope<'_>) {
        let (start, holder) = match scope {
            Scope::Page { .. } => (Start::Fresh, None),
            Scope::Annotation { annotation, .. } => (Start::Fresh, annotation.appearance.clone()),
            Scope::Form { form, .. } => (Start::Caller, Some((*form).clone())),
            Scope::SoftMask { mask, .. } => (Start::Caller, Some(mask.group.clone())),
            Scope::Glyph { font, .. } => (Start::Glyph, Some((*font).clone())),
            Scope::Pattern { pattern, .. } => {
                let paint = pattern.dict().and_then(|dict| dict.get(b"PaintType"));
                let doc: &Document = self.pass.colors.doc;
                let start = match paint.and_then(|own| at_end(doc, own, Object::as_int)) {
                    Some(2) => Start::Cell,
                    _ => Start::Fresh,
                };
                (start, Some((*pattern).clone()))
            }
        };
        let first = match (start, self.colours.levels.last()) {
            (Start::Caller | Start::Glyph, Some(caller)) => caller.last,
            _ => [None, None],
        };
        self.colours.levels.push(Level {
            start,
            first,
            last: first,
            holder,
            ground: None,
            open: false,
            owed: Vec::new(),
            cell: None,
        });
    }

    pub(super) fn colours_leave(&mut self) {
        let level = self.colours.levels.pop();
        if level.is_some_and(|level| level.start == Start::Cell)
            && let Some(by) = self.colours.levels.last().and_then(|level| level.cell)
        {
            self.owed_done(&by);
        }
    }

    /// The resources in force in the stream that runs: its own, or those of the page (7.8.3).
    fn ground(&mut self) -> Arc<Ground> {
        let page = self.colours.page.clone();
        let Some(level) = self.colours.levels.last() else {
            return page;
        };
        if let Some(known) = &level.ground {
            return known.clone();
        }
        let holder = level.holder.clone();
        let id = holder.as_ref().and_then(Value::id);
        let known = id.and_then(|id| self.colours.grounds.get(&id)).cloned();
        let doc: &Document = self.pass.colors.doc;
        let found = match (known, holder) {
            (Some(known), _) => known,
            (None, None) => page,
            (None, Some(holder)) => {
                let own = Resources::of(doc, &holder).ok().and_then(|read| read.value);
                let found = match own {
                    Some(own) => Arc::new(self.ground_in(&own)),
                    None => page,
                };
                // Without resources of its own it takes those of each page.
                if let (Some(id), false) = (id, Arc::ptr_eq(&found, &self.colours.page)) {
                    let stored = &mut self.pass.out.stored;
                    (self.colours.grounds).keep_at(id, stored, || found.clone());
                }
                found
            }
        };
        if let Some(level) = self.colours.levels.last_mut() {
            level.ground = Some(found.clone());
        }
        found
    }

    /// The number of a setting; a new one is kept.
    fn setting(&mut self, key: Key, make: impl FnOnce() -> Setting) -> usize {
        if let Some(known) = self.colours.at.get(&key) {
            return *known;
        }
        let stored = &mut self.pass.out.stored;
        let number = self.colours.settings.len();
        self.colours.settings.keep_last(make(), stored);
        *self.colours.at.keep_at(key, stored, || number)
    }

    /// An operator of any kind, behind its paint.
    pub(super) fn colours_operator(&mut self, op: &Operator<'_>) {
        if !self.operators {
            return;
        }
        match op.name {
            b"Tj" | b"TJ" | b"'" | b"\"" => self.owed_done(&op.span),
            b"rg" | b"RG" | b"g" | b"G" | b"k" | b"K" | b"sc" | b"scn" | b"SC" | b"SCN" | b"cs"
            | b"CS" => self.colour_set(op),
            _ => {}
        }
        if let Some(level) = self.colours.levels.last_mut() {
            level.last = [op.state.fill.set_by, op.state.stroke.set_by];
            match op.name {
                b"m" | b"l" | b"c" | b"v" | b"y" | b"h" | b"re" => level.open = true,
                b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"n" => {
                    level.open = false;
                }
                _ => {}
            }
        }
    }

    fn colour_set(&mut self, op: &Operator<'_>) {
        let fill = fill_operator(op.name);
        let color = if fill {
            &op.state.fill
        } else {
            &op.state.stroke
        };
        // In an uncoloured cell or glyph it sets nothing.
        if color.set_by != Some(op.span) {
            return;
        }
        let ground = self.ground();
        let at = target(&op.span);
        let number = self.setting(Key::Set(at), || {
            let operand = op.operands.last();
            Setting {
                span: Some(op.span),
                name: SetName::new(op.name),
                operand: operand.and_then(Object::as_name).map(Name::new),
                ..Setting::new(Key::Set(at), fill)
            }
        });
        let follows = takes_space(op.name);
        let before = self
            .colours
            .levels
            .last()
            .and_then(|level| *of(&level.last, fill));
        let before = before.filter(|_| follows).map(|span| target(&span));
        let base = before.and_then(|before| {
            let number = self.colours.at.get(&Key::Set(before))?;
            let own = self.colours.settings.get(*number)?;
            Some(match own.takes_space() {
                true => (own.base, own.bases),
                false => (Some(before), false),
            })
        });
        let stored = &mut self.pass.out.stored;
        let Some(own) = self.colours.settings.get_mut(number) else {
            return;
        };
        let first = own.grounds.dicts.is_empty();
        own.grounds.add(&ground, stored);
        // The most that a run takes: a space can have more components on another page.
        let taken = match op.name {
            b"cs" | b"CS" => 1,
            _ => color.components.len() + usize::from(color.pattern.is_some()),
        };
        if self.copy_shared && own.taken < taken {
            own.text = set_again(op, taken);
            own.taken = taken;
            let bytes = own.text.as_ref().map_or(0, |text| text.len());
            *stored = stored.saturating_add(bytes);
        }
        if follows {
            let (base, bases) = base.unwrap_or_default();
            own.bases |= bases || !first && own.base != base;
            if first {
                own.base = base;
            }
            if let Some(before) = before {
                own.before.keep_inside(before, stored);
            }
        }
    }

    /// The sides that the paint at `by` uses, each with its colour. `begin`: the first operator.
    pub(super) fn colours_paint(
        &mut self,
        sides: [(bool, &Color<'_>); 2],
        state: &GState<'_>,
        by: &Span,
        begin: Pos,
        shape: Shape,
    ) {
        if !self.operators {
            return;
        }
        let way = self.pass.colors.way_of(state);
        let group = self.pass.group_state();
        let [fill, stroke] = sides;
        let over = state.overprint;
        for ((used, color), fill, overprint) in
            [(fill, true, over.fill), (stroke, false, over.stroke)]
        {
            if !used {
                continue;
            }
            let cell = match &color.pattern {
                None => Cell::None,
                Some(pattern) if pattern.tiling && pattern.uncolored => Cell::Bare,
                Some(pattern) => Cell::Own(pattern.id),
            };
            if let (Cell::Bare, Some(level)) = (&cell, self.colours.levels.last_mut()) {
                level.cell = Some(*by);
            }
            let used = Use {
                masked: self.pass.frame() == Frame::Mask,
                fill,
                set: color.set_by,
                space: color.space.clone(),
                components: color.components.clone(),
                cell,
                way,
                group,
                overprint: overprint && over.mode == 1,
            };
            self.colour_used(by, begin, shape, used);
        }
    }

    /// The show or the paint at `span` ends: its glyphs, or a mask in its cell, have painted in colours
    /// of this level, as its own paints.
    fn owed_done(&mut self, span: &Span) {
        let Some(level) = self.colours.levels.last_mut() else {
            return;
        };
        let owed = std::mem::take(&mut level.owed);
        let held = owed.len() * size_of::<Use>();
        self.pass.out.stored = self.pass.out.stored.saturating_sub(held);
        for used in owed {
            self.colour_used(span, span.from, Shape::Show, used);
        }
    }

    fn colour_used(&mut self, by: &Span, begin: Pos, shape: Shape, used: Use) {
        let at = target(by);
        let Target::Operator { stream, offset } = at else {
            return;
        };
        let named = self
            .list
            .side(stream, offset)
            .is_some_and(|side| match used.fill {
                true => side != ifpdf_content::edit::Side::Stroke,
                false => side != ifpdf_content::edit::Side::Fill,
            });
        // A glyph that paints in a colour set outside it paints for its show, an uncoloured cell for
        // the paint that runs it, which has the colour itself.
        let levels = &mut self.colours.levels;
        let mut top = levels.len();
        let outside = loop {
            top = match top.checked_sub(1) {
                Some(top) => top,
                None => break None,
            };
            match levels.get(top) {
                Some(level) if level.start == Start::Caller => {}
                Some(level) if level.start == Start::Cell => {
                    break Some(top.checked_sub(1).filter(|_| used.masked));
                }
                Some(level) if level.start == Start::Glyph => {
                    let own = *of(&level.first, used.fill) != used.set;
                    break (!own).then(|| top.checked_sub(1));
                }
                _ => break None,
            }
        };
        let masked = used.masked;
        if let Some(caller) = outside {
            if let Some(level) = caller.and_then(|caller| levels.get_mut(caller)) {
                self.pass.out.work = (self.pass.out.work).saturating_add(level.owed.len() as u64);
                if !level.owed.iter().any(|own| own.same(&used)) {
                    self.pass.out.store(size_of::<Use>());
                    level.owed.push(used);
                }
            }
            // In masks alone it is unchanged.
            if named && !masked {
                let reason = self.reason(code::NOT_READY, INHERITED);
                self.leave(at, &reason);
            }
            return;
        }
        if named && masked && self.pass.frame() != Frame::Mask {
            // A mask takes the colour from the operator that runs its glyph or cell, which another
            // colour would change, its own as well.
            let reason = self.reason(code::CONTEXT, MASKED);
            self.leave(at, &reason);
        }
        let number = match used.set.as_ref().map(target) {
            Some(set) => self.colours.at.get(&Key::Set(set)).copied(),
            None => {
                let key = Key::Initial(self.pass.page, used.fill);
                Some(self.setting(key, || Setting::new(key, used.fill)))
            }
        };
        let Some(number) = number else {
            if named && !masked {
                let reason = self.reason(code::NOT_READY, UNKNOWN);
                self.leave(at, &reason);
            }
            return;
        };
        if masked || !named {
            if let Some(own) = self.colours.settings.get_mut(number) {
                own.foreign.get_or_insert(at);
            }
            return;
        }
        let tone = self.tone(number, &used);
        let ground = self.ground();
        let inside = self.colours.levels.last().is_some_and(|level| level.open);
        let visible = self.visible();
        let stored = &mut self.pass.out.stored;
        let Some(own) = self.colours.settings.get_mut(number) else {
            return;
        };
        let rule = used.overprint && own.tone(tone).is_some_and(|made| made.zero);
        own.rule |= rule;
        own.items.keep_inside(at, stored);
        let painter = self.colours.painters.keep_at(at, stored, || Painter {
            span: *by,
            begin,
            shape,
            split: false,
            clips: None,
            inside: false,
            links: BTreeSet::new(),
            grounds: Grounds::default(),
            rule: [false; 2],
            zeros: 0,
        });
        painter.split |= painter.begin != begin;
        painter.inside |= inside && shape != Shape::Path;
        painter.links.keep_inside((number, used.fill, tone), stored);
        painter.grounds.add(&ground, stored);
        let [fill, stroke] = &mut painter.rule;
        *(if used.fill { fill } else { stroke }) |= rule;
        painter.zeros += usize::from(rule && !visible);
    }

    /// A zero under overprint mode 1 is written in DeviceN.
    pub(super) fn visible(&self) -> bool {
        self.pass.colors.target.overprint == Overprint::Visible
    }

    /// What a paint needs of its setting: the number among those of the setting.
    fn tone(&mut self, number: usize, used: &Use) -> usize {
        let alike = |own: &Judged| {
            own.way == used.way
                && own.group == used.group
                && own.components == used.components
                && own.space.same(&used.space)
        };
        let Some(own) = self.colours.settings.get(number) else {
            return 0;
        };
        let pattern = own.operand.clone();
        // A Pattern space in which no pattern is set paints nothing (ISO 32000-2, 8.6.8, CS).
        let empty = matches!(used.cell, Cell::None)
            && matches!(used.space.as_ref(), ColorSpace::Pattern { .. });
        let tone = if empty {
            Tone::Stays
        } else if let Cell::Own(id) = &used.cell {
            let name =
                pattern.map_or_else(|| "a pattern".into(), |name| name_token(name.as_bytes()));
            let id = id
                .map(|id| format!(" (obj {} {})", id.num, id.r#gen))
                .unwrap_or_default();
            let text = format!(
                "painted in {name}{id}, a pattern with colours of its own: name its operators or its \
                 shading"
            );
            Tone::Refused(self.refused(code::NOT_READY, &text))
        } else {
            self.pass.out.work = (self.pass.out.work).saturating_add(own.judged.len() as u64);
            if let Some(known) = own.judged.iter().find(|own| alike(own)) {
                return known.tone;
            }
            let device = self.sets_device(own);
            let pattern = pattern.filter(|_| matches!(used.cell, Cell::Bare));
            self.judge(used, pattern, device)
        };
        let stored = &mut self.pass.out.stored;
        let Some(own) = self.colours.settings.get_mut(number) else {
            return 0;
        };
        let new = own.tones.len();
        self.pass.out.work = (self.pass.out.work).saturating_add(new as u64);
        let found = own
            .tones
            .iter()
            .position(|known| *known == tone)
            .unwrap_or(new);
        if found == new {
            own.tones.keep_last(tone, stored);
        }
        if !empty && !matches!(used.cell, Cell::Own(_)) {
            let judged = Judged {
                way: used.way,
                space: used.space.clone(),
                components: used.components.clone(),
                group: used.group,
                tone: found,
            };
            own.judged.keep_bare(judged, stored);
        }
        found
    }

    /// The setting names the Device space of the model, whatever `/Default…` makes of it.
    fn sets_device(&self, own: &Setting) -> bool {
        let base = own
            .base
            .and_then(|base| self.colours.at.get(&Key::Set(base)));
        let base = base.and_then(|base| self.colours.settings.get(*base));
        let own = base.unwrap_or(own);
        let model = self.pass.colors.target.model;
        match (own.key, own.name.as_slice()) {
            (Key::Initial(..), _) => true,
            (_, b"cs" | b"CS") => own
                .operand
                .as_ref()
                .is_some_and(|name| name.as_bytes() == model.device()),
            (_, name) => name == model.set_op(own.fill).as_bytes(),
        }
    }

    fn judge(&mut self, used: &Use, pattern: Option<Name>, device: bool) -> Tone {
        let space = match used.space.as_ref() {
            ColorSpace::Pattern { base: Some(base) } => Arc::new(base.as_ref().clone()),
            _ => used.space.clone(),
        };
        let (kind, verdict) = self.verdict(&space, &Defaults::default());
        match verdict {
            Verdict::Refused(reason) => return Tone::Refused(reason),
            Verdict::Converts if kind != Kind::Identity || !device => {}
            _ => return Tone::Stays,
        }
        let family = self.family(kind, &space);
        let model = self.pass.colors.target.model;
        let colors = &mut *self.pass.colors;
        let made = match kind {
            Kind::Object => {
                crate::spaces::indexed_device(colors, &space, used.way).and_then(|(_, table)| {
                    let ColorSpace::Indexed { hival, .. } = space.as_ref() else {
                        return Err("the colour space".into());
                    };
                    self.pass.out.work = (self.pass.out.work).saturating_add(u64::from(*hival) + 1);
                    let size = table.len() / (usize::from(*hival) + 1);
                    let index = used.components.first().copied().unwrap_or(0.0);
                    let index = usize::from(ifpdf_color::indexed_index(index, *hival));
                    let entry = table.get(index * size..(index + 1) * size);
                    let model = if family == 2 { Model::Cmyk } else { Model::Rgb };
                    entry
                        .map(|entry| numbers::entry(model, entry))
                        .ok_or_else(|| "short Indexed table".into())
                })
            }
            Kind::Translate => colors
                .plates_operand(&space, &used.components, used.way, used.group.1)
                .map(|plates| numbers::values(model, &plates)),
            _ => Ok(used
                .components
                .iter()
                .map(|value| number(*value))
                .collect::<Vec<_>>()
                .join(" ")),
        };
        match made {
            Ok(numbers) => {
                // An ICC-based space that is the target itself has the rule in the source too.
                let covers = kind != Kind::Identity || self.pass.colors.covers(&space);
                let zero = numbers.split(' ').any(|number| number == "0");
                Tone::Text(Arc::new(Made {
                    family,
                    zero: zero && covers && family == 2 && pattern.is_none(),
                    numbers,
                    pattern,
                }))
            }
            Err(text) => Tone::Refused(self.refused(code::NOT_READY, &text)),
        }
    }

    /// The pages that failed: what they reach serves something unnamed (D9).
    pub(super) fn colours_failed(&mut self) {
        for own in &mut self.colours.settings {
            let Key::Set(Target::Operator { stream, .. }) = own.key else {
                continue;
            };
            if let Some(page) = self.reach.by(stream) {
                own.foreign
                    .get_or_insert(Target::Object(page.unwrap_or(stream)));
            }
        }
    }

    /// The `cs` that an `sc` needs again where what it goes on from leaves its space: in the same
    /// stream, and the same in all runs.
    pub(super) fn space_of(&self, own: &Setting) -> Option<&Setting> {
        let (Key::Set(Target::Operator { stream, .. }), Some(base), false) =
            (own.key, own.base, own.bases)
        else {
            return None;
        };
        let Target::Operator { stream: home, .. } = base else {
            return None;
        };
        let number = self.colours.at.get(&Key::Set(base))?;
        let found = self.colours.settings.get(*number)?;
        let whole = found
            .span
            .is_some_and(|span| span.from.stream == span.to.stream);
        (home == stream && whole && !self.colours.bad.contains_key(&stream)).then_some(found)
    }

    /// The settings that are converted in place, and what becomes of the items that paint in them.
    /// `copies`: the items that may take a colour of their own, all where it is absent.
    pub(super) fn settle_colours(
        &mut self,
        copies: Option<&BTreeSet<Target>>,
        fates: &mut Outcomes,
    ) {
        let context = self.reason(code::CONTEXT, TWO_COLOURS);
        let masked = self.reason(code::CONTEXT, MASKED);
        let nameless = self.reason(code::NOT_READY, NO_NAME);
        let initial = self.reason(code::NOT_READY, INITIAL);
        let refusals = self.copy_shared.then(|| self.refusals());
        let visible = self.visible();
        let mut steps = self.colours.settings.len() + self.colours.painters.len();
        let mut converts = Vec::with_capacity(self.colours.settings.len());
        let mut hinders: Vec<Option<Fate>> = Vec::with_capacity(self.colours.settings.len());
        for own in &self.colours.settings {
            steps += own.tones.len();
            let bad = || {
                let span = own.span?;
                let ends = [span.from.stream.id(), span.to.stream.id()];
                ends.iter().find_map(|id| self.colours.bad.get(id)).cloned()
            };
            let hinder = own.made().and_then(|made| {
                let named = made.pattern.is_some() || own.in_devicen(made, visible);
                let default = own.grounds.defaults.get(made.family).cloned().flatten();
                if let Some(reason) = bad() {
                    Some(Fate::Left(reason))
                } else if let Key::Initial(..) = own.key {
                    Some(Fate::Left(initial.clone()))
                } else if own.colours() > 1 {
                    Some(Fate::Left(context.clone()))
                } else if let Some(reason) = default {
                    Some(Fate::Left(reason))
                } else if named && !own.grounds.named() {
                    Some(Fate::Left(nameless.clone()))
                } else {
                    own.foreign.map(Fate::Shared)
                }
            });
            converts.push(own.made().is_some() && hinder.is_none());
            hinders.push(hinder);
        }
        let mut stays: Vec<usize> = (0..converts.len())
            .filter(|n| converts.get(*n) == Some(&false))
            .collect();
        let mut kept: Vec<Target> = Vec::new();
        for (at, painter) in &self.colours.painters {
            let Some(item) = self.items.get(at) else {
                continue;
            };
            steps += painter.links.len();
            let tones = || {
                let link = |(number, _, tone): &(usize, bool, usize)| {
                    self.colours.settings.get(*number)?.tones.get(*tone)
                };
                painter.links.iter().filter_map(link)
            };
            let refused = tones().find_map(|tone| match tone {
                Tone::Refused(reason) => Some(reason.clone()),
                _ => None,
            });
            let fate = match (&item.left, refused) {
                (Some(reason), _) => Fate::Left(reason.clone()),
                (None, Some(reason)) => Fate::Left(reason),
                _ if item.masked => Fate::Left(masked.clone()),
                _ if tones().any(|tone| matches!(tone, Tone::Text(_))) => Fate::Place,
                _ => Fate::Same,
            };
            if fate != Fate::Place {
                kept.push(*at);
            }
            fates.insert(*at, fate);
        }
        // What stays keeps what it hangs on: an item its settings, a setting its items and the
        // settings whose space an `sc` needs.
        loop {
            if let Some(at) = kept.pop() {
                let painter = self.colours.painters.get(&at);
                for (number, ..) in painter.iter().flat_map(|own| &own.links) {
                    steps += 1;
                    // Whatever keeps the item: a refused paint needs the colour as it is too.
                    if let Some(own) = converts.get_mut(*number).filter(|own| **own) {
                        *own = false;
                        if let Some(hinder) = hinders.get_mut(*number) {
                            *hinder = Some(Fate::Shared(at));
                        }
                        stays.push(*number);
                    }
                }
                continue;
            }
            let Some(number) = stays.pop() else {
                break;
            };
            let Some(own) = self.colours.settings.get(number) else {
                continue;
            };
            if let (Key::Set(at), true) = (own.key, own.takes_space())
                && self.space_of(own).is_none()
            {
                for before in &own.before {
                    steps += 1;
                    let before = self.colours.at.get(&Key::Set(*before)).copied();
                    let Some(before) = before.filter(|n| converts.get(*n) == Some(&true)) else {
                        continue;
                    };
                    if let (Some(own), Some(hinder)) =
                        (converts.get_mut(before), hinders.get_mut(before))
                    {
                        *own = false;
                        *hinder = Some(Fate::Shared(at));
                        stays.push(before);
                    }
                }
            }
            let Some(hinder) = hinders.get(number).cloned().flatten() else {
                continue;
            };
            for at in &own.items {
                steps += 1;
                let Some(painter) = self.colours.painters.get(at) else {
                    continue;
                };
                let mut links = painter
                    .links
                    .range((number, false, 0)..(number + 1, false, 0));
                let needs = links.any(|(_, _, tone)| own.tone(*tone).is_some());
                let Some(fate) = fates
                    .get_mut(at)
                    .filter(|fate| needs && **fate == Fate::Place)
                else {
                    continue;
                };
                let allowed = copies.is_none_or(|copies| copies.contains(at));
                *fate = match refusals.as_ref().filter(|_| allowed) {
                    Some(refusals) => self.own_colour(painter, refusals),
                    None => hinder.clone(),
                };
                kept.push(*at);
            }
        }
        for (own, converts) in self.colours.settings.iter_mut().zip(converts) {
            own.converts = converts;
        }
        self.pass.spend(steps as u64);
    }

    /// The bytes of `span` in its stream; the stream read last is kept.
    pub(super) fn source(&mut self, span: &Span) -> Option<Vec<u8>> {
        let id = span.from.stream.id();
        let (from, to) = (span.from.offset as usize, span.to.offset as usize);
        if self.colours.source.as_ref().is_none_or(|own| own.0 != id) {
            let doc: &Document = self.pass.colors.doc;
            let gone = self.colours.source.take().and_then(|own| own.1);
            let gone = gone.map_or(0, |own| own.len());
            self.pass.out.stored = self.pass.out.stored.saturating_sub(gone);
            let left = self.pass.work_limit.saturating_sub(self.pass.out.work);
            let cost = decode_cost(doc, id, left);
            self.pass.spend(cost);
            let data = (cost <= left).then(|| decoded(doc, id)).flatten();
            self.pass.out.store(data.as_ref().map_or(0, Vec::len));
            self.colours.source = Some((id, data));
        }
        let data = self.colours.source.as_ref()?.1.as_ref()?;
        data.get(from..to).map(<[u8]>::to_vec)
    }

    /// The `cs` that gives the space of the setting `own` again.
    fn space_text(&self, own: &Setting) -> Option<String> {
        let base = self.space_of(own)?;
        let cs = if base.fill { "cs" } else { "CS" };
        let family = match base.name.as_slice() {
            b"g" | b"G" => 0,
            b"rg" | b"RG" => 1,
            b"k" | b"K" => 2,
            _ => {
                let name = name_token(base.operand.as_ref()?.as_bytes());
                return Some(format!("{name} {cs}"));
            }
        };
        let device = String::from_utf8_lossy(FAMILIES.get(family)?.0);
        Some(format!("/{device} {cs}"))
    }

    /// The setting once more, with the `cs` of an `sc`.
    pub(super) fn old_text(&self, number: usize) -> Option<Vec<u8>> {
        let own = self.colours.settings.get(number)?;
        let set = own.text.as_deref()?;
        let space = match own.takes_space() {
            true => self.space_text(own)? + " ",
            false => String::new(),
        };
        let text = [space.as_bytes(), set].concat();
        #[cfg(test)]
        super::tests::count(|counts| counts.copied += text.len());
        Some(text)
    }

    /// How long the long parts of [`Chosen::old_text`] are.
    pub(super) fn old_length(&self, number: usize) -> usize {
        let Some(own) = self.colours.settings.get(number) else {
            return 0;
        };
        own.text.as_ref().map_or(0, |text| text.len()) + self.space_length(own)
    }

    fn space_length(&self, own: &Setting) -> usize {
        let base = own.takes_space().then(|| self.space_of(own)).flatten();
        let name = base.and_then(|base| base.operand.as_ref());
        name.map_or(0, |name| name.as_bytes().len())
    }

    /// The edits for the settings that are converted, and for each `sc` behind one: its `cs`.
    pub(super) fn colour_edits(&mut self, names: &Names, edits: &mut Edits) -> Result<(), Error> {
        let visible = self.visible();
        for number in self.settings_in_order() {
            let Some(own) = self.colours.settings.get(number) else {
                continue;
            };
            let Some(span) = own.span else {
                continue;
            };
            if own.converts {
                let Some(made) = own.made() else {
                    continue;
                };
                let name = names.of(made, own.in_devicen(made, visible));
                room(&self.pass, made.length())?;
                // A name may stand right behind an operator, a number may not.
                let text = format!(" {}", made.text(own.fill, name));
                store(&mut self.pass, text.len())?;
                edits.push((span, Rank::Instead, text.into_bytes()));
                continue;
            }
            let follows = own.before.iter().any(|before| {
                let before = self.colours.at.get(&Key::Set(*before));
                let before = before.and_then(|before| self.colours.settings.get(*before));
                before.is_some_and(|before| before.converts)
            });
            if !follows {
                continue;
            }
            room(&self.pass, self.space_length(own))?;
            if let Some(space) = self.space_text(own) {
                let at = Span {
                    from: span.from,
                    to: span.from,
                };
                let text = format!(" {space} ");
                #[cfg(test)]
                super::tests::count(|counts| counts.copied += text.len());
                store(&mut self.pass, text.len())?;
                edits.push((at, Rank::Instead, text.into_bytes()));
            }
        }
        Ok(())
    }

    /// The settings by stream and offset.
    fn settings_in_order(&self) -> Vec<usize> {
        self.colours.at.values().copied().collect()
    }

    /// The names that the new operators need, and who gets them.
    pub(super) fn colour_names(
        &mut self,
        doc: &Document,
        fates: &Outcomes,
    ) -> Result<Names, Error> {
        let visible = self.visible();
        let mut names = Names::default();
        for own in self.colours.settings.iter().filter(|own| own.converts) {
            if let Some(made) = own.made() {
                names.want(made, own.in_devicen(made, visible), &own.grounds);
            }
        }
        for (at, painter) in &self.colours.painters {
            if fates.get(at) != Some(&Fate::Copy) {
                continue;
            }
            for fill in [true, false] {
                if let Ok(Some(made)) = painter.side(&self.colours.settings, fill) {
                    let devicen = visible && painter.ruled(fill);
                    names.want(made, devicen, &painter.grounds);
                }
            }
        }
        // Each `/ColorSpace` is read once, whatever resources have it.
        let mut read: BTreeMap<EntryDict, BTreeSet<Name>> = BTreeMap::new();
        let mut given: BTreeSet<Name> = BTreeSet::new();
        let mut written: BTreeMap<ObjId, BTreeSet<Name>> = BTreeMap::new();
        let wanted = names.patterns.values_mut().map(|own| (b"CV", own));
        for (prefix, own) in wanted.chain(names.devicen.as_mut().map(|own| (b"DN", own))) {
            work(&mut self.pass, own.1.len() as u64)?;
            let mut places = BTreeSet::new();
            for dict in &own.1 {
                let Some(place) = place_of(doc, &self.pass.colors.places, *dict, b"ColorSpace")
                else {
                    continue;
                };
                if let btree_map::Entry::Vacant(new) = read.entry(place) {
                    new.insert(names_in(doc, &mut self.pass, place, b"ColorSpace")?);
                }
                places.insert(place);
            }
            let found: Vec<&BTreeSet<Name>> =
                places.iter().filter_map(|place| read.get(place)).collect();
            let count: usize = found.iter().map(|names| names.len()).sum();
            work(&mut self.pass, count as u64)?;
            let taken: BTreeSet<&Name> = found.into_iter().flatten().collect();
            let name = |n: u32| Name::new([&prefix[..], n.to_string().as_bytes()].concat());
            let free = |name: &Name| {
                // Another new space in the same dictionary has one too.
                !taken.contains(name)
                    && !given.contains(name)
                    && !self.missed.contains(name.as_bytes())
            };
            if let Some(free) = (0u32..).map(name).find(free) {
                for place in &places {
                    if let EntryDict::Sub(id) = place {
                        store(&mut self.pass, 2 * size_of::<(ObjId, Name)>())?;
                        written.entry(*id).or_default().insert(free.clone());
                    }
                }
                given.insert(free.clone());
                own.0 = free;
            }
        }
        names.written = written;
        Ok(names)
    }

    /// The colours of the changed items that are written in DeviceCMYK with a zero under overprint
    /// mode 1.
    pub(super) fn zeros(&self, fates: &Outcomes) -> usize {
        let changed = |at: &Target| matches!(fates.get(at), Some(Fate::Place | Fate::Copy));
        let own = self.colours.painters.iter().filter(|(at, _)| changed(at));
        own.map(|(_, painter)| painter.zeros).sum()
    }

    /// A name of a colour space that the streams look up, and that a new one could hide.
    pub(super) fn space_looked(&mut self, name: &[u8]) {
        if name.starts_with(b"CV") || name.starts_with(b"DN") {
            self.missed.keep(name.to_vec(), &mut self.pass.out.stored);
        }
    }
}

impl Setting {
    /// It can be written once more.
    pub(super) fn again(&self) -> bool {
        self.text.is_some()
    }

    fn new(key: Key, fill: bool) -> Setting {
        Setting {
            key,
            span: None,
            name: SetName::new(b""),
            operand: None,
            text: None,
            taken: 0,
            fill,
            base: None,
            bases: false,
            before: BTreeSet::new(),
            foreign: None,
            grounds: Grounds::default(),
            judged: Vec::new(),
            tones: Vec::new(),
            items: BTreeSet::new(),
            rule: false,
            converts: false,
        }
    }
}

/// The order of what is written at one place: the end of an item, then what stands for an operator,
/// then what an item begins with.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Rank {
    Behind,
    Instead,
    Before,
}

pub(super) type Edits = Vec<(Span, Rank, Vec<u8>)>;

/// A name of a new colour space, and the dictionaries that get it.
type Named = (Name, BTreeSet<ResDict>);

/// The names of new colour spaces.
#[derive(Default)]
pub(super) struct Names {
    /// `[/Pattern /Device…]` by family.
    pub patterns: BTreeMap<usize, Named>,
    /// The DeviceN of the process inks.
    pub devicen: Option<Named>,
    /// The new names in each `/ColorSpace` that is an object: a `/Shading` can be the same one.
    pub written: BTreeMap<ObjId, BTreeSet<Name>>,
}

impl Names {
    fn want(&mut self, made: &Made, devicen: bool, grounds: &Grounds) {
        let none = || (Name::new(&b""[..]), BTreeSet::new());
        let own = match (&made.pattern, devicen) {
            (Some(_), _) => self.patterns.entry(made.family).or_insert_with(none),
            (None, true) => self.devicen.get_or_insert_with(none),
            (None, false) => return,
        };
        own.1.extend(grounds.dicts.iter().filter_map(|dict| dict.0));
    }

    pub(super) fn of(&self, made: &Made, devicen: bool) -> Option<&Name> {
        let own = match (&made.pattern, devicen) {
            (Some(_), _) => self.patterns.get(&made.family),
            (None, true) => self.devicen.as_ref(),
            (None, false) => None,
        };
        own.map(|own| &own.0)
    }
}
