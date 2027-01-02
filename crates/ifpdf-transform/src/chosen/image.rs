//! Image objects of a list: an image is converted for all that draw it, its space is written in
//! the image itself.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_content::{ColorSpace, GState, Image, Src};
use ifpdf_model::{Dict, Document, Name, ObjId, Object, Resources, Value};

use super::shading::{Around, Fate, MASKED, Verdict};
use super::{Chosen, Reason, Target, place};
use crate::error::{Error, code};
use crate::images::{Images, decide, respaced};
use crate::pass::{
    Collected, Frame, Held, ImageContext, ImageUse, KeepList, KeepMap, Kind, UseIndex, Way, at_end,
    bpc_key, end_of, last,
};
use crate::run::{Limits, Prepared};

const TWO_WAYS: &str = "image in different contexts";

/// A chosen image over its runs.
pub(super) struct Picture {
    /// That of the first run.
    image: Image,
    /// The ways and spaces seen, each judged once.
    seen: Vec<Seen>,
}

struct Seen {
    way: Way,
    space: Arc<ColorSpace>,
    around: Around,
    kind: Kind,
    verdict: Result<bool, Reason>,
}

impl Held for Picture {}
impl Held for Vec<ObjId> {}

/// What is known of the image objects.
#[derive(Default)]
pub(super) struct Pictures {
    seen: BTreeMap<ObjId, Picture>,
    /// The images to convert and their masks with `/Matte`, each with the images that have it for a
    /// mask.
    users: BTreeMap<ObjId, Vec<ObjId>>,
    /// The images to convert, each with its mask with `/Matte`.
    wanted: BTreeMap<ObjId, Option<ObjId>>,
    /// The new images.
    made: Images,
}

/// The images that `dict` names as its masks.
fn masks<'a>(doc: &'a Document, dict: &'a Dict) -> impl Iterator<Item = ObjId> + 'a {
    let keys = [&b"SMask"[..], b"Mask"].into_iter();
    keys.filter_map(move |key| end_of(doc, dict.get(key)?))
}

/// The soft mask of an image whose samples are mixed with the colour `/Matte`, which is written
/// anew with the image.
fn matte(doc: &Document, dict: &Dict) -> Option<ObjId> {
    let mask = end_of(doc, dict.get(b"SMask")?)?;
    let value = doc.value(mask).ok().flatten()?;
    let matte = last(doc, value.dict()?.get(b"Matte")?)?;
    (matte != Object::Null).then_some(mask)
}

impl Chosen<'_, '_, '_> {
    /// A paint of the image object `value`.
    pub(super) fn picture_paint(
        &mut self,
        value: &Value,
        image: &Image,
        state: &GState<'_>,
        resources: &Resources<'_>,
    ) {
        let (Some(id), Some(dict)) = (value.id(), value.dict()) else {
            return;
        };
        let doc: &Document = self.pass.colors.doc;
        if self.objects {
            // Its masks are painted with it.
            for mask in masks(doc, dict) {
                self.runs(Target::Object(mask), true);
                self.drawn_as_mask(Target::Object(mask));
            }
        }
        let at = Target::Object(id);
        if !self.items.contains_key(&at) {
            return;
        }
        self.runs(at, true);
        self.drawn_here(at);
        let (Some(space), Frame::Plain) = (&image.space, self.pass.frame()) else {
            return;
        };
        let own = dict.get(b"Intent").and_then(Object::as_name).map(Name::new);
        let intent = own.as_ref().unwrap_or(&state.intent);
        let way = self.pass.colors.way(intent, bpc_key(state.black_point));
        let around = (self.pass.group_state(), self.defaults_in(resources));
        if let Some(known) = self.pictures.seen.get(&id) {
            let count = known.seen.len() as u64;
            let same = |own: &Seen| own.way == way && own.around == around && own.space.same(space);
            let seen = known.seen.iter().any(same);
            self.pass.spend(count);
            if seen {
                return;
            }
        }
        let (kind, verdict) = self.verdict(space, &around.1);
        let verdict = match verdict {
            Verdict::Refused(reason) => Err(reason),
            Verdict::Converts => Ok(true),
            _ => Ok(false),
        };
        // An unreadable value may be an opacity.
        let opaque = || ifpdf_image::smask::in_data(doc, image) == Ok(0);
        let verdict = match verdict {
            Ok(true) if kind == Kind::Translate && !opaque() => {
                Err(self.refused(code::NOT_READY, "JPX with SMaskInData"))
            }
            verdict => verdict,
        };
        let stored = &mut self.pass.out.stored;
        let known = self.pictures.seen.keep_at(id, stored, || Picture {
            image: image.clone(),
            seen: Vec::new(),
        });
        let seen = Seen {
            way,
            space: space.clone(),
            around,
            kind,
            verdict,
        };
        known.seen.keep_bare(seen, stored);
    }

    /// The images to convert, before the walk over the objects asks who else has them.
    pub(super) fn want_pictures(&mut self, doc: &Document) {
        let masked = self.reason(code::CONTEXT, MASKED);
        let context = self.reason(code::CONTEXT, TWO_WAYS);
        let stored = &mut self.pass.out.stored;
        for (id, picture) in &self.pictures.seen {
            let Some(item) = self.items.get_mut(&Target::Object(*id)) else {
                continue;
            };
            let Some(first) = picture.seen.first() else {
                continue;
            };
            let refused = picture
                .seen
                .iter()
                .find_map(|own| own.verdict.clone().err());
            let changes = |own: &Seen| own.verdict == Ok(true);
            // Only a space that is written as the Device one has no way.
            let alike = |own: &Seen| {
                own.kind == first.kind
                    && (first.kind.as_is() || own.way == first.way && own.space.same(&first.space))
            };
            let fate = if item.masked {
                Fate::Left(masked.clone())
            } else if let Some(reason) = refused {
                Fate::Left(reason)
            } else if !picture.seen.iter().any(changes) {
                Fate::Same
            } else if !picture.seen.iter().all(|own| changes(own) && alike(own)) {
                Fate::Left(context.clone())
            } else {
                Fate::Place
            };
            if fate == Fate::Place && item.left.is_none() {
                let dict = match &picture.image.dict {
                    Src::Value(value) => value.dict(),
                    Src::Inline(_) => None,
                };
                let translate = first.kind == Kind::Translate;
                let matte = dict.filter(|_| translate).and_then(|dict| matte(doc, dict));
                self.pictures.wanted.keep_at(*id, stored, || matte);
                for id in [Some(*id), matte].into_iter().flatten() {
                    self.pictures.users.keep_at(id, stored, Vec::new);
                }
            }
            item.fate = Some(fate);
        }
    }

    /// The walk over the objects has to ask who else has an image.
    pub(super) fn asks_for_pictures(&self) -> bool {
        !self.pictures.wanted.is_empty()
    }

    /// The image `user` of the walk: what it has for masks.
    pub(super) fn masks_of(&mut self, doc: &Document, user: ObjId, dict: &Dict) {
        let image = |own: &Object| (own.as_name() == Some(b"Image")).then_some(());
        if dict
            .get(b"Subtype")
            .and_then(|own| at_end(doc, own, image))
            .is_none()
        {
            return;
        }
        for mask in masks(doc, dict) {
            if let Some(users) = self.pictures.users.get_mut(&mask) {
                users.keep_bare(user, &mut self.pass.out.stored);
            }
        }
    }

    /// What becomes of the images that are to be converted.
    pub(super) fn settle_pictures(&mut self, doc: &Document, limits: &Limits) -> Result<(), Error> {
        let wanted = std::mem::take(&mut self.pictures.wanted);
        let users = std::mem::take(&mut self.pictures.users);
        // The images that one mask with `/Matte` ties together; any other is alone.
        let mut tied: BTreeMap<(ObjId, bool), Vec<ObjId>> = BTreeMap::new();
        for (id, matte) in &wanted {
            let other = users.get(id).and_then(|users| users.first());
            if let Some(user) = other {
                self.share(*id, *user);
            }
            let key = matte.map_or((*id, false), |mask| (mask, true));
            tied.entry(key).or_default().push(*id);
        }
        for ((mask, matted), ids) in tied {
            self.pass.spend(ids.len() as u64);
            let stays = |id: &ObjId| {
                let item = self.items.get(&Target::Object(*id));
                item.is_none_or(|item| item.fate != Some(Fate::Place))
            };
            let own = ids.iter().find(|id| stays(id));
            let others = users.get(&mask).filter(|_| matted);
            let tied: BTreeSet<ObjId> = ids.iter().copied().collect();
            let other = others.and_then(|users| users.iter().find(|id| !tied.contains(id)));
            if let Some(user) = other.or(own).copied() {
                self.share_all(&ids, user);
                continue;
            }
            #[cfg(test)]
            super::tests::count(|counts| counts.opened += 1);
            let refused = self.make(doc, &ids, limits)?;
            let first = refused.keys().next().copied();
            for (id, reason) in refused {
                if let Some(item) = self.items.get_mut(&Target::Object(id)) {
                    item.fate = Some(Fate::Left(reason));
                }
            }
            if let Some(user) = first {
                self.share_all(&ids, user);
            }
        }
        Ok(())
    }

    fn share_all(&mut self, ids: &[ObjId], user: ObjId) {
        for id in ids.iter().filter(|id| **id != user) {
            self.share(*id, user);
        }
    }

    fn share(&mut self, id: ObjId, user: ObjId) {
        let item = self.items.get_mut(&Target::Object(id));
        if let Some(item) = item.filter(|item| item.fate == Some(Fate::Place)) {
            item.fate = Some(Fate::Shared(Target::Object(user)));
        }
    }

    /// Makes the new images `ids`: all of them, or none and which are refused.
    fn make(
        &mut self,
        doc: &Document,
        ids: &[ObjId],
        limits: &Limits,
    ) -> Result<BTreeMap<ObjId, Reason>, Error> {
        let mut own = Collected::default();
        let mut made = Images::default();
        let mut refused = BTreeMap::new();
        for id in ids {
            let Some(picture) = self.pictures.seen.get(id) else {
                continue;
            };
            let Some(Seen {
                way, space, kind, ..
            }) = picture.seen.first()
            else {
                continue;
            };
            if *kind != Kind::Object {
                let context = ImageContext {
                    way: *way,
                    kind: *kind,
                    space: space.clone(),
                    image: picture.image.clone(),
                };
                let used = ImageUse {
                    contexts: vec![context],
                    places: BTreeSet::from([place(Target::Object(*id))]),
                };
                own.images.insert(*id, used);
                continue;
            }
            // An array that others may use: the image gets one of its own.
            let edit = crate::spaces::indexed_device(self.pass.colors, space, *way)
                .map(|(name, table)| respaced(*id, &picture.image, space, name, table));
            match edit {
                Ok(edit) => {
                    made.spaces += 1;
                    made.removed_refs += edit.iter().filter(|(_, gone)| *gone).count();
                    made.bytes += edit.iter().map(|(edit, _)| edit.bytes()).sum::<usize>();
                    made.edits.extend(edit.map(|(edit, _)| edit));
                }
                Err(text) => {
                    refused.insert(*id, self.refused(code::NOT_READY, &text));
                }
            }
        }
        if !own.images.is_empty() {
            let memory = limits.memory.saturating_sub(self.pass.out.stored);
            let none = UseIndex::default();
            let mut rewrite = crate::spaces::Rewrite::new(doc, &[], &[], [&none; 2], 0, 0);
            let bounds = (memory, limits.work);
            made = decide(doc, self.pass.colors, &mut own, &mut rewrite, bounds)?;
            for (code, kinds) in own.refusals {
                for (text, places) in kinds {
                    if code == code::LIMIT {
                        return Err(Error::new(code, text));
                    }
                    let reason = self.refused(code, &text);
                    let gone = ids
                        .iter()
                        .filter(|id| places.contains(&place(Target::Object(**id))));
                    for id in gone {
                        refused.entry(*id).or_insert_with(|| reason.clone());
                    }
                }
            }
        }
        if refused.is_empty() {
            self.pass.out.store(made.bytes);
            self.pictures.made.join(made);
        }
        match self.pass.out.stored > limits.memory {
            true => Err(Error::new(code::LIMIT, "memory limit exceeded")),
            false => Ok(refused),
        }
    }

    /// Writes the new images; their new masks get numbers from `next` on.
    pub(super) fn write_pictures(&mut self, prepared: &mut Prepared, next: &mut u32) {
        let mut made = std::mem::take(&mut self.pictures.made);
        let edits = made.edits.iter().enumerate();
        let edits: BTreeMap<ObjId, usize> = edits.map(|(at, edit)| (edit.id, at)).collect();
        for (image, dict, data) in made.masks {
            let id = ObjId::new(*next, 0);
            *next += 1;
            #[cfg(test)]
            super::tests::count(|counts| counts.searched += 1);
            let edit = edits.get(&image).and_then(|at| made.edits.get_mut(*at));
            if let Some(edit) = edit {
                edit.dict.insert(Name::new(&b"Mask"[..]), Object::Ref(id));
            }
            prepared.functions.push((id, dict, data));
        }
        prepared.images.append(&mut made.edits);
        let report = &mut prepared.report;
        report.images += made.converted;
        report.image_spaces += made.spaces;
        report.removed_refs += made.removed_refs;
        self.images.notes.append(&mut made.notes);
        for (note, places) in made.decoded {
            self.images.decoded.entry(note).or_default().extend(places);
        }
    }
}
