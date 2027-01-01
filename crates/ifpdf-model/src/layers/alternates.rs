//! The alternate configurations of `/Configs` (ISO 32000-2 §8.11.4.2, Table 98) as file information
//! for a viewer: each entry read as `/D` is, with the rules of Table 99 and §8.11.4.4 for an
//! alternate. They change no drawing, and Ghostscript does not read them, so a wrong entry is left
//! out with a note and no note speaks of gs.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_cos::{Body, Error, ObjId, Object, Warning};

use super::config::{Walk, length, text_items};
use super::{
    Base, Known, LayerConfiguration, LayerItem, Layers, NULL, Of, Wrong, at_index, each_intent,
    has_intent, note, read_configured,
};
use crate::Read;
use crate::read::{BY_STANDARD, GS_REPAIR, Got, Reader, kind_of, warning};
use crate::value::Value;

/// The warnings a call gives before it counts the rest.
const WARNINGS: usize = 20;

/// An entry of `/Configs` ([`Layers::alternates`]).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AlternateConfiguration {
    /// The place in `/Configs`, from 0: an entry left out leaves a gap.
    pub index: usize,
    /// `/Name`, `/Order`, `/RBGroups` and `/Locked`; an absent `/Order` or `/RBGroups` is that of
    /// `/D` (Table 99).
    pub config: LayerConfiguration,
    /// The names of `/Intent` without the slash, decoded, for [`LayerChoice::Configuration`]: `View`
    /// without the key, none for an empty array (Table 99).
    ///
    /// [`LayerChoice::Configuration`]: super::LayerChoice::Configuration
    pub intents: BTreeSet<Vec<u8>>,
    /// The states, one per element of [`Layers::groups`], in that order.
    pub states: Vec<AlternateState>,
}

/// The state of an OCG in an entry of `/Configs`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AlternateState {
    /// The state without `/AS`, by the rule of [`Layers::is_on_default`]; `/BaseState /Unchanged`
    /// starts from the state of `/D`.
    pub default: bool,
    /// The state in print: the `/AS` of the entry applied by the standard (§8.11.4.4), where
    /// [`Layers::is_on`] applies that of `/D` as Ghostscript does. Of the categories of `/Category`
    /// `/Print`, `/View` and `/Export` are evaluated, by `/PrintState`, `/ViewState` and
    /// `/ExportState`: the OCG is on when every one of these states it has is, over all the
    /// dictionaries that name it, and keeps its state when it has none.
    pub print: bool,
    /// `print` is by such a state, also where it is the default one.
    pub print_set: bool,
    /// The OCG has an effect under [`AlternateConfiguration::intents`], by the rule of
    /// [`Layers::with_intents`]. True where its `/Intent` cannot be read.
    pub counts: bool,
    /// `/BaseState /Unchanged` leaves the OCG alone: it is in neither `/ON` nor `/OFF`.
    pub unchanged: bool,
}

/// What the entries of one call share.
struct Call<'c> {
    default: &'c LayerConfiguration,
    /// The cost of what an absent `/Order` takes over from `/D`: its elements and labels.
    order: usize,
    /// The elements an absent `/RBGroups` takes over from `/D`.
    rb_groups: usize,
    index: BTreeMap<ObjId, usize>,
    known: Known,
    /// The intents of the OCGs, read at the first entry that comes to them.
    groups: Option<GroupIntents>,
    /// What each distinct set of intents gives, by OCG.
    counts: BTreeMap<BTreeSet<Vec<u8>>, Vec<bool>>,
}

/// The `/Intent` of the OCGs: each distinct value once, and the value of each OCG of
/// [`Layers::groups`]; `None`: it cannot be read, and the OCG counts.
struct GroupIntents {
    values: Vec<GroupIntent>,
    of: Vec<Option<usize>>,
}

/// The names of an `/Intent` of an OCG; `broken`: it is neither a name nor an array of names.
struct GroupIntent {
    names: BTreeSet<Vec<u8>>,
    broken: bool,
}

impl GroupIntent {
    /// The rule of [`Layers::with_intents`].
    fn counts(&self, intents: &BTreeSet<Vec<u8>>) -> bool {
        if self.broken {
            !intents.is_empty()
        } else {
            self.names.iter().any(|name| has_intent(intents, name))
        }
    }
}

/// The warnings of a call: the first [`WARNINGS`] and the number of the rest.
#[derive(Default)]
struct Notes {
    kept: Vec<Warning>,
    rest: usize,
}

impl Notes {
    fn push(&mut self, warning: Warning) {
        if self.kept.len() < WARNINGS {
            self.kept.push(warning);
        } else {
            self.rest += 1;
        }
    }

    /// The warnings of the reading `of`, each with whether it is the reading's own: an own one
    /// names the entry and says nothing of Ghostscript, one of an object read stays as it is.
    fn extend(&mut self, of: Of, warnings: Vec<(Warning, bool)>) {
        for (mut warning, own) in warnings {
            if own {
                match warning.code {
                    BY_STANDARD | "pdf.gs_reading" => continue,
                    GS_REPAIR => warning.code = "pdf.oc",
                    _ => {}
                }
                warning.text = named(&of.to_string(), warning.text);
            }
            self.push(warning);
        }
    }

    /// `bound` is the warning of the bound of the call, given besides.
    fn finish(self, reader: &Reader<'_>, place: ObjId, bound: Option<Warning>) -> Vec<Warning> {
        let mut out = self.kept;
        if self.rest > 0 {
            let text = format!(
                "/Configs: {} more warnings of its entries are not given",
                self.rest
            );
            out.push(warning(reader.file(), "pdf.oc", Some(place), text));
        }
        out.extend(bound);
        out
    }
}

/// `text` with the place `name`, where it does not say it.
fn named(name: &str, text: String) -> String {
    if text.contains(name) {
        text
    } else {
        format!("{name}: {text}")
    }
}

impl Layers<'_> {
    /// The alternate configurations, the entries of `/Configs` in order (ISO 32000-2 Tables 98 and
    /// 99): the names, orders, radio-button groups, locks and states a viewer lists beside those of
    /// `/D`. `default` is the value of [`Layers::config`], empty where that refused: an entry without
    /// `/Order` or `/RBGroups` has those of `/D`. Empty without `/OCProperties` or `/Configs`. The
    /// states describe the file: those of [`Layers::with_states`] do not enter.
    ///
    /// `/Configs` refuses no file. An entry that is not a dictionary, refers to a missing object or is
    /// refused by its reading is left out with one warning, a refusal with its own code; a null entry
    /// without one. To draw an entry, take its states and intents to
    /// [`LayerChoice::Configuration`](super::LayerChoice::Configuration).
    ///
    /// The call is bounded by `Limits::items`: the layers of each entry, the objects read, the
    /// elements walked or taken over from `/D`, the names of the intents compared, and the bytes of
    /// labels and names, 16 for one. At the bound the entry at hand and all after it are left out with one
    /// `pdf.limit` warning. At most 20 other warnings are given, then their remaining number.
    pub fn alternates(&self, default: &LayerConfiguration) -> Read<Vec<AlternateConfiguration>> {
        let mut out = Vec::new();
        let mut reader = self.doc.configs_reader(self.listed.clone());
        let Some(properties) = self.properties.as_ref().filter(|_| self.declared) else {
            return reader.finish(out);
        };
        let Some(configs) = configs(&mut reader, properties) else {
            return reader.finish(out);
        };
        let labels = default.order.iter().map(|entry| match &entry.item {
            LayerItem::Label(bytes) => text_items(bytes.len()),
            LayerItem::Group(_) => 0,
        });
        let mut call = Call {
            default,
            order: labels.fold(default.order.len(), usize::saturating_add),
            rb_groups: default.rb_groups.iter().map(|group| 1 + group.len()).sum(),
            index: self.indices(),
            known: Known::new(&self.listed),
            groups: None,
            counts: BTreeMap::new(),
        };
        let limits = &self.doc.limits;
        let place = configs.holder();
        let mut notes = Notes::default();
        for (warning, _) in reader.take_warnings() {
            notes.push(warning);
        }
        let mut bound = None;
        let len = length(&configs);
        for index in 0..len {
            let of = Of::Alternate(index);
            let entry = self.alternate(&mut reader, &configs, index, &mut call);
            let warnings = reader.take_warnings();
            let error = match entry {
                Ok(entry) => {
                    notes.extend(of, warnings);
                    out.extend(entry);
                    continue;
                }
                Err(error) => error,
            };
            // The count tells the bound of the call from a refusal of the entry.
            if reader.take_overflow().is_some() {
                let text = format!(
                    "/Configs: more than {} items (Limits::items): {} of {len} entries left out, from entry {index}",
                    limits.items,
                    len - index
                );
                bound = Some(warning(reader.file(), "pdf.limit", Some(place), text));
                break;
            }
            notes.push(Warning {
                code: error.code(),
                text: format!(
                    "{}: the entry is left out",
                    named(&of.to_string(), error.message)
                ),
                object: error.object,
                offset: error.offset,
            });
        }
        let warnings = notes.finish(&reader, place, bound);
        Read {
            value: out,
            warnings,
        }
    }

    /// The entry `index` of `configs`; `None` where it is left out, with its warning in `reader`.
    fn alternate(
        &self,
        reader: &mut Reader<'_>,
        configs: &Value,
        index: usize,
        call: &mut Call<'_>,
    ) -> Result<Option<AlternateConfiguration>, Error> {
        let of = Of::Alternate(index);
        let holder = Some(configs.holder());
        reader.charge(1 + self.groups.len(), holder)?;
        let entry = match reader.item(configs, index)? {
            Got::Absent => return Ok(None),
            Got::Missing(target) => {
                reader.missing(holder, &of.to_string(), target, ", the entry is left out");
                return Ok(None);
            }
            Got::Found(found) if matches!(found.object(), Some(Object::Null)) => return Ok(None),
            Got::Found(found) if found.stream().is_none() && found.dict().is_some() => found,
            Got::Found(found) => {
                let kind = kind_of(found.object());
                let text = format!("{of} is not a dictionary ({kind}): the entry is left out");
                note(reader, holder, text);
                return Ok(None);
            }
        };
        let limits = &self.doc.limits;
        let states = read_configured(reader, &entry, of, &mut call.known, limits.items)?;
        let walked = Walk::new(reader, &call.index, of, limits).read(&entry)?;
        let place = Some(entry.holder());
        let intents = intents(reader, &entry, of)?;
        self.count(reader, &intents, call, place)?;
        let order = match walked.order {
            Some(order) => order,
            None => {
                reader.charge(call.order, place)?;
                call.default.order.clone()
            }
        };
        let rb_groups = match walked.rb_groups {
            Some(rb_groups) => rb_groups,
            None => {
                reader.charge(call.rb_groups, place)?;
                call.default.rb_groups.clone()
            }
        };
        let unchanged = states.base == Base::Unchanged;
        // Under `/Unchanged` both states start from those of `/D` without its `/AS` (D3).
        let counts = call.counts.get(&intents);
        let state = |(at, ocg): (usize, &ObjId)| AlternateState {
            default: states.base(*ocg, self.d.base(*ocg, true)),
            print: states.printed(*ocg, self.d.base(*ocg, true)),
            print_set: states.stated.contains(ocg),
            counts: counts.and_then(|counts| counts.get(at)) != Some(&false),
            unchanged: unchanged && !states.on.contains(ocg) && !states.off.contains(ocg),
        };
        Ok(Some(AlternateConfiguration {
            index,
            config: LayerConfiguration {
                name: walked.name,
                order,
                rb_groups,
                locked: walked.locked,
            },
            states: self.groups.iter().enumerate().map(state).collect(),
            intents,
        }))
    }

    /// Works out what the set `intents` gives for each OCG, once in the call.
    fn count(
        &self,
        reader: &mut Reader<'_>,
        intents: &BTreeSet<Vec<u8>>,
        call: &mut Call<'_>,
        place: Option<ObjId>,
    ) -> Result<(), Error> {
        if call.counts.contains_key(intents) {
            return Ok(());
        }
        let groups = match &mut call.groups {
            Some(groups) => groups,
            none => none.insert(self.group_intents(reader, place)?),
        };
        let mut values = Vec::with_capacity(groups.values.len());
        for value in &groups.values {
            reader.charge(1 + value.names.len(), place)?;
            values.push(value.counts(intents));
        }
        let of = |value: &Option<usize>| value.and_then(|at| values.get(at)) != Some(&false);
        let counts = groups.of.iter().map(of).collect();
        call.counts.insert(intents.clone(), counts);
        Ok(())
    }

    /// The intents of the OCGs. The objects are read in silence, their notes are those of
    /// [`Layers::visible`]; an item costs one, a repeat too, and a name its bytes ([`text_items`]).
    fn group_intents(
        &self,
        reader: &mut Reader<'_>,
        place: Option<ObjId>,
    ) -> Result<GroupIntents, Error> {
        let mut silent = self.doc.reader();
        let view = GroupIntent {
            names: [b"View".to_vec()].into(),
            broken: false,
        };
        let mut out = GroupIntents {
            values: vec![view],
            of: Vec::with_capacity(self.groups.len()),
        };
        // The values by reference and by the object at the end of its chain, each read once.
        let mut shared: BTreeMap<ObjId, Option<usize>> = BTreeMap::new();
        for id in &self.groups {
            let group = silent.value(*id).ok().flatten();
            let raw = group.as_ref().and_then(|group| match group.dict() {
                Some(dict) => Some(dict.get(b"Intent").unwrap_or(&NULL)),
                None => None,
            });
            let Some(raw) = raw else {
                out.of.push(None);
                continue;
            };
            let target = raw.as_ref_id();
            if let Some(known) = target.and_then(|target| shared.get(&target)) {
                out.of.push(*known);
                continue;
            }
            let held;
            let mut end = None;
            let value = match target {
                None => Some(raw),
                Some(target) => match silent.reach(target, true) {
                    Ok(super::Reach::At(at, Some(parsed))) => {
                        end = Some(at);
                        held = parsed;
                        match &held.body {
                            Body::Object(object) => Some(object),
                            Body::Stream(_) => Some(&Object::Bool(false)),
                        }
                    }
                    Ok(super::Reach::At(_, None)) => Some(&NULL),
                    Ok(super::Reach::Loop(_)) | Err(_) => None,
                },
            };
            let known = end.and_then(|end| shared.get(&end)).copied();
            let at = match value {
                _ if known.is_some() => known.flatten(),
                None => None,
                Some(Object::Null) => Some(0),
                Some(value) => {
                    let items = match value {
                        Object::Array(items) => items.len(),
                        _ => 1,
                    };
                    reader.charge(items, place)?;
                    let mut names = BTreeSet::new();
                    let mut over = false;
                    let read = each_intent(&mut silent, value, &mut |name| {
                        let spent = reader.charge(text_items(name.len()), place);
                        over |= spent.is_err();
                        spent?;
                        if !names.contains(name) {
                            names.insert(name.to_vec());
                        }
                        Ok(())
                    });
                    match read {
                        Err(error) if over => return Err(error),
                        Err(_) => None,
                        Ok(valid) => {
                            out.values.push(GroupIntent {
                                names,
                                broken: !valid,
                            });
                            Some(out.values.len() - 1)
                        }
                    }
                }
            };
            for id in target.into_iter().chain(end) {
                shared.insert(id, at);
            }
            out.of.push(at);
        }
        Ok(out)
    }
}

/// The intents of the entry `of` (Table 99): `View` without the key. A value that is neither a name
/// nor an array is the absent key, an item that is no name is skipped, and an array of such items
/// alone is the absent key, each with a note. An item costs one, a name its bytes ([`text_items`]).
fn intents(reader: &mut Reader<'_>, entry: &Value, of: Of) -> Result<BTreeSet<Vec<u8>>, Error> {
    let place = Some(entry.holder());
    let view = || BTreeSet::from([b"View".to_vec()]);
    let what = format!("/Intent in {of}");
    let got = reader.key(entry, b"Intent")?;
    let found = match reader.absent(got, place, &what) {
        Got::Found(found) if !matches!(found.object(), Some(Object::Null)) => found,
        Got::Found(_) | Got::Absent | Got::Missing(_) => return Ok(view()),
    };
    let items = match found.object() {
        Some(Object::Name(name)) => {
            reader.charge(text_items(name.as_bytes().len()), place)?;
            return Ok(BTreeSet::from([name.as_bytes().to_vec()]));
        }
        Some(Object::Array(items)) => items.len(),
        other => {
            let kind = kind_of(other);
            let text = format!(
                "{what} is neither a name nor an array of names (Table 99): {kind}: read as /View"
            );
            note(reader, place, text);
            return Ok(view());
        }
    };
    let mut names = BTreeSet::new();
    let mut wrong = Wrong::default();
    for index in 0..items {
        reader.charge(1, place)?;
        let item = reader.item(&found, index)?;
        let object = match &item {
            Got::Found(item) => item.object(),
            Got::Absent | Got::Missing(_) => Some(&NULL),
        };
        match object.and_then(Object::as_name) {
            Some(name) => {
                reader.charge(text_items(name.len()), place)?;
                if !names.contains(name) {
                    names.insert(name.to_vec());
                }
            }
            None => wrong.add(index, kind_of(object)),
        }
    }
    let none = names.is_empty() && items > 0;
    let tail = if none { "read as /View" } else { "skipped" };
    if let Some(text) = wrong.text(
        "items are not names",
        "item is not a name",
        at_index,
        |part, _| format!("{what}: {part} (Table 99): {tail}"),
    ) {
        note(reader, place, text);
    }
    Ok(if none { view() } else { names })
}

/// The array `/Configs` of `properties`; `None` where it is absent or, with a warning, cannot be
/// read.
fn configs(reader: &mut Reader<'_>, properties: &Value) -> Option<Value> {
    let place = Some(properties.holder());
    let got = match reader.key(properties, b"Configs") {
        Ok(got) => got,
        Err(error) => {
            reader.warn(Warning {
                code: error.code(),
                text: format!("{}: no entry is read", named("/Configs", error.message)),
                object: error.object,
                offset: error.offset,
            });
            return None;
        }
    };
    match reader.absent(got, place, "/Configs") {
        Got::Found(found) if matches!(found.object(), Some(Object::Array(_))) => Some(found),
        Got::Found(found) => {
            let kind = kind_of(found.object());
            let text = format!("/Configs is not an array ({kind}): the key has no effect");
            note(reader, place, text);
            None
        }
        Got::Absent | Got::Missing(_) => None,
    }
}
