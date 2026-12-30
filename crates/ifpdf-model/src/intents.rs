//! Output intents of the catalog and of a page (§14.11.5, Table 365; §7.7.3.3, Table 31).
use std::collections::BTreeMap;

use ifpdf_cos::filter::Work;
use ifpdf_cos::{Body, Error, Name, ObjId, Object};
use sha2::{Digest, Sha256};

use crate::Read;
use crate::document::Document;
use crate::layers::Wrong;
use crate::page::Page;
use crate::read::{
    Copies, GS_REPAIR, Got, Nulls, Reader, kind_of, malformed, null_items, number, warning,
};
use crate::transfer;
use crate::value::Value;

/// An element of the `/OutputIntents` of the catalog or of a page.
#[derive(Clone, Debug)]
pub struct OutputIntent {
    /// `None` — a direct dictionary in the array.
    pub id: Option<ObjId>,
    /// `/S`; missing — `pdf.output_intent`. `None` also for a value that is not a name in a
    /// document with the gs reading, with a `pdf.gs_repair` warning.
    pub subtype: Option<Name>,
    /// `/OutputConditionIdentifier` as in the file. `None` also for a value that is not a string
    /// in a document with the gs reading, with a `pdf.gs_repair` warning.
    pub condition_identifier: Option<Vec<u8>>,
    /// `/DestOutputProfile` — an ICC stream. `None` also for a value that is not a stream in a
    /// document with the gs reading, with a `pdf.gs_repair` warning.
    pub profile: Option<ObjId>,
    /// The intent dictionary.
    pub value: Value,
    /// The place of the item in the `/OutputIntents` array, from 0. In a document with the gs
    /// reading a null item keeps its place and gives no intent, so the places may have gaps;
    /// otherwise the place is the index in the list.
    pub place: usize,
}

//
//
//
pub(crate) fn gs_reads(reader: &Reader<'_>) -> bool {
    reader.gs_reading
}

/// The note of the `/OutputIntents` items counted in `wrong`: `many` and `one` say what they
/// are, `tail` what the reading does for one item and for several.
fn wrong_note(wrong: &Wrong<usize>, many: &str, one: &str, tail: [&str; 2]) -> Option<String> {
    wrong.text(
        many,
        one,
        |index| format!("at index {index}"),
        |part, single| match single {
            true => format!("/OutputIntents: {part}: {}", tail[0]),
            false => format!("/OutputIntents: {part}: {}", tail[1]),
        },
    )
}

/// The `/OutputIntents` array of `owner`, the catalog or a page dictionary: `Ok(None)` for none, also
/// for null and a missing object, the latter with a warning; `Err` with the words for a value of
/// another kind or a reference chain that loops, which gs reads as none.
pub(crate) fn array_of(
    reader: &mut Reader<'_>,
    owner: &Value,
) -> Result<Result<Option<Value>, String>, Error> {
    let file = reader.file();
    let got = match reader.key_usable(owner, b"OutputIntents")? {
        Ok(got) => got,
        Err(unusable) => return Ok(Err(unusable.text("/OutputIntents"))),
    };
    Ok(Ok(match got {
        Got::Absent => None,
        Got::Missing(target) => {
            reader.warn(warning(
                file,
                "pdf.output_intent",
                Some(owner.holder()),
                format!(
                    "/OutputIntents refers to a missing object {}: null (§7.3.10), the key is absent",
                    number(target)
                ),
            ));
            None
        }
        Got::Found(array) => match array.object() {
            Some(Object::Null) => None,
            Some(Object::Array(_)) => Some(array),
            other => {
                return Ok(Err(format!(
                    "/OutputIntents is not an array: {}",
                    kind_of(other)
                )));
            }
        },
    }))
}

/// The bytes an item copies from the file: the name `/S` and `/OutputConditionIdentifier`.
fn copied(intent: &OutputIntent) -> usize {
    intent
        .subtype
        .as_ref()
        .map_or(0, |name| name.as_bytes().len())
        + intent.condition_identifier.as_ref().map_or(0, Vec::len)
}

impl Document {
    /// The elements of the catalog's `/OutputIntents`; the array type is checked on opening.
    ///
    /// A document opened with [`Document::open_gs_reading`] or its stop variant reads a malformed
    /// part as Ghostscript 10.08 reads it, with a `pdf.gs_repair` warning: an item that is not a dictionary gives no intent at its place, the later intents keep their
    /// places; a `/DestOutputProfile`, `/S` or `/OutputConditionIdentifier` of another kind is
    /// read as `None`, the intent kept. [`Document::open`] and [`Document::open_with`] refuse such a
    /// part here, with `pdf.malformed`. In every reading an `/OutputIntents` that is not an array,
    /// or refers to a reference chain that loops, gives no intents (its `pdf.gs_repair` warning is
    /// among [`Document::warnings`]).
    pub fn output_intents(&self) -> Result<Read<Vec<OutputIntent>>, Error> {
        self.intents_of(self.catalog_value(), true)
    }

    /// The elements of the page's own `/OutputIntents` (PDF 2.0; §7.7.3.3, Table 31, and §14.11.5):
    /// where a page has them, they are used for it in place of those of the document. The key is
    /// not inherited through the page tree, and the array of the catalog
    /// ([`Document::output_intents`]) is not mixed in: a page without the key gives an empty list,
    /// and the caller goes on to the document's.
    ///
    /// Nothing of the array is read when the document or the page is opened, and a render does not
    /// ask for it: a broken array costs this call alone, not the page. A document opened with
    /// [`Document::open_gs_reading`] or its stop variant reads a malformed part as
    /// [`Document::output_intents`] does. [`Document::open`] and [`Document::open_with`] refuse
    /// every such part here with `pdf.malformed`. The `pdf.gs_repair` warning of an
    /// `/OutputIntents` that is not an array is given here, in every reading.
    pub fn page_output_intents(&self, page: &Page<'_>) -> Result<Read<Vec<OutputIntent>>, Error> {
        self.intents_of(page.value(), false)
    }

    /// The `/OutputIntents` of `owner`, the catalog or a page dictionary. `noted`: opening has
    /// given the warning of an array of another kind (`output_intents_kind`), so it is not given
    /// again.
    fn intents_of(&self, owner: &Value, noted: bool) -> Result<Read<Vec<OutputIntent>>, Error> {
        let file = &self.store;
        let mut reader = self.reader();
        let array = match array_of(&mut reader, owner)? {
            Ok(Some(array)) => array,
            Ok(None) => return Ok(reader.finish(Vec::new())),
            // No output intents. For the catalog noted at open (`output_intents_kind`); for a
            // page here (gs draws the page).
            //
            Err(text) => {
                if !noted {
                    let text = format!("{text}: no output intents");
                    reader.warn(warning(file, GS_REPAIR, Some(owner.holder()), text));
                }
                return Ok(reader.finish(Vec::new()));
            }
        };
        let len = match array.object() {
            Some(Object::Array(items)) => items.len(),
            _ => 0,
        };
        let mut intents: Vec<OutputIntent> = Vec::with_capacity(len);
        // A repeat of one indirect entry is a copy of the one already parsed: a shared object is
        // read once per call, even if the cache evicted it. Beside it the kinds of its wrong
        // `/S`, `/OutputConditionIdentifier` and `/DestOutputProfile`, counted again at each
        // place.
        let mut known: BTreeMap<ObjId, (usize, [Option<&'static str>; 3])> = BTreeMap::new();
        let mut copies = Copies::new(self.limits.file_bytes);
        // The null items under the gs reading: no intent at their places.
        let mut nulls = Nulls::new("/OutputIntents");
        // The items that are not dictionaries, and the items whose `/DestOutputProfile`, `/S`
        // or `/OutputConditionIdentifier` is of another kind.
        let mut items = Wrong::default();
        let mut profiles = Wrong::default();
        let mut subtypes = Wrong::default();
        let mut conditions = Wrong::default();
        for index in 0..len {
            let at = Some(array.holder());
            let element = match array.object() {
                Some(Object::Array(items)) => items.get(index).and_then(Object::as_ref_id),
                _ => None,
            };
            if let Some((seen, kinds)) = element.and_then(|id| known.get(&id)).copied()
                && let Some(intent) = intents.get(seen).cloned()
            {
                copies.spend(file, at, copied(&intent), "/OutputIntents items")?;
                for (wrong, kind) in [&mut subtypes, &mut conditions, &mut profiles]
                    .into_iter()
                    .zip(kinds)
                {
                    if let Some(kind) = kind {
                        wrong.add(index, kind);
                    }
                }
                intents.push(OutputIntent {
                    place: index,
                    ..intent
                });
                continue;
            }
            let got = reader.item(&array, index)?;
            if let Some(item) = reader.null_item(&got, element.is_none()) {
                nulls.add(index, item);
                continue;
            }
            let value = match got {
                Got::Found(value) => value,
                Got::Missing(target) => {
                    return Err(malformed(
                        file,
                        at,
                        format!(
                            "/OutputIntents item refers to a missing object {}",
                            number(target)
                        ),
                    ));
                }
                Got::Absent => return Err(malformed(file, at, "no /OutputIntents item")),
            };
            let place = Some(value.holder());
            if value.stream().is_some() || value.dict().is_none() {
                if gs_reads(&reader) {
                    items.add(index, kind_of(value.object()));
                    continue;
                }
                return Err(malformed(
                    file,
                    place,
                    format!(
                        "/OutputIntents item is not a dictionary: {}",
                        kind_of(value.object())
                    ),
                ));
            }
            let refuse = |key: &str, got: &Got| {
                let what = match got {
                    Got::Missing(target) => {
                        format!("refers to a missing object {}", number(*target))
                    }
                    Got::Found(found) => format!("has the wrong type: {}", kind_of(found.object())),
                    Got::Absent => String::from("is missing"),
                };
                malformed(file, place, format!("/{key} output intent {what}"))
            };
            let mut kinds: [Option<&'static str>; 3] = [None; 3];
            // `/S`, `/OutputConditionIdentifier`, `/DestOutputProfile`: null and a reference to a
            // missing object are the absent key (§7.3.7, §7.3.10).
            let got = reader.key(&value, b"S")?;
            let subtype = match reader.absent(got, place, "/S of the output intent") {
                Got::Absent => {
                    reader.warn(warning(
                        file,
                        "pdf.output_intent",
                        place,
                        "output intent has no /S (Table 365)",
                    ));
                    None
                }
                Got::Found(found) if matches!(found.object(), Some(Object::Name(_))) => {
                    found.object().and_then(Object::as_name).map(Name::new)
                }
                Got::Found(found) if gs_reads(&reader) => {
                    kinds[0] = Some(kind_of(found.object()));
                    subtypes.add(index, kind_of(found.object()));
                    None
                }
                other => return Err(refuse("S", &other)),
            };
            let got = reader.key(&value, b"OutputConditionIdentifier")?;
            let what = "/OutputConditionIdentifier of the output intent";
            let condition_identifier = match reader.absent(got, place, what) {
                Got::Absent => None,
                Got::Found(found) if matches!(found.object(), Some(Object::Str(_))) => {
                    match found.object() {
                        Some(Object::Str(bytes)) => Some(bytes.clone()),
                        _ => None,
                    }
                }
                Got::Found(found) if gs_reads(&reader) => {
                    kinds[1] = Some(kind_of(found.object()));
                    conditions.add(index, kind_of(found.object()));
                    None
                }
                other => return Err(refuse("OutputConditionIdentifier", &other)),
            };
            let raw = value
                .dict()
                .and_then(|dict| dict.get(b"DestOutputProfile"))
                .map(Object::as_ref_id);
            let what = "/DestOutputProfile of the output intent";
            let profile = match raw {
                None => None,
                Some(_) => {
                    let got = reader.key(&value, b"DestOutputProfile")?;
                    match reader.absent(got, place, what) {
                        Got::Absent => None,
                        Got::Found(found) if found.stream().is_some() && raw != Some(None) => {
                            found.id()
                        }
                        Got::Found(found) if gs_reads(&reader) => {
                            kinds[2] = Some(kind_of(found.object()));
                            profiles.add(index, kind_of(found.object()));
                            None
                        }
                        other => return Err(refuse("DestOutputProfile", &other)),
                    }
                }
            };
            if let Some(id) = element {
                known.insert(id, (intents.len(), kinds));
            }
            let intent = OutputIntent {
                id: value.id(),
                subtype,
                condition_identifier,
                profile,
                value,
                place: index,
            };
            // Own copies of `/S` and `/OutputConditionIdentifier` in each item: by a reference to a
            // shared string they repeat.
            copies.spend(file, at, copied(&intent), "/OutputIntents items")?;
            intents.push(intent);
        }
        let text = |count: usize, first: usize| match count {
            1 => format!(
                "/OutputIntents: 1 null item, at index {first}: no output intent at its place"
            ),
            count => format!(
                "/OutputIntents: {}, the first at index {first}: no output intent at their \
                 places",
                null_items(count)
            ),
        };
        nulls.finish(&mut reader, Some(array.holder()), Some(&text));
        let notes = [
            wrong_note(
                &items,
                "items are not dictionaries",
                "item is not a dictionary",
                [
                    "no output intent at its place",
                    "no output intent at their places",
                ],
            ),
            wrong_note(
                &profiles,
                "items have a /DestOutputProfile that is not a stream",
                "item has a /DestOutputProfile that is not a stream",
                ["no profile"; 2],
            ),
            wrong_note(
                &subtypes,
                "items have an /S that is not a name",
                "item has an /S that is not a name",
                ["read as no /S, the profile kept"; 2],
            ),
            wrong_note(
                &conditions,
                "items have an /OutputConditionIdentifier that is not a string",
                "item has an /OutputConditionIdentifier that is not a string",
                ["read as no /OutputConditionIdentifier, the profile kept"; 2],
            ),
        ];
        for text in notes.into_iter().flatten() {
            reader.warn(warning(file, GS_REPAIR, Some(array.holder()), text));
        }
        Ok(reader.finish(intents))
    }
}

/// Filter links to decompress in [`Document::profile_key`]: the work counter is `max` for each, the
/// intermediate links of the chain also deduct their output.
const KEY_STAGES: usize = 4;

impl Document {
    /// The key of profile `id` by the 'same profile' rule: the length and SHA-256 of the
    /// decompressed bytes, decompression as a stream into the hash through [`Document::decode`] no
    /// further than `max` bytes; references in `/Filter` and `/DecodeParms` are resolved. `None` —
    /// 'not equal to any': a stream with external data (`/F`, `/FFilter`, `/FDecodeParms`) and any
    /// decompression error, `Limit` on `max` included. A missing object or a non-stream —
    /// `pdf.malformed`, as for the set of intents.
    pub fn profile_key(&self, id: ObjId, max: usize) -> Result<Option<(usize, [u8; 32])>, Error> {
        let parsed = self
            .get(id)?
            .ok_or_else(|| transfer::malformed(Some(id), "/DestOutputProfile is missing"))?;
        let Body::Stream(stream) = &parsed.body else {
            return Err(transfer::malformed(
                Some(id),
                "/DestOutputProfile is not a stream",
            ));
        };
        if transfer::external(&stream.dict) {
            return Ok(None);
        }
        let mut work = Work::new(max.saturating_mul(KEY_STAGES));
        let mut hasher = Sha256::new();
        let mut length = 0usize;
        let decoded = self.decode(stream, max, &mut work, |chunk| {
            hasher.update(chunk);
            length = length.saturating_add(chunk.len());
        });
        Ok(decoded.ok().map(|_| (length, hasher.finalize().into())))
    }
}
