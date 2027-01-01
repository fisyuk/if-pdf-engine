//! Images: `JPXDecode` and 16 bits per component below PDF 1.5, `JBIG2Decode` below 1.4. Every
//! image is written with the samples the renderer reads ([`ifpdf_image::Opened::rows`]), without
//! loss but for a depth above 8 bits: the preparation ([`plan`]) decodes on every core and
//! refuses, [`Plan::commit`] edits the dictionaries as they stand in the transaction, key by key.
//! The opacity of JPEG 2000 data becomes a new `/SMask` from PDF 1.4 on.
//!
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_content::{ColorSpace, Flow, Image, Interpreter};
use ifpdf_image::encode::{Encode, Encoded, Encoder, Shape, ccitt_fits};
use ifpdf_image::{Codec, ColorKey, JpxColor, Layout, Opacity, Opened, smask};
use ifpdf_model::filter::Work;
use ifpdf_model::{
    Body, Bytes, Dict, Document, Name, ObjId, Object, Page, PageEdit, Put, Real, StreamData,
};

use crate::Limits;
use crate::census::live;
use crate::error::Error;
use crate::held::{Held, held};
use crate::inflated::{self, FREE, Inflated, chained};
use crate::pool::{Room, each};

/// The bytes the header of an ICC profile may take when an image is opened. With fewer left it is
/// passed over without an error (`ifpdf_image::Opened::settle`), so a reading that ends with less is
/// taken for one that spent its budget.
const HEADER: usize = 4 << 20;

/// Why the image cannot be converted, by its dictionary alone; the census reports it. `depth`: the
/// depth changes (16 bits, no JPEG 2000).
pub(crate) fn blocked(
    doc: &Document,
    dict: &Dict,
    depth: bool,
) -> Result<Option<&'static str>, Error> {
    if dict.contains_key(b"F") {
        return Ok(Some("its data are in an external file"));
    }
    if depth
        && held(doc, dict.get(b"Mask"))?
            .is_some_and(|mask| matches!(mask.object(), Some(Object::Array(_))))
    {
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
    /// The budget of its reading was spent: with a larger one it may be read.
    Spent(String),
    /// The limit of the document.
    Limit(inflated::Over),
}

/// An error at the opening of an image.
fn unopened(error: ifpdf_image::Error) -> Why {
    let text = error.to_string();
    match error {
        ifpdf_image::Error::Limit {
            what: "image_work", ..
        } => Why::Spent(text),
        _ => Why::Image(text),
    }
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

/// What the opacity in JPEG 2000 data (`/SMaskInData`) asks for.
enum InData<'a> {
    /// Nothing: none in the data, or the `/SMask` beside it acts.
    No,
    /// It goes into a new `/SMask`.
    Mask {
        opened: Box<Opened<'a>>,
        matte: Option<Vec<f64>>,
    },
    /// The target has no `/SMask`.
    Lost,
}

/// An image opened, before its samples are decoded.
struct Read<'a> {
    opened: Opened<'a>,
    /// `/SMaskInData`.
    coded: i64,
    in_data: InData<'a>,
    drawn: Vec<String>,
    work: Work,
    /// The second decode, of the opacity, has a work of its own.
    second: Work,
}

/// The `/SMask` to write for the opacity of the data.
#[derive(Debug)]
struct Soft {
    encoded: Encoded,
    interpolate: bool,
    matte: Option<Vec<f64>>,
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
    soft: Option<Soft>,
    /// More than 8 bits became 8.
    lost: bool,
    /// The opacity of its data is not written.
    opaque: bool,
    /// The kinds outside the standard that are read as gs draws them.
    drawn: Vec<String>,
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
/// document does not change. `soft`: the target has `/SMask`.
pub(crate) fn plan(
    doc: &Document,
    ids: &BTreeMap<ObjId, String>,
    soft: bool,
    limits: &Limits,
    threads: usize,
    inflated: &Inflated,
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
    let images = each(
        &items,
        threads,
        || Reader::new(doc, limits, soft),
        |reader, (id, named)| {
            reader
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|reader| reader.convert(*id, *named, &room, inflated))
                .map_err(|why| (*id, why))
        },
    )
    .map_err(|(id, why)| match why {
        Why::Image(why) | Why::Spent(why) => {
            let what = ids.get(&id).map_or("an image", String::as_str);
            let mut error = Error::unconvertible(what, &why);
            error.object = Some(id);
            error
        }
        Why::Limit(over) => over.error("the images cannot be converted"),
    })?;
    Ok(Plan(images))
}

/// What names the images `ids` of JPEG 2000 data without `/ColorSpace` or with `/SMaskInData`: only
/// their space and their opacity depend on it, so without such an image nothing is walked.
fn named(doc: &Document, ids: &BTreeMap<ObjId, String>) -> Result<BTreeMap<ObjId, Named>, Error> {
    let mut bare = BTreeSet::new();
    for id in ids.keys() {
        if let Some(parsed) = doc.get(*id)?
            && let Body::Stream(stream) = &parsed.body
            && (stream.dict.contains_key(b"SMaskInData")
                || !stream.dict.contains_key(b"ColorSpace") && !stream.dict.contains_key(b"CS"))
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
        || is_whole(note)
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

/// One thread's reader.
struct Reader<'d> {
    doc: &'d Document,
    interpreter: Interpreter<'d>,
    page: Page<'d>,
    /// The target has `/SMask`.
    soft: bool,
}

impl<'d> Reader<'d> {
    fn new(doc: &'d Document, limits: &Limits, soft: bool) -> Result<Reader<'d>, Why> {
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
            soft,
        })
    }

    /// The opacity in the data of `image`, read as the renderer reads it. `drawn`: the text of an
    /// image that has none.
    fn in_data<'a>(
        &'a self,
        image: &'a Image,
        named: Named,
        limits: &ifpdf_image::Limits,
        work: &mut Work,
        drawn: &mut Vec<String>,
    ) -> Result<InData<'a>, Why> {
        let value = smask::in_data(self.doc, image).map_err(|error| error.to_string())?;
        if value == 0 || image.masks.stencil || smask::is_stream(self.doc, image) {
            return Ok(InData::No);
        }
        let opened = match ifpdf_image::opacity(self.doc, image, limits, work) {
            Ok(Opacity::Channel(opened)) => opened,
            Ok(Opacity::Absent(text)) => {
                drawn.push(text);
                return Ok(InData::No);
            }
            Err(ifpdf_image::Error::NotReady(_)) if !self.soft => return Ok(InData::Lost),
            Err(ifpdf_image::Error::NotReady(kind)) => {
                return Err(format!("its opacity (/SMaskInData): {kind}").into());
            }
            Err(error) => return Err(unopened(error)),
        };
        if !self.soft {
            return Ok(InData::Lost);
        }
        // ISO 32000-2, Table 143: a soft-mask image has no opacity of its own.
        if named.mask {
            return Err("it is a soft mask (/SMask) with an opacity in its data".into());
        }
        let matte = match image.space.as_deref() {
            // The colour table is multiplied, not the index (ISO 32000-2, 11.6.5.2): the matte is
            // what its byte 0 stands for.
            Some(ColorSpace::Indexed { base, .. }) if value == 2 => {
                let default = ifpdf_image::default_decode(self.doc, base, work)
                    .ok()
                    .filter(|default| !default.asks())
                    .ok_or_else(|| {
                        let text = "its /Indexed colours are multiplied by the opacity \
                                    (/SMaskInData 2) and the range of their base is not known";
                        if work.left() < HEADER {
                            Why::Spent(text.into())
                        } else {
                            Why::Image(text.into())
                        }
                    })?;
                let lows = default.pairs().iter().map(|&(low, _)| f64::from(low));
                Some(lows.collect())
            }
            _ => None,
        };
        Ok(InData::Mask { opened, matte })
    }

    /// Opens an image and the opacity in its data, each with at most `budget` bytes of work.
    fn read<'a>(
        &'a self,
        image: &'a Image,
        named: Named,
        limits: &ifpdf_image::Limits,
        budget: usize,
    ) -> Result<Read<'a>, Why> {
        let mut work = Work::new(budget);
        let opened =
            ifpdf_image::open(self.doc, image, None, limits, &mut work).map_err(unopened)?;
        let mut second = Work::new(budget);
        let mut drawn: Vec<String> = image.drawn_repairs().map(str::to_owned).collect();
        let coded = smask::in_data(self.doc, image).map_err(|error| error.to_string())?;
        let in_data = self.in_data(image, named, limits, &mut second, &mut drawn)?;
        Ok(Read {
            opened,
            coded,
            in_data,
            drawn,
            work,
            second,
        })
    }

    fn convert(
        &self,
        id: ObjId,
        named: Named,
        room: &Room,
        inflated: &Inflated,
    ) -> Result<Converted, Why> {
        let value = self
            .doc
            .value(id)
            .map_err(|error| error.to_string())?
            .ok_or("the object is missing")?;
        let stream = value.stream();
        let size = stream.map_or(0, |stream| stream.data.len() as u64);
        let image = self.interpreter.image(&self.page, &value)?;
        let limits = ifpdf_image::Limits::default();
        let budget = limits.image_bytes.saturating_mul(4);
        let whole = |bytes: u64| usize::try_from(bytes).unwrap_or(usize::MAX);
        let (read, given, taken) = room.read(
            size,
            budget,
            |budget| self.read(&image, named, &limits, whole(budget)),
            |read| match read {
                Ok(read) => read.work.left().min(read.second.left()) < HEADER,
                Err(why) => matches!(why, Why::Spent(_)),
            },
        );
        let Read {
            mut opened,
            coded,
            mut in_data,
            mut drawn,
            mut work,
            mut second,
        } = read?;
        // The samples have the rest of the whole budget.
        for work in [&mut work, &mut second] {
            *work = Work::new(whole(budget - given).saturating_add(work.left()));
        }
        // The samples the renderer reads: the new `/SMask` needs no `/Matte` then. No effect over
        // `/Indexed`.
        if coded == 2 && matches!(in_data, InData::Mask { .. }) {
            opened = opened.divided_by_opacity();
        }
        let layout = opened.layout();
        let indexed = matches!(image.space.as_deref(), Some(ColorSpace::Indexed { .. }));
        // With the input of the codec: `open` has read it and holds it.
        let held = |layout: &Layout, work: &Work| {
            (layout.row_bytes as u64)
                .saturating_mul(u64::from(layout.height))
                .saturating_add(layout.codec_memory)
                .saturating_add(budget.saturating_sub(work.left() as u64))
        };
        let mut bytes = held(&layout, &work);
        if let InData::Mask { opened, .. } = &in_data {
            bytes = bytes.saturating_add(held(&opened.layout(), &second));
        }
        let left = |work: &Work, second: &Work| (work.left() as u64, second.left() as u64);
        let before = left(&work, &second);
        let beyond = |bytes: u64| bytes.saturating_sub(size.saturating_mul(FREE));
        inflated.add(beyond(bytes)).map_err(Why::Limit)?;
        // The thread that has the whole room takes no more.
        let taken = taken.unwrap_or_else(|| room.take(bytes));
        let lost = layout.bits == 16;
        if lost && indexed {
            return Err("its /Indexed samples have more than 8 bits".into());
        }
        // An `/SMask` cancels the colour key (ISO 32000-2, 11.6.4.3).
        let masked = self.soft
            && coded != 0
            && (matches!(in_data, InData::Mask { .. }) || smask::is_stream(self.doc, &image));
        if image.masks.color_key && !layout.stencil && !masked {
            let numbers = self.key(&value)?;
            let written = ColorKey::new(
                &numbers,
                if lost { 8 } else { layout.bits },
                usize::from(layout.components),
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
            let precision = opened.jpx_precision().unwrap_or(layout.bits);
            self.scaled(&value, layout.bits, precision)?
        } else {
            Range::Keep
        };
        let (encoded, notes) = encode(&mut opened, &mut work, &limits)?;
        // A kind gs draws is no damage beside an opacity, whose kinds are of the same
        // reading.
        damaged(&notes, coded != 0)?;
        drawn.extend(notes.drawn.into_iter().map(|note| note.text));
        let mut deep = lost;
        let opaque = matches!(in_data, InData::Lost);
        let mut soft = None;
        if let InData::Mask { opened, matte } = &mut in_data {
            deep |= opened.layout().bits == 16;
            let (encoded, notes) = encode(opened, &mut second, &limits)?;
            damaged(&notes, true)?;
            drawn.extend(notes.drawn.into_iter().map(|note| note.text));
            soft = Some(Soft {
                encoded,
                interpolate: image.interpolate,
                matte: matte.take(),
            });
        }
        drop(taken);
        // What a chain of filters gave with the samples: a codec counts its pixels in the work, so
        // for another image it would count those of a scan.
        if stream.is_some_and(|stream| chained(self.doc, stream)) {
            let after = left(&work, &second);
            let given = before.0.saturating_sub(after.0) + before.1.saturating_sub(after.1);
            let more = beyond(bytes.saturating_add(given)) - beyond(bytes);
            inflated.add(more).map_err(Why::Limit)?;
        }
        // The two readings of the same data say the same of them.
        let mut seen = BTreeSet::new();
        drawn.retain(|text| seen.insert(text.clone()));
        Ok(Converted {
            id,
            encoded,
            width: layout.width,
            height: layout.height,
            space,
            decode,
            soft,
            lost: deep,
            opaque,
            drawn,
        })
    }

    /// The numbers of the colour key `/Mask`.
    fn key(&self, value: &ifpdf_model::Value) -> Result<Vec<f64>, String> {
        self.array(value, b"Mask")?.ok_or_else(|| KEY.into())
    }

    /// The `/Decode` of `/Indexed` JPEG 2000 data. Data of a `precision` of 3, 5, 6 or 7 bits are
    /// read as `bits` = 8 with their indices as they are, and `/Decode` maps the highest sample of
    /// the depth (ISO 32000-2, 8.9.5.2): the pair is stretched, so that each index stays.
    fn scaled(&self, value: &ifpdf_model::Value, bits: u8, precision: u8) -> Result<Range, String> {
        let Some(key) = decode_key(value) else {
            return Ok(Range::Keep);
        };
        let written = self.array(value, key.as_bytes())?;
        let Some([low, high, ..]) = written.as_deref() else {
            return Ok(Range::Keep);
        };
        if precision >= bits {
            return Ok(Range::Keep);
        }
        let full = |bits: u8| f64::from((1u32 << bits) - 1);
        let high = low + (high - low) * full(bits) / full(precision);
        Ok(Range::Scaled(key, [*low, high]))
    }

    /// The numbers of an array of the dictionary; `None`: it is no array of numbers.
    fn array(&self, value: &ifpdf_model::Value, key: &[u8]) -> Result<Option<Vec<f64>>, String> {
        let entry = value.dict().and_then(|dict| dict.get(key));
        let array = held(self.doc, entry).map_err(|error| error.to_string())?;
        let Some(Object::Array(items)) = array.as_ref().and_then(Held::object) else {
            return Ok(None);
        };
        items
            .iter()
            .map(|item| {
                let item = held(self.doc, Some(item)).map_err(|error| error.to_string())?;
                Ok(match item.as_ref().and_then(Held::object) {
                    Some(Object::Int(number)) => Some(*number as f64),
                    Some(Object::Real(number)) => Some(number.value()),
                    _ => None,
                })
            })
            .collect()
    }
}

/// The samples of an opened image under the filter written for them, those of 16 bits rounded to 8.
fn encode(
    opened: &mut Opened<'_>,
    work: &mut Work,
    limits: &ifpdf_image::Limits,
) -> Result<(Encoded, ifpdf_image::Notes), Why> {
    let layout = opened.layout();
    let lost = layout.bits == 16;
    let shape = Shape {
        width: layout.width,
        height: layout.height,
        components: layout.components,
        bits: if lost { 8 } else { layout.bits },
        rgb: false,
    };
    let filter = if ccitt_fits(&shape).is_ok() {
        Encode::Ccitt
    } else {
        Encode::Flate
    };
    let mut encoder = Encoder::new(&filter, &shape, limits).map_err(|error| error.to_string())?;
    let mut eight = Vec::new();
    let mut failed = None;
    let notes = opened
        .rows(work, |_, row| {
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
    let encoded = encoder.finish().map_err(|error| error.to_string())?;
    Ok((encoded, notes))
}

/// Refuses damaged data by the notes of their decode; `drawn`: a kind gs draws is none.
fn damaged(notes: &ifpdf_image::Notes, drawn: bool) -> Result<(), Why> {
    let kinds = notes.drawn.iter().map(|note| &note.text);
    let damage = notes.not_ready.iter().chain(&notes.repairs);
    let damage = damage.chain(kinds.filter(|_| !drawn));
    let warned = notes.warnings.iter().filter(|note| !harmless(note));
    match damage.chain(warned).next() {
        Some(note) => Err(format!("its data are damaged: {note}").into()),
        None => Ok(()),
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

    /// The images whose opacity is not written: how many, and the first.
    pub(crate) fn opaque(&self) -> Option<(usize, ObjId)> {
        let mut opaque = self.0.iter().filter(|image| image.opaque);
        let first = opaque.next()?;
        Some((1 + opaque.count(), first.id))
    }

    /// The images with kinds outside the standard, read as gs draws them.
    pub(crate) fn drawn(&self) -> impl Iterator<Item = (ObjId, String)> {
        let images = self.0.iter().filter(|image| !image.drawn.is_empty());
        images.map(|image| (image.id, image.drawn.join("; ")))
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
            let soft = match image.soft {
                Some(soft) => Some(edit.batch().add(soft_mask(
                    soft,
                    image.width,
                    image.height,
                )?)?),
                None => None,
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
            // An abbreviation beside its full name is the one gs takes.
            for short in ["W", "H", "BPC", "DP"] {
                set(short, None);
            }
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
            if let Some(soft) = soft {
                set("SMask", Some(Object::Ref(soft)));
            }
            let bytes = Bytes::from(image.encoded.data);
            let data = StreamData::Encoded(bytes.slice(0..bytes.len()));
            edit.batch().put(id, Put::Stream { dict, data })?;
        }
        Ok(())
    }
}

/// The soft-mask image (ISO 32000-2, Tables 143, 144) of the opacity of an image of `width` ×
/// `height`.
fn soft_mask(soft: Soft, width: u32, height: u32) -> Result<Put, ifpdf_model::Error> {
    let name = |name: &str| Object::Name(Name::new(name));
    let mut dict = Dict::default();
    dict.insert(Name::new("Type"), name("XObject"));
    dict.insert(Name::new("Subtype"), name("Image"));
    dict.insert(Name::new("Width"), Object::Int(i64::from(width)));
    dict.insert(Name::new("Height"), Object::Int(i64::from(height)));
    dict.insert(Name::new("ColorSpace"), name("DeviceGray"));
    let bits = Object::Int(i64::from(soft.encoded.bits));
    dict.insert(Name::new("BitsPerComponent"), bits);
    if let Some(filter) = soft.encoded.filter {
        dict.insert(Name::new("Filter"), Object::Name(filter));
    }
    if let Some(parms) = soft.encoded.parms {
        dict.insert(Name::new("DecodeParms"), Object::Dict(parms));
    }
    if soft.interpolate {
        dict.insert(Name::new("Interpolate"), Object::Bool(true));
    }
    if let Some(matte) = soft.matte {
        dict.insert(Name::new("Matte"), numbers(matte)?);
    }
    let bytes = Bytes::from(soft.encoded.data);
    let data = StreamData::Encoded(bytes.slice(0..bytes.len()));
    Ok(Put::Stream { dict, data })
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
    use crate::inflated::IMAGE_WORK;
    use ifpdf_cos::testing::{Builder, Row};

    /// 16 MiB of zeros in a box after the codestream, under 2 KiB in the file. One reading, twice
    /// the data, what the filters give and what the decoder holds of it, fits in what is left of
    /// the document's work and two do not: the precision that `/Decode` asks for takes no second
    /// one.
    #[test]
    fn data_with_decode_are_read_once() {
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
            let reader = Reader::new(&doc, &Limits::for_ppi(72), true).map_err(|_| "reader");
            let spent = Inflated((IMAGE_WORK - BOX * 3).into());
            let id = ObjId::new(4, 0);
            let room = Room::default();
            reader
                .unwrap()
                .convert(id, Named::default(), &room, &spent)
                .map(|image| image.width)
                .map_err(|why| match why {
                    Why::Image(why) | Why::Spent(why) => why,
                    Why::Limit(_) => "limit".into(),
                })
        };
        assert_eq!(convert(""), Ok(16));
        assert_eq!(convert("/Decode [0 7]"), Ok(16));
    }

    /// Images whose data are past the small budget, at the opening or with the samples, are written
    /// as with the full one; damaged data do not wait for the whole room. Catches: the samples left
    /// with the rest of the small budget; a thread that waits for the room it has; a second reading
    /// of what is damaged.
    #[test]
    fn images_past_the_small_budget() {
        use crate::inflated::tests::{DEEP, padded, streams};
        let jpx = "/Type /XObject /Subtype /Image /Width 16 /Height 16 /ColorSpace [/Indexed \
                   /DeviceGray 7 <0123456789abcdef>] /Filter [/FlateDecode /JPXDecode]";
        let index = include_bytes!("../tests/fixtures/index3.jp2");
        // A box after the codestream makes the data long.
        let mut long = index.to_vec();
        long.extend_from_slice(&(1u32 << 20).to_be_bytes());
        long.extend_from_slice(b"free");
        let long = padded(&long, index.len() + (1 << 20));
        let doc = streams(&[
            (jpx, &long, 1),
            (DEEP, &vec![0; 1 << 20], 1),
            (jpx, b"no box", 1),
        ]);
        let convert = |doc: &Document, number: u32, room: &Room| {
            let reader = Reader::new(doc, &Limits::for_ppi(72), true).ok().unwrap();
            reader
                .convert(
                    ObjId::new(number, 0),
                    Named::default(),
                    room,
                    &Inflated::default(),
                )
                .map(|image| image.encoded.data)
                .map_err(|why| matches!(why, Why::Image(_)))
        };
        let mut small = Room::default();
        small.small = 1;
        for number in [4, 5] {
            let whole = convert(&doc, number, &Room::default());
            assert!(whole.is_ok());
            assert_eq!(convert(&doc, number, &small), whole);
        }
        let (send, answer) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _taken = small.take(crate::pool::ROOM);
            let _ = send.send(convert(&doc, 6, &small));
        });
        let answer = answer.recv_timeout(std::time::Duration::from_secs(20));
        assert_eq!(answer.expect("no wait for the room"), Err(true));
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
