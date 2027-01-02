//! Images in translatable spaces (step 1.1: image XObjects).
//!
//!
//! Indexed, Separation, DeviceN and NChannel images, and ICCBased = P ones, change only
//! their space, data byte for byte. Other images are decoded by `ifpdf-image` (all
//! filters, `/Decode` folded, 1–16 bits) and converted value by value through the
//! renderer's own conversion (`Colors::plates`, cached per value), then written with the
//! model's `/ColorSpace`, no `/Decode`, the new `/Filter`, `/DecodeParms` and
//! `/BitsPerComponent`; other keys byte for byte.
//!
//! Inline images (step 1.2): the whole `BI … EI` span is one edit. Converted data: `/CS`
//! the model's abbreviation (a resource name stays, the resource follows), `/F /Fl`,
//! `/DP` set or removed, `/D` removed, `/BPC` and `/L` (or `/Length`) new; an
//! Indexed array over a translatable base: the new table, data kept. Other keys keep
//! their order, names and values.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use ifpdf_content::{ColorSpace, Flow, Image, Span, Src};
use ifpdf_image::encode::{Encode, Encoded, Shape};
use ifpdf_model::filter::Work;
use ifpdf_model::{Bytes, Dict, Document, Name, ObjId, Object};

use crate::error::{Error, code};
use crate::numbers;
use crate::pass::{
    Collected, Colors, ImageContext, InlineUse, Kind, SetKey, Unit, Way, contains_ref, name_token,
};
use crate::plan::{ImageEncode, Model};
use crate::rows::{Pixels, Rows};
use crate::spaces::Rewrite;

/// The span of an inline image, its new `BI … EI` text (`None`: kept), the places of the calls.
pub(crate) type InlineText = (Span, Option<Arc<[u8]>>, BTreeSet<String>);

/// New dictionary of an image stream; `data`: new encoded data (`None`: kept).
pub(crate) struct ImageEdit {
    pub id: ObjId,
    pub dict: Dict,
    pub data: Option<Bytes>,
}

/// Images of the run.
#[derive(Default)]
pub(crate) struct Images {
    pub edits: Vec<ImageEdit>,
    /// Images with converted data.
    pub converted: usize,
    /// Images whose space alone changed.
    pub spaces: usize,
    pub removed_refs: usize,
    /// New data bytes (in `Limits::memory`).
    pub bytes: usize,
    /// Inline images, one entry per record.
    pub inline: Vec<InlineText>,
    /// What the filters of the inline images gave since the last look, in units of 64 bytes.
    pub given: u64,
    /// New 1-bit `/Mask` image masks in place of colour keys (T16): number (after the new
    /// tint functions), dictionary, Flate data.
    pub masks: Vec<(ObjId, Dict, Bytes)>,
    /// The notes of the `/SMask` reading the render shares: the mask and the render's
    /// `pdf.content` text, once each.
    pub notes: Vec<(ObjId, String)>,
    /// The notes of the decoders: code and text, the places of the images.
    pub decoded: BTreeMap<Note, BTreeSet<String>>,
}

/// A warning of a decoder: code and text.
type Note = (&'static str, String);

/// Converted image: encoded data and, for a colour key in force, the 1-bit mask: width,
/// height, rows (1: not painted).
#[derive(Clone)]
pub(crate) struct Converted {
    encoded: Encoded,
    mask: Option<(u32, u32, Vec<u8>)>,
    /// m′: the converted matte colour written into the soft mask (T12).
    matte: Option<Vec<f64>>,
    /// What the decoder repaired or read its own way.
    notes: Vec<Note>,
}

impl ImageEdit {
    /// What its dictionary holds.
    pub(crate) fn bytes(&self) -> usize {
        crate::spaces::weight_of(&self.dict)
    }
}

impl Images {
    /// Takes the images of `other`; its masks are then under the numbers of their images.
    pub(crate) fn join(&mut self, mut other: Images) {
        for (mask, _, _) in &mut other.masks {
            let own = Object::Ref(*mask);
            let of = |edit: &&ImageEdit| edit.dict.get(b"Mask") == Some(&own);
            if let Some(image) = other.edits.iter().find(of) {
                *mask = image.id;
            }
        }
        self.edits.append(&mut other.edits);
        self.masks.append(&mut other.masks);
        self.notes.append(&mut other.notes);
        self.converted += other.converted;
        self.spaces += other.spaces;
        self.removed_refs += other.removed_refs;
        for (note, places) in other.decoded {
            self.decoded.entry(note).or_default().extend(places);
        }
    }
}

/// The image `id` in the Indexed space `space` with its table `table` over `name`, and whether a
/// reference is gone from it; nothing else of it changes.
pub(crate) fn respaced(
    id: ObjId,
    image: &Image,
    space: &ColorSpace,
    name: &'static [u8],
    table: Vec<u8>,
) -> Option<(ImageEdit, bool)> {
    let (Src::Value(value), ColorSpace::Indexed { hival, .. }) = (&image.dict, space) else {
        return None;
    };
    let mut dict = value.dict()?.clone();
    let old = dict.get(b"ColorSpace").or_else(|| dict.get(b"CS"));
    let gone = old.is_some_and(contains_ref);
    let array = vec![
        Object::Name(Name::new(&b"Indexed"[..])),
        Object::Name(Name::new(name)),
        Object::Int(i64::from(*hival)),
        Object::Str(table),
    ];
    set(&mut dict, b"ColorSpace", Some(Object::Array(array)));
    let edit = ImageEdit {
        id,
        dict,
        data: None,
    };
    Some((edit, gone))
}

impl Converted {
    /// The bytes that a kept result holds.
    pub(crate) fn bytes(&self) -> usize {
        let mask = self.mask.as_ref().map_or(0, |(_, _, data)| data.len());
        self.encoded.data.len().saturating_add(mask)
    }
}

/// Image conversions kept between the repeats of `Plan::keep_unconverted`: number →
/// (places, way, result).
pub(crate) type Reused = BTreeMap<ObjId, (BTreeSet<String>, Way, Result<Converted, Refusal>)>;

/// Pre-blended data (T12, §11.6.5.2): the soft mask, its `/Matte` colour m and α of each
/// parent pixel (row by row).
struct Matte {
    mask: ObjId,
    dict: Dict,
    m: Vec<f64>,
    alpha: Vec<f32>,
    notes: Vec<Note>,
}

/// Refusal of one image: code and kind.
pub(crate) type Refusal = (&'static str, String);

/// Cache entries of one image before it is cleared.
const CACHE: usize = 1 << 20;

/// From how many pixels the rows of an image go to several threads.
const PIXELS: u64 = 32_768;

/// Images of [`Collected::images`] in number order: refusals into `out`, edits out. `work`: the
/// bound of [`Collected::work`] for the inline ones.
pub(crate) fn decide(
    doc: &Document,
    colors: &mut Colors<'_>,
    out: &mut Collected,
    rewrite: &mut Rewrite<'_>,
    (memory, work): (usize, u64),
) -> Result<Images, Error> {
    let used = std::mem::take(&mut out.images);
    let mut images = Images::default();
    let device = Object::Name(Name::new(colors.target.model.device()));
    // Colour keys (T16): (index in `images.edits`, width, height, mask rows).
    let mut keys: Vec<(usize, u32, u32, Vec<u8>)> = Vec::new();
    // Soft masks with `/Matte` written (T12): m′.
    let mut mattes: BTreeMap<ObjId, Vec<f64>> = BTreeMap::new();
    for (id, image_use) in &used {
        // A kept image is left as written, as an image of a mask: the region gets a copy.
        if out.unconverted.object(*id) {
            out.mask_images.insert(*id);
            continue;
        }
        let refuse = |out: &mut Collected, code: &'static str, kind: &str| {
            for place in &image_use.places {
                out.refuse(code, kind, place.clone(), Unit::Object(*id));
            }
        };
        let Some(ImageContext {
            way,
            kind,
            space,
            image,
        }) = image_use.contexts.first()
        else {
            continue;
        };
        let translate = image_use
            .contexts
            .iter()
            .any(|used| used.kind == Kind::Translate);
        let kinds_differ = image_use.contexts.iter().any(|used| used.kind != *kind);
        if (translate && image_use.contexts.len() > 1) || kinds_differ {
            refuse(out, code::CONTEXT, "image in different contexts");
            continue;
        }
        let Src::Value(value) = &image.dict else {
            continue;
        };
        let Some(stream) = value.stream() else {
            continue;
        };
        let mut dict = stream.dict.clone();
        // By either name, as the interpreter reads it.
        let old = dict.get(b"ColorSpace").or_else(|| dict.get(b"CS"));
        let old = old.cloned().unwrap_or(Object::Null);
        let key = |k: &[u8]| Name::new(k);
        // `/Decode` of a JPX without `/ColorSpace` has no effect (ISO 32000-2, Table 87); beside a
        // written space it would have one.
        let own_space = image.space.is_none();
        let set_space = |dict: &mut Dict, space: Object| {
            set(dict, b"ColorSpace", Some(space));
            if own_space {
                set(dict, b"Decode", None);
            }
        };
        match kind {
            // `gray: KOnly` (decision 2): `/ColorSpace /DeviceGray`, data, `/Decode`, filters,
            // `/BitsPerComponent` and `/SMask` as they are; nothing re-encoded.
            Kind::GrayDevice => {
                let gray = Object::Name(Name::new(&b"DeviceGray"[..]));
                if old != gray {
                    if contains_ref(&old) {
                        images.removed_refs += 1;
                    }
                    set_space(&mut dict, gray);
                    images.edits.push(ImageEdit {
                        id: *id,
                        dict,
                        data: None,
                    });
                }
                images.spaces += 1;
            }
            Kind::Object => {
                match rewrite.value(colors, &old, space) {
                    Ok(new) => {
                        if !matches!(old, Object::Ref(_)) {
                            set_space(&mut dict, new);
                            images.edits.push(ImageEdit {
                                id: *id,
                                dict,
                                data: None,
                            });
                        }
                    }
                    Err(why) => refuse(out, code::NOT_READY, &why),
                }
                images.spaces += 1;
            }
            Kind::Identity => {
                if old != device {
                    if contains_ref(&old) {
                        images.removed_refs += 1;
                    }
                    set_space(&mut dict, device.clone());
                    images.edits.push(ImageEdit {
                        id: *id,
                        dict,
                        data: None,
                    });
                }
                images.spaces += 1;
            }
            Kind::Translate => {
                let Some(encode) = colors.target.image_encode else {
                    refuse(out, code::IMAGE_ENCODE, "image without image_encode");
                    continue;
                };
                let left = memory.saturating_sub(images.bytes);
                let matte = match matte_of(doc, out, image, &dict, left, &mut images.notes)? {
                    Ok(matte) => matte,
                    Err((code, why)) => {
                        refuse(out, code, &why);
                        continue;
                    }
                };
                let left = left.saturating_sub(matte.as_ref().map_or(0, |m| m.alpha.len() * 4));
                // A conversion of the last repeat whose callers are the same: an image
                // without `/Matte`, within what is left of the memory.
                let reused = match (matte.is_none(), colors.converted.get(id)) {
                    (true, Some((places, at, result)))
                        if *places == image_use.places
                            && at == way
                            && result
                                .as_ref()
                                .map_or(true, |c| c.encoded.data.len() <= left) =>
                    {
                        Some(result.clone())
                    }
                    _ => None,
                };
                let result = match reused {
                    Some(result) => result,
                    None => {
                        // Each is decoded once: what its filters give is not counted here.
                        let mut room = Work::new(left);
                        let result = convert(
                            colors,
                            image,
                            space,
                            *way,
                            encode,
                            &mut room,
                            matte.as_ref(),
                        )?;
                        // A try converts here what the run then writes.
                        if (out.unconverted.on || out.strict.is_some()) && matte.is_none() {
                            colors
                                .converted
                                .insert(*id, (image_use.places.clone(), *way, result.clone()));
                        }
                        result
                    }
                };
                match result {
                    Ok(Converted {
                        encoded,
                        mask,
                        matte: m2,
                        notes,
                    }) => {
                        let place = |id: ObjId| format!("obj {} {}", id.num, id.r#gen);
                        for note in notes {
                            images.decoded.entry(note).or_default().insert(place(*id));
                        }
                        for (note, matte) in (matte.iter())
                            .flat_map(|matte| matte.notes.iter().map(move |note| (note, matte)))
                        {
                            let places = images.decoded.entry(note.clone()).or_default();
                            places.insert(place(matte.mask));
                        }
                        if let (Some(matte), Some(m2)) = (&matte, m2) {
                            match mattes.get(&matte.mask) {
                                Some(written) if *written != m2 => {
                                    refuse(
                                        out,
                                        code::MATTE,
                                        "soft mask /Matte shared by images in different contexts",
                                    );
                                    continue;
                                }
                                Some(_) => {}
                                None => {
                                    let mut mask_dict = matte.dict.clone();
                                    let values = m2.iter().map(|v| number(*v)).collect();
                                    mask_dict.insert(key(b"Matte"), Object::Array(values));
                                    images.edits.push(ImageEdit {
                                        id: matte.mask,
                                        dict: mask_dict,
                                        data: None,
                                    });
                                    mattes.insert(matte.mask, m2);
                                }
                            }
                        }
                        if contains_ref(&old) {
                            images.removed_refs += 1;
                        }
                        set(&mut dict, b"ColorSpace", Some(device.clone()));
                        set(&mut dict, b"Decode", None);
                        set(&mut dict, b"Filter", encoded.filter.map(Object::Name));
                        set(&mut dict, b"DecodeParms", encoded.parms.map(Object::Dict));
                        let bits = Object::Int(i64::from(encoded.bits));
                        set(&mut dict, b"BitsPerComponent", Some(bits));
                        // The data are in the stream now: beside `/F` a reader ignores them (ISO
                        // 32000-2, Table 5).
                        for name in [&b"F"[..], b"FFilter", b"FDecodeParms"] {
                            dict.remove(name);
                        }
                        images.bytes = images.bytes.saturating_add(encoded.data.len());
                        // A colour key (T16): a 1-bit mask from the source samples; a key
                        // the renderer cancels is dropped.
                        if matches!(dict.get(b"Mask"), Some(Object::Array(_))) {
                            dict.remove(b"Mask");
                        }
                        if let Some((width, height, rows)) = mask {
                            images.bytes = images.bytes.saturating_add(rows.len());
                            keys.push((images.edits.len(), width, height, rows));
                        }
                        images.edits.push(ImageEdit {
                            id: *id,
                            dict,
                            data: Some(Bytes::from(encoded.data)),
                        });
                        images.converted += 1;
                    }
                    Err((code, why)) => refuse(out, code, &why),
                }
            }
            Kind::No | Kind::Later(_) => {}
        }
    }
    // Mask numbers after every new tint function of `rewrite` (functions are added first).
    for (at, width, height, rows) in keys {
        let id = ObjId::new(rewrite.next, 0);
        rewrite.next += 1;
        let (dict, data) = mask_stream(width, height, &rows)
            .map_err(|e| Error::new(code::NOT_READY, format!("mask compression failed: {e}")))?;
        if let Some(edit) = images.edits.get_mut(at) {
            edit.dict.insert(Name::new(&b"Mask"[..]), Object::Ref(id));
        }
        images.masks.push((id, dict, Bytes::from(data)));
    }
    decide_inline(doc, colors, out, &mut images, (memory, work))?;
    Ok(images)
}

/// Writes the full name `key` of an image dictionary, or removes it, and removes its abbreviation:
/// 8.9.7 of ISO 32000-2 allows those in inline images only, and beside the full name gs takes the
/// abbreviation, the old value.
fn set(dict: &mut Dict, key: &[u8], value: Option<Object>) {
    match value {
        Some(value) => dict.insert(Name::new(key), value),
        None => dict.remove(key),
    };
    let short = match key {
        b"ColorSpace" => &b"CS"[..],
        b"BitsPerComponent" => b"BPC",
        b"DecodeParms" => b"DP",
        b"Decode" => b"D",
        _ => return,
    };
    dict.remove(short);
}

/// Number object: an integer when whole.
fn number(v: f64) -> Object {
    if v.fract() == 0.0 {
        return Object::Int(v as i64);
    }
    ifpdf_model::Real::new(v)
        .map(Object::Real)
        .unwrap_or(Object::Int(v.round() as i64))
}

/// Pre-blended data of image `dict` (event `image`, T12): its soft mask with `/Matte`, read
/// as the render reads it ([`ifpdf_image::smask::read`]) and in full through `ifpdf-image` (every
/// filter, DCT and JPX included). A `/Matte` the reading takes as absent, an ignored, dropped or
/// forbidden `/SMask`: no pre-blend; the reading's notes go to `notes` at the mask. A mask shared
/// with an image that is not converted, unreadable or of another size than the image:
/// `transform.matte`; α over `memory` (4 bytes a pixel): `pdf.limit`.
fn matte_of(
    doc: &Document,
    out: &Collected,
    image: &Image,
    dict: &Dict,
    memory: usize,
    notes: &mut Vec<(ObjId, String)>,
) -> Result<Result<Option<Matte>, Refusal>, Error> {
    let mask = dict.get(b"SMask");
    let Some(mask) = mask.and_then(|mask| crate::pass::end_of(doc, mask)) else {
        return Ok(Ok(None));
    };
    let Some(value) = doc.value(mask).ok().flatten() else {
        return Ok(Ok(None));
    };
    // An error reading objects: no pre-blend, as an unreadable mask object.
    let Ok(soft) = ifpdf_image::smask::read(doc, image) else {
        return Ok(Ok(None));
    };
    let ifpdf_image::smask::Soft::Image(mut soft, matte, read_notes) = soft else {
        return Ok(Ok(None));
    };
    let read_notes = read_notes.into_iter();
    for (_, text) in read_notes.filter(|(code, _)| *code == "pdf.content") {
        let note = (mask, text);
        if !notes.contains(&note) {
            notes.push(note);
        }
    }
    let Some(m) = matte else {
        return Ok(Ok(None));
    };
    let Some(stream) = value.stream() else {
        return Ok(Ok(None));
    };
    let refusal = |why: &str| Ok(Err((code::MATTE, why.to_string())));
    if out
        .matte
        .get(&mask)
        .is_some_and(|parents| parents.iter().any(|(_, converted)| !converted))
    {
        return refusal("soft mask /Matte shared with an image not converted");
    }
    let int = |d: &Dict, k: &[u8]| d.get(k).and_then(Object::as_int).unwrap_or(-1);
    let mask_dict = &stream.dict;
    let (w, h) = (int(mask_dict, b"Width"), int(mask_dict, b"Height"));
    if w <= 0 || h <= 0 || w != int(dict, b"Width") || h != int(dict, b"Height") {
        return refusal("soft mask /Matte of another size than the image");
    }
    let (d0, d1) = match mask_dict.get(b"Decode") {
        Some(Object::Array(d)) => match (
            d.first().and_then(object_number),
            d.get(1).and_then(object_number),
        ) {
            (Some(a), Some(b)) => (a, b),
            _ => return refusal("soft mask /Matte unreadable"),
        },
        _ => (0.0, 1.0),
    };
    let (w, h) = (w as u64, h as u64);
    let need = w.saturating_mul(h).saturating_mul(4);
    if need > memory as u64 {
        return Err(Error::new(
            code::LIMIT,
            format!("soft mask of {need} bytes over the memory limit {memory}"),
        ));
    }
    let budget = u64::try_from(memory).unwrap_or(u64::MAX);
    let limits = ifpdf_image::Limits {
        image_bytes: budget,
        codec_memory: budget,
    };
    let mut work = Work::new(memory);
    let limit_error = |need: u64, limit: u64| {
        Err(Error::new(
            code::LIMIT,
            format!("soft mask limit: need {need}, limit {limit}"),
        ))
    };
    // The kinds the render skips keep their former error here (`undrawn`).
    let mut opened = match ifpdf_image::smask::open_smask(doc, &mut soft, &limits, &mut work)
        .map_err(ifpdf_image::Error::undrawn)
    {
        Ok((opened, _)) => opened,
        Err(ifpdf_image::Error::Limit { need, limit, .. }) => return limit_error(need, limit),
        Err(_) => return refusal("soft mask /Matte unreadable"),
    };
    let layout = opened.layout();
    if u64::from(layout.width) != w || u64::from(layout.height) != h || layout.components != 1 {
        return refusal("soft mask /Matte unreadable");
    }
    let bits = i64::from(layout.bits);
    if !matches!(bits, 1 | 2 | 4 | 8 | 16) {
        return refusal("soft mask /Matte unreadable");
    }
    let row_bytes = layout.row_bytes as u64;
    let mut bytes = Vec::new();
    let rows = opened.rows(&mut work, |_, row| {
        bytes.extend_from_slice(row);
        Flow::Continue
    });
    let notes = match rows.map_err(ifpdf_image::Error::undrawn) {
        Ok(notes) => match decoder_notes(notes) {
            Ok(notes) => notes,
            Err(refusal) => return Ok(Err(refusal)),
        },
        Err(ifpdf_image::Error::Limit { need, limit, .. }) => return limit_error(need, limit),
        Err(_) => return refusal("soft mask /Matte unreadable"),
    };
    let max = ((1u32 << bits) - 1) as f64;
    let mut alpha = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            let bit = y * row_bytes * 8 + x * bits as u64;
            let at = (bit / 8) as usize;
            let s = match bits {
                16 => {
                    let hi = bytes.get(at).copied().unwrap_or(0);
                    let lo = bytes.get(at + 1).copied().unwrap_or(0);
                    u32::from(u16::from_be_bytes([hi, lo]))
                }
                _ => {
                    let byte = bytes.get(at).copied().unwrap_or(0);
                    let shift = 8 - bits as u64 - bit % 8;
                    (u32::from(byte) >> shift) & ((1u32 << bits) - 1)
                }
            };
            let a = d0 + f64::from(s) / max * (d1 - d0);
            alpha.push(a.clamp(0.0, 1.0) as f32);
        }
    }
    Ok(Ok(Some(Matte {
        mask,
        dict: stream.dict.clone(),
        m,
        alpha,
        notes,
    })))
}

/// The warnings of a decoder's notes: the data violate the standard or are read by it where gs
/// differs, and the image is written as it is drawn. An entry of `not_ready` that no drawn kind
/// stands for refuses the image, as in the render.
fn decoder_notes(notes: ifpdf_image::Notes) -> Result<Vec<Note>, Refusal> {
    let stands = |kind: &String| {
        let drawn = notes.drawn.iter().filter_map(|note| note.was.as_ref());
        drawn.into_iter().any(|was| was == kind)
    };
    if let Some(kind) = notes.not_ready.iter().find(|kind| !stands(kind)) {
        return Err((code::NOT_READY, kind.clone()));
    }
    let drawn = notes.drawn.into_iter().map(|note| note.text);
    let repaired = drawn.chain(notes.repairs);
    Ok((repaired.map(|text| (code::GS_REPAIR, text)))
        .chain(notes.warnings.into_iter().map(|text| (code::IMAGE, text)))
        .chain((notes.standard.into_iter()).map(|text| (code::BY_STANDARD, text)))
        .collect())
}

fn object_number(object: &Object) -> Option<f64> {
    match object {
        Object::Int(i) => Some(*i as f64),
        Object::Real(r) => Some(r.value()),
        _ => None,
    }
}

/// Image mask stream (§8.9.6.2: `/Decode [0 1]`, 1 is not painted) of `rows`, Flate.
fn mask_stream(width: u32, height: u32, rows: &[u8]) -> std::io::Result<(Dict, Vec<u8>)> {
    use std::io::Write as _;
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(6));
    encoder.write_all(rows)?;
    let packed = encoder.finish()?;
    let name = |n: &[u8]| Object::Name(Name::new(n));
    let mut dict = Dict::default();
    dict.insert(Name::new(&b"Type"[..]), name(b"XObject"));
    dict.insert(Name::new(&b"Subtype"[..]), name(b"Image"));
    dict.insert(Name::new(&b"Width"[..]), Object::Int(i64::from(width)));
    dict.insert(Name::new(&b"Height"[..]), Object::Int(i64::from(height)));
    dict.insert(Name::new(&b"ImageMask"[..]), Object::Bool(true));
    dict.insert(Name::new(&b"BitsPerComponent"[..]), Object::Int(1));
    dict.insert(Name::new(&b"Filter"[..]), name(b"FlateDecode"));
    Ok((dict, packed))
}

/// Result of one inline image call: new text (`None`: kept) or a refusal.
type InlineResult = Result<Option<Arc<[u8]>>, Refusal>;

/// Results of one (span, way) of [`decide_inline`], one per distinct space.
type InlineBucket = Vec<(Arc<ColorSpace>, InlineResult)>;

/// Inline images of [`Collected::inline_images`]: the new `BI … EI` text per call into
/// `images.inline`, refusals into `out`. Calls of one span with the same way and space
/// share one result.
fn decide_inline(
    doc: &Document,
    colors: &mut Colors<'_>,
    out: &mut Collected,
    images: &mut Images,
    (memory, work): (usize, u64),
) -> Result<(), Error> {
    let uses = std::mem::take(&mut out.inline_images);
    let pdf2 = doc.version().major >= 2;
    // Keyed by (span, way), so a hostile stream of many distinct spans stays linear; the
    // map is only looked up, never iterated, so output order does not depend on it.
    let mut done: HashMap<(SetKey, Way), InlineBucket> = HashMap::new();
    for used in uses {
        let bucket = done.entry((SetKey(used.span), used.way)).or_default();
        let found = bucket
            .iter()
            .find(|(space, _)| space.same(&used.space))
            .map(|(_, result)| result.clone());
        let result = match found {
            Some(result) => result,
            None => {
                let result = inline_text(colors, &used, images, (memory, pdf2, false))?;
                out.work = (out.work).saturating_add(std::mem::take(&mut images.given));
                if out.work > work {
                    return Err(Error::new(code::LIMIT, "work limit exceeded"));
                }
                bucket.push((used.space.clone(), result.clone()));
                result
            }
        };
        // The new text goes to a copy of the stream of `BI`, with both offsets in it; an image left
        // as it is needs neither (`EI` in the next part of `/Contents`).
        let result = match result {
            Ok(Some(_)) if used.span.from.stream != used.span.to.stream => Err((
                code::NOT_READY,
                "inline image lies in two parts of /Contents".to_string(),
            )),
            result => result,
        };
        match result {
            Ok(text) => images.inline.push((used.span, text, used.places)),
            Err((code, why)) => {
                for place in used.places {
                    let unit = Unit::Stream(used.span.from.stream.id());
                    out.refuse(code, &why, place, unit);
                }
            }
        }
    }
    Ok(())
}

/// New text of one inline image in a list of chosen objects: its space is named in the image
/// itself, so that no entry of the resources changes.
pub(crate) fn inline_chosen(
    colors: &mut Colors<'_>,
    used: &InlineUse,
    images: &mut Images,
    memory: usize,
    pdf2: bool,
) -> Result<InlineResult, Error> {
    let (Src::Inline(Object::Dict(dict)), kind) = (&used.image.dict, used.kind) else {
        return Ok(Ok(None));
    };
    if used.span.from.stream != used.span.to.stream {
        let text = "inline image lies in two parts of /Contents";
        return Ok(Err((code::NOT_READY, text.to_string())));
    }
    if kind == Kind::Translate {
        return inline_text(colors, used, images, (memory, pdf2, true));
    }
    let short = |name: &[u8]| match name {
        b"DeviceCMYK" => "/CMYK",
        b"DeviceRGB" => "/RGB",
        _ => "/G",
    };
    let space = match used.space.as_ref() {
        ColorSpace::Indexed { hival, .. } => {
            let (name, table) = match crate::spaces::indexed_device(colors, &used.space, used.way) {
                Ok(made) => made,
                Err(text) => return Ok(Err((code::NOT_READY, text))),
            };
            let mut array = format!("[/I {} {hival} ", short(name)).into_bytes();
            object_bytes(&mut array, &Object::Str(table));
            array.push(b']');
            array
        }
        _ => {
            let name = kind.device_name(colors.target.model.device());
            let old = dict.get(b"CS").or_else(|| dict.get(b"ColorSpace"));
            let old = old.and_then(Object::as_name).unwrap_or_default();
            if old == name || name_token(old) == short(name) {
                return Ok(Ok(None));
            }
            short(name).as_bytes().to_vec()
        }
    };
    let Some(data) = used.image.inline_data() else {
        let text = "inline image data unreadable";
        return Ok(Err((code::NOT_READY, text.into())));
    };
    let text = inline_bytes(dict, Some(space), None, data, pdf2);
    images.bytes = images.bytes.saturating_add(text.len());
    images.spaces += 1;
    Ok(Ok(Some(text.into())))
}

/// New text of one inline image call (decision 1, step 1.2); `named`: the image names its space
/// itself, whatever entry it named before.
fn inline_text(
    colors: &mut Colors<'_>,
    used: &InlineUse,
    images: &mut Images,
    (memory, pdf2, named): (usize, bool, bool),
) -> Result<InlineResult, Error> {
    let Src::Inline(Object::Dict(dict)) = &used.image.dict else {
        return Ok(Ok(None));
    };
    let Some(data) = used.image.inline_data() else {
        return Ok(Err((
            code::NOT_READY,
            "inline image data unreadable".into(),
        )));
    };
    let model = colors.target.model;
    let abbreviation = match model {
        Model::Cmyk => "/CMYK",
        Model::Rgb => "/RGB",
        Model::Gray => "/G",
    };
    let cs = dict.get(b"CS").or_else(|| dict.get(b"ColorSpace"));
    let resource =
        !named && matches!(cs, Some(Object::Name(n)) if !crate::pass::inline_device(n.as_bytes()));
    match used.kind {
        Kind::Translate => {
            let Some(encode) = colors.target.image_encode else {
                return Ok(Err((
                    code::IMAGE_ENCODE,
                    "image without image_encode".into(),
                )));
            };
            let left = memory.saturating_sub(images.bytes);
            let mut work = Work::new(left);
            let (image, space) = (&used.image, &used.space);
            let made = convert(colors, image, space, used.way, encode, &mut work, None);
            let given = left.saturating_sub(work.left()) as u64 / 64;
            images.given = images.given.saturating_add(given);
            let encoded = match made? {
                Ok(converted) => {
                    for note in converted.notes {
                        let places = images.decoded.entry(note).or_default();
                        places.insert(used.place.clone());
                    }
                    converted.encoded
                }
                Err(refusal) => return Ok(Err(refusal)),
            };
            if holds_ei(&encoded.data) {
                return Ok(Err((code::NOT_READY, "inline image data holds EI".into())));
            }
            let cs = (!resource).then(|| abbreviation.as_bytes().to_vec());
            let text = inline_bytes(dict, cs, Some(&encoded), &encoded.data, pdf2);
            images.bytes = images.bytes.saturating_add(text.len());
            images.converted += 1;
            Ok(Ok(Some(text.into())))
        }
        Kind::Object if matches!(cs, Some(Object::Array(_))) => {
            let ColorSpace::Indexed { base, hival, .. } = used.space.as_ref() else {
                return Ok(Ok(None));
            };
            if colors.kind(base) != Kind::Translate {
                return Ok(Ok(None));
            }
            let table = match crate::spaces::converted_table(colors, &used.space, used.way) {
                Ok(Ok(table)) => table,
                Ok(Err(kind)) => return Ok(Err((code::NOT_READY, kind.into()))),
                Err(message) => return Ok(Err((code::NOT_READY, message))),
            };
            let mut array = format!("[/I {abbreviation} {hival} <").into_bytes();
            for byte in &table {
                array.extend_from_slice(format!("{byte:02X}").as_bytes());
            }
            array.extend_from_slice(b">]");
            let text = inline_bytes(dict, Some(array), None, data, pdf2);
            images.bytes = images.bytes.saturating_add(text.len());
            images.spaces += 1;
            Ok(Ok(Some(text.into())))
        }
        Kind::Object | Kind::Identity | Kind::GrayDevice => {
            // The space follows its resource, the text stays.
            images.spaces += 1;
            Ok(Ok(None))
        }
        Kind::No | Kind::Later(_) => Ok(Ok(None)),
    }
}

/// Encoded data a reader searching for the end of an inline image would cut: a white-space
/// byte, `EI`, then a boundary byte or the end (our `EI` follows after a newline).
fn holds_ei(data: &[u8]) -> bool {
    data.windows(3).enumerate().any(|(at, w)| {
        matches!(w, [space, b'E', b'I'] if ifpdf_cos::lexer::whitespace(*space))
            && data
                .get(at + 3)
                .is_none_or(|b| ifpdf_cos::lexer::boundary(*b))
    })
}

/// `BI … EI` text: keys in their order; `/CS` replaced by `cs` when given; with `encoded`,
/// `/F`, `/DP`, `/BPC`, `/L` (`/Length`) new and `/D` removed, missing ones appended (`/L`
/// only in PDF 2.0, §8.9.7: «shall be present on all inline images»); then `ID`, `data`,
/// a newline and `EI`.
fn inline_bytes(
    dict: &Dict,
    cs: Option<Vec<u8>>,
    encoded: Option<&Encoded>,
    data: &[u8],
    pdf2: bool,
) -> Vec<u8> {
    let filter = encoded
        .and_then(|e| e.filter.as_ref())
        .map(|f| match f.as_bytes() {
            b"FlateDecode" => b"/Fl".to_vec(),
            other => name_token(other).into_bytes(),
        });
    let parms = encoded.and_then(|e| e.parms.as_ref()).map(|p| {
        let mut text = Vec::new();
        object_bytes(&mut text, &Object::Dict(p.clone()));
        text
    });
    let bits = encoded.map(|e| e.bits.to_string().into_bytes());
    let length = encoded.map(|e| e.data.len().to_string().into_bytes());
    let mut seen = [false; 4];
    let mut out = b"BI".to_vec();
    for (key, value) in dict.iter() {
        let new: Option<Option<Vec<u8>>> = match (key.as_bytes(), encoded) {
            (b"CS" | b"ColorSpace", _) => cs.clone().map(Some),
            (b"F" | b"Filter", Some(_)) => {
                seen[0] = true;
                Some(filter.clone())
            }
            (b"DP" | b"DecodeParms", Some(_)) => {
                seen[1] = true;
                Some(parms.clone())
            }
            (b"BPC" | b"BitsPerComponent", Some(_)) => {
                seen[2] = true;
                Some(bits.clone())
            }
            (b"L" | b"Length", Some(_)) => {
                seen[3] = true;
                Some(length.clone())
            }
            (b"D" | b"Decode", Some(_)) => Some(None),
            _ => None,
        };
        let text = match new {
            None => {
                let mut text = Vec::new();
                object_bytes(&mut text, value);
                text
            }
            Some(None) => continue,
            Some(Some(text)) => text,
        };
        out.push(b' ');
        out.extend_from_slice(name_token(key.as_bytes()).as_bytes());
        out.push(b' ');
        out.extend_from_slice(&text);
    }
    if encoded.is_some() {
        let appended = [
            (seen[0], &b"/F"[..], filter),
            (seen[1], &b"/DP"[..], parms),
            (seen[2], &b"/BPC"[..], bits),
            (seen[3] || !pdf2, &b"/L"[..], length),
        ];
        for (present, key, value) in appended {
            if let (false, Some(value)) = (present, value) {
                out.push(b' ');
                out.extend_from_slice(key);
                out.push(b' ');
                out.extend_from_slice(&value);
            }
        }
    }
    out.extend_from_slice(b" ID ");
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nEI");
    out
}

/// Content-stream text of a direct value: numbers by their lexeme, strings in hex.
fn object_bytes(out: &mut Vec<u8>, object: &Object) {
    match object {
        Object::Null => out.extend_from_slice(b"null"),
        Object::Bool(b) => out.extend_from_slice(if *b { b"true" } else { b"false" }),
        Object::Int(i) => out.extend_from_slice(i.to_string().as_bytes()),
        Object::Real(r) => out.extend_from_slice(r.lexeme()),
        Object::Str(bytes) => {
            out.push(b'<');
            for b in bytes {
                out.extend_from_slice(format!("{b:02X}").as_bytes());
            }
            out.push(b'>');
        }
        Object::Name(name) => out.extend_from_slice(name_token(name.as_bytes()).as_bytes()),
        Object::Array(items) => {
            out.push(b'[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(b' ');
                }
                object_bytes(out, item);
            }
            out.push(b']');
        }
        Object::Dict(dict) => {
            out.extend_from_slice(b"<<");
            for (key, value) in dict.iter() {
                out.push(b' ');
                out.extend_from_slice(name_token(key.as_bytes()).as_bytes());
                out.push(b' ');
                object_bytes(out, value);
            }
            out.extend_from_slice(b" >>");
        }
        Object::Ref(id) => out.extend_from_slice(format!("{} {} R", id.num, id.r#gen).as_bytes()),
    }
}

/// Decoded, converted and encoded data of `image` (an inline one with its data from the
/// content stream) in `space` at `way`. `work`: the memory it may take; what its filters gave is
/// gone from it, after an error too. `Err`: a limit (`pdf.limit`, the run fails);
/// `Ok(Err)`: a refusal of this image.
fn convert(
    colors: &mut Colors<'_>,
    image: &Image,
    space: &Arc<ColorSpace>,
    way: Way,
    encode: ImageEncode,
    work: &mut Work,
    matte: Option<&Matte>,
) -> Result<Result<Converted, Refusal>, Error> {
    let memory = work.left();
    let limit = u64::try_from(memory).unwrap_or(u64::MAX);
    let limits = ifpdf_image::Limits {
        image_bytes: limit,
        codec_memory: limit,
    };
    let doc = colors.doc;
    let mut opened = match ifpdf_image::open(doc, image, image.inline_data(), &limits, work) {
        Ok(opened) => opened,
        Err(e) => return image_error(&e),
    };
    // The default pairs by the space the converter converts.
    if opened.asks_numbers() {
        let Ok(numbers) = colors.image_numbers(space) else {
            return Ok(Err((
                code::NOT_READY,
                "image color conversion failed".to_string(),
            )));
        };
        opened.answer_numbers(numbers);
    }
    let layout = opened.layout();
    let model = colors.target.model;
    let n = usize::from(layout.components);
    if n == 0 || n > 4 {
        return Ok(Err((
            code::NOT_READY,
            "image with more than 4 components".to_string(),
        )));
    }
    let bits: u8 = if layout.bits == 16 { 16 } else { 8 };
    // T12: m′ by the same conversion, rounded to 5 decimals as written; premultiplication
    // removed before conversion (c = m + (c′ − m)/α, α > 0) and applied again with m′.
    let mut matte_out: Option<(Vec<f64>, &[f32], &[f64])> = None;
    if let Some(matte) = matte {
        let pixels = u64::from(layout.width) * u64::from(layout.height);
        if matte.m.len() != n || matte.alpha.len() as u64 != pixels {
            return Ok(Err((
                code::MATTE,
                "soft mask /Matte or size does not fit the image".to_string(),
            )));
        }
        let Ok(plates) = colors.plates_sample(space, &matte.m, way) else {
            return Ok(Err((
                code::NOT_READY,
                "image color conversion failed".to_string(),
            )));
        };
        let m2: Vec<f64> = plates
            .iter()
            .take(model.components())
            .map(|&p| (f64::from(p) / 65535.0 * 1e5).round() / 1e5)
            .collect();
        matte_out = Some((m2, &matte.alpha, &matte.m));
    }
    let encode = match encode {
        ImageEncode::Flate => Encode::Flate,
    };
    let m = model.components();
    let shape = Shape {
        width: layout.width,
        height: layout.height,
        components: m as u8,
        bits,
        rgb: model == Model::Rgb,
    };
    let need = (shape.row_bytes() as u64).saturating_mul(u64::from(layout.height));
    if need > limit {
        return Err(Error::new(
            code::LIMIT,
            format!("converted image of {need} bytes over the memory limit {limit}"),
        ));
    }
    let mut data: Vec<u8> = Vec::with_capacity(usize::try_from(need).unwrap_or(0));
    let decode = opened.decode().clone();
    let pixel = m * usize::from(bits / 8);
    // With `/Matte` the pixel depends on its alpha too: the plates are held. Without it the written
    // bytes, and the pixel before the current one.
    let mut cache: HashMap<[u32; 4], [u16; 4]> = HashMap::new();
    let mut written: HashMap<[u32; 4], [u8; 8]> = HashMap::new();
    let mut last: Option<([u32; 4], [u8; 8])> = None;
    let mut values = vec![0f32; n];
    let mut components = vec![0f64; n];
    let mut failure = false;
    let width = layout.width;
    let key = opened.color_key().cloned();
    let mask_row = usize::try_from(width.div_ceil(8)).unwrap_or(0);
    let mut mask: Vec<u8> = Vec::new();
    // The pixel of an image with `/Matte` depends on its alpha too: not there. Nor where a
    // batch beside the written data is over the memory limit.
    let held = Rows::held(layout.row_bytes, layout.height);
    let mut threaded = match matte_out {
        None if u64::from(width) * u64::from(layout.height) >= PIXELS
            && need.saturating_add(held as u64) <= limit =>
        {
            let pixels = Pixels {
                decode: decode.clone(),
                model,
                bits,
                bytes: pixel,
                components: n,
                width,
            };
            Rows::new(colors, pixels, space, way, CACHE, held)
        }
        _ => None,
    };
    let rows = opened.rows(work, |y, row| {
        if let Some(key) = &key {
            let start = mask.len();
            mask.resize(start + mask_row, 0);
            for x in 0..width {
                if key.hides_at(row, x, y)
                    && let Some(byte) = mask.get_mut(start + (x / 8) as usize)
                {
                    *byte |= 0x80 >> (x % 8);
                }
            }
        }
        if let Some(threaded) = &mut threaded {
            failure = threaded.push(colors, row, &mut data).is_err();
            return if failure { Flow::Stop } else { Flow::Continue };
        }
        for x in 0..width {
            decode.numbers(row, x, &mut values);
            let alpha = matte_out.as_ref().map(|(_, alpha, m)| {
                let at = u64::from(y) * u64::from(width) + u64::from(x);
                let a = usize::try_from(at)
                    .ok()
                    .and_then(|at| alpha.get(at))
                    .copied()
                    .unwrap_or(1.0);
                for (v, m) in values.iter_mut().zip(m.iter()) {
                    let m = *m as f32;
                    *v = if a > 0.0 { m + (*v - m) / a } else { m };
                }
                a
            });
            let mut key = [0u32; 4];
            for (k, v) in key.iter_mut().zip(&values) {
                *k = v.to_bits();
            }
            if matte_out.is_none() {
                let held = match last {
                    Some((before, bytes)) if before == key => Some(bytes),
                    _ => written.get(&key).copied(),
                };
                if let Some(bytes) = held {
                    last = Some((key, bytes));
                    data.extend_from_slice(bytes.get(..pixel).unwrap_or(&[]));
                    continue;
                }
            }
            let mut plates = match cache.get(&key) {
                Some(plates) => *plates,
                None => {
                    for (c, v) in components.iter_mut().zip(&values) {
                        *c = f64::from(*v);
                    }
                    let Ok(plates) = colors.plates_sample(space, &components, way) else {
                        failure = true;
                        return Flow::Stop;
                    };
                    if matte_out.is_some() {
                        if cache.len() >= CACHE {
                            cache.clear();
                        }
                        cache.insert(key, plates);
                    }
                    plates
                }
            };
            if let (Some(a), Some((m2, ..))) = (alpha, matte_out.as_ref()) {
                for (p, m2) in plates.iter_mut().zip(m2) {
                    let c = f64::from(*p) / 65535.0;
                    let blended = m2 + f64::from(a) * (c - m2);
                    *p = (blended.clamp(0.0, 1.0) * 65535.0).round() as u16;
                }
            }
            let bytes = sample_bytes(model, bits, &plates);
            if matte_out.is_none() {
                if written.len() >= CACHE {
                    written.clear();
                }
                written.insert(key, bytes);
                last = Some((key, bytes));
            }
            data.extend_from_slice(bytes.get(..pixel).unwrap_or(&[]));
        }
        Flow::Continue
    });
    // The rows before an error of the data too: a colour that fails comes first.
    if let Some(threaded) = &mut threaded
        && !failure
    {
        failure = threaded.flush(colors, &mut data).is_err();
    }
    if failure {
        return Ok(Err((
            code::NOT_READY,
            "image color conversion failed".to_string(),
        )));
    }
    let notes = match rows {
        Ok(notes) => notes,
        Err(e) => return image_error(&e),
    };
    // An unfiltered inline image whose `EI` is not at its W·H bytes is not re-encoded into the
    // written file; its data can be longer than its size.
    if image.past_ei {
        return Ok(Err((
            code::NOT_READY,
            "inline image without a filter: its data are not W·H bytes before EI".to_string(),
        )));
    }
    // Nor is a kind drawn as gs draws it (the bytes before `endstream`, a partial predictor row),
    // which can bring short data to its full size. A drawn kind that stands for a `not_ready`
    // entry keeps the reading it had before.
    let completed = notes.drawn.iter().any(|note| note.was.is_none());
    let notes = match decoder_notes(notes) {
        Ok(notes) => notes,
        Err(refusal) => return Ok(Err(refusal)),
    };
    if data.len() as u64 != need || completed {
        return Ok(Err((
            code::NOT_READY,
            "image data shorter than its size".to_string(),
        )));
    }
    match ifpdf_image::encode::encode(&encode, &shape, &data, &limits) {
        Ok(encoded) => Ok(Ok(Converted {
            encoded,
            mask: key.map(|_| (layout.width, layout.height, mask)),
            matte: matte_out.map(|(m2, ..)| m2),
            notes,
        })),
        Err(_) => Ok(Err((
            code::IMAGE_ENCODE,
            "image compression failed".to_string(),
        ))),
    }
}

/// Samples of one pixel for plates (CMYK) or group values (Gray, RGB) `plates`: the
/// smallest of the nearest by the renderer's reading, 16 bits big-endian.
pub(crate) fn sample_bytes(model: Model, bits: u8, plates: &[u16; 4]) -> [u8; 8] {
    let mut out = [0u8; 8];
    let mut at = 0;
    for &v in plates.iter().take(model.components()) {
        let sixteen = match (model, bits) {
            (Model::Cmyk, 16) => Some(numbers::sample(v)),
            (Model::Cmyk, _) => {
                if let Some(slot) = out.get_mut(at) {
                    *slot = numbers::table_byte(v);
                }
                None
            }
            (_, 16) => Some(numbers::unit_sample(v)),
            _ => {
                if let Some(slot) = out.get_mut(at) {
                    *slot = numbers::unit_byte(v);
                }
                None
            }
        };
        match sixteen {
            Some(s) => {
                if let Some(slot) = out.get_mut(at..at + 2) {
                    slot.copy_from_slice(&s.to_be_bytes());
                }
                at += 2;
            }
            None => at += 1,
        }
    }
    out
}

/// `ifpdf-image` failure: a limit fails the run (`pdf.limit`), other kinds refuse the image.
fn image_error(error: &ifpdf_image::Error) -> Result<Result<Converted, Refusal>, Error> {
    // The kinds the render skips keep their former error here.
    match error.clone().undrawn() {
        ifpdf_image::Error::Limit { need, limit, .. } => Err(Error::new(
            code::LIMIT,
            format!("image limit: need {need}, limit {limit}"),
        )),
        // Only `open_mask` raises it, which this transform does not call: an image's own data is
        // never a `/Mask` stream.
        ifpdf_image::Error::Forbidden { .. } => {
            Ok(Err((code::NOT_READY, "image data unreadable".to_string())))
        }
        _ => Ok(Err((code::NOT_READY, "image data unreadable".to_string()))),
    }
}
