//! The end of a run with a list: the outcomes, the edits and what is written.
//!
use std::collections::{BTreeMap, BTreeSet, btree_map};

use ifpdf_content::edit::{self, Rewrite};
use ifpdf_model::{Body, Bytes, Document, Name, ObjId, Object};

use super::colour::{Edits, Names, Rank, pattern_space};
use super::shading::{Fate, Verdict};
use super::{Chosen, Item, Outcomes, Target, need_appearances, store, work};
use crate::error::{Error, code};
use crate::pass::{EntryDict, KeepMap, Pass, Places, ResDict, ShadingAt, at_end, end_of};
use crate::plan::ColorTarget;
use crate::report::Warning;
use crate::run::{Limits, Prepared, damaged_sources};
use crate::shadings::Shadings;
use crate::spaces::weight;

/// What one operand finds: by dictionary the shading and the context whose result it takes, `None`
/// for the shading as it is.
type Finds = Vec<(EntryDict, usize, Option<usize>)>;

/// The new entries of `/Shading`: what each names.
type Entries = BTreeMap<(EntryDict, Name), (usize, Option<usize>)>;

impl Chosen<'_, '_, '_> {
    /// The outcomes, and what has to be written for them.
    pub(super) fn conclude(
        mut self,
        doc: &Document,
        target: &ColorTarget,
        limits: &Limits,
    ) -> Result<(Prepared, Vec<Item>), Error> {
        if need_appearances(doc) {
            let text = "in the appearance of a field alone, which the reader makes anew \
                        (/NeedAppearances)";
            let reason = self.refused(code::NOT_READY, text);
            let gone = |item: &&mut super::Known| !item.pages.is_empty() && !item.lasting;
            for item in self.items.values_mut().filter(gone) {
                item.left.get_or_insert_with(|| reason.clone());
            }
        }
        self.decide_shadings(doc, limits)?;
        self.want_pictures(doc);
        self.find_unrun(doc, limits)?;
        self.settle_pictures(doc, limits)?;
        self.settle_inlines(limits)?;
        self.colours_failed();
        self.read_paths();
        let mut fates = self.settle(None);
        self.settle_colours(None, &mut fates);
        let (mut edits, mut entries, mut names) = self.edits(doc, &fates)?;
        // An edit that cannot be made comes back. The error is a limit: an object that a page names
        // and that does not read hinders no edit.
        let (mut streams, back) = edits.prepare_each(doc)?;
        if !back.is_empty() {
            // What hangs on an edit that cannot be made is left; then all is made once more from
            // the items that remain, with no copy that was not there before.
            for (span, error) in back {
                let reason = self.model_reason(&error);
                self.leave(super::target(&span), &reason);
                let (stream, stored) = (span.from.stream.id(), &mut self.pass.out.stored);
                self.colours.bad.keep_at(stream, stored, || reason);
            }
            let copied = fates.iter().filter(|(_, fate)| **fate == Fate::Copy);
            let copied: BTreeSet<Target> = copied.map(|(at, _)| *at).collect();
            fates = self.settle(Some(&copied));
            self.settle_colours(Some(&copied), &mut fates);
            (edits, entries, names) = self.edits(doc, &fates)?;
            streams = edits.prepare(doc)?;
        }
        let mut prepared = self.prepared(doc, &fates, entries, names)?;
        prepared.streams = streams;
        let scanned = self.pass.colors.take_scanned();
        self.pass.out.work = self.pass.out.work.saturating_add(scanned);
        if self.pass.out.stored > limits.memory || self.pass.out.work > limits.work {
            return Err(Error::new(code::LIMIT, "work or memory limit exceeded"));
        }
        #[cfg(test)]
        super::tests::count(|counts| {
            counts.steps = self.pass.out.work;
            counts.stored = self.pass.out.stored;
        });
        let zeros = self.zeros(&fates);
        let report = &mut prepared.report;
        if zeros > 0 {
            report.warnings.push(crate::run::opm_zero(zeros));
        }
        report.warnings.extend(damaged_sources(target));
        let damaged = std::mem::take(&mut self.pass.colors.damaged).into_iter();
        let damaged = damaged.map(|(message, places)| ((code::CONTENT, message), places));
        for (mask, text) in std::mem::take(&mut self.images.notes) {
            report.warnings.push(Warning {
                code: code::CONTENT.to_string(),
                message: text,
                places: vec![super::place(Target::Object(mask))],
            });
        }
        let decoded = std::mem::take(&mut self.images.decoded);
        for ((code, message), places) in decoded.into_iter().chain(damaged) {
            report.warnings.push(Warning {
                code: code.to_string(),
                message,
                places: places.into_iter().collect(),
            });
        }
        (report.warnings).sort_by(|a, b| (&a.code, &a.message).cmp(&(&b.code, &b.message)));
        for (at, fate) in fates {
            if let Some(item) = self.items.get_mut(&at) {
                item.fate = Some(fate);
            }
        }
        Ok((prepared, self.finish()))
    }

    /// The edits of the streams, and the entries that the new operands name. Operators that find the
    /// same in the same way have one name, free in every dictionary where they look.
    fn edits(
        &mut self,
        doc: &Document,
        fates: &Outcomes,
    ) -> Result<(Rewrite, Entries, Names), Error> {
        let mut all = Edits::new();
        let spaces = self.colour_names(doc, fates)?;
        self.colour_edits(&spaces, &mut all)?;
        self.own_edits(&spaces, fates, &mut all)?;
        for (at, inline) in &self.inlines {
            let open = self.items.get(at).is_some_and(|item| item.left.is_none());
            if let (true, Ok(Some(text))) = (open, &inline.result)
                && self.items.get(at).and_then(|item| item.fate.as_ref()) == Some(&Fate::Place)
            {
                store(&mut self.pass, text.len())?;
                all.push((inline.span, Rank::Instead, text.to_vec()));
            }
        }
        let mut names: BTreeMap<Finds, Name> = BTreeMap::new();
        let mut taken: BTreeMap<EntryDict, BTreeSet<Name>> = BTreeMap::new();
        let mut entries = Entries::new();
        let mut next = 0usize;
        for (at, finder) in &self.finders {
            if fates.get(at) != Some(&Fate::Copy) {
                continue;
            }
            let mut finds: BTreeMap<EntryDict, (usize, Option<usize>)> = BTreeMap::new();
            for (dict, number, index) in &finder.finds {
                let result = index.and_then(|index| self.found(*number, index)?.result());
                let find = finds.entry(*dict).or_insert((*number, None));
                find.1 = find.1.or(result);
            }
            let key: Finds = finds
                .iter()
                .map(|(dict, found)| (*dict, found.0, found.1))
                .collect();
            let name = match names.get(&key) {
                Some(name) => name.clone(),
                None => {
                    for dict in finds.keys() {
                        if let btree_map::Entry::Vacant(new) = taken.entry(*dict) {
                            let mut all = names_in(doc, &mut self.pass, *dict, b"Shading")?;
                            // One object can be the `/ColorSpace` too.
                            if let EntryDict::Sub(id) = dict {
                                all.extend(spaces.written.get(id).into_iter().flatten().cloned());
                            }
                            new.insert(all);
                        }
                    }
                    let free = |name: &Name| {
                        !self.missed.contains(name.as_bytes())
                            && !(finds.keys().filter_map(|dict| taken.get(dict)))
                                .any(|names| names.contains(name))
                    };
                    let name = loop {
                        work(&mut self.pass, 1 + finds.len() as u64)?;
                        let name = Name::new(format!("CV{next}"));
                        next += 1;
                        if free(&name) {
                            break name;
                        }
                    };
                    for (dict, found) in &finds {
                        entries.insert((*dict, name.clone()), *found);
                    }
                    let held =
                        (key.len() * 2 + 1) * size_of::<((EntryDict, Name), (usize, [usize; 2]))>();
                    self.pass.out.stored = self.pass.out.stored.saturating_add(held);
                    names.insert(key, name.clone());
                    name
                }
            };
            let text = format!("{} sh", crate::pass::name_token(name.as_bytes()));
            store(&mut self.pass, text.len())?;
            all.push((finder.span, Rank::Instead, text.into_bytes()));
        }
        all.sort_by_key(|(span, rank, _)| (span.from, *rank));
        let mut rewrite = Rewrite::new();
        for (span, _, bytes) in all {
            rewrite.replace(edit::Scope::Object, span, bytes);
        }
        Ok((rewrite, entries, spaces))
    }

    /// The objects and entries for the items that change: the shadings in place, then the copies.
    fn prepared(
        &mut self,
        doc: &Document,
        fates: &Outcomes,
        entries: Entries,
        names: Names,
    ) -> Result<Prepared, Error> {
        let mut prepared = Prepared::default();
        prepared.places = self.pass.colors.places.clone();
        let visible = self.visible();
        let mut next = doc.store().next_id().num;
        let mut numbers = BTreeMap::new();
        let mut placed: BTreeSet<(usize, usize)> = BTreeSet::new();
        for (at, fate) in fates.iter().filter(|(_, fate)| **fate == Fate::Place) {
            debug_assert!(*fate == Fate::Place);
            let finds = self.finders.get(at).map(|finder| &finder.finds);
            for (_, number, index) in finds.into_iter().flatten() {
                let result = index.and_then(|index| self.found(*number, index)?.result());
                placed.extend(result.map(|result| (*number, result)));
            }
            if let Target::Object(id) = at {
                let ats = [ShadingAt::Object(*id), ShadingAt::Pattern(*id)];
                for number in ats.iter().filter_map(|at| self.shade_at.get(at)) {
                    placed.insert((*number, 0));
                }
            }
        }
        self.write_pictures(&mut prepared, &mut next);
        for (number, index) in placed {
            let Some(mut made) = self.taken(number, index) else {
                continue;
            };
            made.number_on(&mut next, &mut numbers)?;
            count(&mut prepared, &made);
            prepared.functions.append(&mut made.functions);
            prepared.images.append(&mut made.streams);
            prepared.objects.extend(made.objects);
            for (_, (dict, name), value) in made.entries {
                enter(&mut prepared, dict, name, value);
            }
        }
        let wanted: BTreeSet<(usize, usize)> = (entries.values())
            .filter_map(|(number, index)| Some((*number, (*index)?)))
            .collect();
        let mut copies: BTreeMap<(usize, usize), ObjId> = BTreeMap::new();
        let mut plain = Vec::new();
        // The data of a mesh as they lie in the file, for all its copies.
        let mut sources: BTreeMap<ObjId, Bytes> = BTreeMap::new();
        for (number, index) in wanted {
            let Some(mut made) = self.taken(number, index) else {
                continue;
            };
            made.number_on(&mut next, &mut numbers)?;
            count(&mut prepared, &made);
            prepared.report.copies += 1;
            prepared.functions.append(&mut made.functions);
            if let Some(stream) = made.streams.pop() {
                let data = match stream.data {
                    Some(data) => data,
                    None => encoded(doc, &mut self.pass, stream.id, &mut sources)?,
                };
                let id = ObjId::new(next, 0);
                next += 1;
                prepared.functions.push((id, stream.dict, data));
                copies.insert((number, index), id);
            } else {
                let object = made.objects.pop().map(|(_, value)| value);
                let value = object.or_else(|| Some(made.entries.pop()?.2));
                plain.extend(value.map(|value| ((number, index), value)));
            }
        }
        prepared.versions.first = next;
        for (key, value) in plain {
            copies.insert(key, ObjId::new(next, 0));
            next += 1;
            prepared.versions.arrays.push(value);
        }
        for (family, (name, dicts)) in names.patterns {
            prepared.names.push((name, ObjId::new(next, 0), dicts));
            next += 1;
            prepared.versions.arrays.push(pattern_space(family));
            prepared.report.pattern_spaces += 1;
        }
        if let Some((name, dicts)) = names.devicen {
            prepared.add_devicen(next, name, dicts);
        }
        for ((dict, name), (number, index)) in entries {
            let copy = index.and_then(|index| copies.get(&(number, index)));
            let value = match (copy, self.shades.get(number)) {
                (Some(id), _) => Object::Ref(*id),
                (None, Some(shade)) => match (&shade.at, &shade.entry) {
                    (ShadingAt::Object(id) | ShadingAt::Pattern(id), _) => Object::Ref(*id),
                    (_, Some(entry)) => {
                        store(&mut self.pass, entry.object().map_or(0, weight))?;
                        #[cfg(test)]
                        super::tests::count(|counts| counts.weighed += 1);
                        entry.object().cloned().unwrap_or(Object::Null)
                    }
                    (_, None) => continue,
                },
                (None, None) => continue,
            };
            enter(&mut prepared, dict, name, value);
        }
        let report = &mut prepared.report;
        report.operators += fates.values().filter(|fate| **fate == Fate::Copy).count();
        for own in self.colours.settings.iter().filter(|own| own.converts) {
            report.operators += 1;
            let devicen = own.made().is_some_and(|made| own.in_devicen(made, visible));
            report.devicen_settings += usize::from(devicen);
        }
        for (at, inline) in &self.inlines {
            let item = self.items.get(at).filter(|item| item.left.is_none());
            if item.and_then(|item| item.fate.as_ref()) == Some(&Fate::Place) {
                match inline.space_only {
                    true => report.image_spaces += 1,
                    false => report.images += 1,
                }
            }
        }
        Ok(prepared)
    }

    /// The result of a context, for the one place that takes it.
    fn taken(&mut self, number: usize, index: usize) -> Option<Shadings> {
        let context = self.shades.get_mut(number)?.contexts.get_mut(index)?;
        match context.take() {
            Verdict::Done(made) => Some(made),
            _ => None,
        }
    }
}

fn count(prepared: &mut Prepared, made: &Shadings) {
    let report = &mut prepared.report;
    report.shadings += made.converted;
    report.shading_spaces += made.spaces;
    report.mesh_splits += made.splits;
    report.removed_refs += made.removed_refs;
}

/// An entry of `/Shading` with its new value.
fn enter(prepared: &mut Prepared, dict: EntryDict, name: Name, value: Object) {
    match dict {
        EntryDict::Res(dict) => {
            prepared.shading_entries.insert((dict, name), Some(value));
        }
        EntryDict::Sub(id) => {
            prepared.sub_entries.insert((id, name), Some(value));
        }
    }
}

/// The data of the stream `id` as they lie in the file, copied once into `sources`. Each object that
/// has them counts.
fn encoded(
    doc: &Document,
    pass: &mut Pass<'_, '_>,
    id: ObjId,
    sources: &mut BTreeMap<ObjId, Bytes>,
) -> Result<Bytes, Error> {
    if let Some(known) = sources.get(&id) {
        store(pass, known.len())?;
        return Ok(known.clone());
    }
    match doc.get(id)?.as_ref().map(|parsed| &parsed.body) {
        Some(Body::Stream(stream)) => {
            store(pass, stream.data.len())?;
            #[cfg(test)]
            super::tests::count(|counts| counts.copied += stream.data.len());
            let data = Bytes::from(stream.data.to_vec());
            sources.insert(id, data.clone());
            Ok(data)
        }
        _ => Err(Error::new(code::NOT_READY, "shading unreadable")),
    }
}

/// Where the dictionary `key` of the resources `dict` stands.
pub(super) fn place_of(
    doc: &Document,
    places: &Places,
    dict: ResDict,
    key: &[u8],
) -> Option<EntryDict> {
    places.read(doc, dict, |own| {
        Some(end_of(doc, own.get(key)?).map_or(EntryDict::Res(dict), EntryDict::Sub))
    })
}

/// The names in the dictionary `key` at `at` that a new one could be equal to.
pub(super) fn names_in(
    doc: &Document,
    pass: &mut Pass<'_, '_>,
    at: EntryDict,
    key: &[u8],
) -> Result<BTreeSet<Name>, Error> {
    let places = pass.colors.places.clone();
    let mut read = |value: &Object| {
        at_end(doc, value, |entries| {
            let entries = entries.as_dict()?;
            if let Err(error) = work(pass, entries.len() as u64) {
                return Some(Err(error));
            }
            #[cfg(test)]
            super::tests::count(|counts| counts.gone += entries.len() as u64);
            let new = |name: &&Name| {
                let name = name.as_bytes();
                name.starts_with(b"CV") || name.starts_with(b"DN")
            };
            let names: BTreeSet<Name> = (entries.iter().map(|(name, _)| name))
                .filter(new)
                .cloned()
                .collect();
            let room = store(pass, 2 * names.len() * size_of::<Name>());
            Some(room.map(|()| names))
        })
    };
    let names = match at {
        EntryDict::Sub(id) => read(&Object::Ref(id)),
        EntryDict::Res(dict) => places.read(doc, dict, |own| read(own.get(key)?)),
    };
    names.unwrap_or_else(|| Ok(BTreeSet::new()))
}
