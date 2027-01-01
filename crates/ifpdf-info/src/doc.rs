//! Document info: file, `/Info`, XMP, output intents, layers.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_host::Cancel;
use ifpdf_model::filter::Work;
use ifpdf_model::{
    Document, Error, ErrorKind, LayerConfiguration, LayerItem, LayerOrder, Layers, ObjId, Object,
    OutputIntent, Value, Version,
};
use sha2::{Digest, Sha256};

pub use ifpdf_model::icc::{TEXT, cut};

use crate::data::{
    AlternateConfig, AlternateLayer, FileData, IntentData, LayerConfig, LayerData, MetadataData,
    OrderEntry, ProcessingStepData, ProfileData, RefusalData, State, ValueKind,
};
use crate::read::{Found, Reader, VALUE};
use crate::texts::{Kind, PRICE, Texts};
use crate::{icc, text, xmp};

/// Decompressed bytes of one output intent profile — at most this (R4, R10).
pub(crate) const PROFILE_BUDGET: usize = 64 << 20;

/// Distinct output intent profiles per call, the pages' own included — at most this (R4).
pub(crate) const PROFILES: usize = 16;

/// The output intent profiles read in a call, by object: a failed read is `None`.
pub type Profiles = BTreeMap<ObjId, Option<ProfileData>>;

/// R9: a document with edits or without a source file — refusal `pdf.unsupported`, before reading
/// the info: otherwise the `sha256` and `/ID` of the source would mix with the edited one. The
/// answer is the file as given, the bytes before `%PDF-` included.
pub fn unedited(doc: &Document) -> Result<&ifpdf_model::Bytes, Error> {
    let store = doc.store();
    let Some(file) = store.file() else {
        return Err(Error::new(
            ErrorKind::Unsupported,
            "information about a document without a file is out of scope",
        ));
    };
    if store.changed().next().is_some()
        || store.required().is_some()
        || store.trailer() != file.trailer()
    {
        return Err(Error::new(
            ErrorKind::Unsupported,
            "information about an edited document is not supported yet",
        ));
    }
    Ok(file.input())
}

fn version(version: Version) -> String {
    format!("{}.{}", version.major, version.minor)
}

/// The name 'digits.digits'.
fn version_name(bytes: &[u8]) -> bool {
    let mut parts = bytes.split(|&byte| byte == b'.');
    let digits = |part: Option<&[u8]>| {
        part.is_some_and(|p| !p.is_empty() && p.iter().all(u8::is_ascii_digit))
    };
    digits(parts.next()) && digits(parts.next()) && parts.next().is_none()
}

/// The bytes hashed between two polls of the cancel flag.
const HASH_BLOCK: usize = 1 << 20;

/// SHA-256 of `bytes`; `cancel` is polled before each block, a set flag gives `None`.
fn hash(bytes: &[u8], cancel: &Cancel) -> Option<[u8; 32]> {
    let mut hasher = Sha256::new();
    for block in bytes.chunks(HASH_BLOCK) {
        if cancel.is_cancelled() {
            return None;
        }
        hasher.update(block);
    }
    Some(hasher.finalize().into())
}

/// `sha256`: the digest the host holds (`Request::file_sha256`); `None` hashes `bytes`, and a
/// `cancel` set meanwhile gives no data.
pub fn file(
    reader: &mut Reader<'_>,
    doc: &Document,
    bytes: &[u8],
    sha256: Option<[u8; 32]>,
    cancel: &Cancel,
) -> Option<FileData> {
    let digest = match sha256 {
        Some(digest) => digest,
        None => hash(bytes, cancel)?,
    };
    let catalog_version = doc
        .catalog()
        .get(b"Version")
        .and_then(|object| reader.found(object, "catalog /Version"))
        .and_then(|found| match found.object() {
            Some(Object::Name(name)) if version_name(name.as_bytes()) => {
                Some(text::name(name.as_bytes()))
            }
            _ => None,
        });
    Some(FileData {
        bytes: bytes.len() as u64,
        sha256: text::hex(&digest),
        header: version(doc.header()),
        version: version(doc.version()),
        catalog_version,
        id: id(reader, doc),
        repairs: Vec::new(),
    })
}

/// `/ID` of the trailer: an array of two strings, hex in lower case.
fn id(reader: &mut Reader<'_>, doc: &Document) -> Option<[String; 2]> {
    let what = "trailer /ID";
    let object = doc.store().trailer().get(b"ID")?;
    let found = reader.found(object, what)?;
    let pair = match found.object() {
        Some(Object::Array(items)) => match items.as_slice() {
            [Object::Str(first), Object::Str(second)] => {
                Some([text::hex(first), text::hex(second)])
            }
            _ => None,
        },
        _ => None,
    };
    if pair.is_none() {
        reader.note(VALUE, format!("{what}: not an array of two strings"));
    }
    pair
}

/// Values and kinds of the trailer `/Info`.
pub type Info = (BTreeMap<String, String>, BTreeMap<String, ValueKind>);

/// Trailer `/Info`: key — by the name rule; string — as text, name — by the name rule; anything
/// else — skipped with `info.value`. In the same loop — the kind of each value read: `null` and
/// unread — without a kind; notes — as before. A value is paid before it is copied, and its key
/// with it; one that does not fit is in neither map.
pub fn document_info(reader: &mut Reader<'_>, doc: &Document, texts: &mut Texts) -> Info {
    let mut out = BTreeMap::new();
    let mut kinds = BTreeMap::new();
    let Some(dict) = doc.info() else {
        return (out, kinds);
    };
    for (name, object) in dict.iter() {
        let key = text::name(name.as_bytes());
        let what = format!("/Info /{key}");
        let Some(found) = reader.found(object, &what) else {
            continue;
        };
        let kind = match found.object() {
            Some(Object::Null) => None,
            Some(Object::Str(_)) => Some(ValueKind::String),
            Some(Object::Name(_)) => Some(ValueKind::Name),
            Some(Object::Bool(_)) => Some(ValueKind::Boolean),
            _ => Some(ValueKind::Other),
        };
        if let Some(kind) = kind {
            let value = match found.object() {
                Some(Object::Str(bytes)) => PRICE + bytes.len(),
                Some(Object::Name(name)) => PRICE + name.as_bytes().len(),
                _ => 0,
            };
            if !texts.take(Kind::Info, name.as_bytes().len().saturating_add(value)) {
                continue;
            }
            kinds.insert(key.clone(), kind);
        }
        let value = match found.object() {
            Some(Object::Str(bytes)) => text::text(bytes),
            Some(Object::Name(name)) => text::name(name.as_bytes()),
            _ => {
                reader.note(VALUE, format!("{what}: neither a string nor a name"));
                continue;
            }
        };
        out.insert(key, value);
    }
    (out, kinds)
}

/// `/Metadata` of the catalog — the stream (`Data.xmp`) and the properties of the packet;
/// `/Metadata` is read once. Decompression — with the budget [`xmp::XMP_BUDGET`]: an error — a core
/// code, an image filter — `info.value`, warnings — into notes; otherwise — [`xmp::read`]. The
/// third value is the decoded packet, `None` when it is not decoded.
pub fn xmp(reader: &mut Reader<'_>, doc: &Document) -> (bool, MetadataData, Option<Vec<u8>>) {
    let what = "catalog /Metadata";
    let Some(found) = doc
        .catalog()
        .get(b"Metadata")
        .and_then(|object| reader.found(object, what))
    else {
        return (false, xmp::unread(), None);
    };
    let stream = match &found {
        Found::Value(value) => value.stream(),
        Found::Direct(_) => None,
    };
    let Some(stream) = stream else {
        if !matches!(found.object(), Some(Object::Null)) {
            reader.note(VALUE, format!("{what}: not a stream"));
        }
        return (false, xmp::unread(), None);
    };
    let mut bytes = Vec::new();
    let mut work = Work::new(xmp::XMP_BUDGET);
    let decoded = match reader
        .doc
        .decode(stream, xmp::XMP_BUDGET, &mut work, |block| {
            bytes.extend_from_slice(block)
        }) {
        Ok(decoded) => decoded,
        Err(error) => {
            reader.note(error.code(), format!("XMP: {error}"));
            return (true, xmp::unread(), None);
        }
    };
    for warning in decoded.warnings {
        reader.note(warning.code, format!("XMP: {}", warning.text));
    }
    if decoded.image.is_some() {
        reader.note(VALUE, "XMP: image filter".to_string());
        return (true, xmp::unread(), None);
    }
    let mut notes = Vec::new();
    let metadata = xmp::read(&bytes, &mut notes);
    for (code, text) in notes {
        reader.note(code, text);
    }
    (true, metadata, Some(bytes))
}

/// The output intents of the catalog ([`intents`]), with one note `info.limit` of those whose
/// profile is past [`PROFILES`], and one of those whose records are past the bytes of the call,
/// [`crate::pages::PAGE_INTENT_BYTES`]: many references may name one intent with a long string.
/// The list keeps the records before the cut, so a position still names the same intent.
pub fn catalog_intents(
    reader: &mut Reader<'_>,
    set: &[OutputIntent],
    profiles: &mut Profiles,
    cancel: &Cancel,
) -> Vec<IntentData> {
    let bytes = crate::pages::PAGE_INTENT_BYTES;
    catalog_intents_within(reader, set, profiles, bytes, cancel)
}

/// [`catalog_intents`] with `bytes` for the records.
fn catalog_intents_within(
    reader: &mut Reader<'_>,
    set: &[OutputIntent],
    profiles: &mut Profiles,
    mut bytes: usize,
    cancel: &Cancel,
) -> Vec<IntentData> {
    let read = intents(reader, set, profiles, Some(&mut bytes), cancel);
    if read.cut {
        reader.note(
            crate::pages::LIMIT,
            format!(
                "output intents: the limit of their records ({} MB) is reached: the last {} of {} are not listed",
                crate::pages::PAGE_INTENT_BYTES >> 20,
                set.len() - read.list.len(),
                set.len()
            ),
        );
    }
    let over = read.over;
    if over > 0 {
        reader.note(
            crate::pages::LIMIT,
            format!(
                "output intents: more than {PROFILES} profiles, {over} intents have `profile: null`"
            ),
        );
    }
    read.list
}

/// A read set of output intents.
pub struct Intents {
    pub list: Vec<IntentData>,
    /// How many have `profile: null` because their profile is past [`PROFILES`].
    pub over: usize,
    /// The bytes left did not hold the set: `list` is a part of it.
    pub cut: bool,
}

/// What a record takes: its size and the bytes of its strings.
fn weight(data: &IntentData) -> usize {
    let texts = [
        &data.subtype,
        &data.condition_identifier,
        &data.condition,
        &data.registry_name,
        &data.info,
    ];
    let own: usize = texts.into_iter().flatten().map(String::len).sum();
    let profile = data.profile.as_ref().map_or(0, |profile| {
        let texts = [
            &profile.version,
            &profile.class,
            &profile.space,
            &profile.pcs,
            &profile.id,
            &profile.description,
        ];
        let texts: usize = texts.into_iter().flatten().map(String::len).sum();
        profile.sha256.len() + texts
    });
    std::mem::size_of::<IntentData>() + own + profile
}

/// Output intents in array order (R4): the former fields, `/RegistryName`, `/Info`,
/// `/DestOutputProfileRef`, the profile. The profile of one object is parsed once per call (the
/// result — in `profiles`, the bytes — only while parsing); distinct ones — at most [`PROFILES`],
/// beyond that — `null`, counted in [`Intents::over`]. With `left`, the bytes left for records in
/// the call, every record is charged there when it is built ([`weight`]), and one that does not
/// fit ends the loop with nothing left. `cancel` is polled before each intent, so before each
/// profile read: a set flag stops the loop, and the caller turns the call into `info.cancelled`.
///
pub fn intents(
    reader: &mut Reader<'_>,
    intents: &[OutputIntent],
    profiles: &mut Profiles,
    mut left: Option<&mut usize>,
    cancel: &Cancel,
) -> Intents {
    let mut over = 0usize;
    let mut cut = false;
    let mut out = Vec::new();
    for (index, intent) in intents.iter().enumerate() {
        if cancel.is_cancelled() {
            break;
        }
        let what = "output intent";
        let place = format!("output intent {}", index + 1);
        let condition = reader
            .string(&intent.value, b"OutputCondition", what)
            .map(|bytes| text::text(&bytes));
        let stream = intent.profile.and_then(|id| match reader.doc.value(id) {
            Ok(Some(value)) => Some((id, value)),
            Ok(None) => None,
            Err(error) => {
                reader.note(error.code(), format!("{what}: {error}"));
                None
            }
        });
        let profile_components = stream.as_ref().and_then(|(_, value)| {
            let n = reader.integer(value, b"N", "/DestOutputProfile")?;
            u32::try_from(n).ok()
        });
        let registry_name = reader
            .string(
                &intent.value,
                b"RegistryName",
                &format!("{place}: /RegistryName"),
            )
            .map(|bytes| text::text(&bytes));
        let info = reader
            .string(&intent.value, b"Info", &format!("{place}: /Info"))
            .map(|bytes| text::text(&bytes));
        let profile = match stream {
            Some((id, value)) => match profiles.get(&id) {
                Some(done) => done.clone(),
                None if profiles.len() >= PROFILES => {
                    over += 1;
                    None
                }
                None => {
                    // The count of the decoded bytes is for the profiles of drawing: the output
                    // intents keep their reading.
                    let (done, _) = profile(reader, &value, &place);
                    profiles.insert(id, done.clone());
                    done
                }
            },
            None => None,
        };
        let data = IntentData {
            subtype: intent
                .subtype
                .as_ref()
                .map(|name| text::name(name.as_bytes())),
            condition_identifier: intent.condition_identifier.as_deref().map(text::text),
            condition,
            profile_components,
            registry_name,
            info,
            // `null` — the same as no key (ISO 32000-1 §7.3.7).
            profile_ref: intent
                .value
                .key(b"DestOutputProfileRef")
                .is_some_and(|value| !matches!(value.object(), Some(Object::Null))),
            profile,
        };
        if let Some(left) = left.as_deref_mut() {
            match left.checked_sub(weight(&data)) {
                Some(rest) => *left = rest,
                None => {
                    *left = 0;
                    cut = true;
                    break;
                }
            }
        }
        out.push(data);
    }
    Intents {
        list: out,
        over,
        cut,
    }
}

/// Profile: decompression with the budget [`PROFILE_BUDGET`], SHA-256 as a stream, the ICC header.
/// A decompression error — `None` and a core code; an image filter — `None` and `info.value`;
/// decompression warnings — into notes, parsing goes over the decompressed data. The count is the
/// bytes the read decoded on every path, as the census counts its header read: the blocks it saw
/// plus the external bytes.
pub fn profile(reader: &mut Reader<'_>, value: &Value, place: &str) -> (Option<ProfileData>, u64) {
    let Some(stream) = value.stream() else {
        return (None, 0);
    };
    let mut hasher = Sha256::new();
    // Capacity — the whole budget at once: untouched pages of the reserve are not resident, while
    // growth by doubling left freed regions in the RSS on macOS (V: 16 profiles of 64 MiB — peak
    // 1.18 GB, with the reserve — one profile).
    let mut bytes = Vec::with_capacity(PROFILE_BUDGET);
    let mut work = Work::new(PROFILE_BUDGET);
    let decoded = match reader
        .doc
        .decode(stream, PROFILE_BUDGET, &mut work, |block| {
            hasher.update(block);
            bytes.extend_from_slice(block);
        }) {
        Ok(decoded) => decoded,
        Err(error) => {
            reader.note(error.code(), format!("{place}: profile: {error}"));
            return (None, bytes.len() as u64);
        }
    };
    let count = (bytes.len() as u64).saturating_add(decoded.external as u64);
    for warning in decoded.warnings {
        reader.note(warning.code, format!("{place}: profile: {}", warning.text));
    }
    if decoded.image.is_some() {
        reader.note(VALUE, format!("{place}: profile: image filter"));
        return (None, count);
    }
    let header = icc::parse(&bytes);
    for note in header.notes {
        reader.note(VALUE, format!("{place}: profile: {note}"));
    }
    let data = ProfileData {
        bytes: bytes.len() as u64,
        sha256: text::hex(&hasher.finalize()),
        version: header.version,
        class: header.class,
        space: header.space,
        pcs: header.pcs,
        id: header.id,
        description: header.description,
    };
    (Some(data), count)
}

/// The layers of `layers` (`Data::layers`): the reading of the call, the same as its census
/// interpreter's, so `/OCProperties` is read once. An absent or a refused key gives none. `locked`
/// holds the indices of the locked layers ([`layer_config`]). A layer whose object cannot be read
/// counts, with no note beyond that of its `/Name`; another refusal of [`Layers::counts`] counts
/// too, with a note carrying its code. The processing step: [`processing_step`].
pub fn layers(
    reader: &mut Reader<'_>,
    layers: &Layers<'_>,
    locked: &BTreeSet<usize>,
    texts: &mut Texts,
) -> Vec<LayerData> {
    let state = |on: bool| if on { State::On } else { State::Off };
    let mut out = Vec::with_capacity(layers.groups().len());
    for (index, &ocg) in layers.groups().iter().enumerate() {
        let mut counts = true;
        let (name, processing_step) = match reader.doc.value(ocg) {
            Ok(Some(value)) => {
                counts = match layers.counts(ocg) {
                    Ok(counts) => counts,
                    Err(error) => {
                        reader.note(
                            error.code(),
                            format!(
                                "layer {} {}: /Intent: {error}: counted as affecting visibility",
                                ocg.num, ocg.r#gen
                            ),
                        );
                        true
                    }
                };
                let what = format!("layer /Name {} {}", ocg.num, ocg.r#gen);
                let name = match reader.get(&value, b"Name", &what) {
                    Some(found) => match found.object() {
                        Some(Object::Str(bytes)) => texts
                            .take(Kind::Layer, bytes.len())
                            .then(|| text::text(bytes)),
                        _ => {
                            reader.note(VALUE, format!("{what}: not a string"));
                            None
                        }
                    },
                    None => None,
                };
                (name, processing_step(reader, &value, ocg, texts))
            }
            Ok(None) => (None, None),
            Err(error) => {
                reader.note(
                    error.code(),
                    format!("layer {} {}: {error}", ocg.num, ocg.r#gen),
                );
                (None, None)
            }
        };
        out.push(LayerData {
            id: [ocg.num, u32::from(ocg.r#gen)],
            name,
            default: state(layers.is_on_default(ocg)),
            print: state(layers.is_on(ocg)),
            print_set: layers.print_is_set(ocg),
            locked: locked.contains(&index),
            counts,
            processing_step,
        });
    }
    out
}

/// The processing step of the OCG `ocg` of dictionary `value` (ISO 19593-1:2018 §6.2, Tables 1
/// and 2): its `/GTS_Metadata` as the file writes it, the values not checked. Absent and null
/// are alike: `None` without a note. A broken entry gives `None` and one note, `info.value` or
/// the core code of a reference that cannot be followed: `/GTS_Metadata` that is not a
/// dictionary (a stream included), a group absent, null or not a name. A type that is not a name
/// is `None` with a note and keeps the group.
fn processing_step(
    reader: &mut Reader<'_>,
    value: &Value,
    ocg: ObjId,
    texts: &mut Texts,
) -> Option<ProcessingStepData> {
    let what = format!("layer /GTS_Metadata {} {}", ocg.num, ocg.r#gen);
    let metadata = reader.get(value, b"GTS_Metadata", &what)?;
    match metadata.object() {
        Some(Object::Dict(_)) => {}
        Some(Object::Null) => return None,
        _ => {
            reader.note(VALUE, format!("{what}: not a dictionary"));
            return None;
        }
    }
    let required = format!("{what}: no /GTS_ProcStepsGroup, which ISO 19593-1 Table 2 requires");
    let at = format!("layer /GTS_ProcStepsGroup {} {}", ocg.num, ocg.r#gen);
    let group = match reader.get(&metadata, b"GTS_ProcStepsGroup", &at) {
        Some(found) => match found.object() {
            Some(Object::Name(name)) => texts.name(Kind::Step, name.as_bytes())?,
            Some(Object::Null) => {
                reader.note(VALUE, required);
                return None;
            }
            _ => {
                reader.note(VALUE, format!("{at}: not a name"));
                return None;
            }
        },
        None if metadata.key(b"GTS_ProcStepsGroup").is_none() => {
            reader.note(VALUE, required);
            return None;
        }
        None => return None,
    };
    let at = format!("layer /GTS_ProcStepsType {} {}", ocg.num, ocg.r#gen);
    let kind = reader
        .name(&metadata, b"GTS_ProcStepsType", &at)
        .and_then(|name| texts.name(Kind::StepType, name.as_bytes()));
    Some(ProcessingStepData { group, kind })
}

/// The layer configuration of `layers` (`Data::layer_config`), the indices of the locked layers and
/// the alternate configurations ([`alternate_configs`]): `None` without `/OCProperties`; with
/// `refused`, the refusal and nothing else. The warnings of [`Layers::config`] become notes; its
/// refusal leaves the configuration empty, with a note carrying its code, since drawing is not
/// affected.
pub fn layer_config(
    reader: &mut Reader<'_>,
    layers: &Layers<'_>,
    refused: Option<RefusalData>,
) -> (Option<LayerConfig>, BTreeSet<usize>, Vec<AlternateConfig>) {
    let mut config = LayerConfig {
        name: None,
        order: Vec::new(),
        rb_groups: Vec::new(),
        refused: None,
    };
    if refused.is_some() {
        config.refused = refused;
        return (Some(config), BTreeSet::new(), Vec::new());
    }
    if !layers.declared() {
        return (None, BTreeSet::new(), Vec::new());
    }
    let value = match layers.config() {
        Ok(read) => {
            for warning in read.warnings {
                reader.note(warning.code, warning.text);
            }
            read.value
        }
        Err(error) => {
            reader.note(
                error.code(),
                format!("layer configuration /D: {error}: none read"),
            );
            LayerConfiguration::default()
        }
    };
    let alternates = alternate_configs(reader, layers, &value);
    config.name = value.name.as_deref().map(text::text);
    config.order = order(value.order);
    config.rb_groups = value.rb_groups;
    (Some(config), value.locked.into_iter().collect(), alternates)
}

fn order(entries: Vec<LayerOrder>) -> Vec<OrderEntry> {
    entries
        .into_iter()
        .map(|entry| {
            let level = u32::try_from(entry.level).unwrap_or(u32::MAX);
            match entry.item {
                LayerItem::Group(index) => OrderEntry {
                    level,
                    layer: Some(index),
                    label: None,
                },
                LayerItem::Label(bytes) => OrderEntry {
                    level,
                    layer: None,
                    label: Some(text::text(&bytes)),
                },
            }
        })
        .collect()
}

/// The alternate configurations of `layers` (`Data::alternate_configs`); `default` is the
/// configuration of `/D`, empty where it was refused. The warnings of [`Layers::alternates`] become
/// notes, those of a limit with the code of the limits of a report.
fn alternate_configs(
    reader: &mut Reader<'_>,
    layers: &Layers<'_>,
    default: &LayerConfiguration,
) -> Vec<AlternateConfig> {
    let read = layers.alternates(default);
    for warning in read.warnings {
        let code = match warning.code {
            "pdf.limit" => crate::pages::LIMIT,
            code => code,
        };
        reader.note(code, warning.text);
    }
    let state = |on: bool| if on { State::On } else { State::Off };
    read.value
        .into_iter()
        .map(|entry| {
            let locked: BTreeSet<usize> = entry.config.locked.into_iter().collect();
            AlternateConfig {
                index: entry.index,
                name: entry.config.name.as_deref().map(text::text),
                order: order(entry.config.order),
                rb_groups: entry.config.rb_groups,
                intents: entry.intents.iter().map(|name| text::name(name)).collect(),
                layers: entry
                    .states
                    .into_iter()
                    .enumerate()
                    .map(|(index, layer)| AlternateLayer {
                        default: state(layer.default),
                        print: state(layer.print),
                        print_set: layer.print_set,
                        counts: layer.counts,
                        locked: locked.contains(&index),
                        unchanged: layer.unchanged,
                    })
                    .collect(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file of the object bodies `objects` (numbers from 1, the catalog 1), classic table.
    fn file(objects: &[&[u8]]) -> Document {
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (number, body) in (1..).zip(objects) {
            offsets.push(out.len());
            out.extend_from_slice(format!("{number} 0 obj\n").as_bytes());
            out.extend_from_slice(body);
            out.extend_from_slice(b"\nendobj\n");
        }
        let size = offsets.len() + 1;
        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f \n").as_bytes());
        for at in offsets {
            out.extend_from_slice(format!("{at:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!("trailer\n<</Size {size} /Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        Document::open(
            ifpdf_model::Bytes::from(out),
            &ifpdf_model::Limits::default(),
        )
        .expect("file")
    }

    /// The hash by blocks is the digest of the whole at the edges of a block, and a set flag stops
    /// it inside the file information.
    #[test]
    fn hash_by_blocks_polls_the_flag() {
        let cancel = Cancel::new();
        let bytes: Vec<u8> = (0..=HASH_BLOCK).map(|at| (at % 251) as u8).collect();
        for len in [0, HASH_BLOCK, HASH_BLOCK + 1] {
            let whole: [u8; 32] = Sha256::digest(&bytes[..len]).into();
            assert_eq!(hash(&bytes[..len], &cancel), Some(whole), "{len} bytes");
        }
        let doc = file(&[
            b"<</Type /Catalog /Pages 2 0 R>>",
            b"<</Type /Pages /Kids [3 0 R] /Count 1>>",
            b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 10 10]>>",
        ]);
        let read = |cancel: &Cancel| {
            super::file(&mut Reader::new(&doc), &doc, &bytes, None, cancel).is_some()
        };
        assert!(read(&cancel));
        cancel.cancel();
        assert!(!read(&cancel));
    }

    /// A set flag stops the loop of the output intents before the read of their profile, which an
    /// unset flag reads.
    #[test]
    fn intents_poll_the_cancel_flag() {
        let doc = file(&[
            b"<</Type /Catalog /Pages 2 0 R /OutputIntents [<</Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (X) /DestOutputProfile 4 0 R>>]>>",
            b"<</Type /Pages /Kids [3 0 R] /Count 1>>",
            b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 10 10]>>",
            b"<</N 4 /Length 4>>\nstream\nabcd\nendstream",
        ]);
        let set = doc.output_intents().expect("output intents");
        let cancel = Cancel::new();
        let mut reader = Reader::new(&doc);
        let read = catalog_intents(&mut reader, &set.value, &mut Profiles::new(), &cancel);
        assert!(
            read.iter().any(|intent| intent.profile.is_some()),
            "{read:?}"
        );
        cancel.cancel();
        let mut reader = Reader::new(&doc);
        let read = catalog_intents(&mut reader, &set.value, &mut Profiles::new(), &cancel);
        assert!(
            read.iter().all(|intent| intent.profile.is_none()),
            "{read:?}"
        );
    }

    /// The records of the catalog's intents have a bound of bytes. Three references to one
    /// intent, room for two and a half: two records and one note of the third.
    #[test]
    fn catalog_intents_are_bounded() {
        let intent = format!(
            "<</Type /OutputIntent /S /GTS_PDFX /Info ({})>>",
            "a".repeat(1000)
        );
        let doc = file(&[
            b"<</Type /Catalog /Pages 2 0 R /OutputIntents [4 0 R 4 0 R 4 0 R]>>",
            b"<</Type /Pages /Kids [3 0 R] /Count 1>>",
            b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 10 10]>>",
            intent.as_bytes(),
        ]);
        let set = doc.output_intents().expect("output intents").value;
        let cancel = Cancel::new();
        let mut reader = Reader::new(&doc);
        let mut read =
            |bytes| catalog_intents_within(&mut reader, &set, &mut Profiles::new(), bytes, &cancel);
        let one = weight(&read(usize::MAX)[0]);
        assert_eq!(read(2 * one + one / 2).len(), 2);
        let [(code, text)] = &reader.notes[..] else {
            panic!("one note: {:?}", reader.notes);
        };
        assert_eq!(*code, crate::pages::LIMIT);
        assert!(text.ends_with("the last 1 of 3 are not listed"), "{text}");
    }
}
