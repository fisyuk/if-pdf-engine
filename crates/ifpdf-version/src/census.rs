//! The census of the features above a target version (T303): each with its class, its version
//! and its places. Read only; the document does not change.
use std::collections::BTreeMap;

use ifpdf_model::filter::Work;
use ifpdf_model::{Annotation, Appearance, Body, Dict, Document, ObjId, Object, Page, Version};

use crate::error::{Error, LOWER};
use crate::held::{Held, held};
use crate::inflated::Inflated;
use crate::{LOWEST, Limits, V14, V15, V20, cmaps, dotted, fonts, images, layers, lists, strings};

const V16: Version = Version { major: 1, minor: 6 };

/// What the change does with a feature above the target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Class {
    /// The change converts it (flattening, T306, the classic layout).
    Convert,
    /// The change refuses ([`crate::LOWER`]).
    Refuse,
    /// A reader of the target ignores it and prints the same page: kept (principle 1).
    Keep,
}

/// A feature introduced after the target version.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Feature {
    /// The document itself is PDF 2.0.
    Pdf20,
    /// A text string or a text stream in UTF-8 (PDF 2.0; ISO 32000-2, 7.9.2.2), also in a property
    /// list of marked content.
    Utf8,
    /// The `/BM` of an annotation other than `/Normal` (Table 166): a key of PDF 2.0, which the
    /// renderer applies in every version.
    AnnotationBlend,
    /// `/UseBlackPtComp` of a graphics state other than `/Default` (PDF 2.0; Table 57).
    BlackPoint,
    /// `/HTO` of a graphics state (PDF 2.0; Table 57).
    HalftoneOrigin,
    /// The `/OutputIntents` of a page (PDF 2.0; Table 31).
    PageIntents,
    /// `/VE` of an optional content membership dictionary (PDF 1.6; Table 97).
    Membership,
    /// A stream filtered by `JBIG2Decode` (PDF 1.4).
    Jbig2,
    /// A stream filtered by `JPXDecode` (PDF 1.5).
    Jpx,
    /// An image with 16 bits per component (PDF 1.5).
    Image16,
    /// An inline image with 16 bits per component (PDF 1.5).
    Inline16,
    /// An OpenType font program, `/FontFile3 /Subtype /OpenType` (PDF 1.6).
    OpenType,
    /// A predefined CMap, by the name of a composite font or of a CMap based on it (PDF 1.4 or 1.5;
    /// ISO 32000-1, Table 119).
    CMap,
    /// A page `/UserUnit` other than 1 (PDF 1.6; ISO 32000-2, Table 31).
    UserUnit,
    /// Transparency (PDF 1.4) on the pages `ifpdf_flatten::detect` finds.
    Transparency,
    /// Optional content (PDF 1.5) that T306 rewrites.
    OptionalContent,
    /// Optional content T306 cannot rewrite; the text names why (rollback 1).
    HiddenContent(String),
    /// A cross-reference stream in the source (PDF 1.5): the full save writes the classic
    /// layout under the cap.
    XrefStream,
    /// An ICC profile newer than the target's row of ISO 32000-2, Table 66.
    IccProfile,
    /// An image or a font program the change does not convert; the text names it and says why.
    Unconvertible(String),
}

/// The text of [`Feature::Unconvertible`].
pub(crate) fn unconvertible(what: &str, why: &str) -> String {
    format!("{what} cannot be converted: {why}")
}

impl Feature {
    /// The name of the feature in messages.
    pub fn name(&self) -> String {
        match self {
            Feature::Pdf20 => "a PDF 2.0 document".into(),
            Feature::Utf8 => "a UTF-8 text string".into(),
            Feature::AnnotationBlend => "an annotation /BM".into(),
            Feature::BlackPoint => "/UseBlackPtComp".into(),
            Feature::HalftoneOrigin => "/HTO".into(),
            Feature::PageIntents => "/OutputIntents of a page".into(),
            Feature::Membership => "/VE of an optional content membership dictionary".into(),
            Feature::Jbig2 => "JBIG2Decode".into(),
            Feature::Jpx => "JPXDecode".into(),
            Feature::Image16 | Feature::Inline16 => "a 16-bit image".into(),
            Feature::OpenType => "an OpenType font program".into(),
            Feature::CMap => "a predefined CMap".into(),
            Feature::UserUnit => "a page /UserUnit other than 1".into(),
            Feature::Transparency => "transparency".into(),
            Feature::OptionalContent => "optional content".into(),
            Feature::HiddenContent(why) | Feature::Unconvertible(why) => why.clone(),
            Feature::XrefStream => "a cross-reference stream".into(),
            Feature::IccProfile => "an ICC profile".into(),
        }
    }
}

/// A place of a feature: a page (from 1), an object.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Place {
    pub page: Option<usize>,
    pub object: Option<ObjId>,
}

/// A feature with its class, the version it needs and its places in document order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub feature: Feature,
    pub class: Class,
    pub version: Version,
    pub places: Vec<Place>,
}

impl Found {
    /// The refusal of the lowering to `target` on this feature: its name, its version and the
    /// first place.
    pub fn refusal(&self, target: Version) -> Error {
        let place = self.places.first().copied().unwrap_or(Place {
            page: None,
            object: None,
        });
        let text = match &self.feature {
            Feature::Unconvertible(text) => format!("lowering to PDF {}: {text}", dotted(target)),
            feature => format!(
                "lowering to PDF {}: {} needs PDF {}",
                dotted(target),
                feature.name(),
                dotted(self.version)
            ),
        };
        Error {
            code: LOWER.into(),
            text,
            object: place.object,
            page: place.page,
        }
    }
}

/// The census of a document for a target version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Census {
    pub target: Version,
    pub features: Vec<Found>,
}

/// The census as it grows. A text in a feature can name any number of them, so each is found by a
/// map from it to its place in the list.
struct Draft {
    target: Version,
    features: Vec<Found>,
    known: BTreeMap<Feature, usize>,
}

impl Draft {
    fn add(&mut self, feature: Feature, class: Class, version: Version, place: Place) {
        if version <= self.target {
            return;
        }
        let known = self.known.get(&feature);
        match known.and_then(|index| self.features.get_mut(*index)) {
            Some(found) => found.places.push(place),
            None => {
                self.known.insert(feature.clone(), self.features.len());
                self.features.push(Found {
                    feature,
                    class,
                    version,
                    places: vec![place],
                });
            }
        }
    }
}

/// The features of `doc` above `target` (T303): every live object is read once (filters, image
/// depth, font programs, ICC profiles), every page for `/UserUnit` and, below 1.4, for transparency;
/// below 1.5 the optional content is analysed by T306.
pub fn census(doc: &Document, target: Version, limits: &Limits) -> Result<Census, Error> {
    Ok(survey(doc, target, limits, crate::threads())?.census)
}

/// The census and what it read already, for the lowering to write.
pub(crate) struct Survey {
    pub(crate) census: Census,
    pub(crate) fonts: fonts::Plan,
    pub(crate) cmaps: cmaps::Plan,
    pub(crate) strings: strings::Plan,
    pub(crate) lists: lists::Plan,
    /// The pages' transparency, below PDF 1.4.
    pub(crate) detections: Vec<ifpdf_flatten::Detection>,
    /// The optional content, below PDF 1.5.
    pub(crate) layers: Option<layers::Plan>,
    /// What the chains of filters gave so far.
    pub(crate) inflated: Inflated,
}

pub(crate) fn survey(
    doc: &Document,
    target: Version,
    limits: &Limits,
    threads: usize,
) -> Result<Survey, Error> {
    let mut census = Draft {
        target,
        features: Vec::new(),
        known: BTreeMap::new(),
    };
    let nowhere = Place {
        page: None,
        object: None,
    };
    if target < LOWEST {
        return Err(Error::new(
            LOWER,
            format!(
                "lowering to PDF {}: the lowest level is 1.3",
                dotted(target)
            ),
        ));
    }
    // Entries of PDF 2.0 that change no page are neither touched nor named (ISO 32000-2, I.3).
    let two = doc.version() >= V20 && target < V20;
    let mut strings = strings::Plan::default();
    let mut lists = lists::Plan::default();
    if two {
        census.add(Feature::Pdf20, Class::Convert, V20, nowhere);
        strings = strings::plan(doc, limits.content.decoded)?;
        for id in strings.ids() {
            census.add(Feature::Utf8, Class::Convert, V20, at(id));
        }
        lists = lists::plan(doc, target < V15, limits, threads)?;
        for place in lists.places() {
            census.add(Feature::Utf8, Class::Convert, V20, *place);
        }
    }
    let inflated = Inflated::default();
    let (fonts, cmaps) = objects(doc, limits, threads, two, &inflated, &mut census)?;
    let mut detections = Vec::new();
    let mut resolved = None;
    for number in 1..=doc.page_count() {
        let Some(page) = doc.page(number) else {
            continue;
        };
        let page = page?;
        let unit = page.user_unit();
        if (unit - 1.0).abs() > f64::EPSILON {
            census.add(
                Feature::UserUnit,
                Class::Refuse,
                V16,
                Place {
                    page: Some(number),
                    object: page.id(),
                },
            );
        }
        if two {
            page_2(doc, &page, number, &mut census)?;
        }
        if target < V14 {
            if detections.is_empty() {
                detections = ifpdf_flatten::detect_pages(doc, limits)?;
            }
            let Some(detection) = detections.get(number - 1) else {
                continue;
            };
            let annotation = detection
                .annotations
                .iter()
                .any(|annotation| annotation.drawn && annotation.drawn_transparent);
            if !detection.content.is_empty() || annotation {
                census.add(
                    Feature::Transparency,
                    Class::Convert,
                    V14,
                    Place {
                        page: Some(number),
                        object: page.id(),
                    },
                );
            }
            // `page_2` has listed the annotations of a PDF 2.0 file.
            if !two {
                for found in own_blends(doc, &page, detection)? {
                    let place = Place {
                        page: Some(number),
                        object: found.or(page.id()),
                    };
                    census.add(Feature::AnnotationBlend, Class::Refuse, V14, place);
                }
            }
        }
    }
    if target < V15 {
        let plan = layers::plan(doc, limits)?;
        for (place, why) in plan.refusals() {
            census.add(
                Feature::HiddenContent((*why).to_owned()),
                Class::Refuse,
                V15,
                *place,
            );
        }
        for place in plan.images16() {
            census.add(Feature::Inline16, Class::Refuse, V15, *place);
        }
        if plan.present() {
            census.add(Feature::OptionalContent, Class::Convert, V15, nowhere);
        }
        let xref_stream = doc
            .store()
            .file()
            .and_then(|file| file.index().revisions.first())
            .is_some_and(|revision| matches!(revision.kind, ifpdf_cos::SectionKind::Stream(_)));
        if xref_stream {
            census.add(Feature::XrefStream, Class::Convert, V15, nowhere);
        }
        resolved = Some(plan);
    }
    Ok(Survey {
        census: Census {
            target,
            features: census.features,
        },
        fonts,
        cmaps,
        strings,
        lists,
        detections,
        layers: resolved,
        inflated,
    })
}

fn at(id: ObjId) -> Place {
    Place {
        page: None,
        object: Some(id),
    }
}

/// The entries of PDF 2.0 in a page dictionary and its annotations.
fn page_2(doc: &Document, page: &Page<'_>, number: usize, census: &mut Draft) -> Result<(), Error> {
    let place = |object| Place {
        page: Some(number),
        object,
    };
    let intents = held(doc, page.dict().get(b"OutputIntents"))?;
    let intents = intents.as_ref().and_then(Held::object);
    if !matches!(intents, None | Some(Object::Null)) {
        census.add(Feature::PageIntents, Class::Keep, V20, place(page.id()));
    }
    for annotation in page.annotations()?.value {
        if annotation_blends(doc, &annotation)? {
            let place = place(annotation.id.or(page.id()));
            census.add(Feature::AnnotationBlend, Class::Refuse, V20, place);
        }
    }
    Ok(())
}

/// Whether an annotation has a blend mode: a `Popup` has none (Table 166); an unknown mode is
/// `/Normal`.
fn annotation_blends(doc: &Document, annotation: &Annotation) -> Result<bool, Error> {
    Ok(annotation.subtype.as_bytes() != b"Popup"
        && held(doc, annotation.dict().get(b"BM"))?
            .as_ref()
            .and_then(Held::name)
            .is_some_and(blends))
}

/// The printed annotations of a page without an appearance stream that have a blend mode, by
/// number: below PDF 1.4 the key goes, and the detection does not draw what the renderer draws for
/// them, so nothing would flatten the mode.
fn own_blends(
    doc: &Document,
    page: &Page<'_>,
    detection: &ifpdf_flatten::Detection,
) -> Result<Vec<Option<ObjId>>, Error> {
    let mut out = Vec::new();
    for (index, annotation) in page.annotations()?.value.iter().enumerate() {
        let hidden = detection
            .annotations
            .get(index)
            .is_some_and(|found| found.layer_hidden);
        if annotation.printed()
            && !hidden
            && matches!(annotation.appearance(), Appearance::Own)
            && annotation_blends(doc, annotation)?
        {
            out.push(annotation.id);
        }
    }
    Ok(out)
}

/// A known blend mode (ISO 32000-2, Tables 134 and 135, and `CompatibleOverprint`, which the
/// renderer reads too) other than `/Normal` and its twin `/Compatible`.
fn blends(mode: &[u8]) -> bool {
    matches!(
        mode,
        b"Multiply"
            | b"Screen"
            | b"Overlay"
            | b"Darken"
            | b"Lighten"
            | b"ColorDodge"
            | b"ColorBurn"
            | b"HardLight"
            | b"SoftLight"
            | b"Difference"
            | b"Exclusion"
            | b"Hue"
            | b"Saturation"
            | b"Color"
            | b"Luminosity"
            | b"CompatibleOverprint"
    )
}

/// Every live object: filters, image depth, font programs, CMaps, ICC profiles.
fn objects(
    doc: &Document,
    limits: &Limits,
    threads: usize,
    two: bool,
    inflated: &Inflated,
    census: &mut Draft,
) -> Result<(fonts::Plan, cmaps::Plan), Error> {
    let mut seen = Seen {
        profiles: Vec::new(),
        two,
        // Below 1.5 optional content is resolved.
        membership: (V15..V16).contains(&census.target),
        kept: Vec::new(),
        encoded: false,
    };
    let mut cmaps = cmaps::Plan::default();
    let mut programs = Vec::new();
    for id in live(doc) {
        let Some(parsed) = doc.get(id)? else {
            continue;
        };
        let place = at(id);
        let dict = match &parsed.body {
            Body::Stream(stream) => &stream.dict,
            Body::Object(Object::Dict(dict)) => dict,
            Body::Object(object) => {
                seen.object(object);
                seen.places(id, census);
                if seen.encoded(census.target) {
                    cmaps.find(doc, id, &parsed.body, census.target)?;
                }
                continue;
            }
        };
        if let Body::Stream(_) = &parsed.body {
            image(doc, dict, place, census)?;
            if census.target < V16
                && dict.get(b"Subtype").and_then(Object::as_name) == Some(b"OpenType")
            {
                programs.push(id);
            }
        }
        seen.dict(dict);
        seen.places(id, census);
        if seen.encoded(census.target) {
            cmaps.find(doc, id, &parsed.body, census.target)?;
        }
    }
    for (id, version) in cmaps.holders() {
        census.add(Feature::CMap, Class::Convert, version, at(id));
    }
    let fonts = fonts::plan(doc, &programs, limits, threads, inflated)?;
    for refused in &fonts.refused {
        let text = unconvertible(&Feature::OpenType.name(), &refused.why);
        let feature = Feature::Unconvertible(text);
        census.add(feature, Class::Refuse, V16, at(refused.object));
    }
    for id in fonts.ids() {
        census.add(Feature::OpenType, Class::Convert, V16, at(id));
    }
    let mut profiles = seen.profiles;
    profiles.sort();
    profiles.dedup();
    for id in profiles {
        if let Some(version) = icc_version(doc, id, limits.content.decoded, inflated)? {
            census.add(Feature::IccProfile, Class::Keep, version, at(id));
        }
    }
    Ok((fonts, cmaps))
}

/// The live objects but for the service ones (object and cross-reference streams), by number.
pub(crate) fn live(doc: &Document) -> impl Iterator<Item = ObjId> {
    let store = doc.store();
    (1..store.next_id().num).filter_map(move |number| {
        let r#gen = store.live_gen(number)?;
        (!store.is_service(number)).then(|| ObjId::new(number, r#gen))
    })
}

/// A stream whose filter or depth is above the target: converted, or refused by its dictionary.
fn image(doc: &Document, dict: &Dict, place: Place, census: &mut Draft) -> Result<(), Error> {
    // The filters of an external file are `/FFilter` (ISO 32000-2, Table 5).
    let key: &[u8] = if dict.contains_key(b"F") {
        b"FFilter"
    } else {
        b"Filter"
    };
    // `/Filter` and its items may be indirect (ISO 32000-2, 7.3.10).
    let list = held(doc, dict.get(key))?;
    let items = match list.as_ref().and_then(Held::object) {
        Some(Object::Array(items)) => items.as_slice(),
        Some(other) => std::slice::from_ref(other),
        None => &[],
    };
    let mut filters: Vec<Held<'_>> = Vec::new();
    for item in items {
        filters.extend(held(doc, Some(item))?);
    }
    let has = |name: &[u8]| filters.iter().any(|filter| filter.name() == Some(name));
    let jpx = has(b"JPXDecode");
    let (feature, version) = if jpx {
        (Feature::Jpx, V15)
    } else if dict.get(b"Subtype").and_then(Object::as_name) == Some(b"Image")
        && depth(doc, dict)? == Some(16)
    {
        (Feature::Image16, V15)
    } else if has(b"JBIG2Decode") {
        (Feature::Jbig2, V14)
    } else {
        return Ok(());
    };
    if version <= census.target {
        return Ok(());
    }
    match images::blocked(doc, dict, feature == Feature::Image16)? {
        Some(why) => {
            let text = unconvertible(&feature.name(), why);
            census.add(Feature::Unconvertible(text), Class::Refuse, version, place);
        }
        None => census.add(feature, Class::Convert, version, place),
    }
    Ok(())
}

/// The depth of an image: `/BPC` counts where `/BitsPerComponent` is absent, as the renderer reads it.
fn depth(doc: &Document, dict: &Dict) -> Result<Option<i64>, Error> {
    for key in [&b"BitsPerComponent"[..], b"BPC"] {
        let value = held(doc, dict.get(key))?;
        let value = value.as_ref().and_then(Held::object);
        if let Some(value) = value.filter(|value| **value != Object::Null) {
            return Ok(value.as_int());
        }
    }
    Ok(None)
}

/// What the walk over the values of an object looks for.
struct Seen {
    /// The profiles named: the stream of `[/ICCBased …]` and `/DestOutputProfile`.
    profiles: Vec<ObjId>,
    /// The document is PDF 2.0: the keys of its graphics states count.
    two: bool,
    membership: bool,
    /// The kept keys of the object being read, one for each dictionary.
    kept: Vec<(Feature, Version)>,
    /// The object being read has a key that may name a CMap.
    encoded: bool,
}

impl Seen {
    /// Whether the object read last may name a CMap newer than `target`.
    fn encoded(&mut self, target: Version) -> bool {
        std::mem::take(&mut self.encoded) && target < V15
    }

    fn places(&mut self, id: ObjId, census: &mut Draft) {
        for (feature, version) in self.kept.drain(..) {
            census.add(feature, Class::Keep, version, at(id));
        }
    }

    fn object(&mut self, object: &Object) {
        match object {
            Object::Array(items) => {
                if let [Object::Name(name), Object::Ref(id), ..] = items.as_slice()
                    && name.as_bytes() == b"ICCBased"
                {
                    self.profiles.push(*id);
                }
                for item in items {
                    self.object(item);
                }
            }
            Object::Dict(dict) => self.dict(dict),
            _ => {}
        }
    }

    fn dict(&mut self, dict: &Dict) {
        for (key, value) in dict.iter() {
            match (key.as_bytes(), value) {
                (_, Object::Null) => {}
                (b"DestOutputProfile", Object::Ref(id)) => self.profiles.push(*id),
                (b"Encoding" | b"UseCMap", Object::Name(_) | Object::Ref(_)) => self.encoded = true,
                (b"UseBlackPtComp", value) if self.two && value.as_name() != Some(b"Default") => {
                    self.kept.push((Feature::BlackPoint, V20));
                }
                (b"HTO", _) if self.two => self.kept.push((Feature::HalftoneOrigin, V20)),
                (b"VE", _)
                    if self.membership
                        && dict.get(b"Type").and_then(Object::as_name) == Some(b"OCMD") =>
                {
                    self.kept.push((Feature::Membership, V16));
                }
                _ => {}
            }
            self.object(value);
        }
    }
}

/// The PDF version of a profile by its header version (bytes 8 and the high nibble of 9) and
/// ISO 32000-2, Table 66 (8.6.5.5): up to 2.1 — 1.3; 2.2, 2.3 — 1.4; later 2.x, 3.x, 4.0 — 1.5;
/// 4.1 — 1.6; later — 1.7. An unreadable profile — `None` (its colour space rules judge it).
/// It is decoded whole: a profile that breaks after its header has no version.
pub(crate) fn icc_version(
    doc: &Document,
    id: ObjId,
    budget: usize,
    inflated: &Inflated,
) -> Result<Option<Version>, Error> {
    let Some(parsed) = doc.get(id)? else {
        return Ok(None);
    };
    let Body::Stream(stream) = &parsed.body else {
        return Ok(None);
    };
    let mut head = Vec::new();
    let mut work = Work::new(budget);
    let decoded = doc.decode(stream, budget, &mut work, |chunk| {
        if head.len() < 10 {
            head.extend(chunk.iter().take(10 - head.len()));
        }
    });
    inflated
        .read(doc, stream, (budget - work.left()) as u64)
        .map_err(|over| over.error("the ICC profiles cannot be read"))?;
    if decoded.is_err() {
        return Ok(None);
    }
    let (Some(major), Some(minor)) = (head.get(8), head.get(9)) else {
        return Ok(None);
    };
    Ok(Some(of_icc(*major, minor >> 4)))
}

fn of_icc(major: u8, minor: u8) -> Version {
    let v = |minor| Version { major: 1, minor };
    match (major, minor) {
        (0..=1, _) | (2, 0..=1) => v(3),
        (2, 2..=3) => v(4),
        (2, _) | (3, _) | (4, 0) => v(5),
        (4, 1) => v(6),
        _ => v(7),
    }
}
