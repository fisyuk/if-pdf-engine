//! Wrong extension schema descriptions of the catalog packet under `Remove` (row 45;
//! ISO 19005-2, 6.6.2.3.2 and 6.6.2.3.3; part 1 6.7.8; "remove the description and the
//! properties of its schema"):
//!
//! - a finding names its description by the bytes it gives: the schema item of
//!   `pdfaExtension:schemas` whose fields hold them;
//! - a finding at the container bytes names the whole container for the container rule
//!   (6.6.2.3.3-1, part 1 6.7.8-2: not a `rdf:Bag` of structures, another prefix), and for
//!   another rule every schema item with a defect of its own fields (one missing other than
//!   `valueType`, one repeated, one outside the schema table);
//! - the top properties of the namespace of a removed description leave the packet too,
//!   except the predefined ones and those a kept description of that namespace names.
//!
//! A finding these do not name (another packet, no bytes, no item) is class `Cannot`.
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use ifpdf_xmp::{Packet, Property, RDF, Value};

use crate::predefined::{EXTENSION, EXTENSION_PREFIX, SCHEMAS, Struct, predefined_type, structure};

/// A description to remove: the index of its container among the `pdfaExtension:schemas`
/// properties of the packet and the index of the schema item; `None` — the whole container.
pub(crate) type Description = (usize, Option<usize>);

/// Whether `rule` (local id) is a description rule of part `number`.
pub(crate) fn is_rule(number: u8, rule: &str) -> bool {
    if number == 1 {
        rule.starts_with("6.7.8-")
    } else {
        rule == "6.6.2.3.2-1" || rule.starts_with("6.6.2.3.3-")
    }
}

/// The container rule of part `number`.
fn container_rule(number: u8) -> &'static str {
    if number == 1 {
        "6.7.8-2"
    } else {
        "6.6.2.3.3-1"
    }
}

/// The description containers of the packet, in packet order.
fn containers(packet: &Packet) -> impl Iterator<Item = &Property> {
    packet
        .properties()
        .iter()
        .filter(|property| property.uri == EXTENSION && property.name == SCHEMAS)
}

/// Whether `span` lies within `whole`.
fn inside(span: &Range<usize>, whole: &Range<usize>) -> bool {
    whole.start <= span.start && span.end <= whole.end
}

/// The items of an array value; another value has none.
fn items(value: &Value) -> &[Value] {
    match value {
        Value::Bag(list) | Value::Seq(list) => list,
        _ => &[],
    }
}

/// The fields of a structure item.
fn fields(item: &Value) -> Option<&[Property]> {
    match item {
        Value::Struct(fields) => Some(fields),
        _ => None,
    }
}

/// A simple value: text, URI, or the `rdf:value` of a qualified value (ISO 16684-1, 7.5,
/// 7.8).
fn simple(value: &Value) -> Option<&str> {
    match value {
        Value::Text(text) | Value::Uri(text) => Some(text),
        Value::Struct(fields) => fields
            .iter()
            .find(|field| field.uri == RDF && field.name == "value")
            .and_then(|field| simple(&field.value)),
        _ => None,
    }
}

/// The one field `name` of a structure of kind `which`.
fn field<'p>(fields: &'p [Property], which: Struct, name: &str) -> Option<&'p Property> {
    let uri = structure(which).uri;
    let mut found = fields
        .iter()
        .filter(|field| field.uri == uri && field.name == name);
    match (found.next(), found.next()) {
        (Some(one), None) => Some(one),
        _ => None,
    }
}

/// A defect of the own fields of a schema item: a field missing (other than `valueType`,
/// TN 0010 A029), repeated, or outside the schema table.
fn own_defect(fields: &[Property]) -> bool {
    let def = structure(Struct::Schema);
    let outside = fields.iter().any(|field| {
        !(field.uri == def.uri && def.fields.iter().any(|known| known.name == field.name))
    });
    outside
        || def.fields.iter().any(|known| {
            let count = fields
                .iter()
                .filter(|field| field.uri == def.uri && field.name == known.name)
                .count();
            count > 1 || (count == 0 && known.name != "valueType")
        })
}

/// Places of a packet, each in another one or apart from it, and what stands at them.
struct Spans(Vec<Span>);

struct Span {
    place: Range<usize>,
    at: usize,
    /// The smallest place around this one.
    around: Option<usize>,
}

impl Spans {
    fn of(places: impl Iterator<Item = (Range<usize>, usize)>) -> Self {
        let mut list: Vec<_> = places.collect();
        // One around another comes before it.
        list.sort_by_key(|(place, _)| (place.start, std::cmp::Reverse(place.end)));
        let mut spans: Vec<Span> = Vec::with_capacity(list.len());
        let mut open: Vec<usize> = Vec::new();
        for (place, at) in list {
            crate::tally::add("descriptions", 1);
            let holds = |index: usize| {
                spans
                    .get(index)
                    .is_some_and(|one| inside(&place, &one.place))
            };
            while open.last().is_some_and(|index| !holds(*index)) {
                open.pop();
            }
            let around = open.last().copied();
            open.push(spans.len());
            spans.push(Span { place, at, around });
        }
        Self(spans)
    }

    /// What stands at the places around `span`.
    fn around(&self, span: &Range<usize>) -> impl Iterator<Item = usize> {
        let before = self.0.partition_point(|one| one.place.start <= span.start);
        let last = before.checked_sub(1).and_then(|index| self.0.get(index));
        let places = std::iter::successors(last, |one| self.0.get(one.around?));
        places
            .inspect(|_| crate::tally::add("descriptions", 1))
            .filter(|one| inside(span, &one.place))
            .map(|one| one.at)
    }
}

/// The description containers of a packet with the places of their items' fields.
pub(crate) struct Named<'p> {
    number: u8,
    containers: Vec<(&'p Property, Spans)>,
    places: Spans,
    /// The containers whose wrong items a finding named, and whether there are any.
    wrong: BTreeMap<usize, bool>,
}

impl<'p> Named<'p> {
    pub(crate) fn of(packet: &'p Packet, number: u8) -> Self {
        let fields = |container: &'p Property| {
            let items = items(&container.value).iter().enumerate();
            Spans::of(items.flat_map(|(at, item)| {
                let fields = fields(item).unwrap_or_default().iter();
                fields.map(move |field| (field.whole.clone(), at))
            }))
        };
        let containers: Vec<_> = containers(packet)
            .map(|container| (container, fields(container)))
            .collect();
        let places = containers.iter().enumerate();
        let places = Spans::of(places.map(|(at, (container, _))| (container.whole.clone(), at)));
        Self {
            number,
            containers,
            places,
            wrong: BTreeMap::new(),
        }
    }

    /// The descriptions a finding of `rule` (local id) at the bytes `span` of the packet names, without
    /// those an earlier finding at the same container named; `None` — the step cannot name them.
    pub(crate) fn by(&mut self, rule: &str, span: &Range<usize>) -> Option<Vec<Description>> {
        // The first in packet order.
        let index = self.places.around(span).min()?;
        let (container, spans) = self.containers.get(index)?;
        if *span == container.whole {
            if rule == container_rule(self.number) {
                return Some(vec![(index, None)]);
            }
            if let Some(any) = self.wrong.get(&index) {
                return any.then(Vec::new);
            }
            let found: Vec<Description> = items(&container.value)
                .iter()
                .enumerate()
                .inspect(|_| crate::tally::add("descriptions", 1))
                .filter(|(_, item)| fields(item).is_some_and(own_defect))
                .map(|(item, _)| (index, Some(item)))
                .collect();
            self.wrong.insert(index, !found.is_empty());
            return (!found.is_empty()).then_some(found);
        }
        let items: BTreeSet<usize> = spans.around(span).collect();
        let found = items.into_iter().map(|item| (index, Some(item)));
        Some(found.collect::<Vec<_>>()).filter(|found| !found.is_empty())
    }
}

/// Whether description `(container, item)` is removed.
fn removed(gone: &BTreeSet<Description>, container: usize, item: usize) -> bool {
    gone.contains(&(container, None)) || gone.contains(&(container, Some(item)))
}

/// The namespace URI of a schema item.
fn namespace(item: &Value) -> Option<&str> {
    fields(item)
        .and_then(|fields| field(fields, Struct::Schema, "namespaceURI"))
        .and_then(|field| simple(&field.value))
}

/// The property names a schema item describes.
fn described(item: &Value) -> Vec<&str> {
    let Some(own) = fields(item) else {
        return Vec::new();
    };
    let uri = structure(Struct::Schema).uri;
    own.iter()
        .filter(|field| field.uri == uri && field.name == "property")
        .flat_map(|field| items(&field.value))
        .filter_map(|property| {
            fields(property)
                .and_then(|fields| field(fields, Struct::Property, "name"))
                .and_then(|name| simple(&name.value))
        })
        .collect()
}

/// Top properties (namespace URI, name) that leave with the descriptions `gone`; part
/// `number` gives the predefined ones, which stay.
pub(crate) fn drops<'p>(
    packet: &'p Packet,
    number: u8,
    gone: &BTreeSet<Description>,
) -> Vec<(&'p str, &'p str)> {
    let mut lost = BTreeSet::new();
    let mut kept: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (index, container) in containers(packet).enumerate() {
        for (at, item) in items(&container.value).iter().enumerate() {
            let Some(uri) = namespace(item) else {
                continue;
            };
            if removed(gone, index, at) {
                lost.insert(uri);
            } else {
                kept.entry(uri).or_default().extend(described(item));
            }
        }
    }
    packet
        .properties()
        .iter()
        .filter(|property| {
            property.uri != EXTENSION
                && lost.contains(property.uri.as_str())
                && predefined_type(number, &property.uri, &property.name).is_none()
                && !kept
                    .get(property.uri.as_str())
                    .is_some_and(|names| names.contains(property.name.as_str()))
        })
        .map(|property| (property.uri.as_str(), property.name.as_str()))
        .collect()
}

/// The `pdfa.removed` text of each description of `gone`.
pub(crate) fn labels(packet: &Packet, gone: &BTreeSet<Description>) -> Vec<String> {
    let list: Vec<&Property> = containers(packet).collect();
    gone.iter()
        .filter_map(|&(index, item)| {
            let container = list.get(index)?;
            Some(match item {
                None => format!(
                    "the XMP extension schema container {} ({} descriptions) removed: it is not \
                     a rdf:Bag of structures with the prefix {EXTENSION_PREFIX}",
                    index + 1,
                    items(&container.value).len()
                ),
                Some(at) => {
                    let uri = items(&container.value).get(at).and_then(namespace);
                    format!(
                        "the XMP extension schema description of {} removed with its \
                         properties: the description is wrong",
                        uri.unwrap_or("no namespace URI")
                    )
                }
            })
        })
        .collect()
}

/// Take the descriptions `gone` out of the packet. One container that stays keeps its
/// place and prefix; else the kept descriptions of every container go into one new
/// container, none if none is kept.
pub(crate) fn apply(packet: &mut Packet, gone: &[Description]) -> Result<(), ifpdf_xmp::Error> {
    if gone.is_empty() {
        return Ok(());
    }
    let gone: BTreeSet<Description> = gone.iter().copied().collect();
    let list: Vec<Property> = containers(packet).cloned().collect();
    let mut kept: Vec<Value> = Vec::new();
    for (index, container) in list.iter().enumerate() {
        for (at, item) in items(&container.value).iter().enumerate() {
            if !removed(&gone, index, at) {
                kept.push(item.clone());
            }
        }
    }
    if list.len() == 1 && !kept.is_empty() && !gone.contains(&(0, None)) {
        return packet.replace(EXTENSION, SCHEMAS, Value::Bag(kept));
    }
    packet.remove_property(EXTENSION, SCHEMAS);
    if kept.is_empty() {
        return Ok(());
    }
    packet.add(ifpdf_xmp::property(
        EXTENSION,
        EXTENSION_PREFIX,
        SCHEMAS,
        Value::Bag(kept),
    ))
}
