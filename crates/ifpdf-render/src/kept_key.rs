//! The content key of a kept image record (brief S1-266-P2, D1–D4): a SHA-256 digest of the image
//! stream's token, so that images of one content in several objects share one record.
//!
//! A token is injective: every value is one tag byte and a body; an array, dictionary or stream
//! enters its parent as its tag and its own SHA-256. No object number, pointer or file order enters
//! a token, so equal contents get one digest in any document and process.

use std::collections::{HashMap, HashSet};

use ifpdf_model::{Body, Dict, Document, ObjId, Object, Stream};
use sha2::{Digest as _, Sha256};

/// The version of the token form and the entry lists ([`DEFINED`], [`IGNORED`]). Bump it when the
/// token form or the entry lists change. The digest names the content, not the decoder: a
/// persistent cache adds the engine's version beside it.
pub(crate) const VERSION: u32 = 1;

/// The fixed tag before [`VERSION`] in a digest's pre-image.
const PREFIX: &[u8] = b"ifpdf-render image content";

/// The SHA-256 digest of an image content.
pub(crate) type Digest = [u8; 32];

/// What an image record is kept by (D1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Source {
    /// The content: equal digests are one content, with no byte comparison (D3).
    Content(Digest),
    /// The object: its content cannot key it (D1).
    Object(ObjId),
}

/// The entries of an image dictionary kept in its token (D2): ISO 32000-2 Table 5 (every stream,
/// 7.3.8.2), Table 87 (an image XObject, 8.9.5.1), Table 91 (the abbreviations of 8.9.7, which the
/// engine also reads in an image XObject) and Table 144 (a soft mask image, 11.6.5.2), each under
/// its own name, less [`IGNORED`].
const DEFINED: [&[u8]; 40] = [
    b"Length",
    b"Filter",
    b"DecodeParms",
    b"F",
    b"FFilter",
    b"FDecodeParms",
    b"DL",
    b"Type",
    b"Subtype",
    b"Width",
    b"Height",
    b"ColorSpace",
    b"BitsPerComponent",
    b"Intent",
    b"ImageMask",
    b"Mask",
    b"Decode",
    b"Interpolate",
    b"Alternates",
    b"SMask",
    b"SMaskInData",
    b"Name",
    b"StructParent",
    b"ID",
    b"OPI",
    b"Metadata",
    b"OC",
    b"AF",
    b"Measure",
    b"PtData",
    b"Matte",
    b"W",
    b"H",
    b"BPC",
    b"CS",
    b"D",
    b"DP",
    b"IM",
    b"I",
    b"L",
];

/// The defined entries of an image dictionary left out of its token (D2): naming, structure,
/// metadata, visibility and associated files, never the samples; no decode path reads them
/// (`docs/tasks/S1-266-P2/measurements.md`, step 1).
const IGNORED: [&[u8]; 9] = [
    b"Name",
    b"StructParent",
    b"ID",
    b"OPI",
    b"Metadata",
    b"OC",
    b"AF",
    b"Measure",
    b"PtData",
];

/// The greatest height of an image stream's token (D1): a scalar 0, an array, dictionary or stream
/// one more than its highest value, a reference its target's.
const DEPTH: u32 = 32;

/// The bytes past the data of a stream with no filter in effect that its decode may read (rule T of
/// S1-96 P2): an end-of-line of at most 3 bytes and `endstream`.
const TAIL: usize = 12;

/// The fixed part of the cap of the token bytes a store hashes (D4).
pub(crate) const READS: u64 = 64 << 20;

const NULL: u8 = 0;
const BOOL: u8 = 1;
const INT: u8 = 2;
const REAL: u8 = 3;
const NAME: u8 = 4;
pub(crate) const STRING: u8 = 5;
const ARRAY: u8 = 6;
const DICT: u8 = 7;
const STREAM: u8 = 8;

/// The token of an indirect array, dictionary or stream: its tag, digest and height.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    tag: u8,
    digest: Digest,
    height: u32,
}

/// The tables of a store (D4): the row of every indirect array, dictionary or stream a key reached,
/// and the source of every image keyed, so that an image is not walked again.
#[derive(Default)]
pub(crate) struct Tables {
    objects: HashMap<ObjId, Row>,
    images: HashMap<ObjId, Source>,
}

impl Tables {
    /// The source of the image `id`, when it was keyed.
    pub(crate) fn image(&self, id: ObjId) -> Option<Source> {
        self.images.get(&id).copied()
    }

    /// The row of the object `id`, when a key reached it.
    pub(crate) fn row(&self, id: ObjId) -> Option<Row> {
        self.objects.get(&id).copied()
    }

    /// Put what the walk of the image `id` found: the rows of the objects it completed and its
    /// source. A row already there wins. The source of the image.
    pub(crate) fn put(&mut self, id: ObjId, walked: Walked) -> Source {
        for (object, row) in walked.rows {
            self.objects.entry(object).or_insert(row);
        }
        *self.images.entry(id).or_insert(walked.source)
    }

    /// The bytes the tables hold, as the system allocator's blocks of their two maps: an estimate
    /// of the hash table's one block (the slots, a control byte per slot and a group of them).
    pub(crate) fn bytes(&self) -> u64 {
        map_block(&self.objects).saturating_add(map_block(&self.images))
    }
}

/// The block of a hash map's table at its capacity: its slots (a power of two, seven eighths of
/// them usable from 8 on), a control byte per slot and 16 more.
fn map_block<K, V>(map: &HashMap<K, V>) -> u64 {
    let capacity = map.capacity();
    if capacity == 0 {
        return 0;
    }
    let slots = if capacity < 7 {
        (capacity + 1).next_power_of_two()
    } else {
        capacity
            .saturating_mul(8)
            .div_ceil(7)
            .checked_next_power_of_two()
            .unwrap_or(usize::MAX)
    };
    let data = (slots as u64)
        .saturating_mul(std::mem::size_of::<(K, V)>() as u64)
        .next_multiple_of(16);
    crate::kept::block(data.saturating_add(slots as u64).saturating_add(16))
}

/// What the walk of one image found: its source, the rows of the indirect objects it completed,
/// and the token bytes it hashed.
pub(crate) struct Walked {
    pub(crate) source: Source,
    rows: Vec<(ObjId, Row)>,
    pub(crate) hashed: u64,
}

/// The walk stopped: the image is keyed by its object (D1).
struct Stop;

/// The walk of one image stream's token.
struct Walk<'a> {
    doc: &'a Document,
    /// The rows the store holds.
    look: &'a dyn Fn(ObjId) -> Option<Row>,
    /// The token bytes the walk may hash.
    room: u64,
    hashed: u64,
    /// The rows of the objects this walk completed.
    rows: HashMap<ObjId, Row>,
    /// The references on the path from the image: one met again is a loop.
    path: HashSet<ObjId>,
}

/// The key of the image stream `stream`, the object `id` of `doc` (D1, D2): its content, or its
/// object when it has `/F` or what it reaches loops, is higher than [`DEPTH`], fails to resolve, or
/// passes `room` token bytes. `look` gives the rows the store holds; it is asked outside the walk's
/// own rows, so the store's lock is taken only for each lookup.
pub(crate) fn key(
    doc: &Document,
    id: ObjId,
    stream: &Stream,
    room: u64,
    look: &dyn Fn(ObjId) -> Option<Row>,
) -> Walked {
    let mut walk = Walk {
        doc,
        look,
        room,
        hashed: 0,
        rows: HashMap::new(),
        path: HashSet::from([id]),
    };
    let source = match walk.image(stream) {
        Ok(digest) => Source::Content(digest),
        Err(Stop) => Source::Object(id),
    };
    Walked {
        source,
        rows: walk.rows.into_iter().collect(),
        hashed: walk.hashed,
    }
}

impl Walk<'_> {
    /// The digest of the image stream: of the version and its token.
    fn image(&mut self, stream: &Stream) -> Result<Digest, Stop> {
        if stream.dict.get(b"F").is_some() {
            return Err(Stop);
        }
        let (token, height) = self.stream(stream, true, 0)?;
        if height > DEPTH {
            return Err(Stop);
        }
        let mut out = Sha256::new();
        self.feed(&mut out, PREFIX)?;
        self.feed(&mut out, &VERSION.to_le_bytes())?;
        self.feed(&mut out, &[STREAM])?;
        self.feed(&mut out, &token)?;
        Ok(out.finalize().into())
    }

    /// `bytes` into `out`, counted against the room as they are hashed (D4).
    fn feed(&mut self, out: &mut Sha256, bytes: &[u8]) -> Result<(), Stop> {
        let count = bytes.len() as u64;
        if self.hashed.saturating_add(count) > self.room {
            return Err(Stop);
        }
        self.hashed += count;
        out.update(bytes);
        Ok(())
    }

    /// A name or string token: its tag, a u64 LE length and the bytes.
    fn text(&mut self, out: &mut Sha256, tag: u8, bytes: &[u8]) -> Result<(), Stop> {
        self.feed(out, &[tag])?;
        self.feed(out, &(bytes.len() as u64).to_le_bytes())?;
        self.feed(out, bytes)
    }

    /// The token of a container: its tag and digest.
    fn sealed(&mut self, out: &mut Sha256, tag: u8, digest: &Digest) -> Result<(), Stop> {
        self.feed(out, &[tag])?;
        self.feed(out, digest)
    }

    /// The token of `value` into `out`; its height. `depth`: the containers above it.
    fn value(&mut self, out: &mut Sha256, value: &Object, depth: u32) -> Result<u32, Stop> {
        match value {
            Object::Null => {
                self.feed(out, &[NULL])?;
                Ok(0)
            }
            Object::Bool(b) => {
                self.feed(out, &[BOOL, u8::from(*b)])?;
                Ok(0)
            }
            Object::Int(n) => {
                self.feed(out, &[INT])?;
                self.feed(out, &n.to_le_bytes())?;
                Ok(0)
            }
            Object::Real(r) => {
                // −0 as 0: one value, one token.
                let x = r.value();
                let x = if x == 0.0 { 0.0 } else { x };
                self.feed(out, &[REAL])?;
                self.feed(out, &x.to_bits().to_le_bytes())?;
                Ok(0)
            }
            Object::Name(name) => {
                self.text(out, NAME, name.as_bytes())?;
                Ok(0)
            }
            Object::Str(bytes) => {
                self.text(out, STRING, bytes)?;
                Ok(0)
            }
            Object::Array(items) => {
                let (digest, height) = self.array(items, depth)?;
                self.sealed(out, ARRAY, &digest)?;
                Ok(height)
            }
            Object::Dict(dict) => {
                let (digest, height) = self.dict(dict, false, depth)?;
                self.sealed(out, DICT, &digest)?;
                Ok(height)
            }
            Object::Ref(id) => self.reference(out, *id, depth),
        }
    }

    /// The token of the object a reference names (D2): a chain of references followed to its end,
    /// an object not in the file null (ISO 32000-2, 7.3.10); the row of an indirect array,
    /// dictionary or stream remembered.
    fn reference(&mut self, out: &mut Sha256, id: ObjId, depth: u32) -> Result<u32, Stop> {
        let mut at = id;
        let mut chain = Vec::new();
        let found = loop {
            if let Some(row) = self.rows.get(&at).copied().or_else(|| (self.look)(at)) {
                break Ok(Some(row));
            }
            if !self.path.insert(at) {
                break Err(Stop);
            }
            chain.push(at);
            let parsed = match self.doc.get(at) {
                Ok(Some(parsed)) => parsed,
                Ok(None) => break Ok(None),
                Err(_) => break Err(Stop),
            };
            let row = match &parsed.body {
                Body::Object(Object::Ref(next)) => {
                    at = *next;
                    continue;
                }
                Body::Object(Object::Array(items)) => self
                    .array(items, depth)
                    .map(|(digest, height)| (ARRAY, digest, height)),
                Body::Object(Object::Dict(dict)) => self
                    .dict(dict, false, depth)
                    .map(|(digest, height)| (DICT, digest, height)),
                Body::Object(scalar) => {
                    // A scalar is not remembered: its token is its value.
                    let scalar = scalar.clone();
                    for id in &chain {
                        self.path.remove(id);
                    }
                    return self.value(out, &scalar, depth);
                }
                Body::Stream(stream) if stream.dict.get(b"F").is_some() => Err(Stop),
                Body::Stream(stream) => {
                    let image =
                        stream.dict.get(b"Subtype").and_then(Object::as_name) == Some(b"Image");
                    self.stream(stream, image, depth)
                        .map(|(digest, height)| (STREAM, digest, height))
                }
            };
            break row.map(|(tag, digest, height)| {
                let row = Row {
                    tag,
                    digest,
                    height,
                };
                self.rows.insert(at, row);
                Some(row)
            });
        };
        for id in &chain {
            self.path.remove(id);
        }
        match found? {
            Some(row) => {
                self.sealed(out, row.tag, &row.digest)?;
                Ok(row.height)
            }
            None => {
                self.feed(out, &[NULL])?;
                Ok(0)
            }
        }
    }

    /// An array's digest, of a u64 LE count and the elements' tokens, and its height.
    fn array(&mut self, items: &[Object], depth: u32) -> Result<(Digest, u32), Stop> {
        if depth >= DEPTH {
            return Err(Stop);
        }
        let mut out = Sha256::new();
        self.feed(&mut out, &(items.len() as u64).to_le_bytes())?;
        let mut height = 0;
        for item in items {
            height = height.max(self.value(&mut out, item, depth + 1)?);
        }
        Ok((out.finalize().into(), height + 1))
    }

    /// A dictionary's digest, of a u64 LE count of the entries kept and, per entry sorted by name
    /// bytes, the key as a name token and the value's token; and its height. `image`: an image
    /// dictionary, of which only the [`DEFINED`] entries outside [`IGNORED`] are kept.
    fn dict(&mut self, dict: &Dict, image: bool, depth: u32) -> Result<(Digest, u32), Stop> {
        if depth >= DEPTH {
            return Err(Stop);
        }
        let mut entries: Vec<(&[u8], &Object)> = dict
            .iter()
            .map(|(name, value)| (name.as_bytes(), value))
            .filter(|(name, _)| !image || (DEFINED.contains(name) && !IGNORED.contains(name)))
            .collect();
        if image
            && entries
                .iter()
                .any(|(name, value)| matches!(*name, b"ColorSpace" | b"CS") && self.named(value))
        {
            return Err(Stop);
        }
        entries.sort_unstable_by(|a, b| a.0.cmp(b.0));
        let mut out = Sha256::new();
        self.feed(&mut out, &(entries.len() as u64).to_le_bytes())?;
        let mut height = 0;
        for (name, value) in entries {
            self.text(&mut out, NAME, name)?;
            height = height.max(self.value(&mut out, value, depth + 1)?);
        }
        Ok((out.finalize().into(), height + 1))
    }

    /// Whether an image's colour space `value` is a name other than a device family, directly or
    /// through a chain of references: the draw takes the space of that name from the current
    /// resources, outside the image, so the image is keyed by its object (diff review P2, 2).
    fn named(&self, value: &Object) -> bool {
        let mut value = value.clone();
        let mut seen = HashSet::new();
        loop {
            match value {
                Object::Name(name) => {
                    return !matches!(
                        name.as_bytes(),
                        b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK" | b"G" | b"RGB" | b"CMYK"
                    );
                }
                // A loop or a reference that fails to resolve stops the walk where it is hashed.
                Object::Ref(id) if seen.insert(id) => match self.doc.get(id) {
                    Ok(Some(parsed)) => match &parsed.body {
                        Body::Object(object) => value = object.clone(),
                        Body::Stream(_) => return false,
                    },
                    _ => return false,
                },
                _ => return false,
            }
        }
    }

    /// A stream's digest, of its dictionary's token, the data as a u64 LE length and the bytes, and
    /// with no filter in effect the tail likewise; its height, its dictionary's.
    fn stream(&mut self, stream: &Stream, image: bool, depth: u32) -> Result<(Digest, u32), Stop> {
        let (dict, height) = self.dict(&stream.dict, image, depth)?;
        let mut out = Sha256::new();
        self.sealed(&mut out, DICT, &dict)?;
        let data: &[u8] = &stream.data;
        self.feed(&mut out, &(data.len() as u64).to_le_bytes())?;
        self.feed(&mut out, data)?;
        if !self.filtered(&stream.dict)? {
            let bytes = stream.data.bytes();
            let after = bytes.get(stream.data.range().end..).unwrap_or_default();
            let tail = after.get(..after.len().min(TAIL)).unwrap_or_default();
            self.feed(&mut out, &(tail.len() as u64).to_le_bytes())?;
            self.feed(&mut out, tail)?;
        }
        Ok((out.finalize().into(), height))
    }

    /// A filter is in effect: `/Filter`, past a reference chain, is neither absent, null nor an
    /// empty array.
    fn filtered(&self, dict: &Dict) -> Result<bool, Stop> {
        let mut value = dict.get(b"Filter").cloned();
        let mut seen = HashSet::new();
        loop {
            match value {
                None | Some(Object::Null) => return Ok(false),
                Some(Object::Array(items)) => return Ok(!items.is_empty()),
                Some(Object::Ref(id)) => {
                    if !seen.insert(id) {
                        return Err(Stop);
                    }
                    value = match self.doc.get(id) {
                        Ok(Some(parsed)) => match &parsed.body {
                            Body::Object(object) => Some(object.clone()),
                            Body::Stream(_) => return Ok(true),
                        },
                        Ok(None) => None,
                        Err(_) => return Err(Stop),
                    };
                }
                Some(_) => return Ok(true),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use ifpdf_model::{Body, Bytes, Document, Limits, ObjId};

    use super::{STRING, Source};
    use crate::kept::KeptDocument;

    /// A stream object's body: `dict`, `/Length` of `data`, and `eol` before `endstream`.
    fn stream_eol(dict: &str, data: &[u8], eol: &str) -> Vec<u8> {
        let mut out = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
        out.extend_from_slice(data);
        out.extend_from_slice(eol.as_bytes());
        out.extend_from_slice(b"endstream");
        out
    }

    fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
        stream_eol(dict, data, "\n")
    }

    /// A document of `objects` from object 3 on: object 1 is the catalog, 2 the pages, and the
    /// last an empty page.
    fn document(objects: &[Vec<u8>]) -> Arc<Document> {
        document_in(objects, &Limits::default())
    }

    /// [`document`] opened under `limits`.
    fn document_in(objects: &[Vec<u8>], limits: &Limits) -> Arc<Document> {
        let page = objects.len() + 3;
        let mut all = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            format!("<< /Type /Pages /Kids [{page} 0 R] /Count 1 >>").into_bytes(),
        ];
        all.extend_from_slice(objects);
        all.push(b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1 1] >>".to_vec());
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (k, body) in all.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", k + 1).as_bytes());
            out.extend_from_slice(body);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        out.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", all.len() + 1).as_bytes(),
        );
        for offset in offsets {
            out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                all.len() + 1
            )
            .as_bytes(),
        );
        Arc::new(Document::open(Bytes::from(out), limits).expect("the file opens"))
    }

    /// The object number of `objects[k]` in [`document`].
    fn num(k: usize) -> u32 {
        k as u32 + 3
    }

    /// The sources of the objects `a` and `b` (indexes into the objects), keyed through one store.
    fn sources(objects: &[Vec<u8>], a: usize, b: usize) -> (Source, Source) {
        let doc = document(objects);
        let kept = KeptDocument::new(doc, u64::MAX);
        (
            kept.source(ObjId::new(num(a), 0), true),
            kept.source(ObjId::new(num(b), 0), true),
        )
    }

    fn one(objects: &[Vec<u8>], case: &str) {
        let (a, b) = sources(objects, 0, 1);
        assert!(matches!(a, Source::Content(_)), "{case}: {a:?}");
        assert_eq!(a, b, "{case}: one source");
    }

    fn two(objects: &[Vec<u8>], case: &str) {
        let (a, b) = sources(objects, 0, 1);
        assert!(matches!(a, Source::Content(_)), "{case}: {a:?}");
        assert!(matches!(b, Source::Content(_)), "{case}: {b:?}");
        assert_ne!(a, b, "{case}: two sources");
    }

    /// The source of the image at `objects[0]`: keyed by its object.
    fn by_object(objects: &[Vec<u8>], case: &str) {
        let (a, _) = sources(objects, 0, 0);
        assert_eq!(a, Source::Object(ObjId::new(num(0), 0)), "{case}");
    }

    const GRAY: &str = "/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceGray /BitsPerComponent 8";

    fn flate(extra: &str) -> String {
        format!("{GRAY} /Filter /FlateDecode {extra}")
    }

    /// T2 (brief S1-266-P2): pairs of image streams in one document, one case per code path of D1
    /// and D2, each "one source" or "two sources".
    #[test]
    fn content_key_separates() {
        let data = b"0123456789abcdef".to_vec();
        let mut last = data.clone();
        last[15] ^= 1;
        // (a) The data differ in the last byte.
        two(
            &[stream(&flate(""), &data), stream(&flate(""), &last)],
            "(a)",
        );
        // (b) `/DP` of two predictors, no `/DecodeParms`: equal layouts, different rows.
        two(
            &[
                stream(&flate("/DP << /Predictor 15 /Columns 4 >>"), &data),
                stream(&flate("/DP << /Predictor 2 /Columns 4 >>"), &data),
            ],
            "(b)",
        );
        // (c) `/DecodeParms` differing in `/Predictor`: a nested dictionary.
        two(
            &[
                stream(&flate("/DecodeParms << /Predictor 15 >>"), &data),
                stream(&flate("/DecodeParms << /Predictor 2 >>"), &data),
            ],
            "(c)",
        );
        // (d) `/SMask` streams differing in one data byte: a nested stream.
        two(
            &[
                stream(&flate("/SMask 5 0 R"), &data),
                stream(&flate("/SMask 6 0 R"), &data),
                stream(GRAY, &data),
                stream(GRAY, &last),
            ],
            "(d)",
        );
        // (e) Equal data with no filter in effect, the bytes past the data differing.
        for filter in ["", "/Filter []"] {
            two(
                &[
                    stream_eol(&format!("{GRAY} {filter}"), &data, "\n"),
                    stream_eol(&format!("{GRAY} {filter}"), &data, "\r\n"),
                ],
                &format!("(e) {filter:?}"),
            );
        }
        // (f) A private key, `/Name` and `/Metadata` differing: one.
        one(
            &[
                stream(&flate("/XPrivate (a) /Name /Im1 /Metadata 5 0 R"), &data),
                stream(&flate("/XPrivate (b) /Name /Im2 /Metadata 6 0 R"), &data),
                stream("/Type /Metadata /Subtype /XML", b"<a/>"),
                stream("/Type /Metadata /Subtype /XML", b"<b/>"),
            ],
            "(f)",
        );
        // (g) A reference loop inside `/DecodeParms`.
        by_object(
            &[
                stream(&flate("/DecodeParms 4 0 R"), &data),
                b"<< /Predictor 1 /K [4 0 R] >>".to_vec(),
            ],
            "(g)",
        );
        // (h) An `/SMask` with `/F`, and an `/SMask` whose object fails to parse.
        by_object(
            &[
                stream(&flate("/SMask 4 0 R"), &data),
                stream(&format!("{GRAY} /F (mask.bin)"), b""),
            ],
            "(h) /F",
        );
        // The mask's dictionary passes `value_items`: its value fails when read.
        let wide = format!("{GRAY} /XPrivate [{}]", "0 ".repeat(64));
        let broken = [stream(&flate("/SMask 4 0 R"), &data), stream(&wide, &data)];
        let limits = Limits {
            value_items: 40,
            ..Limits::default()
        };
        let doc = document_in(&broken, &limits);
        assert!(doc.get(ObjId::new(4, 0)).is_err(), "(h): the mask fails");
        let kept = KeptDocument::new(doc, u64::MAX);
        let id = ObjId::new(3, 0);
        assert_eq!(kept.source(id, true), Source::Object(id), "(h) broken");
        // (i) A 24-level binary DAG in `/DecodeParms`: height 26 of 32, in under 1 s.
        let mut dag = vec![stream(&flate("/DecodeParms << /K 4 0 R >>"), &data)];
        for level in 0..24u32 {
            dag.push(match level {
                23 => b"[0 0]".to_vec(),
                _ => format!("[{0} 0 R {0} 0 R]", level + 5).into_bytes(),
            });
        }
        let started = Instant::now();
        let (a, _) = sources(&dag, 0, 0);
        assert!(matches!(a, Source::Content(_)), "(i): {a:?}");
        assert!(started.elapsed() < Duration::from_secs(1), "(i)");
        // (j) Strings that differ only by where the bytes fall: the length before each.
        let tag = STRING as char;
        two(
            &[
                stream(
                    &flate(&format!("/DecodeParms << /K [(a) (b{tag}c)] >>")),
                    &data,
                ),
                stream(
                    &flate(&format!("/DecodeParms << /K [(a{tag}b) (c)] >>")),
                    &data,
                ),
            ],
            "(j)",
        );
        // (k) A colour space named by a resource, directly and through a reference (diff review
        // P2, 2); a device family abbreviation stays a content.
        by_object(
            &[stream(&GRAY.replace("/DeviceGray", "/CS0"), &data)],
            "(k)",
        );
        by_object(
            &[
                stream(&GRAY.replace("/DeviceGray", "4 0 R"), &data),
                b"/CS0".to_vec(),
            ],
            "(k) reference",
        );
        let abbreviated = GRAY.replace("/DeviceGray", "/G");
        one(
            &[stream(&abbreviated, &data), stream(&abbreviated, &data)],
            "(k) /G",
        );
    }

    /// T3 (brief S1-266-P2): one image with its `/SMask` in two documents, at other object numbers,
    /// its entries in another order, its private key differing: one digest.
    #[test]
    fn digest_stable_across_documents() {
        let data = b"0123456789abcdef";
        let first = document(&[
            stream(&format!("{} /SMask 4 0 R /XPrivate (one)", flate("")), data),
            stream(&format!("{GRAY} /XPrivate (one)"), b"fedcba9876543210"),
        ]);
        let second = document(&[
            stream(
                "/XPrivate (two) /BitsPerComponent 8 /ColorSpace /DeviceGray /Height 4 /Width 4 \
                 /Subtype /Image /Type /XObject",
                b"fedcba9876543210",
            ),
            b"<< /Unused true >>".to_vec(),
            stream(&format!("/SMask 3 0 R {} /XPrivate (two)", flate("")), data),
        ]);
        assert!(matches!(
            second.get(ObjId::new(5, 0)).unwrap().unwrap().body,
            Body::Stream(_)
        ));
        let a = KeptDocument::new(first, u64::MAX).source(ObjId::new(3, 0), true);
        let b = KeptDocument::new(second, u64::MAX).source(ObjId::new(5, 0), true);
        assert!(matches!(a, Source::Content(_)), "{a:?}");
        assert_eq!(a, b);
    }
}
