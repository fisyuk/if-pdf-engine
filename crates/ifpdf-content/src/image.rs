//! An image: an XObject or an inline one (§8.9). The data is not unpacked.
//!
//! The dictionary is checked by a table of kinds measured on gs: a kind that gs complains about is
//! `repair` (G), a kind outside the standard where gs is silent is `content` (class 2). An image
//! that gs does not draw is not drawn here either; the rest goes with the gs values ('draft'). The
//! kinds that are not visible without data, and the unmeasured ones, belong to `ifpdf-image`.
//!
use std::ops::Range;
use std::sync::Arc;

use ifpdf_model::{Error, Name, Object, Page, Value};

use crate::Interpreter;
use crate::color::{ColorSpace, Src};
use crate::events::{NoSink, Span};
use crate::ops::{ImageRefusal, Nested};
use crate::run::{Repeats, Run};
use crate::space::device;

/// The masks of an image (§8.9.6).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Masks {
    /// `/ImageMask true`: a stencil mask in the fill colour.
    pub stencil: bool,
    /// `/Mask` as an array: a colour key mask.
    pub color_key: bool,
    /// `/Mask` as a stream: an explicit mask.
    pub explicit: bool,
    /// `/SMask` or `/SMaskInData`.
    pub soft: bool,
    /// The `/SMask` stream has `/Interpolate true`, direct or by reference; a damaged value is none.
    pub soft_interpolate: bool,
}

/// An image to draw.
#[derive(Clone, Debug)]
pub struct Image {
    /// The dictionary: the XObject stream, or the dictionary of an inline image (`BI … ID`, the
    /// keys as in the file).
    pub dict: Src,
    /// The space; `None` for a stencil mask and for a JPX without `/ColorSpace`.
    pub space: Option<Arc<ColorSpace>>,
    pub width: f64,
    pub height: f64,
    pub bits: Option<i64>,
    pub masks: Masks,
    /// The filters in order, the names as in the file (for an inline image, with the
    /// abbreviations); a shared `/Filter` object is one list per run.
    pub filters: Arc<[Name]>,
    /// The census features by filter, once per list.
    pub(crate) filter_features: Arc<[crate::census::Feature]>,
    pub decode: bool,
    pub interpolate: bool,
    /// The data of an inline image: from the byte after `ID` and the white-space to `EI`.
    pub data: Option<Span>,
    /// The space is the shared `Arc` of the run (an image XObject, a `/ColorSpace` resource of the
    /// inline image), not one parsed from the inline image dictionary at this `BI`.
    pub(crate) shared_space: bool,
    /// The space is written in the inline image dictionary as an array, not as a family or a
    /// `/ColorSpace` resource name: ISO 32000-2 §8.9.7 allows only a device space, an Indexed over
    /// one or a resource name there.
    pub(crate) written_space: bool,
    /// The bytes of the content stream of the inline image and the segment of its data in them: a
    /// slice without a copy.
    pub(crate) inline_bytes: Option<(Arc<[u8]>, Range<usize>)>,
    /// The kinds of the dictionary (R3): written at every drawing.
    pub(crate) notes: Arc<[DictNote]>,
    /// gs does not draw the image (kind G 'not drawn').
    pub(crate) skip: Skip,
    /// The space is an `/Indexed` whose table is shorter than (hival + 1)·m bytes, drawn as gs
    /// draws it: [`Image::short_table`].
    pub(crate) short_table: bool,
    /// The space, or each of the three below, is a default space applied in the content of a soft mask group (ISO 32000-2
    /// 8.6.5.6): a luminosity mask takes it by its own profile. The same space set explicitly has no
    /// mark.
    pub(crate) default_in_mask: bool,
    /// A JPX without `/ColorSpace`: the `/DefaultRGB` of the stream where the image is drawn
    /// (§8.6.5.6); the renderer takes it instead of DeviceRGB for `colr` 18, not for `colr` 16
    /// (measurement Sh0.6). `None` means no replacement.
    pub default_rgb: Option<Arc<ColorSpace>>,
    /// A JPX without `/ColorSpace`: the `/DefaultCMYK` of the stream; the renderer takes it instead
    /// of DeviceCMYK for `colr` 12. `None` means no replacement.
    ///
    pub default_cmyk: Option<Arc<ColorSpace>>,
    /// A JPX without `/ColorSpace`: the `/DefaultGray` of the stream (§8.6.5.6); the renderer takes
    /// it instead of the DeviceGray that ISO 32000-2 §7.4.9 selects for 1 channel without a
    /// supported `colr` box. gs does not apply `/DefaultGray` to `colr` 17 (`jpx_g_*`), the
    /// enumerated grey space: there it is not taken. `None` means no replacement.
    pub gray_default_space: Option<Arc<ColorSpace>>,
    /// `space` is the replacement of the `/ColorSpace` DeviceGray, DeviceRGB or DeviceCMYK of the
    /// dictionary by the `/Default*` of the stream (ISO 32000-2 §8.6.5.6); here it is the declared
    /// Device space: the default `/Decode` is that of it, [0 1] (Table 90), not by the `/Range` of
    /// the ICCBased replacement.
    pub declared_device: Option<ColorSpace>,
    /// The data of an unfiltered inline image that are its W·H bytes though `EI` does not follow
    /// them: the first `EI` comes before their end, after more bytes, or not at all; and the coded
    /// data of a filtered one that more bytes follow before `EI`, for the codings whose decoder
    /// refuses these. A reader that writes the data back (conversion, downsampling) keeps such an
    /// image as it is: its own data are not W·H bytes before `EI`.
    ///
    pub past_ei: bool,
    /// An inline image without a filter whose `/L` or `/Length` holds and is less than its W·H
    /// bytes (`content::Row::Short`): it is painted with its missing samples completed.
    pub short_data: bool,
}

/// Whether gs draws an image with the dictionary kind: by the measurement M8, gs finds some kinds
/// before the space is set (no colourant), some after (there is a colourant on `tiffsep`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Skip {
    #[default]
    No,
    /// The space is registered, there is no drawing.
    Paint,
    /// Neither a space nor a drawing.
    All,
}

impl<'d> Interpreter<'d> {
    /// The image XObject `value` read without page content, as `Do` reads it in a stream whose
    /// resources are empty: no `/Default*` replaces its space, and `/Alternates` is not asked. The
    /// data is not unpacked. `page`, any page of the document, gives the run its context only.
    /// A `/ColorSpace` (or `/CS`) `/G`, `/RGB` or `/CMYK` is its device space with or without
    /// [`Interpreter::set_gs_reading`], with the note of the page run ([`Image::drawn_repairs`]).
    /// `Err` holds the text of the refusal: a stream that is no image, a colour space that does
    /// not parse, an object that cannot be read, a limit.
    pub fn image(&self, page: &Page<'d>, value: &Value) -> Result<Image, String> {
        let mut sink = NoSink;
        let mut run = Run::new(self, page, &mut sink, Repeats::Run);
        let found = run
            .short_space(value)
            .and_then(|space| run.image_uncached(value, space, &mut Vec::new()));
        match found {
            Ok(Ok(image)) => Ok(image),
            Ok(Err(ImageRefusal::Space(text) | ImageRefusal::Other(text))) => Err(text),
            Err(error) => Err(error.to_string()),
        }
    }
}

impl Run<'_, '_> {
    /// The abbreviation of a device space that the image XObject `value` has as its `/ColorSpace`,
    /// else as its `/CS`: what the gs reading of the page run takes before any lookup of a name.
    ///
    fn short_space(&mut self, value: &Value) -> Result<Option<Nested>, Error> {
        for key in [&b"ColorSpace"[..], b"CS"] {
            let found = self.key(value, key)?;
            match found.as_ref().and_then(Value::object) {
                None | Some(Object::Null) => {}
                Some(Object::Name(name)) if device(name.as_bytes(), false).is_none() => {
                    let space = device(name.as_bytes(), true);
                    return Ok(space.map(|space| Nested::Device(name.clone(), space)));
                }
                Some(_) => return Ok(None),
            }
        }
        Ok(None)
    }
}

impl Image {
    /// The texts of the `pdf.gs_repair` notes of the dictionary that a run gives when it draws the
    /// image as gs draws it.
    pub fn drawn_repairs(&self) -> impl Iterator<Item = &str> {
        self.notes
            .iter()
            .filter(|note| note.kind == NoteKind::DrawnRepair)
            .map(|note| note.text.as_str())
    }

    /// The space where the run keeps it: that of an image XObject, or a `/ColorSpace` resource an
    /// inline image names. `None` for one read from the inline image's own dictionary, which is a
    /// new one at every `BI`: its address tells nothing.
    pub fn held_space(&self) -> Option<&Arc<ColorSpace>> {
        self.space.as_ref().filter(|_| self.shared_space)
    }

    pub fn inline(&self) -> bool {
        matches!(self.dict, Src::Inline(_))
    }

    /// Whether the image's space is an `/Indexed` whose table is shorter than (hival + 1)·m bytes
    /// (ISO 32000-2 §8.6.6.3) and the image is drawn as Ghostscript draws it, the missing bytes
    /// read as 0, with the note `pdf.gs_repair`. Elsewhere such a table is refused.
    ///
    pub fn short_table(&self) -> bool {
        self.short_table
    }

    /// Whether the image's space is a default space applied in the content of a soft mask group: a
    /// luminosity mask takes it by its own profile. For a JPX image without `/ColorSpace` it holds
    /// for `default_rgb`, `default_cmyk` and `gray_default_space`, not for a space of the image's
    /// data.
    #[doc(hidden)]
    pub fn default_in_mask(&self) -> bool {
        self.default_in_mask
    }

    /// A copy of the image whose samples are `samples`: 16-bit components of `space`, row by row,
    /// unfiltered, read with the default `/Decode`. The `/SMask` stays; a `/Mask`, a colour key and
    /// the dictionary do not, but for the `/Intent` of an image XObject. The render's de-matted
    /// image of ISO 32000-2 11.6.5.2 over a parent space its compositor holds no group of.
    ///
    pub fn with_samples(&self, space: Arc<ColorSpace>, samples: Arc<[u8]>) -> Image {
        let mut dict = ifpdf_model::Dict::default();
        if let Src::Value(value) = &self.dict
            && let Some(intent) = value.dict().and_then(|d| d.get(b"Intent"))
        {
            dict.insert(Name::new("Intent"), intent.clone());
        }
        let len = samples.len();
        Image {
            dict: Src::Inline(Object::Dict(dict)),
            space: Some(space),
            width: self.width,
            height: self.height,
            bits: Some(16),
            masks: Masks {
                soft: self.masks.soft,
                soft_interpolate: self.masks.soft_interpolate,
                ..Masks::default()
            },
            filters: Arc::from([]),
            filter_features: Arc::from([]),
            decode: false,
            interpolate: self.interpolate,
            data: None,
            shared_space: false,
            written_space: false,
            inline_bytes: Some((samples, 0..len)),
            notes: Arc::from([]),
            skip: Skip::No,
            short_table: false,
            default_in_mask: self.default_in_mask,
            default_rgb: None,
            default_cmyk: None,
            gray_default_space: None,
            declared_device: None,
            past_ei: false,
            short_data: false,
        }
    }

    /// The data of an inline image is a slice of the content stream, from the byte after `ID` to
    /// `EI`; for an XObject, `None`.
    pub fn inline_data(&self) -> Option<&[u8]> {
        let (bytes, range) = self.inline_bytes.as_ref()?;
        bytes.get(range.clone())
    }
}

/// A note of an image dictionary and its kind.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct DictNote {
    pub kind: NoteKind,
    pub text: String,
    /// The note leaves the image out, with this reason, wholly (true) or in part
    /// (an own mask dropped while the image is drawn), and the clauses of the rule its site
    /// applies to an image XObject and to an inline image where the text names two (None: the
    /// clause the text names).
    pub omit: Option<(&'static str, bool, Option<[&'static str; 2]>)>,
}

/// The kind of a [`DictNote`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NoteKind {
    /// Class G, refusing (`Run::repair`).
    Repair,
    /// Class G drawn as gs draws it (`Run::drawn_repair`).
    DrawnRepair,
    /// Class G drawn as gs draws it, which gs stops on under `-dPDFSTOPONERROR`
    /// (`Run::stop_repair`).
    StopRepair,
    /// Class 2 (`pdf.content`).
    Content,
    /// Class 1≠ (`pdf.gs_reading`).
    Reading,
    /// By the standard, gs differently (`pdf.by_standard`).
    Standard,
}

/// The values of the dictionary keys after dereferencing; arrays by elements (`None` means not a
/// number).
#[derive(Default)]
pub(crate) struct DictKeys<'o> {
    pub width: Option<&'o Object>,
    pub height: Option<&'o Object>,
    pub bits: Option<&'o Object>,
    pub decode: Option<Vec<Option<f64>>>,
    /// `/Mask` as an array.
    pub key: Option<Vec<Option<f64>>>,
    pub intent: Option<&'o Object>,
    pub interpolate: Option<&'o Object>,
    /// Key abbreviations in an XObject (E13).
    pub abbreviated: Vec<&'static str>,
    /// The full names in an XObject beside an abbreviation of another value, both named.
    pub beside: Vec<String>,
}

/// The check result: the values that gs takes, the kinds and the 'not drawn' flag.
pub(crate) struct Checked {
    pub width: f64,
    pub height: f64,
    pub bits: Option<i64>,
    pub notes: Vec<DictNote>,
    pub skip: Skip,
}

/// An image description suitable for the check.
pub(crate) struct Shape {
    /// The stencil mask after the rule E8, E9.
    pub stencil: bool,
    /// The components of a space; `None` means unknown (JPX without `/ColorSpace`).
    pub components: Option<usize>,
    /// The last filter is `JPXDecode`: the bit depth and the space come from the file.
    pub jpx: bool,
}

const INTENTS: [&[u8]; 4] = [
    b"AbsoluteColorimetric",
    b"RelativeColorimetric",
    b"Saturation",
    b"Perceptual",
];

/// The dictionary check by the table R3 (M8). The sizes: `None` at a key means the caller has
/// already refused ('no /Width').
pub(crate) fn check_dict(keys: &DictKeys<'_>, shape: &Shape) -> Checked {
    let mut notes = Vec::new();
    let mut skip = Skip::No;
    // A kind 'after the space' does not cancel a kind 'before it'.
    let paint_off = |skip: &mut Skip| {
        if *skip == Skip::No {
            *skip = Skip::Paint;
        }
    };
    let repair = |notes: &mut Vec<DictNote>, text: String| {
        notes.push(DictNote {
            kind: NoteKind::Repair,
            text,
            omit: None,
        })
    };
    let content = |notes: &mut Vec<DictNote>, text: String| {
        notes.push(DictNote {
            kind: NoteKind::Content,
            text,
            omit: None,
        })
    };
    // The last note leaves the image out for `reason`.
    let left_out = |notes: &mut Vec<DictNote>, reason: &'static str, whole: bool| {
        if let Some(note) = notes.last_mut() {
            note.omit = Some((reason, whole, None));
        }
    };
    for short in &keys.abbreviated {
        repair(
            &mut notes,
            format!("abbreviation /{short} in an image XObject dictionary: accepted"),
        );
    }
    if !keys.beside.is_empty() {
        notes.push(DictNote {
            kind: NoteKind::Standard,
            text: format!(
                "image XObject: {}: by the standard (ISO 32000-2 8.9.7) the full name is taken",
                keys.beside.join(", ")
            ),
            omit: None,
        });
    }
    let size = |value: Option<&Object>, what: &str, notes: &mut Vec<DictNote>| -> f64 {
        let Some(number) = value.and_then(crate::read::number) else {
            return 0.0;
        };
        if number < 0.0 {
            // 0 is taken: there is no drawing after the space is set (SG8).
            repair(notes, format!("negative /{what}: 0 is taken"));
            return 0.0;
        }
        let whole = number.trunc();
        let fraction = number - whole;
        if fraction >= 0.5 {
            repair(
                notes,
                format!(
                    "fractional /{what} with a fraction of at least 0.5: the integer part is taken"
                ),
            );
        } else if fraction > 0.0 {
            content(
                notes,
                format!("fractional /{what}: the integer part is taken (class 2)"),
            );
        }
        whole
    };
    let width = size(keys.width, "Width", &mut notes);
    let height = size(keys.height, "Height", &mut notes);
    let mut bits = None;
    if shape.stencil {
        match keys.bits {
            None => bits = Some(1),
            Some(object) => match crate::read::number(object) {
                Some(1.0) => bits = Some(1),
                // Table 87: with ImageMask true BitsPerComponent "shall be 1"; gs complains and
                // does not draw it (E7). Read by the standard: not drawn, a `pdf.content` note.
                //
                _ => {
                    content(
                        &mut notes,
                        "ImageMask with /BitsPerComponent other than 1 (ISO 32000-2 Table 87): not drawn"
                            .into(),
                    );
                    left_out(&mut notes, "image_dict", true);
                    skip = Skip::All;
                }
            },
        }
    } else {
        match keys.bits {
            None if shape.jpx => {}
            None => {
                content(
                    &mut notes,
                    "no /BitsPerComponent: 1 is taken (class 2)".into(),
                );
                bits = Some(1);
            }
            Some(object) => {
                let value = crate::read::number(object);
                match value {
                    Some(v) if [1.0, 2.0, 4.0, 8.0, 16.0].contains(&v) => {
                        if matches!(object, Object::Real(_)) {
                            repair(&mut notes, "/BitsPerComponent written as a fraction".into());
                        }
                        bits = Some(v as i64);
                    }
                    _ if shape.jpx => {}
                    _ => {
                        repair(
                            &mut notes,
                            "/BitsPerComponent is not one of 1, 2, 4, 8, 16: not drawn".into(),
                        );
                        left_out(&mut notes, "image_dict", true);
                        skip = Skip::All;
                    }
                }
            }
        }
    }
    let pairs = shape.components;
    // A space of no components is a Pattern space without an underlying one: an image's space is
    // any but Pattern (ISO 32000-2 Table 87; an inline image's, 8.9.7). The image is not drawn.
    //
    if pairs == Some(0) && !shape.stencil && !shape.jpx {
        content(
            &mut notes,
            "image /ColorSpace is a Pattern colour space (ISO 32000-2 Table 87; 8.9.7 for an inline image): not drawn"
                .into(),
        );
        if let Some(note) = notes.last_mut() {
            note.omit = Some((
                "image_dict",
                true,
                Some(["ISO 32000-2 Table 87", "ISO 32000-2 8.9.7"]),
            ));
        }
        skip = Skip::All;
    }
    if let Some(decode) = &keys.decode {
        if decode.iter().any(Option::is_none) {
            repair(&mut notes, "/Decode with a non-number: not drawn".into());
            left_out(&mut notes, "image_dict", true);
            paint_off(&mut skip);
        } else if decode.len() % 2 == 0
            && let Some(n) = pairs
        {
            if decode.len() < 2 * n {
                content(
                    &mut notes,
                    "/Decode shorter than 2·n: the missing pairs are [0 1] (class 2)".into(),
                );
            } else if decode.len() > 2 * n {
                content(
                    &mut notes,
                    "/Decode longer than 2·n: the extra has no effect (class 2)".into(),
                );
            }
        }
    }
    if let Some(key) = &keys.key
        && let Some(n) = pairs
        && !shape.stencil
    {
        let numbers: Vec<f64> = key.iter().map(|v| v.unwrap_or(f64::NAN)).collect();
        let max = bits.map(|b| ((1u64 << b.clamp(1, 16)) - 1) as f64);
        if numbers.iter().any(|v| *v < 0.0) {
            repair(&mut notes, "/Mask with a negative number: not drawn".into());
            left_out(&mut notes, "image_dict", true);
            paint_off(&mut skip);
        } else if numbers.len() < 2 * n {
            content(
                &mut notes,
                "/Mask shorter than 2·n (ISO 32000-2 8.9.6.4): the key has no effect (class 2)"
                    .into(),
            );
            left_out(&mut notes, "mask_dropped", false);
        } else if numbers.len() == 2 * n {
            if numbers.iter().any(|v| v.fract() != 0.0) {
                repair(&mut notes, "/Mask with a fractional number".into());
            }
            if let Some(max) = max
                && numbers.iter().any(|v| (*v + 0.5).trunc() > max)
            {
                repair(&mut notes, "/Mask with a number above 2^bpc − 1".into());
            }
            if numbers
                .chunks(2)
                .any(|pair| matches!(pair, [min, max] if (min + 0.5).trunc() > (max + 0.5).trunc()))
            {
                content(
                    &mut notes,
                    "/Mask: min is greater than max: the key has no effect (class 2)".into(),
                );
                left_out(&mut notes, "mask_dropped", false);
            }
        }
    }
    match keys.intent {
        None => {}
        Some(Object::Name(name)) if INTENTS.contains(&name.as_bytes()) => {}
        Some(Object::Name(_)) => content(
            &mut notes,
            "/Intent is an unknown name: RelativeColorimetric (ISO 32000-2 §8.6.5.8)".into(),
        ),
        Some(_) => {
            repair(&mut notes, "/Intent is not a name: not drawn".into());
            left_out(&mut notes, "image_dict", true);
            skip = Skip::All;
        }
    }
    if let Some(object) = keys.interpolate
        && !matches!(object, Object::Bool(_))
    {
        repair(
            &mut notes,
            "/Interpolate is not a boolean: not drawn".into(),
        );
        left_out(&mut notes, "image_dict", true);
        skip = Skip::All;
    }
    Checked {
        width,
        height,
        bits,
        notes,
        skip,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{Flow, Paint, PaintKind, Sink};
    use ifpdf_model::{Bytes, Document, Limits, Omitted};

    /// The held space of each image.
    #[derive(Default)]
    struct Held(Vec<Option<Arc<ColorSpace>>>);

    impl Sink for Held {
        fn omitted(&mut self, _: Omitted) {}
        fn paint(&mut self, paint: &Paint<'_>) -> Flow {
            if let PaintKind::Image(image) = &paint.kind {
                self.0.push(image.held_space().cloned());
            }
            Flow::Continue
        }
    }

    /// A resource that an inline image names is one space at each `BI`; a space of the image's
    /// own dictionary is held by nobody else.
    #[test]
    fn an_inline_image_holds_the_space_of_a_resource() {
        let image = |space: &str| format!("BI /W 1 /H 1 /BPC 8 /CS {space} ID 0 EI\n");
        let content = [
            image("/N"),
            image("/N"),
            image("[/I /RGB 0 <000000>]"),
            image("/G"),
        ]
        .concat();
        let space =
            "[/Separation /X /DeviceGray <</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1>>]";
        let objects = [
            "<</Type /Catalog /Pages 2 0 R>>".to_owned(),
            "<</Type /Pages /Kids [3 0 R] /Count 1>>".to_owned(),
            format!("<</Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Contents 4 0 R /Resources <</ColorSpace <</N {space}>>>>>>"),
            format!("<</Length {}>>\nstream\n{content}\nendstream", content.len()),
        ]
        .map(String::into_bytes);
        let bytes = ifpdf_cos::testing::document(&objects);
        let doc = Document::open(Bytes::from(bytes), &Limits::default()).expect("file");
        let page = doc.page(1).expect("page").expect("page");
        let mut held = Held::default();
        Interpreter::new(&doc, crate::Options::default())
            .expect("interpreter")
            .value
            .run(&page, &mut held)
            .expect("run");
        let [Some(first), Some(second), None, None] = held.0.as_slice() else {
            panic!("{:?}", held.0);
        };
        assert!(Arc::ptr_eq(first, second));
    }
}
