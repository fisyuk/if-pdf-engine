//! Shadings of a list: a chosen shading is converted in place for all who draw it, a chosen `sh`
//! with the shadings it finds, or with copies of them.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_content::edit::states;
use ifpdf_content::{ColorSpace, Lookup, PatternRef, Span};
use ifpdf_model::{Body, Document, Name, ObjId, Object, Resources, Step, Value};

use super::{Chosen, Outcomes, Reason, Target, object_id, target};
use crate::error::{Error, code};
use crate::pass::{
    Collected, DEFAULT_NAMES, EntryDict, Frame, Held, KeepList, KeepMap, KeepSet, Kind, ResDict,
    ShadingAt, ShadingUse, UseIndex, Way, at_end, decode_cost, defaults_of, end_of,
};
use crate::plan::Model;
use crate::run::{Limits, default_is_p};
use crate::shadings::{Shadings, decide_on, respaced};

pub(super) const CONTEXTS: &str = "shading in different contexts";
pub(super) const MASKED: &str = "painted in a soft mask and outside";
const TWO_WAYS: &str = "the operator needs two colours of one shading";
const DIRECT: &str =
    "not supported yet: resources of a font or a form written inside another object";

/// A shading that a page draws with `sh`, or that the list names.
pub(super) struct Shade {
    pub at: ShadingAt,
    /// The value of a [`ShadingAt::Entry`].
    pub entry: Option<Value>,
    kind: i64,
    /// The item that is this shading.
    item: Option<Target>,
    pub contexts: Vec<Context>,
    /// The chosen `sh` that find it.
    finders: BTreeSet<Target>,
    /// The first unnamed user.
    foreign: Option<Target>,
    /// The entry lies where no edit reaches it.
    stuck: bool,
    /// The work of reading the data of a mesh.
    cost: Option<u64>,
}

/// What a shading is under one way, space and state around it; judged once.
pub(super) struct Context {
    way: Way,
    space: Arc<ColorSpace>,
    kind: Kind,
    around: Around,
    verdict: Verdict,
    /// The first context with the same result.
    class: usize,
}

/// The group in force, and the `/Default…` entries that a written colour would be read through.
pub(super) type Around = ((bool, bool), Defaults);

pub(super) enum Verdict {
    /// The plan asks for no change.
    Stays,
    Refused(Reason),
    Converts,
    Done(Shadings),
    /// Done by the first context of its class.
    Alike,
}

impl Verdict {
    fn is_done(&self) -> bool {
        matches!(self, Verdict::Done(_) | Verdict::Alike)
    }
}

/// A chosen `sh`: the dictionaries where its name was found, with the shading and, where it
/// painted, its context.
pub(super) struct Finder {
    pub span: Span,
    pub finds: BTreeSet<(EntryDict, usize, Option<usize>)>,
    /// One of the dictionaries takes no edit.
    stuck: bool,
}

/// The `/Default…` of the resources in force by family, each that is not the target's own numbers.
pub(super) type Defaults = [Option<Reason>; 3];
/// A resource dictionary with the way to it inside its object.
pub(super) type ResKey = (ObjId, bool, Vec<Step>);

/// What the look-up of a shading found.
pub(super) struct Looked {
    at: ShadingAt,
    entry: Option<Value>,
    dict: EntryDict,
    stuck: bool,
}

/// What becomes of a chosen `sh`, or of a chosen shading.
#[derive(Clone, PartialEq)]
pub(super) enum Fate {
    Same,
    Place,
    Copy,
    Left(Reason),
    Shared(Target),
}

impl Held for Shade {}
impl Held for Finder {}
impl Held for Defaults {}
impl Held for ShadingAt {
    fn held(&self) -> usize {
        match self {
            ShadingAt::Entry { name, .. } => name.held(),
            _ => 0,
        }
    }
}

/// Whether the list writes into these resources: an object, or the value of `/Resources`.
pub(super) fn written_in(resources: &Resources<'_>) -> bool {
    resources.id().is_some() || resources.path().len() == 1
}

impl Chosen<'_, '_, '_> {
    /// A `sh` looks its name up. Its paint comes next, its event last.
    pub(super) fn shading_looked(&mut self, lookup: &Lookup<'_>) {
        self.looked = None;
        let Some((value, resources)) = lookup.found else {
            // A name that is not there is taken: with an entry under it the operator would draw.
            let name = lookup.name.to_vec();
            self.missed.keep(name, &mut self.pass.out.stored);
            return;
        };
        let Some(own) = self.pass.colors.places.of(resources) else {
            return;
        };
        let dict = match resources.dict().get(b"Shading") {
            Some(value @ Object::Ref(_)) => match end_of(self.pass.colors.doc, value) {
                Some(id) => EntryDict::Sub(id),
                None => return,
            },
            _ => EntryDict::Res(own),
        };
        let stuck = matches!(dict, EntryDict::Res(_)) && !written_in(resources);
        let (at, entry) = match object_id(value) {
            Some(id) => (ShadingAt::Object(id), None),
            None => {
                let name = Name::new(lookup.name);
                let pattern = false;
                let at = ShadingAt::Entry {
                    dict,
                    pattern,
                    name,
                };
                (at, Some(value.clone()))
            }
        };
        self.looked = Some(Looked {
            at,
            entry,
            dict,
            stuck,
        });
    }

    /// The number of a shading; a new one is kept.
    fn shade(&mut self, at: ShadingAt, entry: Option<Value>, stuck: bool) -> usize {
        if let Some(known) = self.shade_at.get(&at) {
            return *known;
        }
        let stored = &mut self.pass.out.stored;
        let item = match &at {
            ShadingAt::Object(id) | ShadingAt::Pattern(id) => Some(Target::Object(*id)),
            ShadingAt::Entry { .. } => None,
        };
        let stuck = stuck && item.is_none();
        let shade = Shade {
            at: at.clone(),
            entry,
            kind: 0,
            item: item.filter(|at| self.items.contains_key(at)),
            contexts: Vec::new(),
            finders: BTreeSet::new(),
            foreign: None,
            stuck,
            cost: None,
        };
        let number = self.shades.len();
        self.shades.keep_last(shade, stored);
        *self.shade_at.keep_at(at, stored, || number)
    }

    /// The `sh` at `span`, once for its look-up: who it is for the shading it found. The number of
    /// that, the item, the dictionary.
    pub(super) fn shading_operator(
        &mut self,
        span: &Span,
    ) -> Option<(usize, Option<Target>, EntryDict)> {
        let looked = self.looked.take()?;
        let at = target(span);
        let chosen = self.items.contains_key(&at);
        let named = match &looked.at {
            ShadingAt::Object(id) => self.items.contains_key(&Target::Object(*id)),
            _ => false,
        };
        // With a list of objects alone nobody asks who else draws a shading.
        if !self.operators && !named {
            return None;
        }
        let number = self.shade(looked.at, looked.entry, looked.stuck);
        let masked = self.pass.frame() == Frame::Mask;
        let stored = &mut self.pass.out.stored;
        let shade = self.shades.get_mut(number)?;
        if !chosen || masked {
            shade.foreign.get_or_insert(at);
        }
        if chosen && !masked {
            shade.finders.keep_inside(at, stored);
            let finder = self.finders.keep_at(at, stored, || Finder {
                span: *span,
                finds: BTreeSet::new(),
                stuck: false,
            });
            finder.stuck |= looked.stuck;
            let find = (looked.dict, number, None);
            finder.finds.keep_inside(find, stored);
        }
        Some((number, chosen.then_some(at), looked.dict))
    }

    /// The paint of the `sh` at `span`.
    pub(super) fn shading_paint(
        &mut self,
        span: &Span,
        shading: &Value,
        space: &Arc<ColorSpace>,
        way: Way,
        resources: &Resources<'_>,
    ) {
        let Some((number, chosen, dict)) = self.shading_operator(span) else {
            return;
        };
        let item = self.shades.get(number).and_then(|shade| shade.item);
        for at in item.into_iter().chain(chosen) {
            self.drawn_here(at);
        }
        if item.is_none() && chosen.is_none() || self.pass.frame() != Frame::Plain {
            return;
        }
        let kind = shading.dict().and_then(|d| d.get(b"ShadingType"));
        let kind = kind.and_then(Object::as_int).unwrap_or(0);
        let context = self.context(number, kind, space, way, resources);
        if let Some(finder) = chosen.and_then(|at| self.finders.get_mut(&at)) {
            let find = (dict, number, Some(context));
            (finder.finds).keep_inside(find, &mut self.pass.out.stored);
        }
    }

    /// A path or a text of the operator `by` is painted in a shading pattern.
    pub(super) fn shading_pattern(&mut self, pattern: &PatternRef<'_>, by: Target, way: Way) {
        let Some((space, kind)) = &pattern.shading else {
            return;
        };
        if let Some(id) = pattern.id {
            self.ran.keep(id, &mut self.pass.out.stored);
        }
        let shading = pattern.pattern.key(b"Shading");
        let at = match (shading.as_ref().and_then(object_id), pattern.id) {
            (Some(id), _) => ShadingAt::Object(id),
            (None, Some(id)) => ShadingAt::Pattern(id),
            // A shading of its own in a pattern of its own: no item, and no `sh` finds it.
            (None, None) => return,
        };
        let (ShadingAt::Object(id) | ShadingAt::Pattern(id)) = at else {
            return;
        };
        let item = Target::Object(id);
        let named = self.items.contains_key(&item);
        if named {
            self.runs(item, true);
            self.drawn_here(item);
        }
        let shared = self.operators && matches!(at, ShadingAt::Object(_));
        if !named && !shared {
            return;
        }
        let number = self.shade(at, None, false);
        if let Some(shade) = self.shades.get_mut(number) {
            shade.foreign.get_or_insert(by);
        }
        if named && self.pass.frame() == Frame::Plain {
            self.context(number, i64::from(*kind), space, way, &pattern.resources);
        }
    }

    /// The context of a use of the shading `number`.
    fn context(
        &mut self,
        number: usize,
        kind: i64,
        space: &Arc<ColorSpace>,
        way: Way,
        resources: &Resources<'_>,
    ) -> usize {
        let defaults = self.defaults_in(resources);
        let around = (self.pass.group_state(), defaults);
        let same =
            |known: &Context| known.way == way && known.around == around && known.space.same(space);
        let (known, count) = match self.shades.get(number) {
            Some(shade) => (
                shade.contexts.iter().position(same),
                shade.contexts.len() as u64,
            ),
            None => (None, 0),
        };
        self.pass.spend(count);
        if let Some(known) = known {
            return known;
        }
        let (own, verdict) = self.verdict(space, &around.1);
        let Some(shade) = self.shades.get_mut(number) else {
            return 0;
        };
        shade.kind = kind;
        let alike = |known: &Context| match (&known.verdict, &verdict) {
            (Verdict::Stays, Verdict::Stays) => true,
            (Verdict::Converts, Verdict::Converts) => {
                known.kind == own && (own.as_is() || known.way == way && known.space.same(space))
            }
            _ => false,
        };
        let new = shade.contexts.len();
        let class = shade.contexts.iter().position(alike).unwrap_or(new);
        let context = Context {
            way,
            space: space.clone(),
            kind: own,
            around,
            verdict,
            class,
        };
        (shade.contexts).keep_bare(context, &mut self.pass.out.stored);
        new
    }

    /// Whether a shading or an image in `space` is to be converted here, and may be (D3).
    pub(super) fn verdict(
        &mut self,
        space: &Arc<ColorSpace>,
        defaults: &Defaults,
    ) -> (Kind, Verdict) {
        #[cfg(test)]
        super::tests::count(|counts| counts.judged += 1);
        let kind = self.pass.colors.kind(space);
        if kind == Kind::No {
            return (kind, Verdict::Stays);
        }
        let bare = match space.as_ref() {
            ColorSpace::Indexed { base, .. } => base.as_ref(),
            space => space,
        };
        if let ColorSpace::Separation { alternate, .. } | ColorSpace::DeviceN { alternate, .. } =
            bare
        {
            let alternate = self.pass.colors.kind(alternate);
            if alternate == Kind::No || alternate.as_is() {
                return (kind, Verdict::Stays);
            }
            if alternate == Kind::Translate {
                let text = "a spot colour whose alternate space would have to be converted: its \
                            definition belongs to all objects in that ink";
                let reason = self.reason(code::SPOT_DEFINITION, text);
                return (kind, Verdict::Refused(reason));
            }
        }
        if let Some((code, text)) = self.pass.refused_here(kind, space) {
            return (kind, Verdict::Refused(self.refused(code, text)));
        }
        match defaults.get(self.family(kind, space)) {
            Some(Some(reason)) => (kind, Verdict::Refused(reason.clone())),
            _ => (kind, Verdict::Converts),
        }
    }

    /// The family of the Device space that `space` of the kind `kind` is written in, as in
    /// [`Defaults`].
    pub(super) fn family(&mut self, kind: Kind, space: &ColorSpace) -> usize {
        let written = match (kind, space) {
            (Kind::Object, ColorSpace::Indexed { base, .. }) => self.pass.colors.kind(base),
            _ => kind,
        };
        match (written, self.pass.colors.target.model) {
            (Kind::GrayDevice, _) | (_, Model::Gray) => 0,
            (_, Model::Rgb) => 1,
            (_, Model::Cmyk) => 2,
        }
    }

    /// The `/Default…` entries of `resources` that stand in the way of a written Device colour
    /// (ISO 32000-2, 8.6.5.6); each dictionary is asked once.
    pub(super) fn defaults_in(&mut self, resources: &Resources<'_>) -> Defaults {
        let Some(holder) = resources.holder() else {
            return Defaults::default();
        };
        let indirect = resources.id().is_some();
        let key = (holder, indirect, resources.path().to_vec());
        if let Some(known) = self.defaults.get(&key) {
            return known.clone();
        }
        // The names are looked for among all entries.
        let doc: &Document = self.pass.colors.doc;
        let spaces = resources.dict().get(b"ColorSpace");
        let entries = spaces.and_then(|own| at_end(doc, own, |own| Some(own.as_dict()?.len())));
        let mut found = Defaults::default();
        if !self.pass.spend(entries.unwrap_or(0) as u64) {
            return found;
        }
        if let Some(own) = defaults_of(resources, &self.pass.colors.places) {
            for ((slot, value), name) in found.iter_mut().zip(&own.1).zip(DEFAULT_NAMES) {
                let Some(value) = value else {
                    continue;
                };
                let value = value.object().unwrap_or(&Object::Null);
                if !default_is_p(self.pass.colors.doc, self.pass.colors, value) {
                    let text = format!(
                        "a colour written here would be read through /{} (obj {} {})",
                        String::from_utf8_lossy(name),
                        holder.num,
                        holder.r#gen
                    );
                    *slot = Some(self.refused(code::NOT_READY, &text));
                }
            }
        }
        let stored = &mut self.pass.out.stored;
        self.defaults.keep_at(key, stored, || found.clone());
        found
    }

    /// Converts each shading that an item needs, once for each way and space.
    pub(super) fn decide_shadings(&mut self, doc: &Document, limits: &Limits) -> Result<(), Error> {
        for number in 0..self.shades.len() {
            let Some(shade) = self.shades.get(number) else {
                continue;
            };
            let open = |at: &Target| self.items.get(at).is_some_and(|item| item.left.is_none());
            if !shade.item.iter().chain(&shade.finders).any(open) {
                continue;
            }
            for index in 0..shade.contexts.len() {
                let verdict = self.decide_shading(doc, limits, number, index)?;
                let shade = self.shades.get_mut(number);
                let context = shade.and_then(|shade| shade.contexts.get_mut(index));
                if let (Some(context), Some(verdict)) = (context, verdict) {
                    context.verdict = verdict;
                }
            }
        }
        // A context alike to one before it shares what became of that.
        for shade in &mut self.shades {
            for index in 0..shade.contexts.len() {
                let class = shade.contexts.get(index).map_or(index, |own| own.class);
                if class == index {
                    continue;
                }
                let first = match shade.contexts.get(class).map(|first| &first.verdict) {
                    Some(Verdict::Refused(reason)) => Verdict::Refused(reason.clone()),
                    Some(Verdict::Stays) => Verdict::Stays,
                    Some(Verdict::Done(_)) => Verdict::Alike,
                    _ => continue,
                };
                if let Some(own) = shade.contexts.get_mut(index) {
                    own.verdict = first;
                }
            }
        }
        Ok(())
    }

    fn decide_shading(
        &mut self,
        doc: &Document,
        limits: &Limits,
        number: usize,
        index: usize,
    ) -> Result<Option<Verdict>, Error> {
        let Some(shade) = self.shades.get(number) else {
            return Ok(None);
        };
        let context = shade.contexts.get(index).filter(|own| own.class == index);
        let Some(context) = context.filter(|own| matches!(own.verdict, Verdict::Converts)) else {
            return Ok(None);
        };
        // The data of a mesh are read anew for each conversion.
        let mesh = |id: &ObjId| {
            let parsed = doc.get(*id).ok().flatten()?;
            let Body::Stream(stream) = &parsed.body else {
                return None;
            };
            stream.dict.get(b"Function").is_none().then_some(*id)
        };
        if let (ShadingAt::Object(id) | ShadingAt::Pattern(id), Kind::Translate) =
            (&shade.at, context.kind)
            && let Some(id) = mesh(id)
        {
            let left = limits.work.saturating_sub(self.pass.out.work);
            let cost = shade.cost.unwrap_or_else(|| decode_cost(doc, id, left));
            super::work(&mut self.pass, cost)?;
            if let Some(shade) = self.shades.get_mut(number) {
                shade.cost = Some(cost);
            }
        }
        let Some(shade) = self.shades.get(number) else {
            return Ok(None);
        };
        let Some(context) = shade.contexts.get(index) else {
            return Ok(None);
        };
        #[cfg(test)]
        super::tests::count(|counts| counts.opened += 1);
        let memory = limits.memory.saturating_sub(self.pass.out.stored);
        let (way, space) = (context.way, context.space.clone());
        let unreadable = (code::NOT_READY, "shading unreadable".to_string());
        let made = if context.kind == Kind::Object {
            match crate::spaces::indexed_device(self.pass.colors, &space, way) {
                Ok((name, table)) => {
                    let ColorSpace::Indexed { hival, .. } = space.as_ref() else {
                        return Ok(None);
                    };
                    let array = Object::Array(vec![
                        Object::Name(Name::new(&b"Indexed"[..])),
                        Object::Name(Name::new(name)),
                        Object::Int(i64::from(*hival)),
                        Object::Str(table),
                    ]);
                    respaced(doc, &shade.at, shade.entry.as_ref(), array, memory)?.ok_or(unreadable)
                }
                Err(text) => Err((code::NOT_READY, text)),
            }
        } else {
            let mut own = Collected::default();
            own.work = self.pass.out.work;
            let used = ShadingUse {
                contexts: vec![(way, context.kind, space)],
                places: BTreeSet::from([String::new()]),
                entry: shade.entry.clone(),
                shading_type: shade.kind,
            };
            own.shadings.insert(shade.at.clone(), used);
            let none = UseIndex::default();
            let mut rewrite = crate::spaces::Rewrite::new(doc, &[], &[], [&none; 2], 0, 0);
            let bounds = (memory, limits.mesh_rounds, limits.work);
            let colors = &mut *self.pass.colors;
            let sampled = &mut self.sampled;
            let made = decide_on(doc, colors, &mut own, &mut rewrite, bounds, sampled)?;
            self.pass.out.work = own.work;
            let refused = own.refusals.into_iter().next();
            match refused.and_then(|(code, kinds)| Some((code, kinds.into_iter().next()?.0))) {
                Some(refusal) => Err(refusal),
                None => Ok(made),
            }
        };
        Ok(Some(match made {
            Ok(made) if made.is_empty() => Verdict::Stays,
            Ok(made) => {
                self.pass.out.store(made.bytes);
                if self.pass.out.stored > limits.memory {
                    return Err(Error::new(code::LIMIT, "memory limit exceeded"));
                }
                Verdict::Done(made)
            }
            Err((code::LIMIT, text)) => return Err(Error::new(code::LIMIT, text)),
            Err((code, text)) => Verdict::Refused(self.refused(code, &text)),
        }))
    }

    /// Who else has the shadings that a chosen `sh` is to change: what a failed page reaches, and
    /// what no page ran (D4). One walk over the objects, and only where such an `sh` is.
    pub(super) fn find_unrun(&mut self, doc: &Document, limits: &Limits) -> Result<(), Error> {
        let changes = |shade: &Shade| shade.contexts.iter().any(|own| own.verdict.is_done());
        let asks = |shade: &&mut Shade| {
            shade.item.is_none() && !shade.finders.is_empty() && changes(shade)
        };
        let mut any = self.asks_for_pictures();
        for shade in self.shades.iter_mut().filter(asks) {
            any = true;
            let id = match &shade.at {
                ShadingAt::Object(id) | ShadingAt::Pattern(id) => *id,
                ShadingAt::Entry { dict, .. } => match dict {
                    EntryDict::Res(dict) => dict.holder,
                    EntryDict::Sub(id) => *id,
                },
            };
            if let Some(page) = self.reach.by(id) {
                let page = Target::Object(page.unwrap_or(id));
                shade.foreign.get_or_insert(page);
            }
        }
        if !any {
            return Ok(());
        }
        let mut seen = BTreeSet::new();
        for (number, generation) in states::live(doc.store()) {
            let id = ObjId::new(number, generation);
            let Ok(Some(parsed)) = doc.get(id) else {
                continue;
            };
            let dict = match &parsed.body {
                Body::Object(Object::Dict(dict)) => dict,
                Body::Stream(stream) => {
                    self.masks_of(doc, id, &stream.dict);
                    &stream.dict
                }
                Body::Object(_) => continue,
            };
            let ran = self.ran.contains(&id);
            let kind = dict.get(b"PatternType");
            if kind.and_then(|own| at_end(doc, own, Object::as_int)) == Some(2) {
                let shading = dict.get(b"Shading").and_then(Object::as_ref_id);
                if let (Some(shading), false) = (shading, ran) {
                    self.also(ShadingAt::Object(shading), id);
                }
            } else if let Some(resources) = dict.get(b"Resources")
                && dict.get(b"Type").and_then(Object::as_name) != Some(b"Pages")
            {
                self.held_by(doc, id, ran, resources, &mut seen);
            }
            if !self.pass.spend(1) || self.pass.out.stored > limits.memory {
                return Err(Error::new(code::LIMIT, "work limit exceeded"));
            }
        }
        Ok(())
    }

    /// The object `user` has the shading at `at`, if an item needs it.
    fn also(&mut self, at: ShadingAt, user: ObjId) {
        let number = self.shade_at.get(&at).copied();
        if let Some(shade) = number.and_then(|number| self.shades.get_mut(number)) {
            shade.foreign.get_or_insert(Target::Object(user));
        }
    }

    /// The shadings in the `resources` of `user`; of one that `ran` the patterns written in them
    /// alone, whose paints are events. A dictionary that several have is gone over once.
    fn held_by(
        &mut self,
        doc: &Document,
        user: ObjId,
        ran: bool,
        resources: &Object,
        seen: &mut BTreeSet<(ObjId, bool, bool)>,
    ) {
        let own = end_of(doc, resources);
        for (key, pattern) in [(&b"Shading"[..], false), (&b"Pattern"[..], true)] {
            if ran && !pattern {
                continue;
            }
            // Nothing is copied: many objects can have one large dictionary.
            at_end(doc, resources, |all| {
                let value = all.as_dict()?.get(key)?;
                let sub = end_of(doc, value);
                if let Some(id) = sub.or(own)
                    && !seen.keep((id, ran, pattern), &mut self.pass.out.stored)
                {
                    return None;
                }
                at_end(doc, value, |entries| {
                    self.in_entries(entries, pattern, (sub, own), user)
                })
            });
        }
    }

    /// The shadings that `entries` have, a `/Shading` or `/Pattern` dictionary of `user`. `sub`, `own`:
    /// its own number and that of the resources.
    fn in_entries(
        &mut self,
        entries: &Object,
        pattern: bool,
        (sub, own): (Option<ObjId>, Option<ObjId>),
        user: ObjId,
    ) -> Option<()> {
        let entries = entries.as_dict()?;
        if !self.pass.spend(entries.len() as u64) {
            return None;
        }
        #[cfg(test)]
        super::tests::count(|counts| counts.gone += entries.len() as u64);
        for (name, entry) in entries.iter() {
            let at = match (entry, pattern) {
                (Object::Ref(id), false) => ShadingAt::Object(*id),
                (Object::Dict(pattern), true) => match pattern.get(b"Shading") {
                    Some(Object::Ref(id)) => ShadingAt::Object(*id),
                    _ => continue,
                },
                (_, true) => continue,
                (_, false) => ShadingAt::Entry {
                    dict: match (sub, own) {
                        (Some(sub), _) => EntryDict::Sub(sub),
                        (None, own) => {
                            EntryDict::Res(own.map_or(ResDict::own(user), ResDict::object))
                        }
                    },
                    pattern: false,
                    name: name.clone(),
                },
            };
            self.also(at, user);
        }
        Some(())
    }

    /// What becomes of the chosen shadings and of every chosen `sh`. `copies`: the `sh` that may
    /// take copies, all where it is absent.
    pub(super) fn settle(&mut self, copies: Option<&BTreeSet<Target>>) -> Outcomes {
        let contexts = self.reason(code::CONTEXT, CONTEXTS);
        let masked = self.reason(code::CONTEXT, MASKED);
        let two = self.reason(code::CONTEXT, TWO_WAYS);
        let direct = self.reason(code::NOT_READY, DIRECT);
        let mut fates = Outcomes::new();
        let mut steps = 0;
        // By shading: whether it is converted, and what hinders an `sh` that needs it so.
        let mut shades: Vec<(bool, Option<Fate>)> = Vec::with_capacity(self.shades.len());
        for shade in &self.shades {
            steps += 1 + shade.contexts.len();
            let refused = shade.contexts.iter().find_map(|own| match &own.verdict {
                Verdict::Refused(reason) => Some(reason.clone()),
                _ => None,
            });
            let converts = shade.contexts.iter().any(|own| own.verdict.is_done());
            let several = converts && shade.contexts.iter().any(|own| own.class != 0);
            let own = if shade.stuck {
                Some(direct.clone())
            } else {
                refused.or(several.then(|| contexts.clone()))
            };
            let known = shade.item.and_then(|at| Some((at, self.items.get(&at)?)));
            let fate = known.map(|(at, item)| {
                let fate = match (&item.left, &own) {
                    (Some(reason), _) => Fate::Left(reason.clone()),
                    _ if !item.plain => Fate::Same,
                    _ if item.masked => Fate::Left(masked.clone()),
                    (_, Some(reason)) => Fate::Left(reason.clone()),
                    _ if converts => Fate::Place,
                    _ => Fate::Same,
                };
                fates.insert(at, fate.clone());
                fate
            });
            let hinders = match (fate, own) {
                (Some(Fate::Place), _) => None,
                (_, Some(reason)) => Some(Fate::Left(reason)),
                (_, None) if shade.foreign.is_some() => shade.foreign.map(Fate::Shared),
                (Some(Fate::Left(reason)), _) => Some(Fate::Left(reason)),
                _ => None,
            };
            shades.push((converts, hinders));
        }
        let allowed =
            |at: &Target| self.copy_shared && copies.is_none_or(|copies| copies.contains(at));
        // Whether copies can serve an `sh`: one way, and one result in each dictionary.
        let copied = |finder: &Finder| {
            if finder.stuck {
                return Fate::Left(direct.clone());
            }
            let mut way = None;
            let mut dicts = BTreeMap::new();
            for (dict, number, index) in &finder.finds {
                let Some(own) = index.and_then(|index| self.found(*number, index)) else {
                    continue;
                };
                let moves = own.verdict.is_done() && !own.kind.as_is();
                let one = *dicts.entry(*dict).or_insert(own.class) == own.class
                    && (!moves || *way.get_or_insert(own.way) == own.way);
                if !one {
                    return Fate::Left(two.clone());
                }
            }
            Fate::Copy
        };
        let mut stays = Vec::new();
        for (at, finder) in &self.finders {
            let Some(item) = self.items.get(at) else {
                continue;
            };
            steps += 1 + finder.finds.len();
            let found = || {
                let finds = finder.finds.iter();
                finds.filter_map(|(_, number, index)| {
                    Some((*number, self.found(*number, (*index)?)?))
                })
            };
            let refused = found().find_map(|(_, own)| match &own.verdict {
                Verdict::Refused(reason) => Some(reason.clone()),
                _ => None,
            });
            let needs = || found().filter(|(_, own)| own.verdict.is_done());
            let hinders = || needs().filter_map(|(number, _)| shades.get(number)?.1.as_ref());
            let hinder = || {
                let left = hinders().find(|fate| matches!(fate, Fate::Left(_)));
                left.or_else(|| hinders().next()).cloned()
            };
            let fate = match (&item.left, refused) {
                (Some(reason), _) => Fate::Left(reason.clone()),
                _ if !item.plain => Fate::Same,
                _ if item.masked => Fate::Left(masked.clone()),
                (_, Some(reason)) => Fate::Left(reason),
                _ if needs().next().is_none() => Fate::Same,
                _ => match hinder() {
                    None => Fate::Place,
                    Some(_) if allowed(at) => copied(finder),
                    Some(fate) => fate,
                },
            };
            if matches!(fate, Fate::Left(_) | Fate::Shared(_)) {
                stays.push(*at);
            }
            fates.insert(*at, fate);
        }
        // An `sh` that stays keeps its shadings, and with them the other `sh` that find these.
        let mut kept = BTreeSet::new();
        while let Some(at) = stays.pop() {
            let Some(finder) = self.finders.get(&at) else {
                continue;
            };
            steps += finder.finds.len();
            for (_, number, index) in &finder.finds {
                let (Some(shade), Some(_)) = (self.shades.get(*number), index) else {
                    continue;
                };
                let converts = shades.get(*number).is_some_and(|shade| shade.0);
                let placed = shade.item.and_then(|item| fates.get(&item)) == Some(&Fate::Place);
                if !converts || placed || !kept.insert(*number) {
                    continue;
                }
                steps += shade.finders.len();
                for other in &shade.finders {
                    let Some(fate) = fates.get_mut(other).filter(|fate| **fate == Fate::Place)
                    else {
                        continue;
                    };
                    *fate = match self.finders.get(other).filter(|_| allowed(other)) {
                        Some(finder) => copied(finder),
                        None => Fate::Shared(at),
                    };
                    if matches!(fate, Fate::Left(_) | Fate::Shared(_)) {
                        stays.push(*other);
                    }
                }
            }
        }
        self.pass.spend(steps as u64);
        fates
    }

    pub(super) fn found(&self, number: usize, index: usize) -> Option<&Context> {
        self.shades.get(number)?.contexts.get(index)
    }
}

impl Context {
    /// The result, which stays no longer.
    pub(super) fn take(&mut self) -> Verdict {
        std::mem::replace(&mut self.verdict, Verdict::Alike)
    }

    /// The context whose result this one has; `None`: nothing is written for it.
    pub(super) fn result(&self) -> Option<usize> {
        self.verdict.is_done().then_some(self.class)
    }
}
