//! The alternate configurations of `/Configs` (ISO 32000-2 §8.11.4.2, Table 98) as file information
//! for a viewer: each entry read as `/D` is, with the rules of Table 99 and §8.11.4.4 for an
//! alternate. They change no drawing, and Ghostscript does not read them, so a wrong entry is left
//! out with a note and no note speaks of gs.
use std::collections::BTreeMap;

use ifpdf_cos::{Error, ObjId, Object, Warning};

use super::config::{Walk, length};
use super::{Base, Known, LayerConfiguration, LayerItem, Layers, Of, note, read_configured};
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
    /// [`Layers::is_on`] applies that of `/D` as Ghostscript does. An OCG without `/PrintState` keeps
    /// its state, and of the categories of `/Category` only `/Print` is evaluated. An OCG in both
    /// `/ON` and `/OFF`, which Table 99 forbids, is off here also where no `/AS` sets it, as in
    /// [`Layers::is_on`], while `default` can be on.
    pub print: bool,
    /// `/BaseState /Unchanged` leaves the OCG alone: it is in neither `/ON` nor `/OFF`.
    pub unchanged: bool,
}

/// What the entries of one call share.
struct Call<'c> {
    default: &'c LayerConfiguration,
    /// The elements and the label bytes an absent `/Order` takes over from `/D`.
    order: (usize, usize),
    /// The elements an absent `/RBGroups` takes over from `/D`.
    rb_groups: usize,
    index: BTreeMap<ObjId, usize>,
    known: Known,
    /// The bytes of the names and labels, against `Limits::file_bytes`.
    bytes: usize,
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
    /// without one. An `/Intent` other than `/View` gets a `pdf.oc` warning: a drawing of the states
    /// follows the `/Intent` of `/D`.
    ///
    /// The call is bounded by `Limits::items` (the layers of each entry, the objects read, the
    /// elements walked or taken over from `/D`) and, for the bytes of names and labels, by
    /// `Limits::file_bytes`. At a bound the entry at hand and all after it are left out with one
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
            LayerItem::Label(bytes) => bytes.len(),
            LayerItem::Group(_) => 0,
        });
        let mut call = Call {
            default,
            order: (default.order.len(), labels.fold(0, usize::saturating_add)),
            rb_groups: default.rb_groups.iter().map(|group| 1 + group.len()).sum(),
            index: self.indices(),
            known: Known::new(&self.listed),
            bytes: 0,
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
            let over = if reader.take_overflow().is_some() {
                Some(format!("{} items (Limits::items)", limits.items))
            } else if call.bytes > limits.file_bytes {
                Some(format!(
                    "{} bytes of names and labels (Limits::file_bytes)",
                    limits.file_bytes
                ))
            } else {
                None
            };
            if let Some(over) = over {
                let text = format!(
                    "/Configs: more than {over}: {} of {len} entries left out, from entry {index}",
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
        let mut walk = Walk::new(reader, &call.index, of, limits, call.bytes);
        let walked = walk.read(&entry);
        call.bytes = walk.bytes;
        let walked = walked?;
        let place = Some(entry.holder());
        let order = match walked.order {
            Some(order) => order,
            None => {
                let (elements, bytes) = call.order;
                reader.charge(elements, place)?;
                call.bytes = call.bytes.saturating_add(bytes);
                if call.bytes > limits.file_bytes {
                    let text = "the labels of /Order taken over from /D";
                    return Err(crate::read::limit(reader.file(), place, text));
                }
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
        let state = |ocg: &ObjId| AlternateState {
            default: states.opened(*ocg, self.d.opened(*ocg, true)),
            print: states.printed(*ocg, self.d.base(*ocg, true)),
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
            states: self.groups.iter().map(state).collect(),
        }))
    }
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
