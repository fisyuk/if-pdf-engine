//! Fields `output_intent` and `device_defaults` (T9–T11, T62; rows 15 and 18).
//!
//!
//! - `output_intent` replaces the `GTS_PDFA1` intents of the catalog by one new intent
//!   (`ifpdf_pdfx::output_intents`, `IntentEdit::Replace`) when the file has no PDF/A intent or
//!   its PDF/A intent is in violation (6.2.3-1, part 1 6.2.2-1) or cannot be read. A readable PDF/A intent without a
//!   violation is never replaced: device colour it allows would lose it. An intent of another `/S`
//!   is not touched: its profile must decode to the field's bytes, else 6.2.3-2 (part 1 6.2.2-2) is
//!   class `Cannot`.
//! - `device_defaults` puts `/DefaultGray`, `/DefaultRGB`, `/DefaultCMYK` as `[/ICCBased s]` in the
//!   `/ColorSpace` of the resource dictionary of every stream R0 finds painting with device colour
//!   of that model (a shared dictionary once); part 1 too (T11). The colour of such a stream is
//!   then not device colour (ISO 32000-1, 8.6.5.6; T10).
//!
//! The profiles are checked before any edit: an ICC header (ICC.1:2010, 7.2) of version below 3 for
//! part 1 and below 5 for parts 2 and 3 (T9), the intent of class `prtr` or `mntr`, the data colour
//! space of the model asked; else `pdfa.field`.
use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_conform::{Error, Limits, Place};
use ifpdf_cos::{Body, Bytes, Dict, Name, ObjId, Object, Put, StreamData};
use ifpdf_model::{Batch, Document};
use ifpdf_pdfx::output_intents;

use crate::chain;
use crate::checks::Got;

/// A field value cannot serve the target part.
pub const FIELD: &str = "pdfa.field";

/// The PDF/A output intent of the field `output_intent` (`/S /GTS_PDFA1`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PdfaIntent {
    /// An ICC profile: class `prtr` or `mntr`, data colour space `GRAY`, `RGB ` or `CMYK`,
    /// version below 3.0 for part 1 and below 5.0 for parts 2 and 3.
    pub profile: Bytes,
    /// `/OutputConditionIdentifier`; not empty.
    pub condition_identifier: String,
    /// `/OutputCondition`.
    pub condition: Option<String>,
    /// `/RegistryName`.
    pub registry_name: Option<String>,
    /// `/Info`.
    pub info: Option<String>,
}

/// ICC profiles of the field `device_defaults`, by device model.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DeviceDefaults {
    /// `/DefaultGray`: data colour space `GRAY`.
    pub gray: Option<Bytes>,
    /// `/DefaultRGB`: data colour space `RGB `.
    pub rgb: Option<Bytes>,
    /// `/DefaultCMYK`: data colour space `CMYK`.
    pub cmyk: Option<Bytes>,
}

/// A device colour model.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Model {
    Gray,
    Rgb,
    Cmyk,
}

impl Model {
    const ALL: [Model; 3] = [Model::Gray, Model::Rgb, Model::Cmyk];

    pub(crate) fn bit(self) -> u8 {
        match self {
            Model::Gray => 1,
            Model::Rgb => 2,
            Model::Cmyk => 4,
        }
    }

    /// Data colour space of an ICC header (bytes 16–19).
    fn space(self) -> &'static [u8; 4] {
        match self {
            Model::Gray => b"GRAY",
            Model::Rgb => b"RGB ",
            Model::Cmyk => b"CMYK",
        }
    }

    fn components(self) -> i64 {
        match self {
            Model::Gray => 1,
            Model::Rgb => 3,
            Model::Cmyk => 4,
        }
    }

    fn default_name(self) -> &'static str {
        match self {
            Model::Gray => "DefaultGray",
            Model::Rgb => "DefaultRGB",
            Model::Cmyk => "DefaultCMYK",
        }
    }

    fn of_space(space: &[u8]) -> Option<Model> {
        Model::ALL.into_iter().find(|model| model.space() == space)
    }

    /// An output intent of model `self` allows device colour of `family` (T62).
    pub(crate) fn allows(self, family: Model) -> bool {
        family == Model::Gray || family == self
    }
}

/// Device colour rules of part `number`: Gray, RGB, CMYK.
pub(crate) fn device_rules(number: u8) -> [(&'static str, Model); 3] {
    if number == 1 {
        [
            ("6.2.3.3-3", Model::Gray),
            ("6.2.3.3-1", Model::Rgb),
            ("6.2.3.3-2", Model::Cmyk),
        ]
    } else {
        [
            ("6.2.4.3-4", Model::Gray),
            ("6.2.4.3-2", Model::Rgb),
            ("6.2.4.3-3", Model::Cmyk),
        ]
    }
}

/// The intent profile rule of part `number` (class, space, version).
pub(crate) fn header_rule(number: u8) -> &'static str {
    if number == 1 { "6.2.2-1" } else { "6.2.3-1" }
}

/// The full id of the one-profile rule of part `number`.
pub(crate) fn same_id(number: u8) -> &'static str {
    match number {
        1 => "pdfa1:6.2.2-2",
        2 => "pdfa2:6.2.3-2",
        _ => "pdfa3:6.2.3-2",
    }
}

/// The fields of a target, checked for part `number`.
#[derive(Debug, Default)]
pub(crate) struct Fields {
    /// Model of the `output_intent` profile.
    pub intent: Option<Model>,
    /// Models `device_defaults` gives, as bits.
    pub defaults: u8,
}

fn field(text: String) -> Error {
    Error::new(FIELD, text)
}

/// Model and class of `profile`, its version checked for part `number`.
fn header(profile: &[u8], number: u8, what: &str) -> Result<(Model, [u8; 4]), Error> {
    let head: Option<&[u8; 128]> = profile.get(..128).and_then(|head| head.try_into().ok());
    let Some(head) = head else {
        return Err(field(format!(
            "{what}: {} bytes, shorter than an ICC header (128)",
            profile.len()
        )));
    };
    let major = head[8];
    let limit = if number == 1 { 3 } else { 5 };
    if major >= limit {
        return Err(field(format!(
            "{what}: ICC version {major}, part {number} takes versions below {limit}"
        )));
    }
    let four = |at: usize| -> [u8; 4] {
        head.get(at..at + 4)
            .and_then(|bytes| bytes.try_into().ok())
            .unwrap_or_default()
    };
    let (class, space) = (four(12), four(16));
    let model = Model::of_space(&space).ok_or_else(|| {
        field(format!(
            "{what}: data colour space {:?} is not GRAY, RGB or CMYK",
            String::from_utf8_lossy(&space)
        ))
    })?;
    Ok((model, class))
}

/// Check the fields of `target` for part `number` before any edit.
pub(crate) fn check(target: &super::PdfaTarget, number: u8) -> Result<Fields, Error> {
    let mut fields = Fields::default();
    // Flattening rasterizes a page and drops the marked content the structure tree refers
    // to (ISO 19005-2, 6.7.3.3).
    if target.flatten.is_some()
        && crate::parts::conformance(target.part) == crate::parts::Conformance::A
    {
        return Err(field(format!(
            "flatten: flattening drops the marked content of the structure tree, which {} \
             needs",
            target.part.name
        )));
    }
    if let Some(intent) = &target.output_intent {
        let (model, class) = header(&intent.profile, number, "output_intent")?;
        if !matches!(&class, b"prtr" | b"mntr") {
            return Err(field(format!(
                "output_intent: profile class {:?}, an output intent takes prtr or mntr",
                String::from_utf8_lossy(&class)
            )));
        }
        if intent.condition_identifier.is_empty() {
            return Err(field(
                "output_intent: the condition identifier is empty".into(),
            ));
        }
        fields.intent = Some(model);
    }
    if let Some(defaults) = &target.device_defaults {
        for (model, profile) in [
            (Model::Gray, &defaults.gray),
            (Model::Rgb, &defaults.rgb),
            (Model::Cmyk, &defaults.cmyk),
        ] {
            let Some(profile) = profile else {
                continue;
            };
            let what = format!("device_defaults {}", model.default_name());
            if header(profile, number, &what)?.0 != model {
                return Err(field(format!(
                    "{what}: the data colour space is not {:?}",
                    String::from_utf8_lossy(model.space())
                )));
            }
            fields.defaults |= model.bit();
        }
    }
    Ok(fields)
}

/// The value `object` at the end of its references.
fn resolved(doc: &Document, object: &Object) -> Option<Body> {
    match object {
        Object::Ref(id) => Some(chain::get(doc, *id).ok()??.1.body.clone()),
        other => Some(Body::Object(other.clone())),
    }
}

fn dict_of(body: Option<Body>) -> Option<Dict> {
    match body? {
        Body::Object(Object::Dict(dict)) => Some(dict),
        Body::Stream(stream) => Some(stream.dict.clone()),
        Body::Object(_) => None,
    }
}

/// The catalog intents: `(subtype is GTS_PDFA1, DestOutputProfile)`.
fn intents(doc: &Document) -> Result<Vec<(bool, Option<Object>)>, String> {
    let Some(list) = doc.catalog().get(b"OutputIntents") else {
        return Ok(Vec::new());
    };
    let Some(Body::Object(Object::Array(items))) = resolved(doc, list) else {
        return Err("/OutputIntents cannot be read".into());
    };
    let mut found = Vec::new();
    for item in &items {
        let Some(intent) = dict_of(resolved(doc, item)) else {
            return Err("an output intent is not a dictionary".into());
        };
        let pdfa = intent
            .get(b"S")
            .and_then(|kind| chain::read(doc, kind))
            .is_some_and(|kind| kind.name() == Some(b"GTS_PDFA1".as_slice()));
        found.push((pdfa, intent.get(b"DestOutputProfile").cloned()));
    }
    Ok(found)
}

/// The catalog has a `GTS_PDFA1` intent (an unreadable list counts as one).
pub(crate) fn has_pdfa_intent(doc: &Document) -> bool {
    intents(doc).map_or(true, |list| list.iter().any(|(pdfa, _)| *pdfa))
}

/// Every intent of another `/S` with a profile has one that decodes to `profile`.
pub(crate) fn foreign_fit(doc: &Document, profile: &[u8], limits: &Limits) -> Result<(), String> {
    let store = doc.store();
    let mut work = super::lzw::work(limits);
    for (pdfa, dest) in intents(doc)? {
        let Some(dest) = dest.filter(|_| !pdfa) else {
            continue;
        };
        let Some(id) = chain::id(doc, &dest) else {
            return Err("a DestOutputProfile is not a reference".into());
        };
        if super::intents::bytes(store, id, limits, &mut work)? != profile {
            return Err(
                "an output intent of another /S keeps a profile other than the field's".into(),
            );
        }
    }
    Ok(())
}

/// Where the `/ColorSpace` dictionary of a resource dictionary lives.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Spot {
    /// The object is the `/ColorSpace` dictionary.
    Spaces(ObjId),
    /// The object is the resource dictionary.
    Resources(ObjId),
    /// The object (a page, a page tree node, a stream) holds a direct `/Resources`.
    Holder(ObjId),
}

/// Levels of `/Parent` walked for an inherited `/Resources`.
const PARENTS: usize = 64;

/// The spot of the resources `holder` names, walking `/Parent` for a page.
fn spot_of(doc: &Document, holder: ObjId) -> Option<Spot> {
    let mut next = holder;
    for _ in 0..PARENTS {
        // The number of the object itself, not of a link: the step edits it.
        let (id, held) = chain::get(doc, next).ok()??;
        let dict = dict_of(Some(held.body.clone()))?;
        match dict.get(b"Resources") {
            Some(Object::Ref(resources)) => {
                let (resources, held) = chain::get(doc, *resources).ok()??;
                let inner = dict_of(Some(held.body.clone()))?;
                return match inner.get(b"ColorSpace") {
                    Some(Object::Ref(spaces)) => {
                        let (spaces, held) = chain::get(doc, *spaces).ok()??;
                        matches!(held.body, Body::Object(Object::Dict(_)))
                            .then_some(Spot::Spaces(spaces))
                    }
                    None | Some(Object::Dict(_)) => Some(Spot::Resources(resources)),
                    Some(_) => None,
                };
            }
            Some(Object::Dict(inner)) => {
                return match inner.get(b"ColorSpace") {
                    Some(Object::Ref(spaces)) => {
                        let (spaces, held) = chain::get(doc, *spaces).ok()??;
                        matches!(held.body, Body::Object(Object::Dict(_)))
                            .then_some(Spot::Spaces(spaces))
                    }
                    None | Some(Object::Dict(_)) => Some(Spot::Holder(id)),
                    Some(_) => None,
                };
            }
            Some(_) => return None,
            // Only a page tree node inherits; a stream without its own is left alone.
            None => {
                let kind = dict.get(b"Type").and_then(|kind| chain::read(doc, kind));
                let kind = kind.as_ref().and_then(Got::name);
                let node = matches!(kind, Some(b"Page" | b"Pages"));
                match dict.get(b"Parent") {
                    Some(Object::Ref(parent)) if node => next = *parent,
                    _ => return None,
                }
            }
        }
    }
    None
}

/// The spot of the stream a device colour finding names: the page of `place.page` when
/// the object is the page or one of its content streams, else the object itself.
pub(crate) fn spot(doc: &Document, place: &Place) -> Option<Spot> {
    let object = place.object?;
    if let Some(number) = place.page.filter(|number| *number > 0)
        && let Some(Ok(page)) = doc.page(number as usize)
    {
        let list;
        let contents = match page.dict().get(b"Contents") {
            Some(value @ Object::Ref(_)) => {
                list = chain::read(doc, value);
                let items = list.as_ref().and_then(Got::array);
                items.unwrap_or(std::slice::from_ref(value))
            }
            Some(Object::Array(items)) => items,
            _ => &[],
        };
        if page.id() == Some(object)
            || contents
                .iter()
                .any(|item| chain::id(doc, item) == Some(object))
        {
            return spot_of(doc, page.id()?);
        }
    }
    spot_of(doc, object)
}

/// Replace the PDF/A intents by the field's; returns whether the catalog changed.
pub(crate) fn run_intent(doc: &mut Document, intent: &PdfaIntent) -> Result<bool, Error> {
    let failed = |error: Error| field(format!("output_intent: {}", error.message));
    let spec = output_intents::OutputIntentSpec {
        subtype: b"GTS_PDFA1".to_vec(),
        condition_identifier: intent.condition_identifier.clone(),
        condition: intent.condition.clone(),
        registry_name: intent.registry_name.clone(),
        info: intent.info.clone(),
        profile: Some(Arc::from(&intent.profile[..])),
    };
    let done = output_intents::edit(
        doc,
        &output_intents::IntentEdit::Replace(spec),
        &output_intents::IntentLimits::default(),
    )
    .map_err(failed)?;
    if let Some(version) = done.facts.version_low {
        super::batch(doc, |batch| {
            batch.require_version(version);
            Ok(())
        })?;
    }
    Ok(done.action != output_intents::IntentAction::Kept)
}

/// Put `/Default*` of the models in `spots` with the profiles of `defaults`; returns the
/// number of objects changed.
pub(crate) fn run_defaults(
    batch: &mut Batch<'_>,
    spots: &BTreeMap<Spot, u8>,
    defaults: &DeviceDefaults,
) -> Result<usize, Error> {
    let needed = spots.values().fold(0, |all, bits| all | bits);
    let mut spaces: Vec<(Model, Object)> = Vec::new();
    for (model, profile) in [
        (Model::Gray, &defaults.gray),
        (Model::Rgb, &defaults.rgb),
        (Model::Cmyk, &defaults.cmyk),
    ] {
        let Some(profile) = profile.as_ref().filter(|_| needed & model.bit() != 0) else {
            continue;
        };
        let mut dict = Dict::default();
        dict.insert(Name::new("N"), Object::Int(model.components()));
        let id = batch.add(Put::Stream {
            dict,
            data: StreamData::Plain(profile.clone()),
        })?;
        spaces.push((
            model,
            Object::Array(vec![Object::Name(Name::new("ICCBased")), Object::Ref(id)]),
        ));
    }
    let put = |target: &mut Dict, bits: u8| {
        for (model, space) in &spaces {
            if bits & model.bit() != 0 {
                target.insert(Name::new(model.default_name()), space.clone());
            }
        }
    };
    let in_resources = |resources: &mut Dict, bits: u8| {
        let mut colour = match resources.get(b"ColorSpace") {
            Some(Object::Dict(colour)) => colour.clone(),
            _ => Dict::default(),
        };
        put(&mut colour, bits);
        resources.insert(Name::new("ColorSpace"), Object::Dict(colour));
    };
    for (&spot, &bits) in spots {
        let (id, edit): (ObjId, &dyn Fn(&mut Dict)) = match spot {
            Spot::Spaces(id) => (id, &|dict: &mut Dict| put(dict, bits)),
            Spot::Resources(id) => (id, &|dict: &mut Dict| in_resources(dict, bits)),
            Spot::Holder(id) => (id, &|dict: &mut Dict| {
                if let Some(Object::Dict(resources)) = dict.get(b"Resources") {
                    let mut resources = resources.clone();
                    in_resources(&mut resources, bits);
                    dict.insert(Name::new("Resources"), Object::Dict(resources));
                }
            }),
        };
        batch.edit(id, |value| {
            match value {
                Put::Object(Object::Dict(dict)) | Put::Stream { dict, .. } => edit(dict),
                Put::Object(_) => {}
            }
            Ok(())
        })?;
    }
    Ok(spots.len())
}
