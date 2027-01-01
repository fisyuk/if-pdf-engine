//! UTF-8 text strings of a PDF 2.0 document (ISO 32000-2, 7.9.2.2): an older file has no such
//! encoding, so each is written in UTF-16BE. A string is a text string by its key: the list follows
//! the type "text string" of the tables of ISO 32000-2. A key another table types as a byte string
//! counts only in its own dictionary; strings elsewhere stay. So are the streams a table types as
//! "text string or text stream" (7.9.3).
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_model::filter::Work;
use ifpdf_model::{Body, Bytes, Dict, Document, ObjId, Object, PageEdit, Put, Stream, StreamData};

use crate::census::live;
use crate::error::Error;

/// What the strings of a value are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Role {
    /// Nothing by itself; a dictionary in it is read by its keys.
    Plain,
    /// A text string, or an array of them.
    Text,
    /// A text string or a text stream.
    Stream,
    /// Every entry is a text string, whatever its key.
    All,
}

/// The objects with strings to write.
#[derive(Default)]
pub(crate) struct Plan {
    objects: BTreeMap<ObjId, BTreeSet<Role>>,
    /// The converted `/Info` that stands in the trailer itself: it goes to a new object.
    info: Option<Dict>,
    /// The text streams with their new data.
    streams: BTreeMap<ObjId, Vec<u8>>,
    count: usize,
}

/// Finds the UTF-8 text strings and streams; `budget`: the decoded bytes of the streams. The document
/// does not change.
pub(crate) fn plan(doc: &Document, budget: usize) -> Result<Plan, Error> {
    let mut seen: BTreeSet<(ObjId, Role)> = live(doc).map(|id| (id, Role::Plain)).collect();
    let mut queue: Vec<(ObjId, Role)> = seen.iter().copied().collect();
    let mut direct = None;
    let mut count = 0;
    match (doc.info_id(), doc.info()) {
        (Some(info), _) => queue.push((info, Role::All)),
        (None, Some(info)) => {
            let mut found = Found::default();
            direct = found.dict(info, Role::All);
            count = found.count;
            queue.extend(found.refs.into_iter().filter(|next| seen.insert(*next)));
        }
        (None, None) => {}
    }
    let mut objects: BTreeMap<ObjId, BTreeSet<Role>> = BTreeMap::new();
    let mut streams = BTreeMap::new();
    let mut work = Work::new(budget);
    while let Some((id, role)) = queue.pop() {
        let Some(parsed) = doc.get(id)? else {
            continue;
        };
        let mut found = Found::default();
        let changed = match &parsed.body {
            Body::Object(object) => found.object(object, role).is_some(),
            Body::Stream(stream) => {
                if role == Role::Stream
                    && let Some(new) = text_stream(doc, stream, budget, &mut work)
                {
                    streams.insert(id, new);
                }
                found.dict(&stream.dict, Role::Plain).is_some()
            }
        };
        if changed {
            objects.entry(id).or_default().insert(role);
        }
        queue.extend(found.refs.into_iter().filter(|next| seen.insert(*next)));
    }
    let mut plan = Plan {
        objects,
        info: direct,
        count: count + streams.len(),
        streams,
    };
    for (id, roles) in &plan.objects {
        if let Some(parsed) = doc.get(*id)? {
            let mut put = match &parsed.body {
                Body::Object(object) => Put::Object(object.clone()),
                Body::Stream(stream) => Put::Object(Object::Dict(stream.dict.clone())),
            };
            plan.count += write(&mut put, roles);
        }
    }
    Ok(plan)
}

impl Plan {
    pub(crate) fn is_empty(&self) -> bool {
        self.objects.is_empty() && self.info.is_none() && self.streams.is_empty()
    }

    /// The number of strings and streams.
    pub(crate) fn len(&self) -> usize {
        self.count
    }

    /// The objects that hold them.
    pub(crate) fn ids(&self) -> impl Iterator<Item = ObjId> {
        let streams = self.streams.keys();
        let streams = streams.filter(|id| !self.objects.contains_key(id));
        self.objects.keys().chain(streams).copied()
    }

    /// Writes the strings into the objects as they stand in the transaction.
    pub(crate) fn commit(self, edit: &mut PageEdit<'_>) -> Result<(), ifpdf_model::Error> {
        for (id, roles) in self.objects {
            if edit.batch().get(id)?.is_some() {
                edit.batch().edit(id, |put| {
                    write(put, &roles);
                    Ok(())
                })?;
            }
        }
        for (id, new) in self.streams {
            if edit.batch().get(id)?.is_some() {
                edit.batch().edit(id, |put| {
                    if let Put::Stream { dict, data } = put {
                        for key in [&b"Filter"[..], b"DecodeParms", b"DL"] {
                            dict.remove(key);
                        }
                        *data = StreamData::Plain(Bytes::from(new));
                    }
                    Ok(())
                })?;
            }
        }
        if let Some(info) = self.info {
            edit.batch().put_info(None, info)?;
        }
        Ok(())
    }
}

/// The data of a text stream in UTF-16BE; `None`: it is none (such a stream has no `/Type` and no
/// `/Subtype`), it has another encoding, or it cannot be read.
fn text_stream(doc: &Document, stream: &Stream, budget: usize, work: &mut Work) -> Option<Vec<u8>> {
    if [&b"Type"[..], b"Subtype", b"F"]
        .iter()
        .any(|key| stream.dict.contains_key(key))
    {
        return None;
    }
    let mut data = Vec::new();
    doc.decode(stream, budget, work, |chunk| data.extend_from_slice(chunk))
        .ok()?;
    utf16(&data)
}

/// A property list with its strings converted, and how many; `None`: nothing to convert.
pub(crate) fn list(list: &Dict) -> Option<(Dict, usize)> {
    let mut found = Found::default();
    let new = found.dict(list, Role::Plain)?;
    Some((new, found.count))
}

/// Converts the strings of an object under each of its roles; how many.
fn write(put: &mut Put, roles: &BTreeSet<Role>) -> usize {
    let mut found = Found::default();
    for role in roles {
        match put {
            Put::Object(object) => {
                if let Some(new) = found.object(object, *role) {
                    *object = new;
                }
            }
            Put::Stream { dict, .. } => {
                if let Some(new) = found.dict(dict, Role::Plain) {
                    *dict = new;
                }
            }
        }
    }
    found.count
}

/// The walk over one object.
#[derive(Default)]
struct Found {
    count: usize,
    /// The objects a text key refers to.
    refs: Vec<(ObjId, Role)>,
}

impl Found {
    /// The value with its strings converted; `None`: nothing to convert.
    fn object(&mut self, object: &Object, role: Role) -> Option<Object> {
        match object {
            Object::Str(bytes) if role != Role::Plain => {
                let new = utf16(bytes)?;
                self.count += 1;
                Some(Object::Str(new))
            }
            Object::Ref(id) => {
                if role != Role::Plain {
                    self.refs.push((*id, role));
                }
                None
            }
            Object::Array(items) => {
                // An array that starts with a name is a colour space or a destination under a
                // resource name that is spelled as a text key.
                let role = match items.first() {
                    Some(Object::Name(_)) => Role::Plain,
                    // Only the value itself may be a stream.
                    _ if role == Role::Stream => Role::Text,
                    _ => role,
                };
                let mut new: Option<Vec<Object>> = None;
                for (index, item) in items.iter().enumerate() {
                    if let Some(item) = self.object(item, role)
                        && let Some(slot) = new.get_or_insert_with(|| items.clone()).get_mut(index)
                    {
                        *slot = item;
                    }
                }
                new.map(Object::Array)
            }
            Object::Dict(dict) => self.dict(dict, role).map(Object::Dict),
            _ => None,
        }
    }

    fn dict(&mut self, dict: &Dict, role: Role) -> Option<Dict> {
        let kind = dict.get(b"Type").and_then(Object::as_name);
        // A signature covers its own bytes, and `/Contents` there is a byte string (Table 255).
        if dict.contains_key(b"ByteRange") || matches!(kind, Some(b"Sig" | b"DocTimeStamp")) {
            return None;
        }
        // Metadata may name any object of the document: that one is read by its own keys.
        let all = role == Role::All && kind.is_none();
        let mut new: Option<Dict> = None;
        for (key, value) in dict.iter() {
            let role = if all {
                Role::All
            } else {
                by_key(dict, key.as_bytes())
            };
            if let Some(value) = self.object(value, role) {
                new.get_or_insert_with(|| dict.clone())
                    .insert(key.clone(), value);
            }
        }
        new
    }
}

/// What a key of `dict` holds.
fn by_key(dict: &Dict, key: &[u8]) -> Role {
    let has = |key: &[u8]| dict.contains_key(key);
    let stream = match key {
        // The value of a field (Tables 226, 228).
        b"V" | b"DV" | b"RV" => has(b"FT") || has(b"T") || has(b"Parent"),
        // A JavaScript and a rendition action (Tables 221, 218).
        b"JS" => matches!(
            dict.get(b"S").and_then(Object::as_name),
            Some(b"JavaScript" | b"Rendition")
        ),
        _ => false,
    };
    if stream {
        return Role::Stream;
    }
    let text = match key {
        // Outline item (Table 151), document information (Table 349).
        b"Title" | b"Author" | b"Subject" | b"Keywords" | b"Creator" | b"Producer" => true,
        // Annotation (Tables 166, 172, 177, 195), field (Tables 226, 228), structure element
        // (Table 355: `/T`), the date `/M`.
        b"Contents" | b"NM" | b"M" | b"T" | b"Subj" | b"RC" | b"DS" | b"State" | b"StateModel"
        | b"OverlayText" | b"TU" | b"TM" | b"RV" | b"V" | b"DV" | b"Opt" | b"XFA" => true,
        // Appearance characteristics (Table 192); `/CA` of an annotation is a number.
        b"CA" | b"AC" => true,
        // Actions (Tables 214, 218, 239: field names).
        b"JS" | b"Fields" => true,
        // Optional content (Tables 96, 99), viewport and measure (Tables 265 to 268).
        b"Name" | b"Order" | b"R" | b"RT" | b"RD" | b"PS" | b"SS" => true,
        // File specification, collection folder (Tables 43, 157).
        b"UF" | b"Desc" => true,
        // Structure element, property list, media clip (Tables 355, 352, 283), namespace (356).
        b"Alt" | b"ActualText" | b"E" | b"Lang" | b"Phoneme" | b"Short" | b"Summary" | b"NS" => {
            true
        }
        // Output intent (Table 401).
        b"OutputCondition"
        | b"OutputConditionIdentifier"
        | b"RegistryName"
        | b"Info"
        | b"ProfileName" => true,
        // Legal attestation (Table 259), extensions (Table 49), 3D views (Table 315).
        b"Attestation" | b"Reasons" | b"ExtensionRevision" | b"XN" | b"IN" => true,
        // Page label (Table 161), collection subitem (Table 160); a byte string in a target
        // (Table 205), a launch or a web capture command.
        b"P" => !(has(b"R") || has(b"F") || has(b"URL")),
        // Rendition, media clip, collection field, user property (Tables 276, 283, 156, 360); a
        // name of the `/EmbeddedFiles` tree in a target.
        b"N" => !matches!(dict.get(b"R").and_then(Object::as_name), Some(b"C" | b"P")),
        // User property (Table 360); a file name elsewhere.
        b"F" => has(b"N") && has(b"V"),
        // Collection subitem (Table 160); a destination name elsewhere.
        b"D" => dict.get(b"Type").and_then(Object::as_name) == Some(b"CollectionSubitem"),
        // Number format (Table 268).
        b"U" => has(b"C") && !has(b"URL"),
        // Collection item (Table 159), document part metadata (Table 409), a certificate's names
        // (Table 238).
        b"CI" | b"DPM" | b"SubjectDN" => return Role::All,
        _ => false,
    };
    if text { Role::Text } else { Role::Plain }
}

/// A UTF-8 text string in UTF-16BE; `None`: another encoding, or bytes that are no UTF-8. The codes
/// of a language escape sequence stay bytes (ISO 32000-2, 7.9.2.2.2).
fn utf16(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut rest = std::str::from_utf8(bytes.strip_prefix(b"\xEF\xBB\xBF")?).ok()?;
    let mut out = vec![0xFE, 0xFF];
    let unit = |out: &mut Vec<u8>, c: char| {
        let mut units = [0; 2];
        for unit in c.encode_utf16(&mut units) {
            out.extend(unit.to_be_bytes());
        }
    };
    while let Some(c) = rest.chars().next() {
        rest = rest.get(c.len_utf8()..)?;
        unit(&mut out, c);
        let codes = (c == ESCAPE)
            .then(|| rest.split_once(ESCAPE))
            .flatten()
            .filter(|(codes, _)| {
                matches!(codes.len(), 2 | 4) && codes.bytes().all(|b| b.is_ascii_alphabetic())
            });
        if let Some((codes, after)) = codes {
            out.extend(codes.bytes());
            unit(&mut out, ESCAPE);
            rest = after;
        }
    }
    Some(out)
}

const ESCAPE: char = '\u{1B}';

#[cfg(test)]
mod tests {
    use super::*;

    /// ISO 32000-2, 7.9.2.2; RFC 2781 for the surrogates of U+1F600.
    #[test]
    fn a_utf_8_string_is_written_in_utf_16() {
        for (source, written) in [
            (
                "a\u{42F}\u{1F600}".as_bytes(),
                &b"\0a\x04\x2F\xD8\x3D\xDE\x00"[..],
            ),
            (b"\x1BenUS\x1Bhi", b"\0\x1BenUS\0\x1B\0h\0i"),
            (b"\x1Bone\x1B", b"\0\x1B\0o\0n\0e\0\x1B"),
        ] {
            let source = [b"\xEF\xBB\xBF", source].concat();
            let new = utf16(&source).unwrap();
            assert_eq!(new, [b"\xFE\xFF", written].concat());
            assert_eq!(ifpdf_model::text(&new), ifpdf_model::text(&source));
        }
        assert_eq!(utf16(b"\xEF\xBB\xBF\xC3("), None);
        assert_eq!(utf16(b"plain"), None);
    }
}
