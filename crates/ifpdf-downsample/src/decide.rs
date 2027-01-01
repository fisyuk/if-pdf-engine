//! Decision on an image and the new bytes (T2, T4–T9, T16, T17).
//!
//! All on `&Document`, before writing: decompression (`ifpdf_image::open`) → downsampling
//! (`Resampler`) → compression (`encode`); image refusals go to `Report::kept`, a refusal of the
//! whole document — only the limit (`transform.limit`).
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_color::{Converter, Intent};
use ifpdf_content::{ColorSpace, Flow, Image, Inks, Src};
use ifpdf_image::encode::{self, Dct, Encode, Encoded, Estimator, Shape};
use ifpdf_image::resample::{self, Method, Resampler, Size};
use ifpdf_image::smask::Soft;
use ifpdf_image::{Codec, JpxColor, Layout, Opened};
use ifpdf_model::filter::Work;
use ifpdf_model::{Dict, Document, Name, ObjId, Object, Version};

use crate::inline::{self, InlineChange, InlineSrc};
use crate::reads::{Lent, Reading, Reads, deref};
use crate::scan::{Painted, Scan};
use crate::shared;
use crate::{
    ClassEncode, ClassReport, Error, ImagePlan, Kind, Limits, MonoEncode, Place, Reason,
    Recompress, Reencode, Report, TWO_PARTS, Target, codes,
};

mod chosen;

pub(crate) use chosen::Chosen;

/// Image class (T4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Class {
    Color,
    Gray,
    Mono,
}

/// The new dictionary and data of an image XObject (written to the same number).
pub(crate) struct Change {
    pub id: ObjId,
    pub dict: Dict,
    pub data: Vec<u8>,
    /// What it takes of `Limits::document`.
    held: u64,
}

/// What to do with the image.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    Resample(Size),
    Reencode,
    Below,
}

/// Information about the opened image.
struct Facts {
    layout: Layout,
    class: Class,
    indexed: bool,
    color_key: bool,
    rgb: bool,
    /// Output colour space (the task does not do colour conversion): the DCT class of 3 components.
    space: Option<Arc<ColorSpace>>,
    smask: bool,
}

/// The class (T4). `/SMask` (`soft`) — class G at any bit depth; the sample choice at 1 bit — as
/// for the others ([`downsampling`]).
fn class_of(soft: bool, stencil: bool, components: usize, bits: u8, indexed: bool) -> Class {
    if soft && components == 1 {
        Class::Gray
    } else if stencil || (components == 1 && bits == 1 && !indexed) {
        Class::Mono
    } else if components == 1 && !indexed {
        Class::Gray
    } else {
        Class::Color
    }
}

fn facts(doc: &Document, image: &Image, opened: &Opened<'_>, dict: &Dict, soft: bool) -> Facts {
    let layout = opened.layout();
    let space = image.space.as_deref();
    let indexed = matches!(space, Some(ColorSpace::Indexed { .. }));
    let class = class_of(
        soft,
        layout.stencil,
        usize::from(layout.components),
        layout.bits,
        indexed,
    );
    let rgb = match space {
        Some(ColorSpace::DeviceRGB | ColorSpace::CalRGB(_)) => true,
        Some(ColorSpace::IccBased {
            n: 3, alternate, ..
        }) => !matches!(alternate.as_deref(), Some(ColorSpace::Lab(_))),
        None => layout.jpx == Some(JpxColor::Rgb),
        _ => false,
    };
    Facts {
        class,
        indexed,
        color_key: opened.color_key().is_some(),
        rgb,
        space: image.space.clone(),
        smask: has(doc, dict, b"SMask"),
        layout,
    }
}

/// What the plan's answer takes from an image besides its size and drawings.
#[derive(Clone, Copy, Debug)]
struct Traits {
    class: Class,
    codec: Codec,
    bits: u8,
    indexed: bool,
    color_key: bool,
    smask: bool,
}

impl Facts {
    fn traits(&self) -> Traits {
        Traits {
            class: self.class,
            codec: self.layout.codec,
            bits: self.layout.bits,
            indexed: self.indexed,
            color_key: self.color_key,
            smask: self.smask,
        }
    }
}

/// What is known without decoding of an image the step cannot convert: a refusal counts only if
/// the plan would change the image ([`Known::changes`]).
struct Known {
    /// Every combination the image may have: one if it opened.
    traits: Vec<Traits>,
    /// `/Width` and `/Height`; `None` — absent or not a size.
    size: Option<(u32, u32)>,
}

impl Known {
    fn opened(f: &Facts) -> Known {
        Known {
            traits: vec![f.traits()],
            size: Some((f.layout.width, f.layout.height)),
        }
    }

    /// An image that does not open, by its event and dictionary; `soft` — an `/SMask`.
    fn image(doc: &Document, image: &Image, dict: &Dict, soft: bool) -> Known {
        let space = image
            .space
            .as_deref()
            .map(|s| (s.components(), matches!(s, ColorSpace::Indexed { .. })));
        Known {
            traits: traits(
                doc,
                dict,
                &[soft],
                image.masks.stencil,
                space,
                image.bits,
                codec_of(image.filters.iter().map(Name::as_bytes)),
            ),
            size: size_of(image.width, image.height),
        }
    }

    /// An image XObject without an event, by its dictionary; `stencil` — a `/Mask` stream. One
    /// that is no `/Mask` may be the `/SMask` of an image not drawn: both classes count.
    fn dict(doc: &Document, d: &Dict, stencil: bool) -> Known {
        let get = |key: &[u8]| d.get(key).and_then(|o| deref(doc, o));
        let number = |key: &[u8]| match get(key).as_ref().and_then(Lent::object) {
            Some(Object::Int(i)) => *i as f64,
            Some(Object::Real(r)) => r.value(),
            _ => 0.0,
        };
        // The filters of an external file are `/FFilter` (Table 5).
        let filter = get(if d.get(b"F").is_some() {
            b"FFilter"
        } else {
            b"Filter"
        });
        let codec = match filter.as_ref().and_then(Lent::array) {
            Some(items) => items
                .iter()
                .filter_map(|item| deref(doc, item))
                .map(|item| codec_of(item.name().into_iter()))
                .find(|codec| *codec != Codec::None)
                .unwrap_or(Codec::None),
            None => codec_of(filter.as_ref().and_then(Lent::name).into_iter()),
        };
        let mask = get(b"ImageMask");
        let stencil = stencil
            || matches!(
                mask.as_ref().and_then(Lent::object),
                Some(Object::Bool(true))
            );
        Known {
            traits: traits(
                doc,
                d,
                &[false, true],
                stencil,
                dict_space(doc, d),
                get(b"BitsPerComponent").and_then(|bits| bits.int()),
                codec,
            ),
            size: size_of(number(b"Width"), number(b"Height")),
        }
    }

    /// Whether the plan would change the image if it could be converted. `matrices` — its
    /// drawings, `None` if not all of them are seen. An unknown size or resolution counts as one
    /// above the threshold.
    fn changes(&self, plan: &ImagePlan, matrices: Option<&[[f64; 4]]>) -> bool {
        self.traits.iter().any(|t| {
            reencodes(plan, t)
                || match (self.size, matrices) {
                    (Some((w, h)), Some(m)) => resampled(plan, t, w, h, m).is_some(),
                    _ => downsampling(plan, t).is_some(),
                }
        })
    }

    /// Counts an image left as written because the plan asks nothing of it.
    fn count(&self, matrices: &[[f64; 4]], report: &mut Report) {
        let class = self.traits.first().map_or(Class::Color, |t| t.class);
        let c = class_report(report, class);
        if Painted::ppi(matrices, 1, 1).is_some() {
            c.below += 1;
        } else {
            c.unpainted += 1;
        }
    }
}

/// The combinations an image that does not open may have: the space, the bits (for JPX they are
/// those of the codestream) and the effect of a colour key, where they are not known.
fn traits(
    doc: &Document,
    dict: &Dict,
    soft: &[bool],
    stencil: bool,
    space: Option<(usize, bool)>,
    bits: Option<i64>,
    codec: Codec,
) -> Vec<Traits> {
    let spaces = match space {
        _ if stencil => vec![(1, false)],
        Some(s) => vec![s],
        None => vec![(3, false), (1, false)],
    };
    let bits = match bits {
        _ if stencil => vec![1],
        Some(b @ (1 | 2 | 4 | 8 | 16)) if codec != Codec::Jpx => vec![b as u8],
        _ => vec![8, 1],
    };
    let key = dict
        .get(b"Mask")
        .and_then(|o| deref(doc, o))
        .is_some_and(|o| o.array().is_some());
    let keys: &[bool] = if key { &[true, false] } else { &[false] };
    let mut out = Vec::new();
    for &(components, indexed) in &spaces {
        for &bits in &bits {
            for &soft in soft {
                for &color_key in keys {
                    out.push(Traits {
                        class: class_of(soft, stencil, components, bits, indexed),
                        codec,
                        bits,
                        indexed,
                        color_key,
                        smask: has(doc, dict, b"SMask"),
                    });
                }
            }
        }
    }
    out
}

fn size_of(width: f64, height: f64) -> Option<(u32, u32)> {
    let side = |v: f64| (v >= 1.0 && v <= f64::from(u32::MAX)).then_some(v as u32);
    side(width).zip(side(height))
}

/// The image codec of a filter chain (Table 6; the abbreviations of inline images, Table 92).
fn codec_of<'a>(mut filters: impl Iterator<Item = &'a [u8]>) -> Codec {
    filters
        .find_map(|name| match name {
            b"DCTDecode" | b"DCT" => Some(Codec::Dct),
            b"JPXDecode" => Some(Codec::Jpx),
            b"JBIG2Decode" => Some(Codec::Jbig2),
            b"CCITTFaxDecode" | b"CCF" => Some(Codec::Ccitt),
            _ => None,
        })
        .unwrap_or(Codec::None)
}

/// [`Known`] of a drawn image whose refusal came before it was opened: by the opened image, else by
/// its dictionary.
fn known(
    doc: &Document,
    image: &Image,
    dict: &Dict,
    data: Option<&[u8]>,
    limits: &Limits,
    reading: Reading<'_>,
) -> Result<Known, Error> {
    let mut work = Work::new(usize::MAX);
    let opened = ifpdf_image::open(doc, image, data, &limits.image, &mut work);
    reading.ended(&work)?;
    Ok(match opened {
        Ok(opened) => Known::opened(&facts(doc, image, &opened, dict, false)),
        Err(_) => Known::image(doc, image, dict, false),
    })
}

/// The dictionary of an image XObject event.
fn event_dict(image: &Image) -> Option<&Dict> {
    Some(&image.dict.value()?.stream()?.dict)
}

/// [`Known`] of the mask `mid` that is kept or shared, an `/SMask` when `soft`; `parent`: an image
/// drawn with it.
fn mask_known(
    doc: &Document,
    scan: &Scan,
    mid: ObjId,
    soft: bool,
    parent: Option<ObjId>,
    limits: &Limits,
    reads: &Reads,
) -> Result<Option<Known>, Error> {
    let object = Lent::of(doc, mid);
    let Some(stream) = object.as_ref().and_then(Lent::stream) else {
        return Ok(None);
    };
    if !soft {
        return Ok(Some(Known::dict(doc, &stream.dict, true)));
    }
    let parent = parent
        .and_then(|id| scan.painted.get(&Target::Object(id)))
        .and_then(|painted| painted.image.as_ref());
    let Some(Ok(mut sm)) = parent.map(|parent| smask_image(doc, parent)) else {
        return Ok(None);
    };
    let by_dict = Known::image(doc, &sm, &stream.dict, true);
    let reading = reads.image(&sm, Target::Object(mid));
    let mut work = Work::new(usize::MAX);
    let opened = ifpdf_image::smask::open_smask(doc, &mut sm, &limits.image, &mut work);
    reading.ended(&work)?;
    Ok(Some(match opened {
        Ok((opened, sm)) => Known::opened(&facts(doc, sm, &opened, &stream.dict, true)),
        Err(_) => by_dict,
    }))
}

/// The drawings to judge an image kept for `reason` by: on a page with an incomplete run not all
/// of them are seen.
fn seen<'a>(reason: &Reason, matrices: &'a [[f64; 4]]) -> Option<&'a [[f64; 4]]> {
    (*reason != Reason::IncompleteRun).then_some(matrices)
}

/// The reason to keep an image that did not open with the error `e`; `None` — the plan would not
/// change it, and it stays as written without a refusal, a limit included.
fn unopened(
    plan: &ImagePlan,
    known: &Known,
    matrices: &[[f64; 4]],
    target: Target,
    e: ifpdf_image::Error,
    report: &mut Report,
) -> Result<Option<Reason>, Error> {
    if known.changes(plan, Some(matrices)) {
        return refused(target, e).map(Some);
    }
    known.count(matrices, report);
    Ok(None)
}

fn class_report(report: &mut Report, class: Class) -> &mut ClassReport {
    match class {
        Class::Color => &mut report.color,
        Class::Gray => &mut report.gray,
        Class::Mono => &mut report.mono,
    }
}

fn limit_error(target: Target, e: impl std::fmt::Display) -> Error {
    Error::at(codes::LIMIT, e.to_string(), Place::Image(target))
}

/// Count of bytes against the limit; `what` — what is counted (for the error text).
fn charge(sum: &mut u64, n: usize, limit: u64, what: &str, target: Target) -> Result<(), Error> {
    match sum.checked_add(n as u64).filter(|s| *s <= limit) {
        Some(s) => {
            *sum = s;
            Ok(())
        }
        None => Err(limit_error(
            target,
            format!("{what}: {} + {n} bytes, limit {limit}", *sum),
        )),
    }
}

/// New document data kept in memory until writing (`Limits::document`): every prepared edit — an
/// XObject, a mask, an inline image — counts before the transaction.
pub(crate) struct Held {
    sum: u64,
    limit: u64,
}

impl Held {
    pub(crate) fn new(limits: &Limits) -> Held {
        Held {
            sum: 0,
            limit: limits.document,
        }
    }
}

/// An image refusal, sorted by cause: a limit — a document error; a shape the standard forbids
/// ([`ifpdf_image::Error::Forbidden`]) — not drawn by any reader; anything else, repaired data
/// included — 'damaged' (T17): the engine cannot read it, another reader may.
fn refused(target: Target, e: ifpdf_image::Error) -> Result<Reason, Error> {
    // The drawn kinds of the render keep their former reason here.
    let e = e.undrawn();
    match e {
        ifpdf_image::Error::Limit { .. } => Err(limit_error(target, format!("{e:?}"))),
        ifpdf_image::Error::Forbidden { .. } => Ok(Reason::NotDrawn),
        other => Ok(Reason::Damaged(format!("{other:?}"))),
    }
}

/// The `/SMask` event of `parent` as the render reads it, for a mask [`decide`] gave a target:
/// only [`Soft::Image`] reaches here; another outcome is a `NotReady` error with its text.
///
fn smask_image(doc: &Document, parent: &Image) -> Result<Image, ifpdf_image::Error> {
    match ifpdf_image::smask::read(doc, parent)? {
        Soft::Image(image, ..) => Ok(*image),
        Soft::Ignored => Err(ifpdf_image::Error::NotReady("/SMask ignored".into())),
        Soft::Dropped(text) | Soft::Unmodeled(text) => {
            Err(ifpdf_image::Error::NotReady(text.into()))
        }
        Soft::Forbidden(text) => Err(ifpdf_image::Error::NotReady(text)),
    }
}

/// How [`decide`] takes a parent's `/SMask` or `/Mask` stream: the mask's target, with
/// whether it has a `/Matte` the reading keeps; no target (an ignored or dropped `/SMask`);
/// the parent not drawn (a forbidden `/SMask` or `/Mask` shape).
enum MaskRoute {
    Target { matte: bool },
    None,
    NotDrawn,
}

/// The route of the mask `mid` (`src`, an `/SMask` when `soft`) of the parent `image`; `note` takes
/// the notes at the mask.
#[allow(clippy::too_many_arguments)]
fn mask_route(
    doc: &Document,
    image: &Image,
    soft: bool,
    mid: ObjId,
    src: &Src,
    limits: &Limits,
    reads: &Reads,
    note: &mut dyn FnMut((Target, String)),
) -> Result<Result<MaskRoute, ifpdf_image::Error>, Error> {
    if !soft {
        // The stream alone tells it, whatever image it masks.
        let forbidden = reads.forbidden(doc, mid, || {
            let mut work = Work::new(usize::MAX);
            let opened = ifpdf_image::open_mask(doc, src, &limits.image, &mut work);
            reads.mask(doc, src, Target::Object(mid)).ended(&work)?;
            Ok(matches!(opened, Err(ifpdf_image::Error::Forbidden { .. })))
        })?;
        return Ok(Ok(if forbidden {
            MaskRoute::NotDrawn
        } else {
            MaskRoute::Target { matte: false }
        }));
    }
    let read = match ifpdf_image::smask::read(doc, image) {
        Ok(read) => read,
        Err(error) => return Ok(Err(error)),
    };
    Ok(Ok(match read {
        Soft::Image(_, matte, notes) => {
            for (_, text) in notes.into_iter().filter(|(code, _)| *code == "pdf.content") {
                note((Target::Object(mid), text));
            }
            MaskRoute::Target {
                matte: matte.is_some(),
            }
        }
        Soft::Forbidden(_) => MaskRoute::NotDrawn,
        // `Unmodeled` comes only without an `/SMask` key, which no route reads.
        Soft::Ignored | Soft::Dropped(_) | Soft::Unmodeled(_) => MaskRoute::None,
    }))
}

/// The downsampling rule of the image: target, threshold, kind (T4).
fn downsampling(plan: &ImagePlan, t: &Traits) -> Option<(f64, f64, resample::Kind)> {
    let rule = match t.class {
        Class::Mono => {
            return plan
                .mono
                .downsample
                .map(|d| (d.target, d.threshold, resample::Kind::Pick));
        }
        Class::Color => &plan.color,
        Class::Gray => &plan.gray,
    };
    let pick = t.indexed || t.color_key || t.bits == 1;
    rule.downsample.map(|d| {
        let kind = match (pick, d.kind) {
            (true, _) => resample::Kind::Pick,
            (false, Kind::Subsample) => resample::Kind::Subsample,
            (false, Kind::Average) => resample::Kind::Average,
            (false, Kind::Bicubic) => resample::Kind::Bicubic,
        };
        (d.target, d.threshold, kind)
    })
}

/// The size the plan downsamples an image `width × height` to; `None` — it does not (T2).
fn resampled(
    plan: &ImagePlan,
    t: &Traits,
    width: u32,
    height: u32,
    matrices: &[[f64; 4]],
) -> Option<Size> {
    let (target, threshold, kind) = downsampling(plan, t)?;
    let ppi = Painted::ppi(matrices, width, height)?;
    resample::plan(width, height, ppi, target, threshold, kind)
}

/// Whether the plan re-encodes the image without downsampling (T8, T9).
fn reencodes(plan: &ImagePlan, t: &Traits) -> bool {
    let rule = match t.class {
        Class::Mono => return false,
        Class::Color => &plan.color,
        Class::Gray => &plan.gray,
    };
    match t.codec {
        Codec::Dct => match plan.reencode_dct {
            Reencode::All => true,
            Reencode::Masked => t.smask || t.color_key,
            Reencode::Off => false,
        },
        Codec::Jpx => plan.reencode_jpx,
        Codec::None => {
            let lossless = matches!(t.bits, 8 | 16) && !t.indexed && !t.color_key;
            lossless
                && matches!(
                    (rule.recompress, rule.encode),
                    (Recompress::Lossy, ClassEncode::Dct(_))
                        | (Recompress::Auto, ClassEncode::Dct(_) | ClassEncode::Auto(_))
                )
        }
        Codec::Ccitt | Codec::Jbig2 => false,
    }
}

/// Decision without decompression: downsample, recompress or keep (T2, T4, T8, T9). A JPX the step
/// cannot write back is refused only where the plan would change it.
fn action(
    plan: &ImagePlan,
    f: &Facts,
    in_data: i64,
    matrices: &[[f64; 4]],
) -> Result<Action, Reason> {
    let l = &f.layout;
    let t = f.traits();
    let act = match resampled(plan, &t, l.width, l.height, matrices) {
        Some(size) => Action::Resample(size),
        None if reencodes(plan, &t) => Action::Reencode,
        None => return Ok(Action::Below),
    };
    if l.codec == Codec::Jpx {
        if in_data != 0 {
            return Err(Reason::SMaskInData);
        }
        if !matches!(
            l.jpx,
            None | Some(JpxColor::Cmyk | JpxColor::Rgb | JpxColor::Gray)
        ) {
            return Err(Reason::Jpx);
        }
    }
    Ok(act)
}

/// Output samples: decompression of all rows and downsampling; `Err(Reason)` — damaged (T17).
fn samples(
    opened: &mut Opened<'_>,
    f: &Facts,
    action: Action,
    depth: Option<u8>,
    limits: &Limits,
    target: Target,
    work: &mut Work,
) -> Result<Result<(Shape, Vec<u8>), Reason>, Error> {
    let l = &f.layout;
    let mut out = Vec::new();
    let mut failure: Option<ifpdf_image::Error> = None;
    let shape;
    let notes = match action {
        Action::Resample(size) => {
            let mut r = match Resampler::new(
                l.width,
                l.height,
                l.components,
                l.bits,
                &size,
                depth,
                &limits.image,
            ) {
                Ok(r) => r,
                Err(e) => return refused(target, e).map(Err),
            };
            let (w, h, bits) = r.output();
            shape = Shape {
                width: w,
                height: h,
                components: l.components,
                bits,
                rgb: f.rgb,
            };
            let notes = opened.rows(work, |_, row| {
                match r.push(row, &mut |_, o| out.extend_from_slice(o)) {
                    Ok(()) => Flow::Continue,
                    Err(e) => {
                        failure = Some(e);
                        Flow::Stop
                    }
                }
            });
            if failure.is_none()
                && notes.is_ok()
                && let Err(e) = r.finish()
            {
                failure = Some(e);
            }
            notes
        }
        _ => {
            shape = Shape {
                width: l.width,
                height: l.height,
                components: l.components,
                bits: l.bits,
                rgb: f.rgb,
            };
            let cap = limits.image.image_bytes;
            opened.rows(work, |_, row| {
                if (out.len() + row.len()) as u64 > cap {
                    failure = Some(ifpdf_image::Error::Limit {
                        what: "output image",
                        need: (out.len() + row.len()) as u64,
                        limit: cap,
                    });
                    return Flow::Stop;
                }
                out.extend_from_slice(row);
                Flow::Continue
            })
        }
    };
    if let Some(e) = failure {
        return refused(target, e).map(Err);
    }
    let notes = match notes {
        Ok(n) => n.undrawn(),
        Err(e) => return refused(target, e).map(Err),
    };
    if !notes.repairs.is_empty() || !notes.not_ready.is_empty() {
        let mut text = notes.repairs.clone();
        text.extend(notes.not_ready.iter().cloned());
        return Ok(Err(Reason::Damaged(text.join("; "))));
    }
    if out.len() != shape.row_bytes() * shape.height as usize {
        return Ok(Err(Reason::Damaged(format!(
            "rows fewer than the height: {} bytes of {}",
            out.len(),
            shape.row_bytes() * shape.height as usize
        ))));
    }
    Ok(Ok((shape, out)))
}

/// Class of a three-component output space for DCT: the subsampling and the Adobe byte follow
/// from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tri {
    /// Primary colours in RGB are 'pure': subsampling by the plan, YCbCr at any `transform`.
    Rgb,
    /// The first component is lightness: subsampling by the plan, no conversion at any `transform`.
    Lab,
    /// Others: 1×1 for all components (the plan's subsampling does not apply); the plan's
    /// `transform`, without it — YCbCr.
    Other,
}

/// DCT parameters of an image: for 3 components — by the output space class ([`Tri`]); for 1
/// and 4 — the plan as is (for 1 `transform` does not apply, for 4 `Some(true)` — YCCK).
///
fn dct_for(doc: &Document, f: &Facts, shape: &Shape, d: Dct) -> Dct {
    if shape.components != 3 {
        return d;
    }
    match tri(doc, f.space.as_ref()) {
        Tri::Rgb => Dct {
            transform: Some(true),
            ..d
        },
        Tri::Lab => Dct {
            transform: Some(false),
            ..d
        },
        Tri::Other => Dct {
            sampling: crate::Subsampling::S444,
            transform: Some(d.transform.unwrap_or(true)),
            ..d
        },
    }
}

/// Space class. A JPX without `/ColorSpace` is written `/DeviceRGB` (T9) — 'RGB'; colour conversion
/// failed — 'other'.
fn tri(doc: &Document, space: Option<&Arc<ColorSpace>>) -> Tri {
    match space {
        None => Tri::Rgb,
        Some(space) if matches!(**space, ColorSpace::DeviceRGB) => Tri::Rgb,
        Some(space) => classify(doc, space).unwrap_or(Tri::Other),
    }
}

/// Seven colours of the space — into the 8-bit RGB of the recipe (rendering intent Relative): K —
/// all components at the lower bound, P_j — component j at the upper, the rest at the lower; d_j —
/// the absolute values of the differences RGB(P_j) − RGB(K). 'RGB' — for each j the channel j in
/// d_j is more than four times each of the other two (strictly); otherwise 'Lab' — the first
/// component at the upper bound, at its half and at its quarter with the other two equal to 0 gives
/// almost grey (¼·R > |G − R| and ¼·R > |B − R|, strictly); otherwise 'other'.
fn classify(doc: &Document, space: &Arc<ColorSpace>) -> Option<Tri> {
    let planes = ifpdf_color::planes(&Inks::default(), &ifpdf_color::Limits::default()).ok()?;
    let mut conv = Converter::new(doc, &planes, &ifpdf_color::Options::default()).ok()?;
    let group = conv.group_space(&ColorSpace::DeviceRGB).ok()?.ok()?;
    conv.set_target(ifpdf_color::Target::Process(group));
    let mut out = vec![0u16; planes.count()];
    let mut rgb = |c: [f32; 3]| -> Option<[i32; 3]> {
        match conv.convert(space, &c, Intent::RelativeColorimetric, &mut out) {
            Ok(ifpdf_color::Painted::Ink) => {}
            _ => return None,
        }
        match out.get(..3)? {
            &[r, g, b] => Some([r, g, b].map(|v| i32::from(v >> 8))),
            _ => None,
        }
    };
    let bounds = bounds(space);
    let low = bounds.map(|(lo, _)| lo);
    let k = rgb(low)?;
    let mut pure = true;
    for (j, &(_, high)) in bounds.iter().enumerate() {
        let mut c = low;
        if let Some(x) = c.get_mut(j) {
            *x = high;
        }
        let p = rgb(c)?;
        let d: Vec<i32> = p.iter().zip(&k).map(|(a, b)| (a - b).abs()).collect();
        let main = d.get(j).copied().unwrap_or(0);
        pure &= d
            .iter()
            .enumerate()
            .all(|(i, &other)| i == j || main > 4 * other);
    }
    if pure {
        return Some(Tri::Rgb);
    }
    let top = bounds[0].1;
    for l in [top, top / 2.0, top / 4.0] {
        let [r, g, b] = rgb([l, 0.0, 0.0])?;
        if r <= 4 * (g - r).abs() || r <= 4 * (b - r).abs() {
            return Some(Tri::Other);
        }
    }
    Some(Tri::Lab)
}

/// Component bounds: Lab — L [0, 100], a and b by `/Range` (default [−100, 100]); ICCBased — the
/// stream's `/Range` (default [0, 1]); others — [0, 1].
fn bounds(space: &ColorSpace) -> [(f32, f32); 3] {
    let range = |src: &Src| -> Option<Vec<f32>> {
        let dict = match src.value() {
            Some(value) => value.dict()?,
            None => src.object()?.as_dict()?,
        };
        let Object::Array(items) = dict.get(b"Range")? else {
            return None;
        };
        items
            .iter()
            .map(|o| match o {
                Object::Int(i) => Some(*i as f32),
                Object::Real(r) => Some(r.value() as f32),
                _ => None,
            })
            .collect()
    };
    let unit = [(0.0, 1.0); 3];
    match space {
        ColorSpace::Lab(src) => match range(src).as_deref() {
            Some(&[a0, a1, b0, b1]) => [(0.0, 100.0), (a0, a1), (b0, b1)],
            _ => [(0.0, 100.0), (-100.0, 100.0), (-100.0, 100.0)],
        },
        ColorSpace::IccBased { profile, .. } => match range(profile).as_deref() {
            Some(&[a0, a1, b0, b1, c0, c1, ..]) => [(a0, a1), (b0, b1), (c0, c1)],
            _ => unit,
        },
        _ => unit,
    }
}

/// High bytes of 16-bit samples (the Flate length for `Auto` is by them; P1, 'Result'); 8-bit data
/// — borrowed, without a copy.
fn high_bytes<'a>(shape: &Shape, data: &'a [u8]) -> (Shape, Cow<'a, [u8]>) {
    if shape.bits != 16 {
        return (*shape, Cow::Borrowed(data));
    }
    let mut s = *shape;
    s.bits = 8;
    (s, Cow::Owned(data.iter().step_by(2).copied().collect()))
}

/// Filter and compression (T7). `auto_size` — the sides of the input before downsampling (the
/// `Auto` rule); `only_dct` — recompression `recompress: Auto`: Flate decided — `None` (do not
/// touch).
#[allow(clippy::too_many_arguments)]
fn compress(
    doc: &Document,
    plan: &ImagePlan,
    f: &Facts,
    shape: &Shape,
    data: &[u8],
    aborted: bool,
    only_dct: bool,
    limits: &Limits,
    target: Target,
    report: &mut Report,
) -> Result<Option<Encoded>, Error> {
    let run = |e: &Encode| -> Result<Result<Encoded, String>, Error> {
        match encode::encode(e, shape, data, &limits.image) {
            Ok(x) => Ok(Ok(x)),
            Err(encode::Error::Unfit(t)) => Ok(Err(t)),
            Err(encode::Error::Limit { need, limit }) => Err(limit_error(
                target,
                format!("compression: need {need}, limit {limit}"),
            )),
            Err(e) => Err(Error::at(
                codes::IMAGE_PLAN,
                format!("compression: {e:?}"),
                Place::Image(target),
            )),
        }
    };
    let flate = |report: &mut Report, why: Option<String>| -> Result<Option<Encoded>, Error> {
        if let Some(why) = why {
            class_report(report, f.class).flate_instead += 1;
            report.replaced.push((target, Reason::Unfit(why)));
        }
        match run(&Encode::Flate)? {
            Ok(x) => Ok(Some(x)),
            Err(t) => Err(Error::at(codes::IMAGE_PLAN, t, Place::Image(target))),
        }
    };
    if aborted || encode::unfiltered(shape) {
        return Ok(run(&Encode::Plain)?.ok());
    }
    let dct = match f.class {
        Class::Mono => {
            return match plan.mono.encode {
                MonoEncode::Plain => Ok(run(&Encode::Plain)?.ok()),
                MonoEncode::Flate => flate(report, None),
                MonoEncode::Ccitt => match run(&Encode::Ccitt)? {
                    Ok(x) => Ok(Some(x)),
                    Err(why) => flate(report, Some(why)),
                },
            };
        }
        Class::Color => plan.color.encode,
        Class::Gray => plan.gray.encode,
    };
    if f.indexed || f.color_key {
        return match dct {
            ClassEncode::Plain => Ok(run(&Encode::Plain)?.ok()),
            ClassEncode::Flate => flate(report, None),
            ClassEncode::Dct(_) | ClassEncode::Auto(_) => {
                class_report(report, f.class).flate_instead += 1;
                flate(report, None)
            }
        };
    }
    match dct {
        ClassEncode::Plain => Ok(run(&Encode::Plain)?.ok()),
        ClassEncode::Flate => flate(report, None),
        ClassEncode::Dct(d) if !only_dct => match run(&Encode::Dct(dct_for(doc, f, shape, d)))? {
            Ok(x) => Ok(Some(x)),
            Err(why) => flate(report, Some(why)),
        },
        ClassEncode::Dct(d) | ClassEncode::Auto(d) => {
            if !encode::choosable(f.layout.width, f.layout.height, f.indexed) {
                return if only_dct {
                    Ok(None)
                } else {
                    flate(report, None)
                };
            }
            let (s8, d8) = high_bytes(shape, data);
            // The copy of the high bytes and the trial Flate and DCT outputs — counted against the
            // image limit.
            let cap = limits.image.image_bytes;
            let mut trial = 0u64;
            if let Cow::Owned(v) = &d8 {
                charge(&mut trial, v.len(), cap, "Auto probes", target)?;
            }
            let mut est = Estimator::new(s8.width, s8.components);
            for row in d8.chunks(s8.row_bytes().max(1)) {
                est.push(row, s8.bits);
            }
            let flate_len = match encode::encode(&Encode::Flate, &s8, &d8, &limits.image) {
                Ok(x) => {
                    charge(&mut trial, x.data.len(), cap, "Auto probes", target)?;
                    x.data.len() as u64
                }
                Err(_) => u64::MAX,
            };
            drop(d8);
            let dct_out = run(&Encode::Dct(dct_for(doc, f, shape, d)))?.ok();
            if let Some(x) = &dct_out {
                charge(&mut trial, x.data.len(), cap, "Auto probes", target)?;
            }
            let pick = encode::auto(
                est.verdict(),
                flate_len,
                dct_out.as_ref().map(|x| x.data.len() as u64),
            );
            match (pick, dct_out) {
                (true, Some(x)) => Ok(Some(x)),
                _ if only_dct => Ok(None),
                _ => flate(report, None),
            }
        }
    }
}

/// The new dictionary: dimensions, output bit depth, filter; `/DL` removed; JPX — T9. The
/// abbreviations of the keys written go too: a stream must not have them (ISO 32000-2 8.9.7), and
/// beside the full name gs takes the abbreviation, the old value. `/F` of a stream is a file
/// specification: beside it a reader ignores the new data (Table 5), so it goes with its filter and
/// parameters.
#[allow(clippy::too_many_arguments)]
fn new_dict(
    doc: &Document,
    dict: &Dict,
    f: &Facts,
    shape: &Shape,
    enc: &Encoded,
    held: &mut Held,
    target: Target,
    report: &mut Report,
) -> Result<Dict, Error> {
    let mut d = dict.clone();
    for short in [
        &b"W"[..],
        b"H",
        b"BPC",
        b"DP",
        b"F",
        b"FFilter",
        b"FDecodeParms",
    ] {
        d.remove(short);
    }
    d.insert(Name::new("Width"), Object::Int(i64::from(shape.width)));
    d.insert(Name::new("Height"), Object::Int(i64::from(shape.height)));
    d.insert(
        Name::new("BitsPerComponent"),
        Object::Int(i64::from(enc.bits)),
    );
    match &enc.filter {
        Some(n) => d.insert(Name::new("Filter"), Object::Name(n.clone())),
        None => d.remove(b"Filter"),
    };
    match &enc.parms {
        Some(p) => d.insert(Name::new("DecodeParms"), Object::Dict(p.clone())),
        None => d.remove(b"DecodeParms"),
    };
    d.insert(Name::new("Length"), Object::Int(enc.data.len() as i64));
    d.remove(b"DL");
    if f.layout.codec != Codec::Jpx || has(doc, dict, b"ColorSpace") {
        return Ok(d);
    }
    if has(doc, dict, b"CS")
        && let Some(space) = d.remove(b"CS")
    {
        // The space of the samples; `/Decode` counts beside it.
        let space = full_space(doc, &space, true, held, target)?.unwrap_or(space);
        d.insert(Name::new("ColorSpace"), space);
    } else {
        let space = match f.layout.jpx {
            Some(JpxColor::Cmyk) => "DeviceCMYK",
            Some(JpxColor::Gray) => "DeviceGray",
            _ => "DeviceRGB",
        };
        d.insert(Name::new("ColorSpace"), Object::Name(Name::new(space)));
        if !f.layout.stencil {
            d.remove(b"Decode");
        }
    }
    report.jpx_new_space += 1;
    Ok(d)
}

/// The colour space `value` with the abbreviations of Table 92 in full; `None`: it has none.
///
/// `outer`: the base of an Indexed space is looked at too. A base is never Indexed itself (ISO
/// 32000-2, 8.6.6.3), so one step is enough, and a space that names itself as its base ends.
/// A changed array is a copy, and many images can name one array: its values go to `held`.
fn full_space(
    doc: &Document,
    value: &Object,
    outer: bool,
    held: &mut Held,
    target: Target,
) -> Result<Option<Object>, Error> {
    let full = |name: &[u8]| {
        Some(Object::Name(Name::new(match name {
            b"G" => "DeviceGray",
            b"RGB" => "DeviceRGB",
            b"CMYK" => "DeviceCMYK",
            b"I" => "Indexed",
            _ => return None,
        })))
    };
    let value = deref(doc, value);
    if let Some(name) = value.as_ref().and_then(Lent::name) {
        return Ok(full(name));
    }
    let Some(items) = value.as_ref().and_then(Lent::array) else {
        return Ok(None);
    };
    let Some(family) = items.first().and_then(Object::as_name) else {
        return Ok(None);
    };
    let (indexed, name) = (matches!(family, b"I" | b"Indexed"), full(family));
    // The base of an Indexed space; any other family has no space under an abbreviation.
    let base = match items.get(1).filter(|_| indexed && outer) {
        Some(base) => full_space(doc, base, false, held, target)?,
        None => None,
    };
    if name.is_none() && base.is_none() {
        return Ok(None);
    }
    charge(
        &mut held.sum,
        items.iter().map(weight).sum(),
        held.limit,
        "new document data",
        target,
    )?;
    let mut items = items.to_vec();
    for (item, new) in items.iter_mut().zip([name, base]) {
        if let Some(new) = new {
            *item = new;
        }
    }
    Ok(Some(Object::Array(items)))
}

/// What a copy of the value takes: 32 bytes and what it holds.
fn weight(value: &Object) -> usize {
    32 + match value {
        Object::Array(items) => items.iter().map(weight).sum(),
        Object::Dict(dict) => dict.iter().map(|(_, value)| weight(value)).sum(),
        Object::Str(bytes) => bytes.len(),
        _ => 0,
    }
}

/// Result of one image: a change with an action, 'do not change' or a reason to keep.
type Prepared = Result<Option<(Action, Change)>, Reason>;

/// One image: open, decide, prepare. `forced` — the size of a mask with `/Matte` (T5): the action
/// is set by the parent; `soft` — the image is an `/SMask` (class G, T4).
#[allow(clippy::too_many_arguments)]
fn one(
    doc: &Document,
    plan: &ImagePlan,
    limits: &Limits,
    target: Target,
    id: ObjId,
    opened: &mut Opened<'_>,
    image: &Image,
    matrices: &[[f64; 4]],
    forced: Option<Option<Size>>,
    inline: Option<&InlineSrc>,
    soft: bool,
    reading: Reading<'_>,
    held: &mut Held,
    report: &mut Report,
) -> Result<Prepared, Error> {
    let object = Lent::of(doc, id);
    let source = match inline {
        Some(src) => Some((&src.dict, src.before)),
        None => object
            .as_ref()
            .and_then(Lent::stream)
            .map(|stream| (&stream.dict, stream.data.range().len() as u64)),
    };
    let Some((dict, before)) = source else {
        return Ok(Err(Reason::Damaged("not a stream".into())));
    };
    let f = facts(doc, image, opened, dict, soft);
    let act = match forced {
        Some(Some(size)) => Action::Resample(size),
        Some(None) => return Ok(Ok(None)),
        None => {
            // As the renderer reads it; an unreadable value may be an opacity.
            let in_data = ifpdf_image::smask::in_data(doc, image).unwrap_or(1);
            match action(plan, &f, in_data, matrices) {
                Ok(a) => a,
                Err(reason) => return Ok(Err(reason)),
            }
        }
    };
    let rule = match f.class {
        Class::Color => Some(&plan.color),
        Class::Gray => Some(&plan.gray),
        Class::Mono => None,
    };
    if act == Action::Below {
        if Painted::ppi(matrices, f.layout.width, f.layout.height).is_some() || forced.is_some() {
            class_report(report, f.class).below += 1;
        } else {
            class_report(report, f.class).unpainted += 1;
        }
        return Ok(Ok(None));
    }
    let resampled = matches!(act, Action::Resample(_));
    let only_dct = !resampled
        && f.layout.codec == Codec::None
        && rule.is_some_and(|r| r.recompress == Recompress::Auto);
    // An inline image that is to change and cannot be written back is kept before its samples are
    // read: no limit on them stops the document. `Auto` alone reads them to tell whether the image
    // changes at all; if they are over a limit, the image is kept too.
    let unwritable = inline
        .and_then(|src| src.unwritable)
        .map(|why| Reason::Damaged(why.into()));
    if let (Some(reason), false) = (&unwritable, only_dct) {
        return Ok(Err(reason.clone()));
    }
    let (aborted, pick) = match act {
        Action::Resample(s) => (
            s.method == Method::Aborted,
            matches!(s.method, Method::Pick(_)),
        ),
        _ => (false, false),
    };
    let mut depth = rule.and_then(|r| r.depth).filter(|_| resampled);
    if depth.is_some() && (f.indexed || f.color_key || pick || aborted) {
        if f.indexed || f.color_key {
            class_report(report, f.class).depth_skipped += 1;
        }
        depth = None;
    }
    let mut work = Work::new(usize::MAX);
    let read = samples(opened, &f, act, depth, limits, target, &mut work);
    reading.ended(&work)?;
    let read = match (read, &unwritable) {
        (Err(_), Some(reason)) => return Ok(Err(reason.clone())),
        (read, _) => read?,
    };
    let (shape, data) = match read {
        Ok(x) => x,
        Err(reason) => return Ok(Err(reason)),
    };
    let marks = (
        report.replaced.len(),
        class_report(report, f.class).flate_instead,
    );
    // Without a filter the samples of such an image are the same bytes (at most 160 bits): it does
    // not change.
    let Some(enc) = compress(
        doc, plan, &f, &shape, &data, aborted, only_dct, limits, target, report,
    )?
    .filter(|enc| unwritable.is_none() || enc.filter.is_some()) else {
        class_report(report, f.class).below += 1;
        return Ok(Ok(None));
    };
    let sum = held.sum;
    let dict = match inline {
        Some(src) => {
            let false_ei = inline::false_ei(&enc.data, enc.filter.is_some());
            if let Some(reason) = unwritable.or(false_ei.then_some(Reason::FalseEi)) {
                // The image is not changed: counting a filter replacement too (T10).
                report.replaced.truncate(marks.0);
                class_report(report, f.class).flate_instead = marks.1;
                return Ok(Err(reason));
            }
            inline::inline_dict(dict, &shape, &enc, src.v20)
        }
        None => new_dict(doc, dict, &f, &shape, &enc, held, target, report)?,
    };
    charge(
        &mut held.sum,
        enc.data.len(),
        held.limit,
        "new document data",
        target,
    )?;
    let c = class_report(report, f.class);
    if resampled {
        c.downsampled += 1;
    } else {
        c.reencoded += 1;
    }
    report.bytes_before += before;
    report.bytes_after += enc.data.len() as u64;
    Ok(Ok(Some((
        act,
        Change {
            id,
            dict,
            data: enc.data,
            held: held.sum - sum,
        },
    ))))
}

/// Parents' mask: the matrices of their drawings, the parents' events, `/Matte`.
struct MaskUse {
    soft: bool,
    matte: bool,
    matrices: Vec<[f64; 4]>,
    parents: Vec<(ObjId, Src)>,
    kept: Option<Reason>,
}

/// A parent change waiting for a mask with `/Matte` (the mask number and the parent's size), and
/// its counts before and after `one`.
type Pending = (Target, Change, Option<(ObjId, Size)>, Option<Undo>);

/// Counts before and after `one` and the growth of `jpx_new_space`: a rollback if the parent is
/// kept (T5).
type Undo = ((Counts, u64, u64), (Counts, u64, u64), u64);

/// The parent of a mask with `/Matte` is kept after all (T5): its count, bytes and new data — back,
/// as for inline images; its filter replacement goes with those of the others, by `undone`.
fn undo(report: &mut Report, held: &mut Held, change: &Change, u: Option<&Undo>) {
    if let Some(((b, bb, ba), (a, ab, aa), jpx)) = u {
        back(&mut report.color, &b[0], &a[0]);
        back(&mut report.gray, &b[1], &a[1]);
        back(&mut report.mono, &b[2], &a[2]);
        report.bytes_before -= ab - bb;
        report.bytes_after -= aa - ba;
        report.jpx_new_space -= jpx;
    }
    held.sum -= change.held;
}

/// Class and byte counts before one image: a rollback if its write is not accepted.
type Counts = [ClassReport; 3];

fn counts(r: &Report) -> (Counts, u64, u64) {
    (
        [r.color.clone(), r.gray.clone(), r.mono.clone()],
        r.bytes_before,
        r.bytes_after,
    )
}

fn back(c: &mut ClassReport, before: &ClassReport, after: &ClassReport) {
    c.downsampled -= after.downsampled - before.downsampled;
    c.reencoded -= after.reencoded - before.reencoded;
    c.flate_instead -= after.flate_instead - before.flate_instead;
    c.depth_skipped -= after.depth_skipped - before.depth_skipped;
}

/// Inline images (T10): a decision by their own drawings, the key — (stream, place of `BI`).
#[allow(clippy::too_many_arguments)]
fn inline_images(
    doc: &Document,
    plan: &ImagePlan,
    limits: &Limits,
    scan: &Scan,
    chosen: Option<&Chosen<'_>>,
    reads: &Reads,
    kept: &mut BTreeMap<Target, Reason>,
    held: &mut Held,
    undone: &mut BTreeSet<Target>,
    report: &mut Report,
) -> Result<Option<inline::Batch>, Error> {
    let v20 = doc.version() >= Version { major: 2, minor: 0 };
    let mut changes = Vec::new();
    let mut deltas = BTreeMap::new();
    for (target, painted) in &scan.painted {
        let Target::Inline { stream, offset } = *target else {
            continue;
        };
        if chosen.is_some_and(|chosen| !chosen.has_inline(stream, offset)) {
            continue;
        }
        let (Some(image), Some((span, page))) = (&painted.image, painted.inline) else {
            continue;
        };
        let reading = reads.image(image, *target);
        let source = match (&image.dict, image.inline_data()) {
            (Src::Inline(Object::Dict(dict)), Some(data)) => Some((dict, data)),
            _ => None,
        };
        if let Some(r) = scan
            .kept(target)
            .or_else(|| plan.skip.contains(&stream).then_some(Reason::Skip))
        {
            // A refusal only of an image the plan may change; not every drawing is seen.
            let idle = source
                .filter(|_| r.refuses())
                .map(|(dict, data)| known(doc, image, dict, Some(data), limits, reading))
                .transpose()?
                .filter(|k| !k.changes(plan, None));
            match idle {
                Some(k) => k.count(&painted.matrices, report),
                None => {
                    kept.insert(*target, r);
                }
            }
            continue;
        }
        let Some((dict, data)) = source else {
            continue;
        };
        // An unfiltered image whose `EI` is not at its W·H bytes is drawn but never written back,
        // as one whose E1 `undrawn()` returns. The new text replaces one span of one stream; an
        // image whose `EI` is in the next part of `/Contents` lies in two.
        let unwritable = if image.past_ei {
            Some("inline image without a filter: its data are not W·H bytes before EI")
        } else {
            (span.from.stream != span.to.stream).then_some(TWO_PARTS)
        };
        let src = InlineSrc {
            dict: dict.clone(),
            before: data.len() as u64,
            v20,
            unwritable,
        };
        let mut work = Work::new(usize::MAX);
        let opened = ifpdf_image::open(doc, image, Some(data), &limits.image, &mut work);
        reading.ended(&work)?;
        let mut opened = match opened {
            Ok(o) => o,
            Err(e) => {
                let known = Known::image(doc, image, dict, false);
                if let Some(r) = unopened(plan, &known, &painted.matrices, *target, e, report)? {
                    kept.insert(*target, r);
                }
                continue;
            }
        };
        let before = counts(report);
        match one(
            doc,
            plan,
            limits,
            *target,
            stream,
            &mut opened,
            image,
            &painted.matrices,
            None,
            Some(&src),
            false,
            reading,
            held,
            report,
        )? {
            Err(reason) => {
                kept.insert(*target, reason);
            }
            Ok(None) => {}
            Ok(Some((_, c))) => {
                let (bytes, tail) = inline::inline_bytes(&c.dict, &c.data);
                deltas.insert(*target, (before, counts(report)));
                changes.push(InlineChange {
                    target: *target,
                    span,
                    page,
                    bytes,
                    tail,
                });
            }
        }
    }
    if changes.is_empty() {
        return Ok(None);
    }
    let mut refused_list = Vec::new();
    let batch = inline::prepare(doc, changes, shared::AGAIN, &mut refused_list);
    for (target, reason) in refused_list {
        if let Some(((b, bb, ba), (a, ab, aa))) = deltas.remove(&target) {
            back(&mut report.color, &b[0], &a[0]);
            back(&mut report.gray, &b[1], &a[1]);
            back(&mut report.mono, &b[2], &a[2]);
            report.bytes_before -= ab - bb;
            report.bytes_after -= aa - ba;
        }
        undone.insert(target);
        kept.insert(target, reason);
    }
    report.inline += deltas.len() as u64;
    Ok(batch)
}

/// Whether `d` has the image key `key`: a null value is an absent key, also through a reference
/// (ISO 32000-2 7.3.7, 7.3.10).
fn has(doc: &Document, d: &Dict, key: &[u8]) -> bool {
    let value = d.get(key).and_then(|o| deref(doc, o));
    value.is_some_and(|value| value.object() != Some(&Object::Null))
}

/// The components of `/ColorSpace` and whether it is Indexed, by the dictionary alone; `None` —
/// absent or not told by it.
fn dict_space(doc: &Document, d: &Dict) -> Option<(usize, bool)> {
    let space = d.get(b"ColorSpace").and_then(|o| deref(doc, o))?;
    let (family, second) = match space.object()? {
        Object::Name(n) => (n.as_bytes(), None),
        Object::Array(a) => (
            a.first().and_then(Object::as_name)?,
            a.get(1).and_then(|o| deref(doc, o)),
        ),
        _ => return None,
    };
    let components = match family {
        b"DeviceGray" | b"CalGray" | b"Separation" => 1,
        b"DeviceRGB" | b"CalRGB" | b"Lab" => 3,
        b"DeviceCMYK" => 4,
        b"Indexed" => return Some((1, true)),
        b"ICCBased" => second?
            .dict()?
            .get(b"N")
            .and_then(Object::as_int)
            .and_then(|n| usize::try_from(n).ok())?,
        b"DeviceN" => second?.array()?.len(),
        _ => return None,
    };
    Some((components, false))
}

/// Class of an undrawable image by its dictionary (T4, T13): without an interpreter event the space
/// is not parsed; `/ImageMask` or 1 bit not Indexed — M, a one-component space (a name or
/// `/ICCBased` with `/N 1`) — G, other — C.
fn dict_class(doc: &Document, d: &Dict) -> Class {
    if matches!(d.get(b"ImageMask"), Some(Object::Bool(true))) {
        return Class::Mono;
    }
    let space = d.get(b"ColorSpace").and_then(|o| deref(doc, o));
    let items = space.as_ref().and_then(Lent::array);
    let family = match items {
        Some(items) => items.first().and_then(Object::as_name),
        None => space.as_ref().and_then(Lent::name),
    };
    let indexed = matches!(family, Some(b"Indexed" | b"I"));
    if d.get(b"BitsPerComponent").and_then(Object::as_int) == Some(1) && !indexed {
        return Class::Mono;
    }
    let one_component = match family {
        Some(b"DeviceGray" | b"CalGray" | b"G") => true,
        Some(b"ICCBased") => {
            let profile = items.and_then(|items| deref(doc, items.get(1)?));
            let n = profile
                .as_ref()
                .and_then(Lent::dict)
                .and_then(|d| d.get(b"N"));
            n.and_then(Object::as_int) == Some(1)
        }
        _ => false,
    };
    if one_component {
        Class::Gray
    } else {
        Class::Color
    }
}

/// Undrawable (T13): image XObjects reachable from the trailer, without drawings and not masks of
/// drawable ones. The same in the 'hidden layer' and the 'incomplete run' (they have no drawings: a
/// form behind a hidden `Do`, an annotation with `/OC` off) — into `kept` with the pass reason
/// (T1); in the 'incomplete run' only where the plan may change the image. With a list the named
/// ones alone, and among them a mask that only images outside of the list are drawn with.
#[allow(clippy::too_many_arguments)]
fn unpainted(
    doc: &Document,
    plan: &ImagePlan,
    scan: &Scan,
    chosen: Option<&Chosen<'_>>,
    masks: &BTreeSet<ObjId>,
    reached: &BTreeSet<ObjId>,
    kept: &mut BTreeMap<Target, Reason>,
    report: &mut Report,
) -> Result<(), Error> {
    for &id in reached {
        let target = Target::Object(id);
        if scan.painted.contains_key(&target) || masks.contains(&id) {
            continue;
        }
        if chosen.is_some_and(|chosen| !chosen.has(id) || chosen.left.contains(&id)) {
            continue;
        }
        let object = Lent::of(doc, id);
        let Some(d) = object.as_ref().and_then(Lent::stream).map(|s| &s.dict) else {
            continue;
        };
        if !image_object(doc, scan, chosen, id, d) {
            continue;
        }
        if let Some(chosen) = chosen {
            let matrices = chosen.matrices(scan, id);
            if !matrices.is_empty() {
                if plan.skip.contains(&id) {
                    kept.insert(target, Reason::Skip);
                } else {
                    Known::dict(doc, d, false).count(&matrices, report);
                }
                continue;
            }
        }
        match scan.kept(&target) {
            Some(reason) if !reason.refuses() || Known::dict(doc, d, false).changes(plan, None) => {
                kept.entry(target).or_insert(reason);
            }
            _ => class_report(report, dict_class(doc, d)).unpainted += 1,
        }
    }
    Ok(())
}

/// Whether the object `id` with the dictionary `d` is an image: without a list by a direct
/// `/Subtype`, with one as the list takes it.
fn image_object(
    doc: &Document,
    scan: &Scan,
    chosen: Option<&Chosen<'_>>,
    id: ObjId,
    d: &Dict,
) -> bool {
    match chosen {
        Some(_) => chosen::is_image(doc, scan, id),
        None => d.get(b"Subtype").and_then(Object::as_name) == Some(b"Image"),
    }
}

/// What [`decide`] gives to the writing.
pub(crate) struct Decided {
    pub changes: Vec<Change>,
    pub inline: Option<inline::Batch>,
    /// The masks that the drawn images are read with.
    masks: BTreeSet<ObjId>,
}

impl Decided {
    /// The images that change.
    fn written(&self) -> BTreeSet<Target> {
        let objects = self.changes.iter().map(|change| Target::Object(change.id));
        let inline = self.inline.iter().flat_map(inline::Batch::targets);
        objects.chain(inline).collect()
    }
}

/// All decisions: image XObjects (T1: one per object) and inline ones (T10); with `chosen` those of
/// the list and of the masks that go with them.
pub(crate) fn decide(
    doc: &Document,
    plan: &ImagePlan,
    limits: &Limits,
    scan: &Scan,
    chosen: Option<&Chosen<'_>>,
    reads: &Reads,
    report: &mut Report,
) -> Result<Decided, Error> {
    let mut changes = Vec::new();
    let mut noted: BTreeSet<(Target, String)> = BTreeSet::new();
    // The images whose change is taken back: their filter replacements go at the end, together.
    let mut undone: BTreeSet<Target> = BTreeSet::new();
    let mut held = Held::new(limits);
    let mut masks: BTreeMap<ObjId, MaskUse> = BTreeMap::new();
    // Parents with a `/Matte` mask: the mask decision waits for the parent decision.
    let mut matte_parents: BTreeMap<ObjId, ObjId> = BTreeMap::new();
    let mut kept: BTreeMap<Target, Reason> = BTreeMap::new();
    // Masks of a forbidden shape: no target of their own, not counted as unpainted images.
    let mut untargeted: BTreeSet<ObjId> = BTreeSet::new();
    // Images with a reason to refuse that the plan would not change: left as written.
    let mut idle: BTreeSet<Target> = BTreeSet::new();
    for (target, painted) in &scan.painted {
        let Target::Object(id) = *target else {
            continue;
        };
        if chosen.is_some_and(|chosen| chosen.passes(id)) {
            continue;
        }
        let left = chosen.is_some_and(|chosen| chosen.left.contains(&id));
        let Some(image) = &painted.image else {
            if left {
                continue;
            }
            // Only a hidden `Do`: there is no image event — nothing to open with (T1).
            kept.insert(*target, Reason::HiddenLayer);
            continue;
        };
        let Src::Value(v) = &image.dict else { continue };
        let mut reason = scan
            .kept(target)
            .or_else(|| plan.skip.contains(&id).then_some(Reason::Skip));
        let mut uses = Vec::new();
        for (key, soft) in [(&b"SMask"[..], true), (b"Mask", false)] {
            let Some(mid) = v
                .stream()
                .and_then(|s| s.dict.get(key))
                .and_then(Object::as_ref_id)
            else {
                continue;
            };
            let Ok(Some(mv)) = doc.value(mid) else {
                continue;
            };
            let src = Src::Value(mv);
            // The masks as the render reads them; a forbidden shape leaves the parent not drawn
            // and gives the mask no target of its own (D3).
            let mut note = |note: (Target, String)| {
                if noted.insert(note.clone()) {
                    report.notes.push(note);
                }
            };
            match mask_route(doc, image, soft, mid, &src, limits, reads, &mut note)? {
                Ok(MaskRoute::Target { matte }) => uses.push((mid, soft, matte, src)),
                Ok(MaskRoute::None) => {}
                Ok(MaskRoute::NotDrawn) => {
                    untargeted.insert(mid);
                    if reason.is_none() {
                        reason = Some(Reason::NotDrawn);
                    }
                }
                Err(e) => {
                    let why = refused(*target, e)?;
                    reason.get_or_insert(why);
                }
            }
        }
        if reason == Some(Reason::NotDrawn) {
            if let Some(stream) = Lent::of(doc, id).as_ref().and_then(Lent::stream) {
                class_report(report, dict_class(doc, &stream.dict)).unpainted += 1;
            }
            kept.insert(*target, Reason::NotDrawn);
            continue;
        }
        for (mid, soft, matte, src) in uses {
            let u = masks.entry(mid).or_insert_with(|| MaskUse {
                soft,
                matte,
                matrices: Vec::new(),
                parents: Vec::new(),
                kept: None,
            });
            u.matrices.extend(painted.matrices.iter().copied());
            u.parents.push((id, src));
            if u.kept.is_none() {
                u.kept = reason.clone();
            }
            if matte {
                matte_parents.insert(id, mid);
            }
        }
        if let Some(r) = reason.filter(|_| !left) {
            let shared = chosen.is_some_and(|chosen| chosen.idle(id));
            let known = event_dict(image)
                .filter(|_| r.refuses())
                .map(|dict| known(doc, image, dict, None, limits, reads.image(image, *target)))
                .transpose()?;
            match known {
                Some(k) if shared || !k.changes(plan, seen(&r, &painted.matrices)) => {
                    k.count(&painted.matrices, report);
                    idle.insert(*target);
                }
                _ => {
                    kept.insert(*target, r);
                }
            }
        }
    }
    for (mid, u) in &mut masks {
        if plan.skip.contains(mid) {
            u.kept = Some(Reason::Skip);
        }
        if let Some(r) = scan.kept(&Target::Object(*mid)) {
            u.kept = Some(r);
        }
    }
    // Holders of a `/Matte` mask outside the parents (hidden `Do`, not drawn): their size does not
    // change — the mask and all parents stay (Table 143, T5).
    let own;
    let reached = match chosen {
        Some(chosen) => &chosen.reached,
        None => {
            own = crate::write::reachable(doc.store(), limits.reachable)
                .map_err(crate::write::limit_error)?;
            &own
        }
    };
    if masks.values().any(|u| u.matte) {
        for id in reached {
            // A mask with a user that is not named is shared: that user gives it no reason.
            if chosen.is_some_and(|chosen| !chosen.has(*id)) {
                continue;
            }
            let object = Lent::of(doc, *id);
            let Some(d) = object.as_ref().and_then(Lent::stream).map(|s| &s.dict) else {
                continue;
            };
            if !image_object(doc, scan, chosen, *id, d) {
                continue;
            }
            let Some(u) = d
                .get(b"SMask")
                .and_then(Object::as_ref_id)
                .and_then(|mid| masks.get_mut(&mid))
            else {
                continue;
            };
            // The parents came in ascending order.
            let parent = u.parents.binary_search_by_key(id, |(parent, _)| *parent);
            if !u.matte || parent.is_ok() || u.kept.is_some() {
                continue;
            }
            u.kept = Some(if scan.painted.contains_key(&Target::Object(*id)) {
                Reason::HiddenLayer
            } else {
                Reason::Matte
            });
        }
    }
    // Parents in number order; a mask with `/Matte` — together with the parent.
    let mut matte_sizes: BTreeMap<ObjId, BTreeSet<String>> = BTreeMap::new();
    let mut pending: Vec<Pending> = Vec::new();
    for (target, painted) in &scan.painted {
        let Target::Object(id) = *target else {
            continue;
        };
        if kept.contains_key(target) || idle.contains(target) {
            continue;
        }
        if chosen.is_some_and(|chosen| chosen.passes(id) || chosen.left.contains(&id)) {
            continue;
        }
        let Some(image) = &painted.image else {
            continue;
        };
        let Some(dict) = event_dict(image) else {
            continue;
        };
        let reading = reads.image(image, *target);
        if chosen.is_some_and(|chosen| chosen.idle(id)) {
            known(doc, image, dict, None, limits, reading)?.count(&painted.matrices, report);
            continue;
        }
        let matte = matte_parents.get(&id).copied();
        if let Some(mid) = matte
            && masks.get(&mid).is_some_and(|u| u.kept.is_some())
        {
            let known = known(doc, image, dict, None, limits, reading)?;
            if known.changes(plan, Some(&painted.matrices)) {
                kept.insert(*target, Reason::Matte);
            } else {
                known.count(&painted.matrices, report);
            }
            continue;
        }
        let mut work = Work::new(usize::MAX);
        let opened = ifpdf_image::open(doc, image, None, &limits.image, &mut work);
        reading.ended(&work)?;
        let mut opened = match opened {
            Ok(o) => o,
            Err(e) => {
                let known = Known::image(doc, image, dict, false);
                if let Some(r) = unopened(plan, &known, &painted.matrices, *target, e, report)? {
                    kept.insert(*target, r);
                }
                if let Some(mid) = matte {
                    matte_sizes.entry(mid).or_default().insert("kept".into());
                }
                continue;
            }
        };
        let before = (counts(report), report.jpx_new_space);
        match one(
            doc,
            plan,
            limits,
            *target,
            id,
            &mut opened,
            image,
            &painted.matrices,
            None,
            None,
            false,
            reading,
            &mut held,
            report,
        )? {
            Err(reason) => {
                kept.insert(*target, reason);
                if let Some(mid) = matte {
                    matte_sizes.entry(mid).or_default().insert("kept".into());
                }
            }
            Ok(None) => {
                if let Some(mid) = matte {
                    matte_sizes.entry(mid).or_default().insert("none".into());
                }
            }
            Ok(Some((act, change))) => {
                let size = match act {
                    Action::Resample(s) => Some(s),
                    _ => None,
                };
                if let Some(mid) = matte {
                    matte_sizes
                        .entry(mid)
                        .or_default()
                        .insert(format!("{size:?}"));
                }
                let undo =
                    matte.map(|_| (before.0, counts(report), report.jpx_new_space - before.1));
                pending.push((*target, change, matte.zip(size), undo));
            }
        }
    }
    // Masks with `/Matte`: the same size as the parent; different f at parents — all kept (T5).
    let mut matte_done: BTreeMap<ObjId, bool> = BTreeMap::new();
    for (target, change, pair, counted) in pending {
        let Some((mid, size)) = pair else {
            changes.push(change);
            continue;
        };
        if matte_sizes.get(&mid).is_some_and(|s| s.len() > 1) {
            undo(report, &mut held, &change, counted.as_ref());
            undone.insert(target);
            kept.insert(target, Reason::Matte);
            kept.insert(Target::Object(mid), Reason::Matte);
            continue;
        }
        if let Some(ok) = matte_done.get(&mid) {
            if *ok {
                changes.push(change);
            } else {
                undo(report, &mut held, &change, counted.as_ref());
                undone.insert(target);
                kept.insert(target, Reason::Matte);
            }
            continue;
        }
        let u = &masks[&mid];
        let (pid, _) = &u.parents[0];
        let parent_image = scan.painted[&Target::Object(*pid)].image.as_ref();
        let done = match parent_image.map(|p| smask_image(doc, p)) {
            Some(Ok(mut sm)) => {
                let reading = reads.image(&sm, Target::Object(mid));
                let mut work = Work::new(usize::MAX);
                let opened = ifpdf_image::smask::open_smask(doc, &mut sm, &limits.image, &mut work);
                reading.ended(&work)?;
                match opened {
                    Ok((mut opened, sm)) => {
                        let l = opened.layout();
                        let parent = Lent::of(doc, *pid);
                        let parent = parent.as_ref().and_then(Lent::stream);
                        let same = parent.map(|stream| &stream.dict).is_some_and(|d| {
                            d.get(b"Width").and_then(Object::as_int) == Some(i64::from(l.width))
                                && d.get(b"Height").and_then(Object::as_int)
                                    == Some(i64::from(l.height))
                        });
                        if same {
                            one(
                                doc,
                                plan,
                                limits,
                                Target::Object(mid),
                                mid,
                                &mut opened,
                                sm,
                                &u.matrices,
                                Some(Some(size)),
                                None,
                                true,
                                reading,
                                &mut held,
                                report,
                            )?
                        } else {
                            Err(Reason::Matte)
                        }
                    }
                    Err(e) => Err(refused(Target::Object(mid), e)?),
                }
            }
            Some(Err(e)) => Err(refused(Target::Object(mid), e)?),
            None => Err(Reason::Damaged("/SMask: no parent event".into())),
        };
        match done {
            Ok(Some((_, mc))) => {
                report.matte_pairs += 1;
                changes.push(mc);
                changes.push(change);
                matte_done.insert(mid, true);
            }
            Ok(None) => {
                changes.push(change);
                matte_done.insert(mid, true);
            }
            Err(r) => {
                undo(report, &mut held, &change, counted.as_ref());
                undone.insert(target);
                kept.insert(Target::Object(mid), r);
                kept.insert(target, Reason::Matte);
                matte_done.insert(mid, false);
            }
        }
    }
    // Masks without `/Matte` and `/Mask` streams: their own decision by their own ppi on the
    // parents' drawings (T5).
    for (mid, u) in &masks {
        let target = Target::Object(*mid);
        let parent = u.parents.first().map(|(id, _)| *id);
        if let Some(chosen) = chosen {
            if chosen.left.contains(mid) {
                continue;
            }
            if chosen.idle(*mid) && !u.matte && u.kept.as_ref().is_none_or(Reason::refuses) {
                if let Some(k) = mask_known(doc, scan, *mid, u.soft, parent, limits, reads)? {
                    k.count(&chosen.matrices(scan, *mid), report);
                }
                continue;
            }
        }
        if u.matte {
            // Its size follows the parents: a refusal only with one of theirs.
            if let Some(r) = &u.kept
                && (!r.refuses()
                    || u.parents
                        .iter()
                        .any(|(p, _)| kept.get(&Target::Object(*p)).is_some_and(Reason::refuses)))
            {
                kept.entry(target).or_insert_with(|| r.clone());
            }
            continue;
        }
        if let Some(r) = &u.kept {
            let known = match r.refuses() {
                true => mask_known(doc, scan, *mid, u.soft, parent, limits, reads)?,
                false => None,
            };
            match known {
                Some(k) if !k.changes(plan, seen(r, &u.matrices)) => k.count(&u.matrices, report),
                _ => {
                    kept.insert(target, r.clone());
                }
            }
            continue;
        }
        let (pid, src) = &u.parents[0];
        let mut work = Work::new(usize::MAX);
        let result = if u.soft {
            let Some(parent) = scan.painted[&Target::Object(*pid)].image.as_ref() else {
                continue;
            };
            match smask_image(doc, parent) {
                Ok(mut sm) => {
                    let known = event_dict(&sm).map(|d| Known::image(doc, &sm, d, true));
                    let reading = reads.image(&sm, target);
                    let opened =
                        ifpdf_image::smask::open_smask(doc, &mut sm, &limits.image, &mut work);
                    reading.ended(&work)?;
                    match opened {
                        Ok((mut opened, sm)) => one(
                            doc,
                            plan,
                            limits,
                            target,
                            *mid,
                            &mut opened,
                            sm,
                            &u.matrices,
                            None,
                            None,
                            true,
                            reading,
                            &mut held,
                            report,
                        )?,
                        Err(e) => match known {
                            Some(k) => unopened(plan, &k, &u.matrices, target, e, report)?
                                .map_or(Ok(None), Err),
                            None => Err(refused(target, e)?),
                        },
                    }
                }
                Err(e) => Err(refused(target, e)?),
            }
        } else {
            let parent = scan.painted[&Target::Object(*pid)].image.as_ref();
            let reading = reads.mask(doc, src, target);
            let opened = ifpdf_image::open_mask(doc, src, &limits.image, &mut work);
            reading.ended(&work)?;
            match (parent, opened) {
                (Some(parent), Ok(mut opened)) => {
                    // A `/Mask` stream — class M (T4): a stencil mask, the event is the parent's.
                    let f_image = parent.clone();
                    one(
                        doc,
                        plan,
                        limits,
                        target,
                        *mid,
                        &mut opened,
                        &f_image,
                        &u.matrices,
                        None,
                        None,
                        false,
                        reading,
                        &mut held,
                        report,
                    )?
                }
                (_, Err(e)) => match Lent::of(doc, *mid).as_ref().and_then(Lent::stream) {
                    Some(stream) => {
                        let known = Known::dict(doc, &stream.dict, true);
                        unopened(plan, &known, &u.matrices, target, e, report)?
                            .map_or(Ok(None), Err)
                    }
                    None => Err(refused(target, e)?),
                },
                (None, _) => continue,
            }
        };
        match result {
            Ok(Some((_, c))) => changes.push(c),
            Ok(None) => {}
            Err(r) => {
                kept.insert(target, r);
            }
        }
    }
    let mut mask_ids: BTreeSet<ObjId> = masks.keys().copied().collect();
    mask_ids.extend(untargeted.iter().filter(|id| !masks.contains_key(id)));
    unpainted(
        doc, plan, scan, chosen, &mask_ids, reached, &mut kept, report,
    )?;
    let inline = inline_images(
        doc,
        plan,
        limits,
        scan,
        chosen,
        reads,
        &mut kept,
        &mut held,
        &mut undone,
        report,
    )?;
    if !undone.is_empty() {
        report.replaced.retain(|(t, _)| !undone.contains(t));
    }
    report.kept.extend(kept);
    report.kept.sort();
    changes.sort_by_key(|c| c.id);
    Ok(Decided {
        changes,
        inline,
        masks: masks.into_keys().collect(),
    })
}
