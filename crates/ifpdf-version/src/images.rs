//! Images: `JPXDecode` and 16 bits per component below PDF 1.5, `JBIG2Decode` below 1.4. Every
//! image is written with the samples the renderer reads ([`ifpdf_image::Opened::rows`]), without
//! loss but for a depth above 8 bits: the preparation ([`plan`]) decodes on every core and
//! refuses, [`Plan::commit`] edits the dictionaries as they stand in the transaction, key by
//! key.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use ifpdf_content::{ColorSpace, Flow, Interpreter};
use ifpdf_image::encode::{Encode, Encoded, Encoder, Shape, ccitt_fits};
use ifpdf_image::{Codec, ColorKey, JpxColor, Layout};
use ifpdf_model::filter::Work;
use ifpdf_model::{
    Body, Bytes, Dict, Document, Name, ObjId, Object, Page, PageEdit, Put, Real, StreamData,
};

use crate::Limits;
use crate::census::{live, resolve};
use crate::error::{Error, LOWER};
use crate::pool::{Room, each};

/// The samples decoded beyond [`FREE`] bytes for a byte of the stream, in one document.
const IMAGE_WORK: u64 = 32 << 30;
/// Decoded bytes for a byte of the stream that are not counted: the work is then linear in the
/// size of the file. Flate gives about 1,000 at most.
const FREE: u64 = 1024;

/// Why the image cannot be converted, by its dictionary alone; the census reports it. `depth`: the
/// depth changes (16 bits, no JPEG 2000).
pub(crate) fn blocked(
    doc: &Document,
    dict: &Dict,
    jpx: bool,
    depth: bool,
) -> Result<Option<&'static str>, Error> {
    if dict.contains_key(b"F") {
        return Ok(Some("its data are in an external file"));
    }
    if jpx {
        // The seam for the opacity of the data: a new `/SMask` belongs here.
        let opacity = resolve(doc, dict.get(b"SMaskInData"))?;
        if !matches!(opacity, None | Some(Object::Null | Object::Int(0))) {
            return Ok(Some("its opacity is in the data (/SMaskInData)"));
        }
    }
    if depth && matches!(resolve(doc, dict.get(b"Mask"))?, Some(Object::Array(_))) {
        return Ok(Some(KEY));
    }
    Ok(None)
}

const KEY: &str = "its colour key (/Mask) is written for other samples";

/// The `/ColorSpace` written to a JPEG 2000 image that has none.
#[derive(Clone, Debug, PartialEq)]
enum Space {
    Device(&'static str),
    Profile { bytes: Arc<[u8]>, n: u8 },
    Lab([f32; 4]),
}

impl Space {
    /// The space of the data (ISO 32000-2, 7.4.9): the enumerated ones as `/ICCBased`, since a
    /// `/Default*` of the page replaces a Device space and must not act on them.
    fn of(color: &JpxColor, n: u8) -> Space {
        let profile = |bytes: &[u8]| Space::Profile {
            bytes: Arc::from(bytes),
            n,
        };
        match color {
            JpxColor::Gray => Space::Device("DeviceGray"),
            JpxColor::Rgb => Space::Device("DeviceRGB"),
            JpxColor::Cmyk => Space::Device("DeviceCMYK"),
            JpxColor::SRgb | JpxColor::SYcc => profile(ifpdf_color::builtin_rgb_profile()),
            JpxColor::SGray => profile(ifpdf_color::builtin_gray_profile()),
            JpxColor::RommRgb => profile(ifpdf_color::builtin_romm_rgb_profile()),
            JpxColor::Icc(bytes) => profile(bytes),
            JpxColor::Lab(range) => Space::Lab(range.get()),
        }
    }
}

/// The `/Decode` to write.
#[derive(Debug)]
enum Range {
    Keep,
    /// It goes: without `/ColorSpace` it has no effect on JPEG 2000 data (7.4.9), under another
    /// filter it would act.
    Drop,
    /// The pair for the depth written, under the key of the dictionary.
    Scaled(&'static str, [f64; 2]),
}

/// Why an image stops the lowering.
#[derive(Clone)]
enum Why {
    Image(String),
    /// The limit of the document. Which image meets it depends on the threads, so none is named.
    Limit,
}

impl From<String> for Why {
    fn from(why: String) -> Why {
        Why::Image(why)
    }
}

impl From<&str> for Why {
    fn from(why: &str) -> Why {
        Why::Image(why.into())
    }
}

/// An image to write.
#[derive(Debug)]
struct Converted {
    id: ObjId,
    encoded: Encoded,
    width: u32,
    height: u32,
    space: Option<Space>,
    decode: Range,
    /// More than 8 bits became 8.
    lost: bool,
}

/// The images to write, in the order of the objects.
#[derive(Default)]
pub(crate) struct Plan(Vec<Converted>);

/// How the other objects name an image.
#[derive(Clone, Copy, Default)]
struct Named {
    /// The `/SMask` of an image.
    mask: bool,
    other: bool,
}

/// Decodes and encodes the images `ids` (each with the name of its feature, for the refusal). The
/// document does not change.
pub(crate) fn plan(
    doc: &Document,
    ids: &BTreeMap<ObjId, String>,
    limits: &Limits,
    threads: usize,
) -> Result<Plan, Error> {
    if ids.is_empty() {
        return Ok(Plan::default());
    }
    let named = named(doc, ids)?;
    let items: Vec<(ObjId, Named)> = ids
        .keys()
        .map(|id| (*id, named.get(id).copied().unwrap_or_default()))
        .collect();
    let room = Room::default();
    let work = AtomicU64::new(0);
    let images = each(
        &items,
        threads,
        || Reader::new(doc, limits),
        |reader, (id, named)| {
            reader
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|reader| reader.convert(*id, *named, &room, &work))
                .map_err(|why| (*id, why))
        },
    )
    .map_err(|(id, why)| match why {
        Why::Image(why) => {
            let what = ids.get(&id).map_or("an image", String::as_str);
            let mut error = Error::unconvertible(what, &why);
            error.object = Some(id);
            error
        }
        Why::Limit => Error::new(
            LOWER,
            format!(
                "the images cannot be converted: limit image_work: need more than {IMAGE_WORK} \
                 bytes of samples in the document"
            ),
        ),
    })?;
    Ok(Plan(images))
}

/// What names the images `ids` of JPEG 2000 data without `/ColorSpace`: only their space depends
/// on it, so without such an image nothing is walked.
fn named(doc: &Document, ids: &BTreeMap<ObjId, String>) -> Result<BTreeMap<ObjId, Named>, Error> {
    let mut bare = BTreeSet::new();
    for id in ids.keys() {
        if let Some(parsed) = doc.get(*id)?
            && let Body::Stream(stream) = &parsed.body
            && !stream.dict.contains_key(b"ColorSpace")
            && !stream.dict.contains_key(b"CS")
        {
            bare.insert(*id);
        }
    }
    let mut out: BTreeMap<ObjId, Named> = BTreeMap::new();
    if bare.is_empty() {
        return Ok(out);
    }
    let mut other = |id: ObjId| {
        if bare.contains(&id) {
            out.entry(id).or_default().other = true;
        }
    };
    let mut masks = Vec::new();
    for id in live(doc) {
        let Some(parsed) = doc.get(id)? else {
            continue;
        };
        match &parsed.body {
            Body::Object(object) => refs(object, &mut other),
            Body::Stream(stream) => {
                for (key, value) in stream.dict.iter() {
                    match value {
                        Object::Ref(id) if key.as_bytes() == b"SMask" => masks.push(*id),
                        value => refs(value, &mut other),
                    }
                }
            }
        }
    }
    for id in masks {
        if bare.contains(&id) {
            out.entry(id).or_default().mask = true;
        }
    }
    Ok(out)
}

fn refs(object: &Object, found: &mut impl FnMut(ObjId)) {
    match object {
        Object::Ref(id) => found(*id),
        Object::Array(items) => items.iter().for_each(|item| refs(item, found)),
        Object::Dict(dict) => dict.iter().for_each(|(_, value)| refs(value, found)),
        _ => {}
    }
}

/// A note of the decoder that leaves the samples whole: other data than the dictionary says, read
/// by its rows. Any other one is damage.
fn harmless(note: &str) -> bool {
    note.contains("size is not as in the dictionary")
        || note.starts_with("data is more than W·H")
        || note.starts_with("FlateDecode: incomplete adler32")
        || note.starts_with("pdf.gs_reading:")
        // Garbage in `/JBIG2Globals` is passed over, as gs does (`K26` of `ifpdf-image`); a segment
        // that needs a missing one has its own note.
        || note.starts_with("JBIG2: /JBIG2Globals")
}

/// What the JPEG 2000 decoder says of a file whose samples it reads whole: it corrected the number
/// of tile-parts of a tile (`TPsot` equal to `TNsot`), read or passed over a box of the colour
/// description that lies outside `jp2h`. The renderer draws the same samples, gs says nothing.
const WHOLE: [&str; 3] = [
    "Non conformant codestream TPsot==TNsot",
    "Found a misplaced '",
    "JPEG2000 Header box not read yet, '",
];

fn is_whole(message: &str) -> bool {
    WHOLE.iter().any(|text| message.contains(text))
}

/// [`WHOLE`] is all the decoder says: `ifpdf-image` passes on the first message alone, a
/// second one may be damage. Data under another filter too are not looked at.
fn only_whole(value: &ifpdf_model::Value, indexed: bool) -> bool {
    let Some(stream) = value.stream() else {
        return false;
    };
    let sole = match stream.dict.get(b"Filter") {
        Some(Object::Name(_)) => true,
        Some(Object::Array(items)) => items.len() == 1,
        _ => false,
    };
    let limits = ifpdf_jpx::Limits::default();
    let options = ifpdf_jpx::Options {
        raw_palette: indexed,
        strict: true,
    };
    sole && ifpdf_jpx::decode(&stream.data, &limits, &options).is_ok_and(|decoded| {
        decoded.warning_count == decoded.warnings.len() as u64
            && decoded.warnings.iter().all(|w| is_whole(w))
    })
}

/// One thread's reader.
struct Reader<'d> {
    doc: &'d Document,
    interpreter: Interpreter<'d>,
    page: Page<'d>,
}

impl<'d> Reader<'d> {
    fn new(doc: &'d Document, limits: &Limits) -> Result<Reader<'d>, Why> {
        let page = (1..=doc.page_count())
            .find_map(|number| doc.page(number)?.ok())
            .ok_or("the document has no page")?;
        let options = ifpdf_content::Options {
            limits: limits.content,
            ..ifpdf_content::Options::default()
        };
        let interpreter = Interpreter::new(doc, options)
            .map_err(|error| error.to_string())?
            .value;
        Ok(Reader {
            doc,
            interpreter,
            page,
        })
    }

    fn convert(
        &self,
        id: ObjId,
        named: Named,
        room: &Room,
        spent: &AtomicU64,
    ) -> Result<Converted, Why> {
        let value = self
            .doc
            .value(id)
            .map_err(|error| error.to_string())?
            .ok_or("the object is missing")?;
        let size = value.stream().map_or(0, |stream| stream.data.len() as u64);
        let image = self.interpreter.image(&self.page, &value)?;
        let limits = ifpdf_image::Limits::default();
        let budget = limits.image_bytes.saturating_mul(4);
        let mut work = Work::new(usize::try_from(budget).unwrap_or(usize::MAX));
        let mut opened = ifpdf_image::open(self.doc, &image, None, &limits, &mut work)
            .map_err(|error| error.to_string())?;
        let layout = opened.layout();
        let indexed = matches!(image.space.as_deref(), Some(ColorSpace::Indexed { .. }));
        // The input of the codec: `open` has read it and holds it.
        let input = budget.saturating_sub(work.left() as u64);
        let again = if indexed && layout.codec == Codec::Jpx {
            self.again(&value, input)?
        } else {
            0
        };
        let bytes = (layout.row_bytes as u64)
            .saturating_mul(u64::from(layout.height))
            .saturating_add(layout.codec_memory)
            .saturating_add(input)
            .saturating_add(again);
        let beyond = bytes.saturating_sub(size.saturating_mul(FREE));
        let need = spent
            .fetch_add(beyond, Ordering::Relaxed)
            .saturating_add(beyond);
        if need > IMAGE_WORK {
            return Err(Why::Limit);
        }
        let taken = room.take(bytes);
        let lost = layout.bits == 16;
        if lost && indexed {
            return Err("its /Indexed samples have more than 8 bits".into());
        }
        let shape = Shape {
            width: layout.width,
            height: layout.height,
            components: layout.components,
            bits: if lost { 8 } else { layout.bits },
            rgb: false,
        };
        if image.masks.color_key && !layout.stencil {
            let numbers = self.key(&value)?;
            let written = ColorKey::new(
                &numbers,
                shape.bits,
                usize::from(shape.components),
                indexed,
                false,
            )
            .map_err(|error| error.to_string())?;
            if lost || written.as_ref() != opened.color_key() {
                return Err(KEY.into());
            }
        }
        let bare = layout.jpx.is_some() && image.space.is_none() && !layout.stencil;
        let space = if bare {
            Some(space(&layout, named)?)
        } else {
            None
        };
        let decode = if bare {
            Range::Drop
        } else if indexed && layout.codec == Codec::Jpx {
            self.scaled(&value, layout.bits, again, &mut work)?
        } else {
            Range::Keep
        };
        let encode = if ccitt_fits(&shape).is_ok() {
            Encode::Ccitt
        } else {
            Encode::Flate
        };
        let mut encoder =
            Encoder::new(&encode, &shape, &limits).map_err(|error| error.to_string())?;
        let mut eight = Vec::new();
        let mut failed = None;
        let notes = opened
            .rows(&mut work, |_, row| {
                let row = if lost {
                    round(row, &mut eight);
                    eight.as_slice()
                } else {
                    row
                };
                match encoder.push(row) {
                    Ok(()) => Flow::Continue,
                    Err(error) => {
                        failed = Some(error);
                        Flow::Stop
                    }
                }
            })
            .map_err(|error| error.to_string())?;
        if let Some(error) = failed {
            return Err(error.to_string().into());
        }
        let drawn = notes.drawn.iter().map(|note| &note.text);
        let damage = notes.not_ready.iter().chain(&notes.repairs).chain(drawn);
        let warned = notes.warnings.iter().filter(|note| !harmless(note));
        if let Some(note) = damage.chain(warned).next()
            && !(is_whole(note) && only_whole(&value, indexed))
        {
            return Err(format!("its data are damaged: {note}").into());
        }
        let encoded = encoder.finish().map_err(|error| error.to_string())?;
        drop(taken);
        Ok(Converted {
            id,
            encoded,
            width: layout.width,
            height: layout.height,
            space,
            decode,
            lost,
        })
    }

    /// The numbers of the colour key `/Mask`.
    fn key(&self, value: &ifpdf_model::Value) -> Result<Vec<f64>, String> {
        self.array(value, b"Mask")?.ok_or_else(|| KEY.into())
    }

    /// The `/Decode` of `/Indexed` JPEG 2000 data. Data of 3, 5, 6 or 7 bits are read as `bits` = 8
    /// with their indices as they are, and `/Decode` maps the highest sample of the depth (ISO
    /// 32000-2, 8.9.5.2): the pair is stretched, so that each index stays.
    fn scaled(
        &self,
        value: &ifpdf_model::Value,
        bits: u8,
        again: u64,
        work: &mut Work,
    ) -> Result<Range, String> {
        let Some(key) = decode_key(value) else {
            return Ok(Range::Keep);
        };
        let written = self.array(value, key.as_bytes())?;
        let Some([low, high, ..]) = written.as_deref() else {
            return Ok(Range::Keep);
        };
        let precision = self.precision(value, again, work)?;
        if precision >= bits {
            return Ok(Range::Keep);
        }
        let full = |bits: u8| f64::from((1u32 << bits) - 1);
        let high = low + (high - low) * full(bits) / full(precision);
        Ok(Range::Scaled(key, [*low, high]))
    }

    /// The bytes [`Reader::precision`] may decode, the output of every filter counted, for data of
    /// `input` bytes: none without `/Decode` or where the stream is the data itself. Four times the
    /// data covers the text filters (ASCIIHex doubles) and a predictor.
    fn again(&self, value: &ifpdf_model::Value, input: u64) -> Result<u64, String> {
        let filter = value.dict().and_then(|dict| dict.get(b"Filter"));
        let filter = resolve(self.doc, filter).map_err(|error| error.to_string())?;
        let sole = !matches!(filter, Some(Object::Array(items)) if items.len() > 1);
        Ok(if sole || decode_key(value).is_none() {
            0
        } else {
            input.saturating_mul(4).saturating_add(1 << 16)
        })
    }

    /// The bits of a sample of JPEG 2000 data, by their header. Data under another filter too are
    /// decoded a second time, since `ifpdf-image` does not hand out what it read: at most `again`
    /// bytes, taken from `work` before. `read_header` takes whole data only, no beginning of it.
    fn precision(
        &self,
        value: &ifpdf_model::Value,
        again: u64,
        work: &mut Work,
    ) -> Result<u8, String> {
        let stream = value.stream().ok_or("the object is no stream")?;
        let mut decoded = Vec::new();
        let data: &[u8] = if again == 0 {
            &stream.data
        } else {
            let limit = usize::try_from(again).unwrap_or(usize::MAX);
            let left = work.left().checked_sub(limit);
            *work = Work::new(left.ok_or("limit image_work")?);
            self.doc
                .decode(stream, limit, &mut Work::new(limit), |bytes| {
                    decoded.extend_from_slice(bytes);
                })
                .map_err(|error| error.to_string())?;
            &decoded
        };
        let header = ifpdf_jpx::read_header(data, &ifpdf_jpx::Limits::default())
            .map_err(|error| error.message)?;
        let first = header
            .components
            .first()
            .ok_or("its data have no samples")?;
        Ok(first.precision)
    }

    /// The numbers of an array of the dictionary; `None`: it is no array of numbers.
    fn array(&self, value: &ifpdf_model::Value, key: &[u8]) -> Result<Option<Vec<f64>>, String> {
        let read =
            |object: Option<&Object>| resolve(self.doc, object).map_err(|error| error.to_string());
        let Some(Object::Array(items)) = read(value.dict().and_then(|dict| dict.get(key)))? else {
            return Ok(None);
        };
        items
            .iter()
            .map(|item| {
                Ok(match read(Some(item))? {
                    Some(Object::Int(number)) => Some(number as f64),
                    Some(Object::Real(number)) => Some(number.value()),
                    _ => None,
                })
            })
            .collect()
    }
}

/// The key of `/Decode` in the dictionary.
fn decode_key(value: &ifpdf_model::Value) -> Option<&'static str> {
    let dict = value.dict()?;
    ["Decode", "D"]
        .into_iter()
        .find(|key| dict.contains_key(key.as_bytes()))
}

/// The space written to a JPEG 2000 image without `/ColorSpace`. A soft mask is DeviceGray, the
/// only space ISO 32000-2, Table 143 allows.
fn space(layout: &Layout, named: Named) -> Result<Space, String> {
    let color = layout.jpx.as_ref().unwrap_or(&JpxColor::Gray);
    if !named.mask {
        return Ok(Space::of(color, layout.components));
    }
    if layout.components != 1 {
        return Err(format!(
            "a soft mask (/SMask) of {} components",
            layout.components
        ));
    }
    if named.other && *color != JpxColor::Gray {
        return Err("it is a soft mask (/SMask) and is used as an image too".into());
    }
    Ok(Space::Device("DeviceGray"))
}

/// A row of 16 bits as 8 bits: the nearest sample, round(v/257).
fn round(row: &[u8], out: &mut Vec<u8>) {
    out.clear();
    let (pairs, _) = row.as_chunks::<2>();
    out.extend(pairs.iter().map(|pair| {
        let value = u32::from(u16::from_be_bytes(*pair));
        ((value + 128) / 257) as u8
    }));
}

impl Plan {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    /// The images whose samples lost their depth: how many, and the first.
    pub(crate) fn lost(&self) -> Option<(usize, ObjId)> {
        let mut lost = self.0.iter().filter(|image| image.lost);
        let first = lost.next()?;
        Some((1 + lost.count(), first.id))
    }

    /// Writes the images: the data and the keys that describe them; every other key as it stands
    /// in the transaction.
    pub(crate) fn commit(self, edit: &mut PageEdit<'_>) -> Result<(), ifpdf_model::Error> {
        // One object for each profile of the document.
        let mut profiles: Vec<(Arc<[u8]>, ObjId)> = Vec::new();
        for image in self.0 {
            let space = match &image.space {
                None => None,
                Some(Space::Device(name)) => Some(Object::Name(Name::new(*name))),
                Some(Space::Lab(range)) => Some(lab(range)?),
                Some(Space::Profile { bytes, n }) => {
                    let known = profiles.iter().find(|(known, _)| known == bytes);
                    let id = match known {
                        Some((_, id)) => *id,
                        None => {
                            let id = edit.batch().add(profile(bytes, *n)?)?;
                            profiles.push((bytes.clone(), id));
                            id
                        }
                    };
                    Some(Object::Array(vec![
                        Object::Name(Name::new("ICCBased")),
                        Object::Ref(id),
                    ]))
                }
            };
            let id = image.id;
            // As it stands in the transaction: an earlier step may have changed other keys.
            let held = edit.batch().get(id)?;
            let Some(Body::Stream(stream)) = held.as_deref().map(|parsed| &parsed.body) else {
                let mut error = ifpdf_model::Error::new(
                    ifpdf_model::ErrorKind::Malformed,
                    "an image to convert is no stream",
                );
                error.object = Some(id);
                return Err(error);
            };
            let mut dict = stream.dict.clone();
            let mut set = |key: &str, value: Option<Object>| match value {
                Some(value) => {
                    dict.insert(Name::new(key), value);
                }
                None => {
                    dict.remove(key.as_bytes());
                }
            };
            set("Width", Some(Object::Int(i64::from(image.width))));
            set("Height", Some(Object::Int(i64::from(image.height))));
            set(
                "BitsPerComponent",
                Some(Object::Int(i64::from(image.encoded.bits))),
            );
            set("Filter", image.encoded.filter.map(Object::Name));
            set("DecodeParms", image.encoded.parms.map(Object::Dict));
            set("DL", None);
            set("SMaskInData", None);
            match image.decode {
                Range::Keep => {}
                Range::Drop => {
                    set("Decode", None);
                    set("D", None);
                }
                Range::Scaled(key, pair) => set(key, Some(numbers(pair)?)),
            }
            if let Some(space) = space {
                set("ColorSpace", Some(space));
            }
            let bytes = Bytes::from(image.encoded.data);
            let data = StreamData::Encoded(bytes.slice(0..bytes.len()));
            edit.batch().put(id, Put::Stream { dict, data })?;
        }
        Ok(())
    }
}

fn numbers(values: impl IntoIterator<Item = impl Into<f64>>) -> Result<Object, ifpdf_model::Error> {
    let real = |value| Ok(Object::Real(Real::new(value)?));
    Ok(Object::Array(
        values
            .into_iter()
            .map(Into::into)
            .map(real)
            .collect::<Result<_, ifpdf_model::Error>>()?,
    ))
}

/// `/Lab` of the white point D50 of the data (ISO 32000-2, 7.4.9).
fn lab(range: &[f32; 4]) -> Result<Object, ifpdf_model::Error> {
    let white = [0.9642, 1.0, 0.8249].map(|value| Ok(Object::Real(Real::new(value)?)));
    let white = white
        .into_iter()
        .collect::<Result<Vec<_>, ifpdf_model::Error>>()?;
    let mut dict = Dict::default();
    dict.insert(Name::new("WhitePoint"), Object::Array(white));
    dict.insert(Name::new("Range"), numbers(*range)?);
    Ok(Object::Array(vec![
        Object::Name(Name::new("Lab")),
        Object::Dict(dict),
    ]))
}

/// The profile stream of `/ICCBased`. The range of a Lab profile is written: the default one is
/// 0 to 1 (ISO 32000-2, Table 65).
fn profile(bytes: &[u8], n: u8) -> Result<Put, ifpdf_model::Error> {
    let mut dict = Dict::default();
    dict.insert(Name::new("N"), Object::Int(i64::from(n)));
    if bytes.get(16..20) == Some(b"Lab ") {
        let range = ifpdf_content::LAB_RANGE;
        dict.insert(
            Name::new("Range"),
            numbers(range.iter().flat_map(|(low, high)| [*low, *high]))?,
        );
    }
    Ok(Put::Stream {
        dict,
        data: StreamData::Plain(Bytes::from(bytes.to_vec())),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ifpdf_cos::testing::{Builder, Row};

    /// 16 MiB of zeros in a box after the codestream, under 2 KiB in the file. The precision of
    /// `/Decode` reads the data a second time, and the document counts it: where one reading fits
    /// in what is left and two do not, the image without `/Decode` passes and the other does not.
    /// One reading is twice the data, what the filters give and what the decoder holds of it
    /// ([`ifpdf_jpx::working_memory`]); the second adds four times the data.
    #[test]
    fn data_decoded_twice_are_counted_twice() {
        const BOX: u64 = 16 << 20;
        let mut data = include_bytes!("../tests/fixtures/index3.jp2").to_vec();
        data.extend_from_slice(&u32::try_from(BOX).unwrap().to_be_bytes());
        data.extend_from_slice(b"free");
        data.resize(data.len() + BOX as usize - 8, 0);
        let columns = data.len();
        let shape = Shape {
            width: u32::try_from(columns).unwrap(),
            height: 1,
            components: 1,
            bits: 8,
            rgb: false,
        };
        let limits = ifpdf_image::Limits::default();
        let mut encoder = Encoder::new(&Encode::Flate, &shape, &limits).unwrap();
        encoder.push(&data).unwrap();
        // The deflate of zeros is a run itself: a length byte 257 − n and the value (ISO 32000-2,
        // 7.4.5).
        let mut packed = Vec::new();
        for run in encoder.finish().unwrap().data.chunk_by(|a, b| a == b) {
            for part in run.chunks(128) {
                match part {
                    [one] => packed.extend([0, *one]),
                    [value, ..] => packed.extend([(257 - part.len()) as u8, *value]),
                    [] => {}
                }
            }
        }
        packed.push(128);
        assert!(packed.len() < 2048, "{}", packed.len());
        let convert = |decode: &str| {
            let mut builder = Builder::new("1.7");
            let mut rows = vec![(0, Row::Free(65535))];
            let mut image = format!(
                "<< /Type /XObject /Subtype /Image /Width 16 /Height 16 /ColorSpace [/Indexed \
                 /DeviceGray 7 <0123456789abcdef>] /Filter [/RunLengthDecode /FlateDecode /JPXDecode] \
                 /DecodeParms [null << /Predictor 15 /Columns {columns} >> null] {decode} /Length {} >>\nstream\n",
                packed.len()
            )
            .into_bytes();
            image.extend_from_slice(&packed);
            image.extend_from_slice(b"\nendstream");
            let page = b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>";
            let objects: [&[u8]; 4] = [
                b"<< /Type /Catalog /Pages 2 0 R >>",
                b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
                page,
                &image,
            ];
            for (number, body) in (1..).zip(objects) {
                rows.push((number, Row::At(builder.obj(number, 0, body), 0)));
            }
            let xref = builder.table(&rows, "/Size 5 /Root 1 0 R");
            builder.startxref(xref);
            let doc = Document::open(Bytes::from(builder.0), &ifpdf_model::Limits::default());
            let doc = doc.unwrap();
            let reader = Reader::new(&doc, &Limits::for_ppi(72)).map_err(|_| "reader");
            let spent = AtomicU64::new(IMAGE_WORK - BOX * 3);
            let id = ObjId::new(4, 0);
            let room = Room::default();
            reader
                .unwrap()
                .convert(id, Named::default(), &room, &spent)
                .map(|image| image.width)
                .map_err(|why| match why {
                    Why::Image(why) => why,
                    Why::Limit => "limit".into(),
                })
        };
        assert_eq!(convert(""), Ok(16));
        assert_eq!(convert("/Decode [0 7]"), Err("limit".into()));
    }

    /// The spaces no fixture of `ifpdf-jpx` gives.
    #[test]
    fn a_space_of_the_data_becomes_its_object() {
        let device = |name| Space::Device(name);
        assert_eq!(Space::of(&JpxColor::Gray, 1), device("DeviceGray"));
        assert_eq!(Space::of(&JpxColor::Rgb, 3), device("DeviceRGB"));
        // ICC.1, 7.2.6: the data colour space is the bytes 16 to 19 of a profile.
        for (color, n) in [
            (JpxColor::RommRgb, 3),
            (
                JpxColor::Icc(ifpdf_color::builtin_gray_profile().to_vec()),
                1,
            ),
        ] {
            let Space::Profile { bytes, n: written } = Space::of(&color, n) else {
                panic!("{color:?}");
            };
            let data: &[u8] = if n == 3 { b"RGB " } else { b"GRAY" };
            assert_eq!((bytes.get(16..20), written), (Some(data), n));
            if let JpxColor::Icc(own) = &color {
                assert_eq!(&*bytes, own.as_slice());
            }
        }
    }
}
