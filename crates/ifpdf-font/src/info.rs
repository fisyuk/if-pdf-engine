//! The font dictionary's data for choosing a program and a glyph: `/Subtype`, `/BaseFont`,
//! `/Flags`, `/Encoding`, the program stream, the CID descendant.

use std::collections::HashMap;
use std::sync::Arc;

use ifpdf_content::cmap::{Link, ToUnicode, tounicode_chain};
use ifpdf_model::filter::Work;
use ifpdf_model::{Document, ObjId, Object, Stream, Value};

use crate::program::Key;
use crate::{Meter, Refusal};

/// The value after dereferencing references (no deeper than 8); a reference to nothing — `None`.
pub(crate) fn resolve(doc: &Document, value: Value) -> Result<Option<Value>, Refusal> {
    let mut value = value;
    for _ in 0..8 {
        match value.object() {
            Some(Object::Ref(id)) => match doc.value(*id).map_err(Refusal::Pdf)? {
                Some(next) => value = next,
                None => return Ok(None),
            },
            _ => return Ok(Some(value)),
        }
    }
    Ok(None)
}

/// A dictionary key after dereferencing.
pub(crate) fn get(doc: &Document, value: &Value, key: &[u8]) -> Result<Option<Value>, Refusal> {
    match value.key(key) {
        Some(v) => resolve(doc, v),
        None => Ok(None),
    }
}

fn name_of(value: &Option<Value>) -> Option<Vec<u8>> {
    value
        .as_ref()
        .and_then(|v| v.object())
        .and_then(Object::as_name)
        .map(<[u8]>::to_vec)
}

fn int_of(value: &Option<Value>) -> Option<i64> {
    match value.as_ref().and_then(|v| v.object()) {
        Some(Object::Int(i)) => Some(*i),
        Some(Object::Real(r)) => Some(r.value() as i64),
        _ => None,
    }
}

/// The codes 0…255 of `/Differences` and the names: per code the last name of the array, in
/// ascending code order (other codes are not needed for the glyph choice).
///
pub(crate) type Differences = Arc<[(u8, Vec<u8>)]>;

/// The `/Encoding` of a simple font.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum EncodingSpec {
    None,
    Name(Vec<u8>),
    Dict {
        base: Option<Vec<u8>>,
        /// `None` — an element of `/Differences` is neither a name nor an integer (§12.3).
        differences: Option<Differences>,
    },
}

impl EncodingSpec {
    pub(crate) fn present(&self) -> bool {
        !matches!(self, Self::None)
    }

    /// The bytes of names that are copied with every delivery (`/Encoding` or `/BaseEncoding`);
    /// `/Differences` is a shared `Arc`, not counted.
    fn copied(&self) -> usize {
        match self {
            Self::None => 0,
            Self::Name(name) => name.len(),
            Self::Dict { base, .. } => base.as_ref().map_or(0, Vec::len),
        }
    }
}

/// The CID descendant of a Type0.
#[derive(Clone, Debug)]
pub(crate) struct CidInfo {
    /// `CIDFontType2` — TrueType, otherwise CFF.
    pub truetype: bool,
    pub cid_to_gid: Option<Arc<[u8]>>,
    /// The `/Ordering` of the descendant's `/CIDSystemInfo` when `/Registry (Adobe)`: Unicode lists
    /// of the substitution.
    pub ordering: Option<Vec<u8>>,
}

/// Font data.
#[derive(Clone, Debug)]
pub(crate) struct Info {
    pub base_font: Vec<u8>,
    /// A `/Type1` or `/MMType1` dictionary: for a non-embedded one (TrueType substitution by the
    /// map) the built-in encoding is StandardEncoding (ISO 32000-1, Table 111 and Annex D).
    pub type1: bool,
    pub flags: i64,
    pub encoding: EncodingSpec,
    pub cid: Option<CidInfo>,
    /// The program stream and the key.
    pub program: Option<(Value, Key)>,
    /// The `/ToUnicode` of a non-embedded CID font (substitution glyph choice); absent, not a
    /// stream or not parsed — `None`.
    pub tounicode: Option<Arc<ToUnicode>>,
}

/// What was parsed for the page, by object: an `/Encoding`, `/Differences` or `CIDToGIDMap` shared
/// by N fonts is parsed and decompressed once; the bytes of `/Differences` and of the map are a
/// shared `Arc` and count into `held` once, while the names of `/Encoding` and `/BaseEncoding` are
/// copied and counted at each delivery.
#[derive(Default)]
pub(crate) struct Memo {
    encodings: HashMap<ObjId, Result<EncodingSpec, Refusal>>,
    differences: HashMap<ObjId, Result<Option<Differences>, Refusal>>,
    maps: HashMap<ObjId, Result<Arc<[u8]>, Refusal>>,
    tounicodes: HashMap<ObjId, Option<Arc<ToUnicode>>>,
}

/// The object number, if the value is a reference.
fn ref_of(value: Option<Value>) -> Option<ObjId> {
    match value.as_ref().and_then(Value::object) {
        Some(Object::Ref(id)) => Some(*id),
        _ => None,
    }
}

/// A decoded stream and what it cost, also when it failed.
pub(crate) struct Decoded {
    pub data: Result<Vec<u8>, Refusal>,
    /// The buffer's peak: the sum of the old and new capacity at growth.
    pub peak: usize,
    /// The work for [`Meter::work`], see [`spent`].
    pub spent: u64,
}

/// What a decoding of `stream` into `work` of `cap` bytes cost, also when it failed: the larger of
/// the data read, even if nothing comes out of them, and the output of all filters of the chain.
/// It is at least half of their sum, so the work stays bounded, and a font program behind one Flate
/// filter costs its decoded length.
fn spent(
    doc: &Document,
    stream: &Stream,
    result: &Result<ifpdf_model::Decoded, ifpdf_model::Error>,
    cap: usize,
    work: &Work,
) -> u64 {
    // The data of a stream with `/F` lie in a file; a failure does not tell how much was read.
    let external = match result {
        Ok(decoded) => decoded.external as u64,
        Err(_) => doc
            .external_file(&stream.dict, cap)
            .and_then(Result::ok)
            .and_then(|path| std::fs::metadata(path).ok())
            .map_or(0, |meta| meta.len()),
    };
    let output = cap.saturating_sub(work.left()) as u64;
    external.max(stream.data.len() as u64).max(output)
}

/// The whole stream counts into `budget`; larger — `Limit`.
pub(crate) fn decode(doc: &Document, value: &Value, budget: usize) -> Decoded {
    let Some(stream) = value.stream() else {
        return Decoded {
            data: Err(Refusal::Broken("font program is not a stream")),
            peak: 0,
            spent: 0,
        };
    };
    let mut out = Vec::new();
    let mut peak = 0usize;
    let mut work = Work::new(budget);
    let result = doc.decode(stream, budget, &mut work, |block| {
        let before = out.capacity();
        out.extend_from_slice(block);
        if out.capacity() != before {
            peak = peak.max(before.saturating_add(out.capacity()));
        }
    });
    Decoded {
        peak: peak.max(out.capacity()),
        spent: spent(doc, stream, &result, budget, &work),
        data: result.map(|_| out).map_err(Refusal::Pdf),
    }
}

/// The bytes of `CIDToGIDMap` that are needed: a CID is at most 65 535 (a CMap gives 16-bit CIDs,
/// ISO 32000-1, Annex C), the GID is at offset 2·CID (§12.4).
pub(crate) const MAP_BYTES: usize = 2 * 65_536;

/// The beginning of a `CIDToGIDMap` stream no longer than [`MAP_BYTES`]; the tail is dropped.
/// Decompression is with a budget of 2·`MAP_BYTES`: for FlateDecode a chunk is at most 8 KiB, and
/// when the budget refuses, the beginning is already collected (gs measurement: a map of 10⁶ bytes
/// and CID 65 535 is like a map of 131 072 bytes). A shorter beginning means a chain where an
/// intermediate filter exceeded the budget, or a stream without a filter: then the whole stream
/// counts into `budget`, but only the beginning is stored. The work of both attempts ([`spent`])
/// counts into `programs`, the stored beginning into `held`.
fn map_prefix(
    doc: &Document,
    value: &Value,
    budget: usize,
    meter: &mut Meter,
) -> Result<Arc<[u8]>, Refusal> {
    let stream = value
        .stream()
        .ok_or(Refusal::Broken("CIDToGIDMap is not a stream"))?;
    let collect = |cap: usize| {
        let mut out = Vec::new();
        let mut work = Work::new(cap);
        let result = doc.decode(stream, cap, &mut work, |block| {
            let room = MAP_BYTES.saturating_sub(out.len());
            out.extend_from_slice(block.get(..room.min(block.len())).unwrap_or_default());
        });
        let spent = spent(doc, stream, &result, cap, &work);
        (out, result, spent)
    };
    let (out, result, spent) = collect(2 * MAP_BYTES);
    meter.work(spent)?;
    let out = match result {
        Ok(_) => out,
        Err(e) if e.kind == ifpdf_model::ErrorKind::Limit && out.len() == MAP_BYTES => out,
        Err(e) if e.kind == ifpdf_model::ErrorKind::Limit => {
            let (out, result, spent) = collect(budget);
            meter.work(spent)?;
            result.map_err(Refusal::Pdf)?;
            out
        }
        Err(e) => return Err(Refusal::Pdf(e)),
    };
    meter.hold(out.len())?;
    Ok(Arc::from(out))
}

/// The `CIDToGIDMap` of a CID descendant: the stream — once per object per page.
fn cid_to_gid(
    doc: &Document,
    descendant: &Value,
    budget: usize,
    memo: &mut Memo,
    meter: &mut Meter,
) -> Result<Option<Arc<[u8]>>, Refusal> {
    let Some(map) = get(doc, descendant, b"CIDToGIDMap")? else {
        return Ok(None);
    };
    if map.stream().is_none() {
        return Ok(None);
    }
    let id = ref_of(descendant.key(b"CIDToGIDMap"));
    if let Some(id) = id
        && let Some(found) = memo.maps.get(&id)
    {
        return found.clone().map(Some);
    }
    let found = map_prefix(doc, &map, budget, meter);
    if let Some(id) = id {
        memo.maps.insert(id, found.clone());
    }
    found.map(Some)
}

/// A string value (after dereferencing).
fn str_of(value: &Option<Value>) -> Option<Vec<u8>> {
    match value.as_ref().and_then(|v| v.object()) {
        Some(Object::Str(s)) => Some(s.clone()),
        _ => None,
    }
}

/// The `/Ordering` of the descendant when `/Registry (Adobe)` (`/CIDSystemInfo`, Table 116).
fn ordering(doc: &Document, descendant: &Value) -> Result<Option<Vec<u8>>, Refusal> {
    let Some(info) = get(doc, descendant, b"CIDSystemInfo")? else {
        return Ok(None);
    };
    let registry = str_of(&get(doc, &info, b"Registry")?);
    Ok(match registry.as_deref() {
        Some(b"Adobe") => str_of(&get(doc, &info, b"Ordering")?),
        _ => None,
    })
}

/// The `/ToUnicode` of the font `font` with the bases of its `/UseCMap`: the stream is parsed once
/// per object per page, the decompression work of every body, a failed one too, counts into
/// `programs`, the entries into `held`. A base is decoded for every map that names it: keeping it
/// would cost `held`. Not a stream or not parsed — `None` (glyph choice by the table, as without
/// `/ToUnicode`).
pub(crate) fn tounicode(
    doc: &Document,
    font: &Value,
    budget: usize,
    memo: &mut Memo,
    meter: &mut Meter,
) -> Result<Option<Arc<ToUnicode>>, Refusal> {
    let Some(stream) = get(doc, font, b"ToUnicode")? else {
        return Ok(None);
    };
    if stream.stream().is_none() {
        return Ok(None);
    }
    let id = ref_of(font.key(b"ToUnicode"));
    if let Some(id) = id
        && let Some(found) = memo.tounicodes.get(&id)
    {
        return Ok(found.clone());
    }
    let found = tounicode_chain(&stream, |link| {
        // Past the limit the other maps of the page decode nothing more.
        meter.work(0)?;
        let decoded = decode(doc, link, budget);
        meter.work(decoded.spent)?;
        let body = match decoded.data {
            Ok(data) => Ok(data),
            Err(Refusal::Pdf(e)) => Err(e),
            Err(r) => return Err(r),
        };
        let base = match get(doc, link, b"UseCMap") {
            Ok(base) => Ok(base),
            Err(Refusal::Pdf(e)) => Err(e),
            Err(r) => return Err(r),
        };
        Ok(Link { body, base })
    })?;
    let found = match found {
        Some(map) => {
            meter.hold(map.weight())?;
            Some(Arc::new(map))
        }
        None => None,
    };
    if let Some(id) = id {
        memo.tounicodes.insert(id, found.clone());
    }
    Ok(found)
}

/// The `/Encoding` of a simple font: by reference — one parsing per object per page.
pub(crate) fn encoding(
    doc: &Document,
    font: &Value,
    memo: &mut Memo,
    meter: &mut Meter,
) -> Result<EncodingSpec, Refusal> {
    let id = ref_of(font.key(b"Encoding"));
    if let Some(id) = id
        && let Some(found) = memo.encodings.get(&id)
    {
        if let Ok(spec) = found {
            meter.hold(spec.copied())?;
        }
        return found.clone();
    }
    let found = encoding_of(doc, font, memo, meter);
    if let Some(id) = id {
        memo.encodings.insert(id, found.clone());
    }
    found
}

fn encoding_of(
    doc: &Document,
    font: &Value,
    memo: &mut Memo,
    meter: &mut Meter,
) -> Result<EncodingSpec, Refusal> {
    let Some(enc) = get(doc, font, b"Encoding")? else {
        return Ok(EncodingSpec::None);
    };
    if let Some(name) = enc.object().and_then(Object::as_name) {
        meter.hold(name.len())?;
        return Ok(EncodingSpec::Name(name.to_vec()));
    }
    if enc.dict().is_none() {
        return Ok(EncodingSpec::None);
    }
    let base = name_of(&get(doc, &enc, b"BaseEncoding")?);
    meter.hold(base.as_ref().map_or(0, Vec::len))?;
    let id = ref_of(enc.key(b"Differences"));
    if let Some(id) = id
        && let Some(found) = memo.differences.get(&id)
    {
        let differences = found.clone()?;
        return Ok(EncodingSpec::Dict { base, differences });
    }
    let found = match get(doc, &enc, b"Differences") {
        Ok(None) => Ok(Some(Arc::from(Vec::new()))),
        Ok(Some(diff)) => differences(doc, &diff, meter),
        Err(e) => Err(e),
    };
    if let Some(id) = id {
        memo.differences.insert(id, found.clone());
    }
    Ok(EncodingSpec::Dict {
        base,
        differences: found?,
    })
}

/// Parsing of `/Differences` (§12.3): a number is the next code, a name is a code and the next one;
/// only codes 0…255 are stored (the last name of a code), and the bytes of names are checked
/// against the rest of `held` before being stored: an array of 10⁵ names holds at most 256.
fn differences(
    doc: &Document,
    diff: &Value,
    meter: &mut Meter,
) -> Result<Option<Differences>, Refusal> {
    let mut slots: Vec<Option<Vec<u8>>> = vec![None; 256];
    let mut bytes = 0usize;
    let mut code: i64 = 0;
    let mut i = 0;
    while let Some(item) = diff.item(i) {
        i += 1;
        let item = resolve(doc, item)?;
        match item.as_ref().and_then(|v| v.object()) {
            Some(Object::Int(n)) => code = *n,
            Some(Object::Name(name)) => {
                if let Some(slot) = usize::try_from(code).ok().and_then(|c| slots.get_mut(c)) {
                    bytes = bytes - slot.as_ref().map_or(0, Vec::len) + name.as_bytes().len();
                    meter.room(bytes)?;
                    *slot = Some(name.as_bytes().to_vec());
                }
                code = code.saturating_add(1);
            }
            _ => return Ok(None),
        }
    }
    let list: Vec<(u8, Vec<u8>)> = slots
        .into_iter()
        .zip(0u8..=255)
        .filter_map(|(name, code)| Some((code, name?)))
        .collect();
    meter.hold(list.len() * std::mem::size_of::<(u8, Vec<u8>)>() + bytes)?;
    Ok(Some(Arc::from(list)))
}

/// Whether the first filter of the font program `stream` is one of
/// [`ifpdf_content::undrawn_font_filter`].
fn undrawn(doc: &Document, stream: &Value) -> Result<bool, Refusal> {
    let Some(filter) = get(doc, stream, b"Filter")? else {
        return Ok(false);
    };
    let first = match filter.item(0) {
        Some(item) => resolve(doc, item)?,
        None => Some(filter),
    };
    Ok(name_of(&first).is_some_and(|name| ifpdf_content::undrawn_font_filter(&name)))
}

/// Whether the `/Filter` of the font program `stream` is exactly `/FlateDecode` or
/// `[/FlateDecode]` and the first two bytes of its data are not a zlib header: the measured shape
/// of a class B program whose data do not decode. An unreadable `/Filter` is not; nor is deflate
/// data that fail after a valid header, a shape not measured.
pub(crate) fn flate_bad_header(doc: &Document, stream: &Value) -> bool {
    let Ok(Some(filter)) = get(doc, stream, b"Filter") else {
        return false;
    };
    let only = match (filter.item(0), filter.item(1)) {
        (None, _) => Some(filter),
        (Some(item), None) => resolve(doc, item).ok().flatten(),
        _ => None,
    };
    name_of(&only).as_deref() == Some(b"FlateDecode")
        && stream
            .stream()
            .and_then(|s| s.data.first_chunk::<2>())
            .is_some_and(|&[cmf, flg]| !zlib_header(cmf, flg))
}

/// The two checks of a zlib header (RFC 1950 §2.2, https://www.rfc-editor.org/rfc/rfc1950): the
/// compression method CM is 8 (deflate), and CMF·256 + FLG is a multiple of 31.
fn zlib_header(cmf: u8, flg: u8) -> bool {
    cmf & 0x0f == 8 && (u16::from(cmf) << 8 | u16::from(flg)) % 31 == 0
}

fn program_of(doc: &Document, descriptor: &Value) -> Result<Option<(Value, Key)>, Refusal> {
    for (name, key) in [
        (&b"FontFile"[..], Key::FontFile),
        (b"FontFile2", Key::FontFile2),
        (b"FontFile3", Key::FontFile3),
    ] {
        let Some(stream) = get(doc, descriptor, name)? else {
            continue;
        };
        if stream.stream().is_none() {
            continue;
        }
        let key = if key == Key::FontFile3 {
            match name_of(&get(doc, &stream, b"Subtype")?).as_deref() {
                Some(b"Type1C") => Key::FontFile3Type1C,
                Some(b"CIDFontType0C") => Key::FontFile3CidType0C,
                Some(b"OpenType") => Key::FontFile3OpenType,
                _ => Key::FontFile3,
            }
        } else {
            key
        };
        return Ok(Some((stream, key)));
    }
    Ok(None)
}

/// The font data read as if the descriptor had no program: the program is dropped and, for a
/// CID font, its `/ToUnicode` is read as [`read`] reads it for a CID font without a program.
///
pub(crate) fn without_program(
    doc: &Document,
    font: &Value,
    mut info: Info,
    budget: usize,
    memo: &mut Memo,
    meter: &mut Meter,
) -> Result<Info, Refusal> {
    info.program = None;
    if info.cid.is_some() {
        info.tounicode = tounicode(doc, font, budget, memo, meter)?;
    }
    Ok(info)
}

/// Font data of `font` (the dictionary is already dereferenced); `budget` is the `CIDToGIDMap`
/// limit; the page's shared objects go by `memo`, the count by `meter`.
pub(crate) fn read(
    doc: &Document,
    font: &Value,
    budget: usize,
    memo: &mut Memo,
    meter: &mut Meter,
) -> Result<Info, Refusal> {
    let subtype = name_of(&get(doc, font, b"Subtype")?).unwrap_or_default();
    let base_font = name_of(&get(doc, font, b"BaseFont")?).unwrap_or_default();
    meter.hold(base_font.len())?;
    let (holder, cid) = if subtype == b"Type0" {
        let descendant = get(doc, font, b"DescendantFonts")?
            .and_then(|array| array.item(0))
            .map(|item| resolve(doc, item))
            .transpose()?
            .flatten()
            .ok_or(Refusal::Broken("Type0 without DescendantFonts"))?;
        let cid_subtype = name_of(&get(doc, &descendant, b"Subtype")?).unwrap_or_default();
        let cid_to_gid = cid_to_gid(doc, &descendant, budget, memo, meter)?;
        let info = CidInfo {
            truetype: cid_subtype == b"CIDFontType2",
            cid_to_gid,
            ordering: ordering(doc, &descendant)?,
        };
        (descendant, Some(info))
    } else {
        (font.clone(), None)
    };
    let descriptor = get(doc, &holder, b"FontDescriptor")?;
    let flags = descriptor
        .as_ref()
        .map(|d| get(doc, d, b"Flags"))
        .transpose()?
        .flatten();
    let program = match &descriptor {
        Some(d) => program_of(doc, d)?,
        None => None,
    };
    // A simple `/Type1` or `/TrueType` font, or the CIDFont of a `/Type0` font, whose program has
    // a filter gs cannot decode is read as a font without a program, as `ifpdf-content` reads it;
    // the stream is never decoded.
    //
    let gated = cid.is_some() || subtype == b"Type1" || subtype == b"TrueType";
    let program = match program {
        Some((stream, _)) if gated && undrawn(doc, &stream)? => None,
        other => other,
    };
    let tounicode = if cid.is_some() && program.is_none() {
        tounicode(doc, font, budget, memo, meter)?
    } else {
        None
    };
    Ok(Info {
        type1: subtype == b"Type1" || subtype == b"MMType1",
        base_font,
        flags: int_of(&flags).unwrap_or(0),
        encoding: if cid.is_some() {
            EncodingSpec::None
        } else {
            encoding(doc, font, memo, meter)?
        },
        cid,
        program,
        tounicode,
    })
}
