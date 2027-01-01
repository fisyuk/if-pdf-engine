//! The `/SMask` of an image: one reading for the render and the document transforms, and the mask
//! samples, which are those of the same stream opened as a separate DeviceGray image, with its own
//! sizes (T5).
//!
//! `/SMask` has no drawing events, and `ifpdf_content::Image` has closed fields, so the mask event
//! is a clone of the parent's event with the image fields replaced by the mask's: the DeviceGray
//! space, `/Width`, `/Height`, `/BitsPerComponent`, the filters, `/Decode`, `/Interpolate`, the
//! dictionary. [`crate::Opened`] holds a borrow of the event, so opening takes two steps: [`read`]
//! builds the event ([`Soft::Image`]), [`open_smask`] opens it as [`crate::open`] does.
//!
//! The mask dictionary is ISO 32000-2 §11.6.5.2, Table 143: `/ColorSpace` is DeviceGray,
//! `/ImageMask`, `/Mask` and `/SMask` are absent; `/Matte` is Table 144. What the standard forbids
//! leaves the image out ([`Soft::Forbidden`]); the twins gs draws are read so, with a note.

use std::sync::Arc;

use ifpdf_content::{ColorSpace, Image, Src};
use ifpdf_cos::filter::Work;
use ifpdf_model::{Chain, Dict, Document, Object};

use crate::data::FILTERS;
use crate::dict::{self, Item};
use crate::{Error, Limits, MAX_COMPONENTS, Opened};

/// The code of a note of a forbidden key.
const CONTENT: &str = "pdf.content";

/// The note of an image `/SMask` that is a name ([`Soft::Dropped`]).
pub const SMASK_NAME: &str =
    "image /SMask is a name (ISO 32000-2 Table 87: a stream): drawn without the soft mask";

/// The note of an image `/SMask` stream without `/BitsPerComponent`, read at 1 bit as gs reads it.
pub const SMASK_NO_BPC: &str =
    "image /SMask: /BitsPerComponent is absent (ISO 32000-2 Table 143: required): read as 1";

/// The note of a `/Matte` with an item that is not a number, read as absent.
pub const MATTE_ITEMS: &str = "image /SMask: /Matte holds an item that is not a number (ISO 32000-2 Table 144): read as absent";

/// The note of a `/Matte` that is not an array, read as absent.
pub const MATTE_TYPE: &str =
    "image /SMask: /Matte is not an array (ISO 32000-2 Table 144): read as absent";

/// The own mask of an image, as the render reads it.
#[derive(Clone, Debug)]
pub enum Soft {
    /// Absent or not a stream, and an inline image's `/SMask` (8.9.7): gs ignores it (§8.6). A
    /// renderer reads the opacity of a JPX image then, as without the key, where [`in_data`] is
    /// not 0; so with [`Soft::Dropped`].
    Ignored,
    /// A name, which ISO 32000-2 Table 87 forbids (a stream): the image is drawn without a soft
    /// mask, as gs draws it, with the `pdf.content` note ([`SMASK_NAME`]) and a `mask_dropped`
    /// record.
    Dropped(&'static str),
    /// The soft mask is the opacity channel of the JPX data itself (`/SMaskInData`): a renderer
    /// reads it by [`crate::opacity`], a transform leaves such an image as it is.
    Unmodeled(&'static str),
    /// A soft-mask image the standard forbids (Tables 143, 87, 5): the image is not drawn, the
    /// note names the clause (`pdf.content`).
    Forbidden(String),
    /// The mask image (DeviceGray), `/Matte` as numbers and the notes, each with its code:
    /// `pdf.content` of a forbidden key read as gs reads it (an abbreviation of an inline image
    /// (8.9.7), `/BitsPerComponent` absent ([`SMASK_NO_BPC`]), `/Matte` read as absent
    /// ([`MATTE_ITEMS`], [`MATTE_TYPE`])), `pdf.by_standard` of a full name taken where gs takes
    /// the abbreviation beside it.
    Image(Box<Image>, Option<Vec<f64>>, Vec<(&'static str, String)>),
}

/// The `/SMaskInData` of a JPX image (ISO 32000-2, 7.4.9, Table 87), past a reference chain, a real
/// without a fraction as that integer; 0 — absent, no such number, or an image that is no JPX.
pub fn in_data(doc: &Document, image: &Image) -> Result<i64, ifpdf_model::Error> {
    let jpx = (image.filters.last()).is_some_and(|name| name.as_bytes() == b"JPXDecode");
    match dict::of(&image.dict) {
        Some(dict) if jpx => flag(doc, dict),
        _ => Ok(0),
    }
}

/// [`in_data`] of the dictionary of a JPX image.
pub(crate) fn flag(doc: &Document, dict: &Dict) -> Result<i64, ifpdf_model::Error> {
    let number = match dict.get(b"SMaskInData") {
        Some(Object::Ref(id)) => match doc.follow(*id)? {
            Chain::End(end) => doc
                .value(end)?
                .and_then(|value| value.object().and_then(dict::number)),
            Chain::Loop(_) => None,
        },
        Some(object) => dict::number(object),
        None => None,
    };
    Ok(number
        .filter(|v| v.fract() == 0.0 && v.abs() < 9.0e15)
        .map_or(0, |v| v as i64))
}

/// Whether the `/SMask` of `image` is a stream, past a reference chain: only then it acts, and the
/// opacity of [`in_data`] is left unread; null and a reference to no object are an absent key (ISO
/// 32000-2, 7.3.9, 7.3.10), any other value gs passes over. An object that cannot be read counts
/// as one: [`read`] gives its error.
pub fn is_stream(doc: &Document, image: &Image) -> bool {
    let Some(Object::Ref(id)) = dict::of(&image.dict).and_then(|dict| dict.get(b"SMask")) else {
        return false;
    };
    match doc.follow(*id) {
        Ok(Chain::End(end)) => match doc.value(end) {
            Ok(value) => value.is_some_and(|value| value.stream().is_some()),
            Err(_) => true,
        },
        Ok(Chain::Loop(_)) | Err(_) => true,
    }
}

/// The `/SMask` of `image` (§8.6): a stream — the mask image in DeviceGray with its own `/Width`,
/// `/Height`, `/BitsPerComponent`, `/Filter`, `/Decode`; a name — drawn without the soft mask,
/// as gs; anything else — gs ignores it. No `/SMask`: `/SMaskInData` ([`Soft::Unmodeled`]). An
/// error is that of reading objects ([`Error::Pdf`]).
///
pub fn read(doc: &Document, image: &Image) -> Result<Soft, Error> {
    // ISO 32000-2 8.9.7: an inline image's entries other than those of Table 91 "shall be
    // ignored", and `/SMask` is not among them: drawn without it, no note (gs draws it so,
    // measures `p2`, `p2b`). The content reaches no such return today.
    let Src::Value(value) = &image.dict else {
        return Ok(Soft::Ignored);
    };
    let Some(dict) = value.dict() else {
        return Ok(Soft::Ignored);
    };
    let entry = match dict::held(doc, dict, b"SMask")? {
        Some(entry) => entry,
        None => {
            return Ok(Soft::Unmodeled("SMaskInData of JPX"));
        }
    };
    let stream = match entry {
        // Past a reference chain (ISO 32000-2 §7.3.10); a loop refuses.
        Object::Ref(id) => match doc.value(match doc.follow(*id)? {
            ifpdf_model::Chain::End(end) => end,
            ifpdf_model::Chain::Loop(at) => {
                return Err(ifpdf_model::Error {
                    kind: ifpdf_model::ErrorKind::Malformed,
                    message: format!(
                        "object {} {} refers to a reference chain that loops at object {} {}",
                        id.num, id.r#gen, at.num, at.r#gen
                    ),
                    object: Some(*id),
                    offset: None,
                }
                .into());
            }
        })? {
            Some(v) if v.stream().is_some() => v,
            Some(v) if matches!(v.object(), Some(Object::Name(_))) => {
                return Ok(Soft::Dropped(SMASK_NAME));
            }
            _ => return Ok(Soft::Ignored),
        },
        Object::Name(_) => {
            return Ok(Soft::Dropped(SMASK_NAME));
        }
        _ => return Ok(Soft::Ignored),
    };
    let Some(sdict) = stream.dict() else {
        return Ok(Soft::Ignored);
    };
    // The abbreviations of an inline image, which 8.9.7 forbids here, are read for an absent full
    // name as gs reads them (measure `rare`, `m_smask_*`).
    let entry = |long: &[u8], short: &[u8]| dict::entry(doc, sdict, false, long, short);
    let held = |key: &[u8]| dict::held(doc, sdict, key);
    let number = |long: &[u8], short: &[u8]| -> Result<Option<f64>, Error> {
        Ok(match entry(long, short)? {
            Some(object) => dict::resolve(doc, object)?
                .as_ref()
                .and_then(Item::object)
                .and_then(dict::number),
            None => None,
        })
    };
    // Table 143: `/ColorSpace` DeviceGray, `/ImageMask` false or absent, no `/Mask` and no
    // `/SMask`; the gs measure of each (`smask_bad.*`) draws no twin: not drawn (D2). So are
    // `/Width`, `/Height` (Table 87), `/BitsPerComponent` outside 1, 2, 4, 8, 16 (Table 87) and
    // `/Filter` (Table 5).
    //
    let forbidden = |what: &str, clause: &str| {
        Ok(Soft::Forbidden(format!(
            "image /SMask: {what} (ISO 32000-2 {clause}): the image is not drawn"
        )))
    };
    if let Some(space) = held(b"ColorSpace")? {
        let space = dict::resolve(doc, space)?;
        let space = space.as_ref().and_then(Item::object);
        let gray = matches!(space, Some(Object::Name(n)) if n.as_bytes() == b"DeviceGray");
        if !gray {
            return forbidden("/ColorSpace is not DeviceGray", "Table 143");
        }
    }
    let image_mask = match held(b"ImageMask")? {
        None => false,
        Some(item) => !matches!(
            dict::resolve(doc, item)?.as_ref().and_then(Item::object),
            Some(Object::Bool(false))
        ),
    };
    if image_mask {
        return forbidden("/ImageMask is not false", "Table 143");
    }
    if held(b"SMask")?.is_some() {
        return forbidden("an /SMask of its own", "Table 143");
    }
    if held(b"Mask")?.is_some() {
        return forbidden("a /Mask of its own", "Table 143");
    }
    let Some(width) = number(b"Width", b"W")? else {
        return forbidden("/Width is absent or not a number", "Table 87");
    };
    let Some(height) = number(b"Height", b"H")? else {
        return forbidden("/Height is absent or not a number", "Table 87");
    };
    const FILTER: &str = "/Filter is neither a name nor an array of names";

    let mut filters = Vec::new();
    if let Some(item) = held(b"Filter")? {
        match dict::resolve(doc, item)?.as_ref().and_then(Item::object) {
            Some(Object::Name(name)) => filters.push(name.clone()),
            Some(Object::Array(items)) => {
                for item in items.iter().take(FILTERS) {
                    match dict::resolve(doc, item)?.as_ref().and_then(Item::object) {
                        Some(Object::Name(name)) => filters.push(name.clone()),
                        _ => return forbidden(FILTER, "Table 5"),
                    }
                }
            }
            None | Some(Object::Null) => {}
            Some(_) => return forbidden(FILTER, "Table 5"),
        }
    }
    // The data of a JPEG 2000 mask alone give the depth: the key "shall be ignored if present"
    // (Table 87), which outweighs the "Required" of Table 143. [`crate::open`] notes one that gs
    // refuses.
    let jpx = filters
        .last()
        .is_some_and(|name| name.as_bytes() == b"JPXDecode");
    // Table 143: `/BitsPerComponent` is required. gs reads a mask without it at 1 bit, no message,
    // an allowed twin: so read, with the note, no record (D2). Null is absent (7.3.9); another
    // non-number is outside 1, 2, 4, 8, 16 (Table 87).
    //
    let mut notes = Vec::new();
    let bits = if jpx {
        None
    } else {
        let bits = entry(b"BitsPerComponent", b"BPC")?.map(|bits| dict::resolve(doc, bits));
        let bits = bits.transpose()?.flatten();
        Some(match bits.as_ref().and_then(Item::object) {
            None | Some(Object::Null) => {
                notes.push((CONTENT, SMASK_NO_BPC.to_string()));
                1.0
            }
            Some(Object::Int(n)) => *n as f64,
            Some(Object::Real(r)) => r.value(),
            Some(_) => return forbidden("/BitsPerComponent is not 1, 2, 4, 8 or 16", "Table 87"),
        })
    };
    if width < 1.0 || height < 1.0 {
        return forbidden("/Width or /Height is below 1", "Table 87");
    }
    if bits.is_some_and(|bits| ![1.0, 2.0, 4.0, 8.0, 16.0].contains(&bits)) {
        return forbidden("/BitsPerComponent is not 1, 2, 4, 8 or 16", "Table 87");
    }
    let mut keys = vec![("Width", "W"), ("Height", "H"), ("Decode", "D")];
    if !jpx {
        keys.insert(2, ("BitsPerComponent", "BPC"));
    }
    if !filters.is_empty() {
        keys.push(("DecodeParms", "DP"));
    }
    let abbreviated = dict::abbreviations(doc, sdict, "image /SMask", &keys)?;
    notes.extend(abbreviated.into_iter().map(|text| (CONTENT, text)));
    let beside = dict::beside(doc, sdict, "image /SMask", &keys)?;
    notes.extend(beside.map(|text| (ifpdf_content::BY_STANDARD, text)));

    // Table 144: `/Matte` is an array of numbers. One holding another item, or that is no array,
    // is read as absent, as the gs measures draw it (`matte_bad.type`; D2); null is absent
    // (7.3.9). One of more numbers than an image has components matches no parent; a non-number
    // is looked for in its first items alone.
    //
    let matte = match held(b"Matte")? {
        Some(object) => match dict::resolve(doc, object)?.as_ref().and_then(Item::object) {
            Some(Object::Array(items)) => {
                let mut numbers = Vec::with_capacity(items.len().min(dict::LOOKED));
                for item in items.iter().take(dict::LOOKED) {
                    let item = dict::resolve(doc, item)?;
                    match item.as_ref().and_then(Item::object).and_then(dict::number) {
                        Some(number) => numbers.push(number),
                        None => {
                            notes.push((CONTENT, MATTE_ITEMS.to_string()));
                            break;
                        }
                    }
                }
                if items.len() > usize::from(MAX_COMPONENTS)
                    && numbers.len() == items.len().min(dict::LOOKED)
                {
                    let count = items.len();
                    return forbidden(
                        &format!("/Matte of {count} numbers, more than an image has components"),
                        "Table 144",
                    );
                }
                (numbers.len() == items.len()).then_some(numbers)
            }
            None | Some(Object::Null) => None,
            Some(_) => {
                notes.push((CONTENT, MATTE_TYPE.to_string()));
                None
            }
        },
        None => None,
    };
    let mut smask = image.clone();
    smask.space = Some(Arc::new(ColorSpace::DeviceGray));
    smask.width = width.trunc();
    smask.height = height.trunc();
    smask.bits = bits.map(|bits| bits as i64);
    smask.masks = ifpdf_content::Masks::default();
    smask.filters = filters.into();
    smask.decode = entry(b"Decode", b"D")?.is_some();
    // An entry that cannot be read is absent: it must not cost the page its image.
    let interpolate = sdict.get(b"Interpolate").map(|on| dict::resolve(doc, on));
    let interpolate = interpolate.and_then(Result::ok).flatten();
    let interpolate = interpolate.as_ref().and_then(Item::object);
    smask.interpolate = matches!(interpolate, Some(Object::Bool(true)));
    smask.data = None;
    // The parent's: a mask is DeviceGray, whatever space the parent declares (Table 143). A renderer
    // draws this event without [`open_smask`].
    smask.default_rgb = None;
    smask.default_cmyk = None;
    smask.declared_device = None;
    smask.dict = Src::Value(stream.clone());
    Ok(Soft::Image(Box::new(smask), matte, notes))
}

/// The event of the opacity channel of `image` ([`crate::opacity`]): a DeviceGray image of the
/// parent's size and `/Interpolate`, whose dictionary stays the parent's.
pub fn opacity_event(image: &Image) -> Image {
    let mut event = image.clone();
    event.space = Some(Arc::new(ColorSpace::DeviceGray));
    event.masks = ifpdf_content::Masks::default();
    event.decode = false;
    event.data = None;
    event.default_rgb = None;
    event.default_cmyk = None;
    event.declared_device = None;
    event
}

/// Opens the mask event of a [`Soft::Image`] as [`crate::open`] does, its `/Default*` spaces and
/// declared Device space cleared first (the mask is DeviceGray, Table 143). It gives the opened
/// mask and the cleared event, which a reader hands on beside it.
pub fn open_smask<'a>(
    doc: &'a Document,
    mask: &'a mut Image,
    limits: &Limits,
    work: &mut Work,
) -> Result<(Opened<'a>, &'a Image), Error> {
    mask.data = None;
    mask.default_rgb = None;
    mask.default_cmyk = None;
    mask.declared_device = None;
    let mask: &'a Image = mask;
    let opened = crate::open(doc, mask, None, limits, work)?;
    Ok((opened.marked_mask(), mask))
}
