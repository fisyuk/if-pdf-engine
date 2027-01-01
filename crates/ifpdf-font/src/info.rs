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
/// copied and counted at each delivery. The key is the object at the end of the chain of references
/// ([`end`]), so fonts with a reference of their own to one object share it.
///
#[derive(Default)]
pub(crate) struct Memo {
    encodings: HashMap<ObjId, Result<EncodingSpec, Refusal>>,
    differences: HashMap<ObjId, Result<Option<Differences>, Refusal>>,
    maps: HashMap<ObjId, Result<Arc<[u8]>, Refusal>>,
    tounicodes: HashMap<ObjId, Option<Arc<ToUnicode>>>,
    /// What [`Meter::hold`] took for the entries.
    bytes: usize,
    /// The numbers under which an error is kept.
    failed: Vec<ObjId>,
}

impl Memo {
    /// For the next [`Fonts`](crate::Fonts) of one embedding: an error goes, it hangs on what the
    /// last ones had spent; and so does everything past `limit` bytes, so that the memo is never a
    /// reason to refuse.
    pub(crate) fn settle(&mut self, limit: usize) {
        if self.bytes > limit {
            *self = Self::default();
            return;
        }
        for id in std::mem::take(&mut self.failed) {
            drop_error(&mut self.encodings, id);
            drop_error(&mut self.differences, id);
            drop_error(&mut self.maps, id);
        }
    }
}

fn drop_error<T>(found: &mut HashMap<ObjId, Result<T, Refusal>>, id: ObjId) {
    if found.get(&id).is_some_and(Result::is_err) {
        found.remove(&id);
    }
}

/// Where the references of a value lead, see [`end`].
enum End<'m, T> {
    /// To an object that the memo has.
    Known(&'m T),
    /// To this value: an object with its number, or the value itself where it is no reference.
    Value(Option<ObjId>, Value),
    /// To nothing, or further than [`resolve`] goes.
    Absent,
}

/// The end of the chain of references of `value`, as [`resolve`] walks it; each link is looked for in
/// `memo` before it is read. An error comes with the number of the object that was not read.
///
/// The eighth link is not looked for: `resolve` has no value after its eighth read, whatever it read,
/// and an answer there would hang on the order of the fonts.
fn end<'m, T>(
    doc: &Document,
    value: Option<Value>,
    memo: &'m HashMap<ObjId, T>,
) -> Result<End<'m, T>, (ObjId, Refusal)> {
    let Some(mut value) = value else {
        return Ok(End::Absent);
    };
    let mut last = None;
    for left in (0..8).rev() {
        let Some(&Object::Ref(id)) = value.object() else {
            return Ok(End::Value(last, value));
        };
        if left > 0
            && let Some(known) = memo.get(&id)
        {
            return Ok(End::Known(known));
        }
        match doc.value(id).map_err(|e| (id, Refusal::Pdf(e)))? {
            Some(next) => value = next,
            None => return Ok(End::Absent),
        }
        last = Some(id);
    }
    Ok(End::Absent)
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
        #[cfg(test)]
        crate::steps::add(crate::steps::Step::Decoded, 1);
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
    let (id, map) = match end(doc, descendant.key(b"CIDToGIDMap"), &memo.maps) {
        Ok(End::Known(found)) => return found.clone().map(Some),
        Ok(End::Value(id, map)) if map.stream().is_some() => (id, map),
        Ok(End::Value(..) | End::Absent) => return Ok(None),
        Err((_, e)) => return Err(e),
    };
    let held = meter.held;
    let found = map_prefix(doc, &map, budget, meter);
    if let Some(id) = id {
        memo.bytes += meter.held - held;
        memo.failed.extend(found.is_err().then_some(id));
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
    let (id, stream) = match end(doc, font.key(b"ToUnicode"), &memo.tounicodes) {
        Ok(End::Known(found)) => return Ok(found.clone()),
        Ok(End::Value(id, stream)) if stream.stream().is_some() => (id, stream),
        Ok(End::Value(..) | End::Absent) => return Ok(None),
        Err((_, e)) => return Err(e),
    };
    let found = tounicode_chain(&stream, |link| {
        // Past the limit the other maps of the page decode nothing more.
        meter.work(0)?;
        #[cfg(test)]
        crate::steps::add(crate::steps::Step::Decoded, 1);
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
    let held = meter.held;
    let found = match found {
        Some(map) => {
            meter.hold(map.weight())?;
            Some(Arc::new(map))
        }
        None => None,
    };
    if let Some(id) = id {
        memo.bytes += meter.held - held;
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
    let (held, kept) = (meter.held, memo.bytes);
    let (id, found) = match end(doc, font.key(b"Encoding"), &memo.encodings) {
        Ok(End::Known(found)) => {
            if let Ok(spec) = found {
                meter.hold(spec.copied())?;
            }
            return found.clone();
        }
        Ok(End::Value(id, enc)) => (id, encoding_of(doc, &enc, memo, meter)),
        Ok(End::Absent) => return Ok(EncodingSpec::None),
        Err((id, e)) => (Some(id), Err(e)),
    };
    if let Some(id) = id {
        // With its `/Differences`, which the memo may have counted already.
        memo.bytes = kept + (meter.held - held);
        memo.failed.extend(found.is_err().then_some(id));
        memo.encodings.insert(id, found.clone());
    }
    found
}

fn encoding_of(
    doc: &Document,
    enc: &Value,
    memo: &mut Memo,
    meter: &mut Meter,
) -> Result<EncodingSpec, Refusal> {
    if let Some(name) = enc.object().and_then(Object::as_name) {
        meter.hold(name.len())?;
        return Ok(EncodingSpec::Name(name.to_vec()));
    }
    if enc.dict().is_none() {
        return Ok(EncodingSpec::None);
    }
    let base = name_of(&get(doc, enc, b"BaseEncoding")?);
    meter.hold(base.as_ref().map_or(0, Vec::len))?;
    let held = meter.held;
    let (id, found) = match end(doc, enc.key(b"Differences"), &memo.differences) {
        Ok(End::Known(found)) => {
            let differences = found.clone()?;
            return Ok(EncodingSpec::Dict { base, differences });
        }
        Ok(End::Value(id, diff)) => (id, differences(doc, &diff, meter)),
        Ok(End::Absent) => (None, Ok(Some(Arc::from(Vec::new())))),
        Err((id, e)) => (Some(id), Err(e)),
    };
    if let Some(id) = id {
        memo.bytes += meter.held - held;
        memo.failed.extend(found.is_err().then_some(id));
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
        #[cfg(test)]
        crate::steps::add(crate::steps::Step::Walked, 1);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{document, stream};

    const FONTS: u32 = 20;
    /// The objects that end a chain of references, and the first of those that only refer to one.
    const ENCODING: u32 = 3;
    const DIFFERENCES: u32 = 4;
    const MAP: u32 = 5;
    const TOUNICODE: u32 = 6;
    const FIRST: u32 = 7;

    /// For each end in turn, objects that are a reference to it: `FONTS` of them, then a chain of 7.
    fn linked() -> Document {
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [] /Count 0 >>".to_owned(),
            "<< /Differences [65 /a /b] >>".to_owned(),
            "[65 /a /b]".to_owned(),
            stream("", "map!"),
            stream(
                "",
                "begincmap 1 begincodespacerange <00> <FF> endcodespacerange\n\
                 1 beginbfchar <41> <0041> endbfchar endcmap",
            ),
        ];
        for end in [ENCODING, DIFFERENCES, MAP, TOUNICODE] {
            objects.extend((0..FONTS).map(|_| format!("{end} 0 R")));
            let first = objects.len() as u32 + 1;
            objects.extend((1..7).map(|n| format!("{} 0 R", first + n)));
            objects.push(format!("{end} 0 R"));
        }
        let mut fonts = vec![String::new()];
        for (end, key) in [
            (ENCODING, "/Encoding"),
            (DIFFERENCES, "/Encoding << /Differences"),
            (MAP, "/CIDToGIDMap"),
            (TOUNICODE, "/ToUnicode"),
        ] {
            let close = if key.contains("<<") { ">>" } else { "" };
            for n in 0..=FONTS {
                fonts.push(format!("<< {key} {} 0 R {close} >>", link(end, n)));
            }
        }
        // One object holds the font dictionaries: they are read by number.
        objects.extend(fonts.into_iter().skip(1));
        document(&objects)
    }

    /// The object by which font `n` refers to `end`; that of font `FONTS` opens the chain of 7.
    fn link(end: u32, n: u32) -> u32 {
        FIRST + (end - ENCODING) * (FONTS + 7) + n
    }

    fn font(doc: &Document, end: u32, n: u32) -> Value {
        let first = FIRST + 4 * (FONTS + 7);
        let id = ObjId::new(first + (end - ENCODING) * (FONTS + 1) + n, 0);
        doc.value(id).unwrap().unwrap()
    }

    /// The fonts of `end` read by `read` with one memory: what the first is charged, what all the fonts
    /// that share the end are, and whether the font whose chain [`resolve`] does not walk to its end
    /// has anything.
    fn shared(
        doc: &Document,
        end: u32,
        read: impl Fn(&Value, &mut Memo, &mut Meter) -> Result<bool, Refusal>,
    ) -> [usize; 2] {
        let mut memo = Memo::default();
        let mut meter = Meter {
            held: 0,
            held_limit: 1 << 20,
            programs: 0,
            programs_limit: 1 << 20,
        };
        let mut held = Vec::new();
        for n in 0..FONTS {
            let found = read(&font(doc, end, n), &mut memo, &mut meter).unwrap();
            assert!(found && meter.held > 0, "{end}");
            held.push(meter.held);
        }
        let far = read(&font(doc, end, FONTS), &mut memo, &mut meter).unwrap();
        assert!(!far, "{end}: a chain that is too long");
        [held[0], held[FONTS as usize - 1]]
    }

    /// Fonts with a reference of their own to one object pay for it once.
    #[test]
    fn a_memo_goes_by_the_end_of_the_references() {
        let doc = linked();
        let named = |spec: EncodingSpec| match spec {
            EncodingSpec::Dict { differences, .. } => differences.is_some_and(|d| d.len() == 2),
            _ => false,
        };
        let held = [
            shared(&doc, ENCODING, |font, memo, meter| {
                Ok(named(encoding(&doc, font, memo, meter)?))
            }),
            shared(&doc, DIFFERENCES, |font, memo, meter| {
                Ok(named(encoding(&doc, font, memo, meter)?))
            }),
            shared(&doc, MAP, |font, memo, meter| {
                Ok(cid_to_gid(&doc, font, 1 << 20, memo, meter)?.is_some())
            }),
            shared(&doc, TOUNICODE, |font, memo, meter| {
                Ok(tounicode(&doc, font, 1 << 20, memo, meter)?.is_some())
            }),
        ];
        assert_eq!(held.map(|[_, last]| last), held.map(|[first, _]| first));
    }

    /// Between two fonts a memo loses its errors, and past the limit all it has.
    #[test]
    fn a_memo_settles_between_fonts() {
        let [good, bad] = [1, 2].map(|n| ObjId::new(n, 0));
        let filled = || {
            let broken = || Refusal::Broken("test");
            let mut memo = Memo {
                bytes: 100,
                failed: vec![bad],
                ..Memo::default()
            };
            memo.encodings.insert(good, Ok(EncodingSpec::None));
            memo.encodings.insert(bad, Err(broken()));
            memo.differences.insert(good, Ok(None));
            memo.differences.insert(bad, Err(broken()));
            memo.maps.insert(good, Ok(Arc::from(&b"map!"[..])));
            memo.maps.insert(bad, Err(broken()));
            memo.tounicodes.insert(good, None);
            memo
        };
        let left = |limit: usize| {
            let mut memo = filled();
            memo.settle(limit);
            assert!(memo.failed.is_empty(), "{limit}");
            let mut left: Vec<ObjId> = memo.encodings.into_keys().collect();
            left.extend(memo.differences.into_keys());
            left.extend(memo.maps.into_keys());
            left.extend(memo.tounicodes.into_keys());
            (left, memo.bytes)
        };
        assert_eq!(left(100), (vec![good; 4], 100), "at the limit");
        assert_eq!(left(99), (Vec::new(), 0), "past it");
    }
}
