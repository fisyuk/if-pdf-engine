//! The catalog's output intents: set, replace, remove (ISO 32000-1, §14.11.5, Table 365). The
//! writer of the output intent of `-dPDFX` and `-dPDFA` (formerly in the document builder). It
//! writes only the catalog's `/OutputIntents` key and a new profile stream, pushes no warning and
//! hands over [`IntentFacts`]. Codes: `intents.spec` (the spec's strings and `/S`),
//! `intents.profile` (the profile and its requirement), `intents.internal`; core errors keep their
//! own code, with the object and offset in the text.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_conform::Error;
use ifpdf_cos::{Body, Bytes, Dict, Name, ObjId, Object, Put, StreamData, Version};
use ifpdf_model::{Batch, Document, OutputIntent};
use sha2::{Digest, Sha256};

/// The spec: `/S`, the strings, an empty `/OutputConditionIdentifier`.
const SPEC: &str = "intents.spec";
/// The profile: refused by the ICC parser, its class or space, or missing where Table 365 needs it.
const PROFILE: &str = "intents.profile";
/// A state the writer does not expect.
const INTERNAL: &str = "intents.internal";

/// Limits of [`edit`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IntentLimits {
    /// Bytes of the new ICC profile.
    pub icc_bytes: usize,
}

impl Default for IntentLimits {
    fn default() -> Self {
        Self {
            icc_bytes: 16 * 1024 * 1024,
        }
    }
}

/// Distinct profile streams compared with the new one (R3, R7).
const REUSE: usize = 16;

/// The limit of an intent string after encoding, bytes: its own (the standard does not limit a
/// string outside content streams, Annex C).
const MAX_TEXT: usize = 32_767;

/// The limit of the `/S` name, bytes (Annex C, Table C.1).
const MAX_NAME: usize = 127;

/// `/OutputIntents` is PDF 1.4 (Table 28).
const INTENTS_VERSION: Version = Version { major: 1, minor: 4 };

/// New intent (ISO 32000-1, Table 365).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutputIntentSpec {
    /// `/S` is a name without the '/'.
    pub subtype: Vec<u8>,
    /// `/OutputConditionIdentifier`; not empty.
    pub condition_identifier: String,
    /// `/OutputCondition`.
    pub condition: Option<String>,
    /// `/RegistryName`.
    pub registry_name: Option<String>,
    /// `/Info`.
    pub info: Option<String>,
    /// `/DestOutputProfile`: the profile bytes, checked by [`edit`] before the strings.
    pub profile: Option<Arc<[u8]>>,
}

/// Edit of the set of catalog intents.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum IntentEdit {
    /// Intents with the same `/S` → the new one; if there are none, the new one is added.
    Replace(OutputIntentSpec),
    /// The new one only if there is no intent with the same `/S`.
    IfMissing(OutputIntentSpec),
    /// Remove the intents with this `/S`; `None` means all.
    Remove(Option<Vec<u8>>),
}

/// Outcome of the edit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IntentAction {
    /// Elements with the same `/S` were replaced by the new one.
    Replaced,
    /// There was no element with the same `/S`: the new one was added.
    Added,
    /// Nothing changed: `IfMissing` with an existing `/S`, or `Replace` where the
    /// only element with the same `/S` is already equal to the new one.
    Kept,
    /// `Remove` removed elements.
    Removed,
    /// `Remove` found nothing.
    NoMatch,
}

/// Profile of the new element.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProfileUse {
    /// A new stream was written.
    New(ObjId),
    /// A reference to an equal stream of the file; with `Kept`, the profile of the kept element.
    ///
    Existing(ObjId),
    /// No profile, nothing written, or `Remove`.
    None,
}

/// Information for the warnings of the operation (R4).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct IntentFacts {
    /// The `/OutputIntents` key was in the catalog of the input.
    pub had_intents: bool,
    /// After the call ≥ 2 elements with `/DestOutputProfile`, and they are different objects
    /// (veraPDF 6.2.2-2, 6.2.3-2). The state of the set after the call, also without
    /// changes (`Kept`, `NoMatch`): then it is the set of the input.
    pub profiles_differ: bool,
    /// Class of the new profile (header bytes 12–15).
    pub class: Option<[u8; 4]>,
    /// The size field (bytes 0–3, u32 BE) is not equal to the length of the new profile.
    pub size_mismatch: bool,
    /// The version that the document lacks for the new intent (Table 28 and `of_icc`);
    /// only if the input had no `/OutputIntents`. The version is not raised (R3).
    pub version_low: Option<Version>,
}

/// Result of [`edit`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IntentsEdited {
    pub action: IntentAction,
    /// Elements of the former array removed.
    pub removed: usize,
    pub profile: ProfileUse,
    pub facts: IntentFacts,
}

/// The value of a text key for comparison: none, text, not a string.
#[derive(Debug, Eq, PartialEq)]
enum Text {
    Absent,
    Str(String),
    Other,
}

/// The new profile: bytes, channels, the key 'length, SHA-256'.
struct NewProfile {
    bytes: Arc<[u8]>,
    channels: u8,
    key: (usize, [u8; 32]),
}

/// The keys of the decompressed profiles of the file for one call (each stream at most once).
struct Keys<'d> {
    doc: &'d Document,
    max: usize,
    known: BTreeMap<ObjId, Option<(usize, [u8; 32])>>,
}

impl Keys<'_> {
    /// Stream `id` is the same profile as the new one: `/N` equals the number of channels, the
    /// length and the SHA-256 of the decompressed bytes are equal (R3).
    fn same(&mut self, id: ObjId, new: &NewProfile) -> Result<bool, Error> {
        if let Some(known) = self.known.get(&id) {
            return Ok(*known == Some(new.key));
        }
        let channels = match self.doc.get(id).map_err(core)? {
            Some(parsed) => match &parsed.body {
                Body::Stream(stream) => match stream.dict.get(b"N") {
                    Some(Object::Int(n)) => Some(*n),
                    _ => None,
                },
                _ => None,
            },
            None => None,
        };
        let key = if channels == Some(i64::from(new.channels)) {
            self.doc.profile_key(id, self.max).map_err(core)?
        } else {
            None
        };
        self.known.insert(id, key);
        Ok(key == Some(new.key))
    }
}

fn check_name(subtype: &[u8]) -> Result<(), Error> {
    if subtype.is_empty() || subtype.len() > MAX_NAME {
        return Err(Error::new(
            SPEC,
            format!("/S: {} bytes, need 1…{MAX_NAME}", subtype.len()),
        ));
    }
    if !subtype.iter().all(|byte| (0x21..=0x7e).contains(byte)) {
        return Err(Error::new(SPEC, "/S: only bytes 0x21…0x7E"));
    }
    Ok(())
}

fn check_text(key: &str, value: &str) -> Result<(), Error> {
    let length = match text(value) {
        Object::Str(bytes) => bytes.len(),
        _ => 0,
    };
    if length > MAX_TEXT {
        return Err(Error::new(
            SPEC,
            format!("/{key}: {length} bytes after encoding, limit {MAX_TEXT}"),
        ));
    }
    Ok(())
}

/// The strings, `/S` and the requirement of the profile and `/Info` (Table 365, R2).
fn check_spec(spec: &OutputIntentSpec) -> Result<(), Error> {
    check_name(&spec.subtype)?;
    if spec.condition_identifier.is_empty() {
        return Err(Error::new(SPEC, "/OutputConditionIdentifier is empty"));
    }
    check_text("OutputConditionIdentifier", &spec.condition_identifier)?;
    for (key, value) in [
        ("OutputCondition", &spec.condition),
        ("RegistryName", &spec.registry_name),
        ("Info", &spec.info),
    ] {
        if let Some(value) = value {
            check_text(key, value)?;
        }
    }
    // `Custom` is by definition not a standard condition; otherwise the sign of a standard one is
    // the specified registry.
    let custom = spec.condition_identifier == "Custom";
    if (custom || spec.registry_name.is_none()) && (spec.profile.is_none() || spec.info.is_none()) {
        return Err(Error::new(
            PROFILE,
            "condition is not from the registry (or Custom): /DestOutputProfile and /Info are needed (Table 365)",
        ));
    }
    Ok(())
}

/// A text key of an item: a string is decoded, a reference to a string as well.
fn text_of(doc: &Document, dict: &Dict, key: &[u8]) -> Result<Text, Error> {
    let object = match dict.get(key) {
        None => return Ok(Text::Absent),
        Some(Object::Ref(id)) => match doc.get(*id).map_err(core)? {
            Some(parsed) => match &parsed.body {
                Body::Object(object) => object.clone(),
                _ => return Ok(Text::Other),
            },
            None => return Ok(Text::Absent),
        },
        Some(object) => object.clone(),
    };
    Ok(match object {
        Object::Str(bytes) => Text::Str(decode_text(&bytes)),
        Object::Null => Text::Absent,
        _ => Text::Other,
    })
}

fn text_spec(value: Option<&String>) -> Text {
    value.map_or(Text::Absent, |value| Text::Str(value.clone()))
}

/// An item equals the new one (R3): the same `/S`, equal decoded strings of the four text keys of
/// Table 365 (none = none), the profile is the same stream or both have no profile. `/Type` and
/// keys outside Table 365 are not compared.
fn equal(
    doc: &Document,
    intent: &OutputIntent,
    spec: &OutputIntentSpec,
    new: Option<&NewProfile>,
    keys: &mut Keys<'_>,
) -> Result<bool, Error> {
    let Some(dict) = intent.value.dict() else {
        return Ok(false);
    };
    for (key, want) in [
        (
            &b"OutputConditionIdentifier"[..],
            Text::Str(spec.condition_identifier.clone()),
        ),
        (b"OutputCondition", text_spec(spec.condition.as_ref())),
        (b"RegistryName", text_spec(spec.registry_name.as_ref())),
        (b"Info", text_spec(spec.info.as_ref())),
    ] {
        if text_of(doc, dict, key)? != want {
            return Ok(false);
        }
    }
    match (intent.profile, new) {
        (None, None) => Ok(true),
        (Some(id), Some(new)) => keys.same(id, new),
        _ => Ok(false),
    }
}

/// The items of the previous array as in the file: a reference by reference, a direct dictionary by
/// value.
fn raw_items(doc: &Document) -> Result<Vec<Object>, Error> {
    let items = match doc.catalog().get(b"OutputIntents") {
        None => return Ok(Vec::new()),
        Some(Object::Array(items)) => items.clone(),
        Some(Object::Ref(id)) => match doc.get(*id).map_err(core)? {
            Some(parsed) => match &parsed.body {
                Body::Object(Object::Array(items)) => items.clone(),
                _ => return Err(Error::new(INTERNAL, "/OutputIntents is not an array")),
            },
            None => return Err(Error::new(INTERNAL, "/OutputIntents is missing")),
        },
        Some(_) => return Err(Error::new(INTERNAL, "/OutputIntents is not an array")),
    };
    Ok(items)
}

/// A new item: a direct dictionary, keys in the order of Table 365 (ISO 32000-1, §14.11.5).
fn element(spec: &OutputIntentSpec, profile: Option<ObjId>) -> Result<Object, Error> {
    let mut pairs = vec![
        ("Type", name("OutputIntent")),
        ("S", name(spec.subtype.clone())),
        (
            "OutputConditionIdentifier",
            text(&spec.condition_identifier),
        ),
    ];
    for (key, value) in [
        ("OutputCondition", &spec.condition),
        ("RegistryName", &spec.registry_name),
        ("Info", &spec.info),
    ] {
        if let Some(value) = value {
            pairs.push((key, text(value)));
        }
    }
    if let Some(id) = profile {
        pairs.push(("DestOutputProfile", Object::Ref(id)));
    }
    Ok(Object::Dict(dict(pairs)?))
}

/// A place in the new array: the previous item with a number, or a new one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Slot {
    Old(usize),
    New,
}

/// The decision before the commit.
struct Outcome {
    action: IntentAction,
    removed: usize,
    /// The new array; `None` — nothing changes.
    slots: Option<Vec<Slot>>,
    /// An equal file stream for the new item, or the profile of the kept one (`Kept`).
    existing: Option<ObjId>,
}

/// The first one equal to the new among the first [`REUSE`] distinct `/DestOutputProfile` streams
/// of the set in array order (including those being removed).
fn reuse(
    intents: &[OutputIntent],
    new: &NewProfile,
    keys: &mut Keys<'_>,
) -> Result<Option<ObjId>, Error> {
    let mut seen = BTreeSet::new();
    for id in intents.iter().filter_map(|intent| intent.profile) {
        if !seen.insert(id) {
            continue;
        }
        if seen.len() > REUSE {
            break;
        }
        if keys.same(id, new)? {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

/// The `/S` of an item; none — `None`.
fn subtype_of(intent: &OutputIntent) -> Option<&[u8]> {
    intent.subtype.as_ref().map(Name::as_bytes)
}

fn decide(
    edit: &IntentEdit,
    intents: &[OutputIntent],
    new: Option<&NewProfile>,
    keys: &mut Keys<'_>,
) -> Result<Outcome, Error> {
    let unchanged = |action| Outcome {
        action,
        removed: 0,
        slots: None,
        existing: None,
    };
    let (spec, if_missing) = match edit {
        IntentEdit::Replace(spec) => (spec, false),
        IntentEdit::IfMissing(spec) => (spec, true),
        IntentEdit::Remove(target) => {
            let matches = |intent: &OutputIntent| {
                target
                    .as_deref()
                    .is_none_or(|target| subtype_of(intent) == Some(target))
            };
            let slots: Vec<Slot> = (0..intents.len())
                .filter(|&index| intents.get(index).is_some_and(|intent| !matches(intent)))
                .map(Slot::Old)
                .collect();
            let removed = intents.len() - slots.len();
            if removed == 0 {
                return Ok(unchanged(IntentAction::NoMatch));
            }
            return Ok(Outcome {
                action: IntentAction::Removed,
                removed,
                slots: Some(slots),
                existing: None,
            });
        }
    };
    // An item without `/S` is not considered the same.
    let same: Vec<usize> = (0..intents.len())
        .filter(|&index| {
            intents
                .get(index)
                .is_some_and(|intent| subtype_of(intent) == Some(&spec.subtype[..]))
        })
        .collect();
    if if_missing && !same.is_empty() {
        return Ok(unchanged(IntentAction::Kept));
    }
    let doc = keys.doc;
    if let [only] = same.as_slice()
        && let Some(intent) = intents.get(*only)
        && equal(doc, intent, spec, new, keys)?
    {
        return Ok(Outcome {
            existing: intent.profile,
            ..unchanged(IntentAction::Kept)
        });
    }
    let existing = match new {
        Some(new) => reuse(intents, new, keys)?,
        None => None,
    };
    let mut slots = Vec::with_capacity(intents.len() + 1);
    for index in 0..intents.len() {
        if same.first() == Some(&index) {
            slots.push(Slot::New);
        } else if same.binary_search(&index).is_err() {
            slots.push(Slot::Old(index));
        }
    }
    let action = if same.is_empty() {
        // The first intent is taken by gs (`-dUsePDFX3Profile`) and Mako: a new `GTS_PDFX` goes to
        // the front, another `/S` to the end.
        if spec.subtype == b"GTS_PDFX" {
            slots.insert(0, Slot::New);
        } else {
            slots.push(Slot::New);
        }
        IntentAction::Added
    } else {
        IntentAction::Replaced
    };
    Ok(Outcome {
        action,
        removed: same.len(),
        slots: Some(slots),
        existing,
    })
}

/// The class and the size field of the new profile.
fn describe(facts: &mut IntentFacts, new: &NewProfile) {
    facts.class = new
        .bytes
        .get(12..16)
        .and_then(|class| <[u8; 4]>::try_from(class).ok());
    let size = new
        .bytes
        .get(0..4)
        .and_then(|size| <[u8; 4]>::try_from(size).ok())
        .map(u32::from_be_bytes);
    facts.size_mismatch =
        size.is_none_or(|size| usize::try_from(size).ok() != Some(new.bytes.len()));
}

/// The catalog is a copy with a new `/OutputIntents` (a direct array) or without the key.
fn write_catalog(batch: &mut Batch<'_>, array: Vec<Object>) -> Result<(), Error> {
    let root = batch
        .store()
        .root()
        .ok_or_else(|| Error::new(INTERNAL, "no catalog"))?;
    let Some(parsed) = batch.get(root).map_err(core)? else {
        return Err(Error::new(INTERNAL, "no catalog"));
    };
    let Body::Object(Object::Dict(mut catalog)) = parsed.body.clone() else {
        return Err(Error::new(INTERNAL, "catalog is not a dictionary"));
    };
    if array.is_empty() {
        catalog.remove(b"OutputIntents");
    } else {
        catalog.insert(Name::new("OutputIntents"), Object::Array(array));
    }
    batch
        .put(root, Put::Object(Object::Dict(catalog)))
        .map_err(core)?;
    Ok(())
}

/// A core error: its code; the text is the core message with the object and offset.
fn core(error: ifpdf_cos::Error) -> Error {
    let mut message = error.message.clone();
    if let Some(object) = error.object {
        message.push_str(&format!(" (object {} {})", object.num, object.r#gen));
    }
    if let Some(offset) = error.offset {
        message.push_str(&format!(" (offset {offset})"));
    }
    Error::new(error.code(), message)
}

fn name(value: impl Into<Vec<u8>>) -> Object {
    Object::Name(Name::new(value))
}

/// A dictionary from pairs in the given order; the keys are own, without repeats.
fn dict(pairs: Vec<(&str, Object)>) -> Result<Dict, Error> {
    Dict::from_pairs(
        pairs
            .into_iter()
            .map(|(key, value)| (Name::new(key), value))
            .collect(),
    )
    .map_err(core)
}

/// A text string (§7.9.2.2): only printable ASCII — bytes as is (in it PDFDocEncoding coincides
/// with ASCII), otherwise UTF-16BE with the BOM `FE FF`; characters outside the BMP — as surrogate
/// pairs.
fn text(value: &str) -> Object {
    if value.bytes().all(|byte| (0x20..=0x7e).contains(&byte)) {
        return Object::Str(value.as_bytes().to_vec());
    }
    let mut bytes = vec![0xfe, 0xff];
    for unit in value.encode_utf16() {
        bytes.extend_from_slice(&unit.to_be_bytes());
    }
    Object::Str(bytes)
}

/// PDFDocEncoding 0x18–0x1F and 0x80–0xA0 (ISO 32000-1, Annex D, Table D.2); 0x7F, 0x9F, 0xAD are
/// not defined; other bytes — as Latin-1.
const PDF_DOC: [(u8, char); 40] = [
    (0x18, '\u{02D8}'),
    (0x19, '\u{02C7}'),
    (0x1A, '\u{02C6}'),
    (0x1B, '\u{02D9}'),
    (0x1C, '\u{02DD}'),
    (0x1D, '\u{02DB}'),
    (0x1E, '\u{02DA}'),
    (0x1F, '\u{02DC}'),
    (0x80, '\u{2022}'),
    (0x81, '\u{2020}'),
    (0x82, '\u{2021}'),
    (0x83, '\u{2026}'),
    (0x84, '\u{2014}'),
    (0x85, '\u{2013}'),
    (0x86, '\u{0192}'),
    (0x87, '\u{2044}'),
    (0x88, '\u{2039}'),
    (0x89, '\u{203A}'),
    (0x8A, '\u{2212}'),
    (0x8B, '\u{2030}'),
    (0x8C, '\u{201E}'),
    (0x8D, '\u{201C}'),
    (0x8E, '\u{201D}'),
    (0x8F, '\u{2018}'),
    (0x90, '\u{2019}'),
    (0x91, '\u{201A}'),
    (0x92, '\u{2122}'),
    (0x93, '\u{FB01}'),
    (0x94, '\u{FB02}'),
    (0x95, '\u{0141}'),
    (0x96, '\u{0152}'),
    (0x97, '\u{0160}'),
    (0x98, '\u{0178}'),
    (0x99, '\u{017D}'),
    (0x9A, '\u{0131}'),
    (0x9B, '\u{0142}'),
    (0x9C, '\u{0153}'),
    (0x9D, '\u{0161}'),
    (0x9E, '\u{017E}'),
    (0xA0, '\u{20AC}'),
];

/// A text string (§7.9.2.2): UTF-16BE with the BOM `FE FF` or PDFDocEncoding; a byte with no
/// character — U+FFFD.
fn decode_text(bytes: &[u8]) -> String {
    if let Some(body) = bytes.strip_prefix(&[0xfe, 0xff]) {
        let units: Vec<u16> = body
            .chunks(2)
            .map(|pair| match pair {
                [high, low] => u16::from_be_bytes([*high, *low]),
                _ => 0xfffd,
            })
            .collect();
        return String::from_utf16_lossy(&units);
    }
    bytes
        .iter()
        .map(|byte| match *byte {
            0x7f | 0x9f | 0xad => '\u{FFFD}',
            byte => PDF_DOC
                .iter()
                .find(|(code, _)| *code == byte)
                .map_or(char::from(byte), |(_, ch)| *ch),
        })
        .collect()
}

/// The PDF version an ICC profile version needs.
fn of_icc(major: u8, minor: u8) -> Version {
    let minor = match (major, minor) {
        (0..=1, _) | (2, 0..=1) => 3,
        (2, 2..=3) => 4,
        (2, _) | (3, _) | (4, 0) => 5,
        (4, 1) => 6,
        _ => 7,
    };
    Version { major: 1, minor }
}

/// The profile intake: `ifpdf_icc::Profile::from_bytes` with the limit `icc_bytes`; a class
/// `link`, `abst` or `nmcl` and a space other than `GRAY`, `RGB `, `CMYK` are refused; the
/// channel count is that of the space.
fn intake(bytes: &Arc<[u8]>, limits: &IntentLimits) -> Result<NewProfile, Error> {
    let icc = ifpdf_icc::Limits {
        max_profile_bytes: limits.icc_bytes,
        ..ifpdf_icc::Limits::default()
    };
    let profile = ifpdf_icc::Profile::from_bytes(bytes, &icc)
        .map_err(|error| Error::new(PROFILE, format!("ICC profile: {}", error.message)))?;
    use ifpdf_icc::{Class, ColorSpace};
    if matches!(
        profile.class(),
        Class::Link | Class::Abstract | Class::NamedColor
    ) {
        return Err(Error::new(
            PROFILE,
            format!(
                "profile class {:?}: ICCBased describes a space, not a link",
                profile.class()
            ),
        ));
    }
    let channels = match profile.color_space() {
        ColorSpace::Gray => 1,
        ColorSpace::Rgb => 3,
        ColorSpace::Cmyk => 4,
        other => {
            return Err(Error::new(
                PROFILE,
                format!("profile space {other:?}: only GRAY, RGB, CMYK"),
            ));
        }
    };
    if profile.channels().is_some_and(|known| known != channels) {
        return Err(Error::new(
            PROFILE,
            "profile channel count does not agree with the space",
        ));
    }
    Ok(NewProfile {
        bytes: Arc::clone(bytes),
        channels,
        key: (bytes.len(), Sha256::digest(&bytes[..]).into()),
    })
}

/// Checks an output intent profile as [`edit`] checks it first, with no document: the same code,
/// so the refusals and their order are those of `edit`.
///
/// The profile is the `/DestOutputProfile` of an output intent (ISO 32000-2 §14.11.5): an ICC
/// profile of a space with `N` 1, 3 or 4 (§8.6.5.5). Every refusal is code `intents.profile`, in
/// this order:
///
/// - `ICC profile: {message}`: the ICC parser refuses the bytes, also a profile longer than
///   `limits.icc_bytes`;
/// - `profile class {class:?}: ICCBased describes a space, not a link`: a device link, abstract
///   or named colour profile;
/// - `profile space {space:?}: only GRAY, RGB, CMYK`: another data colour space;
/// - `profile channel count does not agree with the space`.
///
/// It does not check the spec (`intents.spec`), read the profile description or open the
/// document: those stay with `edit` or the caller.
pub fn check_profile(bytes: &Arc<[u8]>, limits: &IntentLimits) -> Result<(), Error> {
    intake(bytes, limits).map(|_| ())
}

/// Sets, replaces or removes a catalog output intent.
///
/// The new profile, if any, is checked first (`intents.profile`), then the spec
/// (`intents.spec`); a refusal leaves the document unchanged.
///
/// The set after the edit is the former elements in the former order (a reference stays a
/// reference, a direct
/// dictionary stays a value) plus the new one: `Replace` puts it in the place of the first
/// element
/// with the same `/S` (they are removed), and if there are none, `GTS_PDFX` goes to the start
/// and another `/S` to the
/// end; `IfMissing` with an existing `/S` gives `Kept`; `Remove` removes the elements with `/S`
/// (or all), and if none is left the key is removed. The new element is a direct dictionary,
/// the array is a new direct array of the catalog; the profile is an equal stream of the file
/// or a new `<< /N n >>`. If nothing changes (`Kept`, `NoMatch`), the document is not touched.
/// The version is not raised (R3).
///
pub fn edit(
    doc: &mut Document,
    edit: &IntentEdit,
    limits: &IntentLimits,
) -> Result<IntentsEdited, Error> {
    let spec = match edit {
        IntentEdit::Replace(spec) | IntentEdit::IfMissing(spec) => Some(spec),
        IntentEdit::Remove(Some(subtype)) => {
            check_name(subtype)?;
            None
        }
        IntentEdit::Remove(None) => None,
    };
    // The profile first, as the document builder took it before the edit.
    let new = match spec.and_then(|spec| spec.profile.as_ref()) {
        Some(bytes) => Some(intake(bytes, limits)?),
        None => None,
    };
    if let Some(spec) = spec {
        check_spec(spec)?;
    }
    let intents = doc.output_intents().map_err(core)?.value;
    let raw = raw_items(doc)?;
    if raw.len() != intents.len() {
        return Err(Error::new(INTERNAL, "/OutputIntents: item count"));
    }
    let had_intents = doc.catalog().get(b"OutputIntents").is_some();
    let mut keys = Keys {
        doc: &*doc,
        max: new.as_ref().map_or(0, |new| new.key.0.saturating_add(1)),
        known: BTreeMap::new(),
    };
    let outcome = decide(edit, &intents, new.as_ref(), &mut keys)?;
    let mut facts = IntentFacts {
        had_intents,
        ..IntentFacts::default()
    };
    let assigns =
        matches!(edit, IntentEdit::Replace(_)) || matches!(outcome.action, IntentAction::Added);
    if assigns && let Some(new) = &new {
        describe(&mut facts, new);
    }
    if outcome.action == IntentAction::Added && !had_intents {
        let mut need = INTENTS_VERSION;
        if let Some(new) = &new {
            let major = new.bytes.get(8).copied().unwrap_or(0);
            let minor = new.bytes.get(9).copied().unwrap_or(0) >> 4;
            need = need.max(of_icc(major, minor));
        }
        if doc.version() < need {
            facts.version_low = Some(need);
        }
    }
    // The profiles of the set after the edit; `None` — a new stream.
    let mut profiles: BTreeSet<Option<ObjId>> = BTreeSet::new();
    let old = |index: usize| intents.get(index).and_then(|intent| intent.profile);
    match &outcome.slots {
        Some(slots) => {
            for slot in slots {
                match slot {
                    Slot::Old(index) => profiles.extend(old(*index).map(Some)),
                    Slot::New if new.is_some() => {
                        profiles.insert(outcome.existing);
                    }
                    Slot::New => {}
                }
            }
        }
        None => profiles.extend((0..intents.len()).filter_map(old).map(Some)),
    }
    facts.profiles_differ = profiles.len() >= 2;
    let Some(slots) = outcome.slots else {
        let profile = match (outcome.action, outcome.existing) {
            (IntentAction::Kept, Some(id)) => ProfileUse::Existing(id),
            _ => ProfileUse::None,
        };
        return Ok(IntentsEdited {
            action: outcome.action,
            removed: outcome.removed,
            profile,
            facts,
        });
    };
    let existing = outcome.existing;
    let mut failure = None;
    let written = doc.batch(|batch| {
        let mut write = || {
            let stream = match (&new, existing) {
                (None, _) => None,
                (Some(_), Some(id)) => Some(ProfileUse::Existing(id)),
                (Some(new), None) if slots.contains(&Slot::New) => {
                    let id = batch
                        .add(Put::Stream {
                            dict: dict(vec![("N", Object::Int(i64::from(new.channels)))])?,
                            data: StreamData::Plain(Bytes::from(new.bytes.clone())),
                        })
                        .map_err(core)?;
                    Some(ProfileUse::New(id))
                }
                (Some(_), None) => None,
            };
            let target = match stream {
                Some(ProfileUse::New(id) | ProfileUse::Existing(id)) => Some(id),
                _ => None,
            };
            let mut array = Vec::with_capacity(slots.len());
            for slot in &slots {
                array.push(match (slot, spec) {
                    (Slot::Old(index), _) => raw
                        .get(*index)
                        .cloned()
                        .ok_or_else(|| Error::new(INTERNAL, "no item"))?,
                    (Slot::New, Some(spec)) => element(spec, target)?,
                    (Slot::New, None) => {
                        return Err(Error::new(
                            INTERNAL,
                            "place of the new one without an intent",
                        ));
                    }
                });
            }
            write_catalog(batch, array)?;
            Ok(stream.unwrap_or(ProfileUse::None))
        };
        write().map_err(|error| {
            failure = Some(error);
            ifpdf_cos::Error::new(ifpdf_cos::ErrorKind::Unsupported, "commit was cancelled")
        })
    });
    let profile = match (written, failure) {
        (Ok(profile), _) => profile,
        (Err(_), Some(error)) => return Err(error),
        (Err(error), None) => return Err(core(error)),
    };
    Ok(IntentsEdited {
        action: outcome.action,
        removed: outcome.removed,
        profile,
        facts,
    })
}
