//! Facts of the file for the P1b rules: the catalog XMP, `/Info`, output intents, TrapNet
//! annotations. A broken object — the cause is in the fact (the rule gives `unchecked`, cause
//! `File`), not a refusal of the check (principle 7).
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::BTreeMap;

use ifpdf_conform::{Cause, Limits, Part};
use ifpdf_host::Cancel;
use ifpdf_model::filter::Work;
use ifpdf_model::{Annotation, Chain, Dict, Document, ErrorKind, ObjId, Object, Stream, Value};
use ifpdf_xmp::{Packet, Violation};

/// The URI of the `pdfxid` namespace (15930-7 Table 2).
pub(crate) const PDFXID: &str = "http://www.npes.org/pdfx/ns/id/";
pub(crate) const DC: &str = "http://purl.org/dc/elements/1.1/";
pub(crate) const PDF: &str = "http://ns.adobe.com/pdf/1.3/";
pub(crate) const XMP: &str = "http://ns.adobe.com/xap/1.0/";
pub(crate) const XMP_MM: &str = "http://ns.adobe.com/xap/1.0/mm/";
/// `xmpRights` is a predefined schema of ISO 16684-1 §8.5 (T10).
pub(crate) const XMP_RIGHTS: &str = "http://ns.adobe.com/xap/1.0/rights/";

/// The decompression ceiling of one intent profile. The rules need only the header ([`HEADER`]),
/// but decompression of a stream by a callback does not stop: the stream is decompressed whole,
/// once per object ([`Facts::profile`]), and counts in the common counter of the pass.
const PROFILE_BUDGET: usize = 64 << 20;

/// The header of an ICC profile is the first 128 bytes (ICC.1:2022 §7.2).
const HEADER: usize = 128;

/// A counted poll of the cancel flag of the check: the first turn and each [`Beat::EACH`]th one read
/// it, whatever a turn costs.
pub(crate) struct Beat {
    cancel: Cancel,
    turns: u32,
    set: bool,
}

impl Beat {
    const EACH: u32 = 1024;

    pub(crate) fn new(cancel: &Cancel) -> Beat {
        Beat {
            cancel: cancel.clone(),
            turns: 0,
            set: false,
        }
    }

    /// The loop is to end: once `true`, always.
    pub(crate) fn stop(&mut self) -> bool {
        if self.turns.is_multiple_of(Beat::EACH) {
            self.set |= self.cancel.is_cancelled();
        }
        self.turns = self.turns.wrapping_add(1);
        self.set
    }
}

/// `items` until the flag is set, by a [`Beat`]. What a cut walk leaves is thrown away with the
/// report (`ifpdf_conform::check_cancellable`).
pub(crate) fn polled<I: IntoIterator>(
    cancel: &Cancel,
    items: I,
) -> impl Iterator<Item = I::Item> + use<I> {
    let mut beat = Beat::new(cancel);
    items.into_iter().take_while(move |_| !beat.stop())
}

/// The value by key: none (or `null`, or a reference to a missing object — §7.3.10), direct,
/// indirect or unreadable. From [`got`] a reference chain is read to its end, and a chain that
/// loops is [`Got::Broken`].
pub(crate) enum Got {
    Missing,
    Direct(Object),
    Indirect(Value),
    Broken(String),
}

impl Got {
    pub(crate) fn object(&self) -> Option<&Object> {
        match self {
            Got::Direct(object) => Some(object),
            Got::Indirect(value) => value.object(),
            _ => None,
        }
    }

    pub(crate) fn dict(&self) -> Option<&Dict> {
        match self {
            Got::Direct(object) => object.as_dict(),
            Got::Indirect(value) => value.dict(),
            _ => None,
        }
    }

    pub(crate) fn stream(&self) -> Option<&Stream> {
        match self {
            Got::Indirect(value) => value.stream(),
            _ => None,
        }
    }

    pub(crate) fn id(&self) -> Option<ObjId> {
        match self {
            Got::Indirect(value) => value.id(),
            _ => None,
        }
    }

    pub(crate) fn missing(&self) -> bool {
        matches!(self, Got::Missing)
    }
}

/// Dereference a key value past a reference chain, as the document model reads it (ISO 32000-2
/// §7.3.10): the value is the object at the chain's end ([`got_past`]). A chain that loops is
/// [`Got::Broken`] with the text "object N G: a reference chain that loops at object M G", N G
/// the entry's own reference, M G the object the chain loops at.
pub(crate) fn got(doc: &Document, object: Option<&Object>) -> Got {
    match (object, got_past(doc, object)) {
        (_, Ok(found)) => found,
        (Some(Object::Ref(id)), Err(at)) => Got::Broken(format!(
            "object {} {}: a reference chain that loops at object {} {}",
            id.num, id.r#gen, at.num, at.r#gen
        )),
        (_, Err(at)) => Got::Broken(format!(
            "a reference chain that loops at object {} {}",
            at.num, at.r#gen
        )),
    }
}

/// Dereference a key value one reference deep: the referred object's value as it is, a
/// reference included.
fn got_one(doc: &Document, object: Option<&Object>) -> Got {
    match object {
        None | Some(Object::Null) => Got::Missing,
        Some(Object::Ref(id)) => match doc.value(*id) {
            Ok(Some(value)) if matches!(value.object(), Some(Object::Null)) => Got::Missing,
            Ok(Some(value)) => Got::Indirect(value),
            Ok(None) => Got::Missing,
            Err(error) => Got::Broken(format!("object {} {}: {error}", id.num, id.r#gen)),
        },
        Some(other) => Got::Direct(other.clone()),
    }
}

/// Dereference a key value past a reference chain (ISO 32000-2 §7.3.10): as [`got_one`], but when
/// the referred object's value is itself a reference, the value of the object at the end of its
/// chain, walked by the document model ([`Document::follow`] of the first link). A `null` or
/// undefined end is [`Got::Missing`]. `Err` — the chain loops at that object. A failed walk is
/// [`Got::Broken`] naming the first link; a failed read of the end, the end.
pub(crate) fn got_past(doc: &Document, object: Option<&Object>) -> Result<Got, ObjId> {
    let found = got_one(doc, object);
    let (Some(Object::Ref(id)), Some(Object::Ref(_))) = (object, found.object()) else {
        return Ok(found);
    };
    match doc.follow(*id) {
        Ok(Chain::End(end)) => Ok(got_one(doc, Some(&Object::Ref(end)))),
        Ok(Chain::Loop(at)) => Err(at),
        Err(error) => Ok(Got::Broken(format!(
            "object {} {}: {error}",
            id.num, id.r#gen
        ))),
    }
}

/// A PDF string as text (§7.9.2.2) or a name as text; anything else is `None`.
pub(crate) fn text_of(object: Option<&Object>) -> Option<String> {
    match object? {
        Object::Str(bytes) => Some(ifpdf_info::text(bytes)),
        Object::Name(name) => Some(ifpdf_info::name(name.as_bytes())),
        _ => None,
    }
}

/// Longest name shown whole in a finding text: 127 bytes (PDF Reference 1.6, table C.1).
const NAME_SHOWN: usize = 127;

/// A name in a finding text: cut to [`NAME_SHOWN`] bytes plus `…`.
pub(crate) fn named(bytes: &[u8]) -> String {
    match bytes.get(..NAME_SHOWN) {
        Some(head) if bytes.len() > NAME_SHOWN => {
            format!("{}…", String::from_utf8_lossy(head))
        }
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// The value of an `/Info` key as text (a string or a name); absent or another type is `None`.
pub(crate) fn info_text(doc: &Document, key: &[u8]) -> Option<String> {
    let found = got(doc, doc.info()?.get(key));
    text_of(found.object())
}

/// The value of `pdfxid:GTS_PDFXVersion` of the catalog packet, if it is plain text.
pub(crate) fn xmp_version(doc: &Document, limits: &Limits) -> Option<String> {
    match metadata(doc, limits) {
        Xmp::Read(read) => match &read.packet.get(PDFXID, "GTS_PDFXVersion")?.value {
            ifpdf_xmp::Value::Text(text) => Some(text.clone()),
            _ => None,
        },
        _ => None,
    }
}

/// The read XMP packet of the catalog.
pub(crate) struct XmpRead {
    pub object: Option<ObjId>,
    pub packet: Packet,
    pub violations: Vec<Violation>,
}

/// The XMP of the catalog (`/Metadata`).
pub(crate) enum Xmp {
    /// No key (or `null`).
    Absent,
    /// The value is not a stream.
    NotStream(Option<ObjId>),
    /// Not read: an object error, a decompression error, a limit or an engine restriction.
    Unread {
        reason: String,
        cause: Cause,
    },
    /// Not XML (ISO 16684-1 §7; XML 1.0) or a wrong encoding.
    Malformed {
        object: Option<ObjId>,
        reason: String,
    },
    Read(Box<XmpRead>),
}

/// Read the catalog XMP: decompression within the `ifpdf-xmp` limits and the caller's ceiling
/// `Limits::ceiling.decoded` (its own counter per call), parsing with the RDF kind.
pub(crate) fn metadata(doc: &Document, limits: &Limits) -> Xmp {
    let ceiling = usize::try_from(limits.ceiling.decoded).unwrap_or(usize::MAX);
    read_metadata(doc, &mut Work::new(ifpdf_xmp::XMP_BUDGET.min(ceiling)))
}

/// [`metadata`] counting in the decompression counter `work`.
fn read_metadata(doc: &Document, work: &mut Work) -> Xmp {
    let found = got(doc, doc.catalog().get(b"Metadata"));
    let object = found.id();
    let stream = match &found {
        Got::Missing => return Xmp::Absent,
        Got::Broken(reason) => {
            return Xmp::Unread {
                reason: reason.clone(),
                cause: Cause::File,
            };
        }
        _ => match found.stream() {
            Some(stream) => stream,
            None => return Xmp::NotStream(object),
        },
    };
    let mut bytes = Vec::new();
    match doc.decode(stream, ifpdf_xmp::XMP_BUDGET, work, |block| {
        bytes.extend_from_slice(block)
    }) {
        Ok(decoded) if decoded.image.is_some() => {
            return Xmp::Unread {
                reason: "XMP: image filter".to_string(),
                cause: Cause::File,
            };
        }
        Ok(_) => {}
        Err(error) => {
            return Xmp::Unread {
                reason: format!("XMP: {error}"),
                cause: Cause::File,
            };
        }
    }
    match ifpdf_xmp::shape(&bytes) {
        Ok(shape) if shape.packet.truncated() => Xmp::Unread {
            reason: "XMP: nesting deeper than the model limit".to_string(),
            cause: Cause::File,
        },
        Ok(shape) => Xmp::Read(Box::new(XmpRead {
            object,
            packet: shape.packet,
            violations: shape.violations,
        })),
        Err(error) => match error.kind {
            ErrorKind::Malformed => Xmp::Malformed {
                object,
                reason: error.message,
            },
            ErrorKind::Unsupported => Xmp::Unread {
                reason: format!("XMP: {}", error.message),
                cause: Cause::Engine,
            },
            _ => Xmp::Unread {
                reason: format!("XMP: {}", error.message),
                cause: Cause::File,
            },
        },
    }
}

/// An output intent dictionary.
pub(crate) struct Intent {
    pub object: Option<ObjId>,
    pub dict: Dict,
}

impl Intent {
    pub(crate) fn gts(&self) -> bool {
        self.dict.get(b"S").and_then(Object::as_name) == Some(b"GTS_PDFX".as_slice())
    }
}

/// The `/OutputIntents` of the catalog.
pub(crate) enum Intents {
    Absent,
    Broken(String),
    /// The dictionaries in order and the causes of the unreadable elements.
    List(Vec<Intent>, Vec<String>),
}

fn intents(doc: &Document) -> Intents {
    let found = got(doc, doc.catalog().get(b"OutputIntents"));
    let items = match (&found, found.object()) {
        (Got::Missing, _) => return Intents::Absent,
        (Got::Broken(reason), _) => return Intents::Broken(reason.clone()),
        (_, Some(Object::Array(items))) => items.clone(),
        _ => return Intents::Broken("/OutputIntents is not an array".to_string()),
    };
    let mut list = Vec::new();
    let mut broken = Vec::new();
    for item in &items {
        let found = got(doc, Some(item));
        match (&found, found.dict()) {
            (Got::Broken(reason), _) => broken.push(reason.clone()),
            (_, Some(dict)) => list.push(Intent {
                object: found.id(),
                dict: dict.clone(),
            }),
            _ => broken.push("an item of /OutputIntents is not a dictionary".to_string()),
        }
    }
    Intents::List(list, broken)
}

/// The intent profile: no key, unreadable, or the header — the first up to [`HEADER`] bytes of the
/// decompressed stream.
#[derive(Clone)]
pub(crate) enum Profile {
    Missing,
    Broken(String),
    Header(Vec<u8>),
}

/// The TrapNet annotations of all pages in order (a repeated page is a repeat of annotations).
fn trapnets(doc: &Document, cancel: &Cancel) -> Result<Vec<Annotation>, String> {
    let mut list = Vec::new();
    for number in 1..=doc.page_count() {
        if cancel.is_cancelled() {
            break;
        }
        let Some(page) = doc.page(number) else { break };
        let page = page.map_err(|error| format!("page {number}: {error}"))?;
        let annotations = page
            .annotations()
            .map_err(|error| format!("annotations of page {number}: {error}"))?;
        list.extend(
            annotations
                .value
                .into_iter()
                .filter(|annotation| annotation.subtype.as_bytes() == b"TrapNet"),
        );
    }
    Ok(list)
}

/// The file facts common to the rules.
pub struct Facts<'a> {
    pub(crate) doc: &'a Document,
    pub(crate) part: &'static Part,
    /// The cancel flag of the check, polled by the walks.
    pub(crate) cancel: Cancel,
    pub(crate) xmp: Xmp,
    pub(crate) intents: Intents,
    /// The TrapNet annotations of all pages; an annotation read error is a cause.
    pub(crate) trapnets: Result<Vec<Annotation>, String>,
    /// The rest of the common decompression counter of the pass: the ceiling
    /// `Limits::ceiling.decoded`.
    work: Cell<Work>,
    /// The intent profiles by stream object: decompression is one per object, however many rules,
    /// intents and annotations ask for it.
    profiles: RefCell<BTreeMap<ObjId, Profile>>,
    /// The ceiling of elements of the read objects of the walk: `Limits::ceiling.items`.
    items: u64,
    /// The object walk with the T41 classes ([`Facts::objects`]): once per check and only if a rule
    /// that needs it runs.
    objects: OnceCell<crate::walk::Objects>,
    /// Leaves of the page tree with their boxes ([`Facts::pages`]).
    pages: OnceCell<Vec<crate::boxes::Page>>,
    /// Census of the content of all pages ([`Facts::content`]): once per check, only if a `Content`
    /// or `Fonts` rule runs.
    content: OnceCell<crate::content::Content>,
    /// Operator pass over the streams of the census ([`Facts::ops`]).
    ops: OnceCell<crate::ops::Ops>,
    /// Font program answers per font of the census ([`Facts::programs`]).
    programs: OnceCell<Vec<Option<crate::fonts::Program>>>,
    /// JPX headers by image object ([`Facts::jpx`]): one read per object.
    jpx: RefCell<BTreeMap<ObjId, crate::jpx::Read>>,
}

impl<'a> Facts<'a> {
    pub(crate) fn read(doc: &'a Document, part: &'static Part, limits: &Limits) -> Facts<'a> {
        Facts::read_until(doc, part, limits, &Cancel::new())
    }

    /// [`Facts::read`] with the cancel flag of the check.
    pub(crate) fn read_until(
        doc: &'a Document,
        part: &'static Part,
        limits: &Limits,
        cancel: &Cancel,
    ) -> Facts<'a> {
        let mut work = Work::new(usize::try_from(limits.ceiling.decoded).unwrap_or(usize::MAX));
        let xmp = read_metadata(doc, &mut work);
        Facts {
            doc,
            part,
            cancel: cancel.clone(),
            xmp,
            intents: intents(doc),
            trapnets: trapnets(doc, cancel),
            work: Cell::new(work),
            profiles: RefCell::new(BTreeMap::new()),
            items: limits.ceiling.items,
            objects: OnceCell::new(),
            pages: OnceCell::new(),
            content: OnceCell::new(),
            ops: OnceCell::new(),
            programs: OnceCell::new(),
            jpx: RefCell::new(BTreeMap::new()),
        }
    }

    /// `items` until the flag is set ([`polled`]).
    pub(crate) fn polled<I: IntoIterator>(
        &self,
        items: I,
    ) -> impl Iterator<Item = I::Item> + use<I> {
        polled(&self.cancel, items)
    }

    /// Decompression of one stream, or none once the flag is set.
    fn unpack(
        &self,
        stream: &Stream,
        work: &mut Work,
        sink: impl FnMut(&[u8]),
    ) -> Result<ifpdf_model::Decoded, ifpdf_model::Error> {
        if self.cancel.is_cancelled() {
            let text = "the check is cancelled";
            return Err(ifpdf_model::Error::new(ErrorKind::Limit, text));
        }
        self.doc.decode(stream, PROFILE_BUDGET, work, sink)
    }

    /// The intent's `/DestOutputProfile`: the stream is decompressed once per object, counted in
    /// the common counter of the pass; when the counter is exhausted — `Broken`, and this answer is
    /// likewise given once.
    pub(crate) fn profile(&self, intent: &Intent) -> Profile {
        let found = got(self.doc, intent.dict.get(b"DestOutputProfile"));
        let stream = match &found {
            Got::Missing => return Profile::Missing,
            Got::Broken(reason) => return Profile::Broken(reason.clone()),
            _ => match found.stream() {
                Some(stream) => stream,
                None => return Profile::Broken("/DestOutputProfile is not a stream".to_string()),
            },
        };
        let id = found.id();
        if let Some(id) = id
            && let Some(known) = self.profiles.borrow().get(&id)
        {
            return known.clone();
        }
        let profile = self.header(stream);
        if let Some(id) = id {
            self.profiles.borrow_mut().insert(id, profile.clone());
        }
        profile
    }

    /// Header of the profile of an `ICCBased` space (6.4.3.3): once per stream object, in the
    /// pass budget, like [`Facts::profile`].
    pub(crate) fn icc(&self, value: &ifpdf_model::Value) -> Profile {
        let Some(stream) = value.stream() else {
            return Profile::Broken("ICCBased: the profile is not a stream".to_string());
        };
        let id = value.id();
        if let Some(id) = id
            && let Some(known) = self.profiles.borrow().get(&id)
        {
            return known.clone();
        }
        let profile = self.header(stream);
        if let Some(id) = id {
            self.profiles.borrow_mut().insert(id, profile.clone());
        }
        profile
    }

    /// Whole decoded stream in the pass budget (at most `PROFILE_BUDGET` bytes): profiles
    /// compared byte for byte (T6 b).
    pub(crate) fn bytes(&self, stream: &Stream) -> Result<Vec<u8>, String> {
        match self.decode(stream) {
            (_, Ok(decoded)) if decoded.image.is_some() => {
                Err("stream with an image filter".to_string())
            }
            (out, Ok(_)) => Ok(out),
            (_, Err(error)) => Err(format!("stream: {error}")),
        }
    }

    /// Data of a `JPXDecode` image: the stream decoded up to that filter, in the pass budget. A
    /// decode cut by a limit is the engine's (`Cause::Engine`), not a broken file.
    ///
    pub(crate) fn jpx_data(&self, stream: &Stream) -> Result<Vec<u8>, (Cause, String)> {
        match self.decode(stream) {
            (out, Ok(decoded))
                if decoded
                    .image
                    .as_ref()
                    .is_some_and(|filter| filter.name.as_bytes() == b"JPXDecode") =>
            {
                Ok(out)
            }
            (_, Ok(_)) => Err((
                Cause::File,
                "the filter chain does not end in JPXDecode".to_string(),
            )),
            (_, Err(error)) if error.kind == ErrorKind::Limit => Err((
                Cause::Engine,
                format!("JPX data not decoded within the decode limits: {error}"),
            )),
            (_, Err(error)) => Err((Cause::File, format!("stream: {error}"))),
        }
    }

    /// The JPX header of the image object `id`, read once per object (design "P5", step 5).
    pub(crate) fn jpx(&self, id: ObjId) -> crate::jpx::Read {
        if let Some(read) = self.jpx.borrow().get(&id) {
            return read.clone();
        }
        let read = crate::jpx::read(self, id);
        self.jpx.borrow_mut().insert(id, read.clone());
        read
    }

    /// Decoded bytes of `stream` in the pass budget (at most `PROFILE_BUDGET`) and the
    /// outcome. A failed decode is charged by the decoder, as in [`Facts::header`].
    fn decode(
        &self,
        stream: &Stream,
    ) -> (Vec<u8>, Result<ifpdf_model::Decoded, ifpdf_model::Error>) {
        let mut out = Vec::new();
        let mut work = self.work.get();
        let decoded = self.unpack(stream, &mut work, |block| {
            out.extend_from_slice(block);
        });
        self.work.set(work);
        (out, decoded)
    }

    /// Object and decoded bytes of the `/DestOutputProfile` of the single `GTS_PDFX` intent.
    pub(crate) fn oi_profile(&self) -> Result<(Option<ObjId>, Vec<u8>), String> {
        let gts = self.gts();
        let [intent] = gts.as_slice() else {
            return Err("no single GTS_PDFX output intent".to_string());
        };
        let found = got(self.doc, intent.dict.get(b"DestOutputProfile"));
        let Some(stream) = found.stream() else {
            return Err("/DestOutputProfile is not a stream".to_string());
        };
        Ok((found.id(), self.bytes(stream)?))
    }

    /// Decompress a profile stream counted in the common counter; only the header is kept.
    ///
    /// The decoder charges the link where decompression broke off too: the limit (`Limit`) — its
    /// ceiling `min(PROFILE_BUDGET, remainder)`; any other error — the bytes before the break.
    fn header(&self, stream: &Stream) -> Profile {
        let mut header = Vec::with_capacity(HEADER);
        let mut work = self.work.get();
        let decoded = self.unpack(stream, &mut work, |block| {
            let room = HEADER.saturating_sub(header.len());
            header.extend(block.iter().take(room));
        });
        self.work.set(work);
        match decoded {
            Ok(decoded) if decoded.image.is_some() => {
                Profile::Broken("profile: image filter".to_string())
            }
            Ok(_) => Profile::Header(header),
            Err(error) => Profile::Broken(format!("profile: {error}")),
        }
    }

    /// The object walk with the T41 classes: built at the first call.
    pub(crate) fn objects(&self) -> &crate::walk::Objects {
        self.objects.get_or_init(|| {
            crate::walk::Objects::read(
                self.doc,
                self.part,
                self.items,
                self.colorant_space(),
                &self.cancel,
            )
        })
    }

    /// Census of the content of all pages: run once per check.
    pub(crate) fn content(&self) -> &crate::content::Content {
        self.content
            .get_or_init(|| crate::content::read(self.doc, crate::old(self.part), &self.cancel))
    }

    /// Font program answers, one per font of [`Facts::content`] (decision C1): once per
    /// check.
    pub(crate) fn programs(&self) -> &[Option<crate::fonts::Program>] {
        self.programs.get_or_init(|| crate::fonts::read(self))
    }

    /// Operators, `ri`, inline images and limits over the census streams (decisions B4–B6).
    pub(crate) fn ops(&self) -> &crate::ops::Ops {
        self.ops.get_or_init(|| crate::ops::read(self))
    }

    /// Leaves of the page tree with their boxes: read once per check.
    pub(crate) fn pages(&self) -> &[crate::boxes::Page] {
        self.pages.get_or_init(|| crate::boxes::read(self))
    }

    /// The colourant space for the `/TransferFunction` of halftones: for X-4p — the `/ProfileCS`
    /// string in the `/DestOutputProfileRef` of the only `GTS_PDFX` intent (15930-7 Annex A.2;
    /// read as in `pdfx.x4p.profile_ref`), otherwise — the profile header
    /// ([`Facts::condition_space`]). A code outside GRAY, RGB, CMYK — as 'no space' (T43).
    pub(crate) fn colorant_space(&self) -> Result<[u8; 4], String> {
        let space = if *self.part == crate::X4p {
            let gts = self.gts();
            let [intent] = gts.as_slice() else {
                return Err("no single GTS_PDFX intent".to_string());
            };
            let reference = got(self.doc, intent.dict.get(b"DestOutputProfileRef"));
            let Some(dict) = reference.dict() else {
                return Err("DestOutputProfileRef is not a dictionary".to_string());
            };
            match got(self.doc, dict.get(b"ProfileCS")).object() {
                Some(Object::Str(bytes)) => <[u8; 4]>::try_from(bytes.as_slice())
                    .map_err(|_| "ProfileCS is not a code of 4 bytes".to_string())?,
                _ => return Err("ProfileCS is not a string".to_string()),
            }
        } else {
            self.condition_space()?
        };
        match &space {
            b"GRAY" | b"RGB " | b"CMYK" => Ok(space),
            other => Err(format!(
                "space of the condition '{}' is outside GRAY, RGB, CMYK",
                String::from_utf8_lossy(other)
            )),
        }
    }

    /// The `GTS_PDFX` intents in order.
    pub(crate) fn gts(&self) -> Vec<&Intent> {
        match &self.intents {
            Intents::List(list, _) => list.iter().filter(|intent| intent.gts()).collect(),
            _ => Vec::new(),
        }
    }

    /// The printing condition space by the header of the profile of the only `GTS_PDFX` intent
    /// (ICC.1:2022 §7.2.6: bytes 16–19); none — a cause.
    pub(crate) fn condition_space(&self) -> Result<[u8; 4], String> {
        let gts = self.gts();
        let [intent] = gts.as_slice() else {
            return Err("no single GTS_PDFX intent".to_string());
        };
        match self.profile(intent) {
            Profile::Header(bytes) => bytes
                .get(16..20)
                .and_then(|space| <[u8; 4]>::try_from(space).ok())
                .ok_or_else(|| "profile header is shorter than 20 bytes".to_string()),
            Profile::Missing => Err("the GTS_PDFX intent has no profile".to_string()),
            Profile::Broken(reason) => Err(reason),
        }
    }
}

#[cfg(test)]
mod tests {
    use ifpdf_cos::testing::{document, stream_object};
    use ifpdf_model::{Bytes, Document};

    use super::{Cancel, Facts, Limits, ObjId, Object, Profile};

    const GIVEN: usize = 10_000;

    /// A document whose object 4 is a profile stream that breaks after `GIVEN` bytes.
    fn broken_profile() -> Document {
        let data = [b"41".repeat(GIVEN), b"!".to_vec()].concat();
        let bytes = document(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Resources << >> >>".to_vec(),
            stream_object(&data, "/N 4 /Filter /ASCIIHexDecode"),
        ]);
        Document::open(Bytes::from(bytes), &Default::default()).unwrap()
    }

    /// The bytes the pass budget loses to `read` of the broken profile.
    fn spent(read: impl FnOnce(&Facts<'_>, &ifpdf_model::Stream)) -> usize {
        let doc = broken_profile();
        let facts = Facts::read(&doc, &crate::X4, &Limits::default());
        let value = super::got(&doc, Some(&Object::Ref(ObjId::new(4, 0))));
        let before = facts.work.get().left();
        read(&facts, value.stream().unwrap());
        before - facts.work.get().left()
    }

    /// The broken profile takes its bytes from the pass budget once: the decoder charges
    /// them, the caller does not repeat it.
    #[test]
    fn broken_stream_is_charged_once_by_decode() {
        assert_eq!(
            spent(|facts, stream| assert!(facts.decode(stream).1.is_err())),
            GIVEN
        );
    }

    #[test]
    fn broken_profile_is_charged_once_by_header() {
        assert_eq!(
            spent(|facts, stream| assert!(matches!(facts.header(stream), Profile::Broken(_)))),
            GIVEN
        );
    }

    /// One page that shows a text and uses an operator outside the table.
    fn small() -> Document {
        let mut bytes = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for body in [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Contents 4 0 R \
             /Resources << /Font << /F << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> >>",
            "<< /Length 32 >>\nstream\nBT /F 9 Tf (a) Tj ET q Q unknown \nendstream",
        ] {
            offsets.push(bytes.len());
            let number = offsets.len();
            bytes.extend_from_slice(format!("{number} 0 obj\n{body}\nendobj\n").as_bytes());
        }
        let xref = bytes.len();
        bytes.extend_from_slice(b"xref\n0 5\n0000000000 65535 f\r\n");
        for offset in offsets {
            bytes.extend_from_slice(format!("{offset:010} 00000 n\r\n").as_bytes());
        }
        bytes.extend_from_slice(
            format!("trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default()).unwrap()
    }

    /// A phase with a loop of its own, entered with a set flag, reads nothing, though the
    /// phases before it ran whole.
    #[test]
    fn a_set_flag_reads_nothing() {
        let doc = small();
        let limits = Limits::default();
        let read = |before: &dyn Fn(&Facts<'_>), phase: &dyn Fn(&Facts<'_>) -> usize| {
            let count = |set: bool| {
                let cancel = Cancel::new();
                let facts = Facts::read_until(&doc, &crate::X4, &limits, &cancel);
                before(&facts);
                if set {
                    cancel.cancel();
                }
                phase(&facts)
            };
            (count(false), count(true))
        };
        let objects = |facts: &Facts<'_>| {
            facts.objects();
        };
        let content = |facts: &Facts<'_>| {
            facts.content();
        };
        assert_eq!(read(&|_| {}, &|f| f.objects().pages.len()), (1, 0), "walk");
        let census = |f: &Facts<'_>| f.content().pages.len() + f.content().failed.len();
        assert_eq!(read(&|_| {}, &census), (1, 0), "content");
        assert_eq!(read(&objects, &|f| f.pages().len()), (1, 0), "boxes");
        let ops = |f: &Facts<'_>| f.ops().found.len() + f.ops().failed.len();
        assert_eq!(read(&content, &ops), (1, 0), "ops");
        assert_eq!(read(&content, &|f| f.programs().len()), (1, 0), "fonts");
    }
}
