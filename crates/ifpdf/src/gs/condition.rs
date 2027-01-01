//! The printing condition of a PDF/X file: the profile of its output intent, the one ISO 15930
//! converts colour through. The answer is by the document and its selected pages alone: which
//! devices take it, and which switches come before it, is the caller's.

use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_conform::{Part, RuleSet};
use ifpdf_icc::{Class, ColorSpace, Intent, Model, Precalc, Profile, Transform};
use ifpdf_model::{Dict, Document, ObjId, Object, OutputIntent, Read, Step, Warning};

use super::cond::{Budget, Embedded, embedded, icc_space};
use super::plan::Plan;
use super::switches::Kind;
use super::{raster, simulated};
use crate::pdfwrite::join::names;

/// The profile of an output intent the engine converts through.
#[derive(Debug)]
pub(crate) struct Condition {
    /// `/OutputConditionIdentifier` as text, for a message.
    pub identifier: String,
    /// [`Model::Cmyk`] or [`Model::Rgb`].
    pub model: Model,
    /// The object of the profile: one per set of bytes.
    pub profile: ObjId,
    pub bytes: Arc<[u8]>,
}

/// What one list of output intents says.
#[derive(Clone, Debug, Default)]
pub(crate) enum Choice {
    /// Nothing to use and nothing to tell: no claim, or a valid file without a profile.
    #[default]
    Nothing,
    Condition(Arc<Condition>),
    /// The file claims PDF/X, and its condition cannot be used: the reason.
    Unused(Arc<str>),
}

/// The choice of one page.
#[derive(Clone, Debug, Default)]
pub(crate) struct OfPage {
    pub choice: Choice,
    /// The list is the page's own, not that of the catalog.
    pub own: bool,
}

/// The printing conditions of the selected pages of a document ([`conditions`]).
#[derive(Debug, Default)]
pub(crate) struct Conditions {
    /// By page number; empty without a claim.
    pages: BTreeMap<u32, OfPage>,
    /// The warnings of the `/OutputIntents` read, those of a page's list with its number; empty
    /// without a claim, where nothing is read.
    pub notes: Vec<(Option<u32>, Warning)>,
}

impl Conditions {
    /// What page `number` goes by; without a claim, nothing.
    pub(crate) fn page(&self, number: u32) -> OfPage {
        self.pages.get(&number).cloned().unwrap_or_default()
    }
}

/// The parts whose files may name a registered condition with no profile: X-1, X-1a and X-3 (ISO
/// 15930-1, 6.3.2; 15930-4 and 15930-6, 6.2.2).
static NO_PROFILE: [&Part; 5] = [
    &ifpdf_pdfx::X1_2001,
    &ifpdf_pdfx::X1a2001,
    &ifpdf_pdfx::X1a2003,
    &ifpdf_pdfx::X3_2002,
    &ifpdf_pdfx::X3_2003,
];

/// The PDF/X claim of a file, as written: it is not checked.
pub(crate) struct Claim {
    /// Every claim is of [`NO_PROFILE`].
    pub no_profile: bool,
    /// The claim is `PDF/X-6…`: a page may have intents of its own.
    pub of_pages: bool,
}

/// The claim in XMP and Info; one read of both for a file without one.
pub(crate) fn claim(doc: &Document) -> Option<Claim> {
    let limits = ifpdf_conform::Limits::default();
    let found = ifpdf_pdfx::SET.identify(doc, &limits).ok()?;
    let unknown = match found.notes.iter().any(|n| n.code == "pdfx.id.unknown") {
        true => ifpdf_pdfx::unknown_claims(doc, &limits),
        false => Vec::new(),
    };
    let unknown: Vec<&String> = unknown.iter().filter(|v| v.starts_with("PDF/X-")).collect();
    if found.claims.is_empty() && unknown.is_empty() {
        return None;
    }
    let old = |claim: &ifpdf_conform::Claim| NO_PROFILE.iter().any(|part| **part == *claim.part);
    Some(Claim {
        no_profile: unknown.is_empty() && found.claims.iter().all(old),
        of_pages: unknown.iter().any(|v| v.starts_with("PDF/X-6")),
    })
}

/// Whether the claim to PDF/X makes the file one for print: there is one, and not every page of
/// the document has a printing condition whose profile, usable or not, names RGB or gray in its
/// header. No condition, or none that can be read, counts.
pub(crate) fn for_print(doc: &Document) -> bool {
    let Some(claim) = claim(doc) else {
        return false;
    };
    let mut additive = Additive {
        doc,
        profiles: BTreeMap::new(),
        budget: Budget::new(),
    };
    let mut document = None;
    // Of a page with a list of its own.
    let mut answers: Answers<Option<bool>> = Answers::default();
    let pages = match claim.of_pages {
        true => u32::try_from(doc.page_count()).unwrap_or(u32::MAX),
        false => 1,
    };
    (1..=pages).any(|number| {
        let own = claim.of_pages.then(|| {
            answers.page(doc, number, |read, _| {
                own(read, number, &mut Vec::new()).map(|list| additive.list(list))
            })
        });
        let additive = match own.flatten().flatten() {
            Some(own) => own,
            None => *document
                .get_or_insert_with(|| additive.list(doc.output_intents().map(|read| read.value))),
        };
        !additive
    })
}

/// Which lists of output intents name an RGB or gray printing condition.
struct Additive<'d> {
    doc: &'d Document,
    profiles: BTreeMap<ObjId, bool>,
    budget: Budget,
}

impl Additive<'_> {
    fn list(&mut self, list: List) -> bool {
        let list = list.unwrap_or_default();
        let mut found = list.iter().filter(|intent| pdfx(intent));
        let (Some(intent), None) = (found.next(), found.next()) else {
            return false;
        };
        let Some(id) = intent.profile else {
            return false;
        };
        let Additive {
            doc,
            profiles,
            budget,
        } = self;
        *profiles.entry(id).or_insert_with(|| {
            let Ok(Embedded::Bytes(bytes)) = embedded(doc, id, budget) else {
                return false;
            };
            // ICC.1:2022, 7.2: the colour space in bytes 16 to 19, the signature in 36 to 39.
            bytes.get(36..40) == Some(b"acsp")
                && matches!(icc_space(&bytes), Some(b"RGB " | b"GRAY"))
        })
    }
}

/// The printing condition of each page of `pages`: the profile of the one intent `/S /GTS_PDFX` of
/// the catalog, or, under a claim of PDF/X-6, of the page's own list where it has such an intent
/// (ISO 32000-2, 14.11.5). No error of the read goes up: it is a reason of [`Choice::Unused`]. The
/// notes of a list that pages share are told once, with the first of them.
pub(crate) fn conditions(doc: &Document, pages: &[u32]) -> Conditions {
    let mut out = Conditions::default();
    if pages.is_empty() {
        return out;
    }
    let Some(claim) = claim(doc) else { return out };
    let mut lists = Lists {
        doc,
        no_profile: claim.no_profile,
        profiles: BTreeMap::new(),
        budget: Budget::new(),
    };
    let mut document: Option<Choice> = None;
    let mut answers: Answers<Option<Choice>> = Answers::default();
    for &number in pages {
        if out.pages.contains_key(&number) {
            continue;
        }
        let own = claim.of_pages.then(|| {
            answers.page(doc, number, |read, _| {
                own(read, number, &mut out.notes).map(|list| lists.choice(list))
            })
        });
        let page = match own.flatten().flatten() {
            Some(choice) => OfPage { choice, own: true },
            None => OfPage {
                choice: document
                    .get_or_insert_with(|| {
                        let list = doc.output_intents().map(|read| {
                            out.notes
                                .extend(read.warnings.into_iter().map(|w| (None, w)));
                            read.value
                        });
                        lists.choice(list)
                    })
                    .clone(),
                own: false,
            },
        };
        out.pages.insert(number, page);
    }
    out
}

/// The warning lines of an input on a CMYK device, drawn as in print, or on `pdfwrite` with a
/// conversion or a black key (D1, D4): one per condition that takes the place of a built-in
/// profile with other bytes, and one per reason a condition is not used, the latter unless both
/// CMYK profiles are given by keys: no built-in one serves then. On an RGB or gray device
/// `-sDefaultCMYKProfile` alone gives both. On `pdfwrite` with a conversion one of the two counts:
/// the output profile at `=CMYK`, where the numbers of DeviceCMYK stay, the source at `=RGB` and
/// `=Gray`, whose output profile is not CMYK. A line about a page's own list names the first such
/// page.
pub(crate) fn lines(
    plan: &Plan,
    label: &str,
    conditions: &Conditions,
    pages: &[u32],
) -> Vec<String> {
    let given = |key: &str| raster::last(&plan.switches, key).is_some();
    let (source, output) = (given("DefaultCMYKProfile"), given("OutputICCProfile"));
    let conversion = crate::pdfwrite::plan::conversion(&plan.switches);
    let model = conversion.map(|(model, _)| model);
    let keys = match (plan.kind, model) {
        (Kind::Pdfwrite, Some(ifpdf_transform::Model::Cmyk)) => output,
        (Kind::Pdfwrite, Some(_)) => source,
        (kind, _) => source && (output || simulated::additive(kind)),
    };
    let used = match (plan.kind, model) {
        (Kind::Pdfwrite, None) => {
            "the black keys judge a PDF/X file by the profile of its output intent"
        }
        _ => "a PDF/X file goes through the profile of its output intent",
    };
    let mut seen = std::collections::BTreeSet::new();
    let mut lines = Vec::new();
    for &number in pages {
        let OfPage { choice, own } = conditions.page(number);
        let (id, code, text) = match &choice {
            Choice::Nothing => continue,
            Choice::Condition(c) if refused(plan, c).is_some() => {
                (None, REASON, unused(refused(plan, c).unwrap_or_default()))
            }
            Choice::Condition(c) => (
                Some(c.profile),
                "pdf.by_standard",
                format!(
                    "ISO 15930: {used} ({}); -dUsePDFX3Profile=false: the built-in profile",
                    c.identifier
                ),
            ),
            Choice::Unused(reason) => (None, REASON, unused(reason)),
        };
        if !seen.insert((id, text.clone()))
            || (id.is_none() && keys)
            || (id.is_some() && raster::same(plan, &Choice::Nothing, &choice))
        {
            continue;
        }
        let page = match own {
            true => format!("page {number}: "),
            false => String::new(),
        };
        lines.push(format!("Warning: {code}: {label}: {page}{text}"));
    }
    lines
}

const REASON: &str = "pdf.output_intent";

/// The longest profile a JPEG file holds: 255 APP2 chunks of 65519 bytes (ICC.1:2010, B.4; the
/// limits of `ifpdf-jpeg`).
const JPEG_PROFILE: usize = 255 * 65_519;

/// Why the device of the plan cannot use a condition that is good in itself.
pub(crate) fn refused(plan: &Plan, condition: &Condition) -> Option<&'static str> {
    match condition.model {
        // The output profile is embedded.
        Model::Cmyk
            if plan.device.name == "jpegcmyk"
                && raster::free(plan, "OutputICCProfile")
                && condition.bytes.len() > JPEG_PROFILE =>
        {
            Some("a JPEG file holds no profile over 16707345 bytes")
        }
        _ => None,
    }
}

fn unused(reason: &str) -> String {
    format!("the output intent of a PDF/X file is not used: {reason}; the built-in profile serves")
}

pub(crate) type List = Result<Vec<OutputIntent>, ifpdf_model::Error>;

/// What the read of a list gives.
pub(crate) type Listed = Result<Read<Vec<OutputIntent>>, ifpdf_model::Error>;

/// Where the list of a page stands: pages with one answer. Pages direct in `/Kids` have one holder,
/// and one page object may stand many times in the tree.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum At {
    /// The object at the end of the reference `/OutputIntents`.
    List(ObjId),
    /// The holder and the path of the page dictionary, with a direct list or none.
    Page(ObjId, Vec<Step>),
}

/// The answers of one question about the output intents of the pages of one document: the list that
/// pages share is read and judged once. Nothing else reads the list of a page.
pub(crate) struct Answers<T>(BTreeMap<At, T>);

impl<T> Default for Answers<T> {
    fn default() -> Self {
        Answers(BTreeMap::new())
    }
}

impl<T: Clone> Answers<T> {
    /// The answer for page `number`: what `judge` makes of its list, or of the error of the read,
    /// and of the page dictionary. `None`: the page cannot be read, which its place in the tree
    /// decides, so that is asked again.
    pub(crate) fn page(
        &mut self,
        doc: &Document,
        number: u32,
        judge: impl FnOnce(Listed, &Dict) -> T,
    ) -> Option<T> {
        let page = doc.page(number as usize)?.ok()?;
        let value = doc.page_value(number as usize)?.ok()?;
        let judge = |owner: &Dict| {
            let read = doc.page_output_intents(&page);
            #[cfg(test)]
            crate::pdfwrite::join::names::steps::add(read.as_ref().map_or(0, |r| r.value.len()));
            judge(read, owner)
        };
        let at = match list_end(doc, page.dict()) {
            Some(end) => At::List(end),
            None => At::Page(value.holder(), value.path().to_vec()),
        };
        Some(self.at(at, || judge(page.dict())))
    }

    /// The answer for the list of the catalog, which may be that of pages.
    pub(crate) fn catalog(&mut self, doc: &Document, judge: impl FnOnce(Listed, &Dict) -> T) -> T {
        let catalog = doc.catalog();
        match list_end(doc, catalog) {
            Some(end) => self.at(At::List(end), || judge(doc.output_intents(), catalog)),
            None => judge(doc.output_intents(), catalog),
        }
    }

    fn at(&mut self, at: At, judge: impl FnOnce() -> T) -> T {
        self.0.entry(at).or_insert_with(judge).clone()
    }
}

/// The end of the reference `/OutputIntents` of `owner`.
fn list_end(doc: &Document, owner: &Dict) -> Option<ObjId> {
    names::end(doc, owner.get(b"OutputIntents")?).ok().flatten()
}

/// The page's own list of `read`, if it has a PDF/X intent or cannot be read; its warnings go to
/// `notes` with the number of the page.
pub(crate) fn own(
    read: Listed,
    number: u32,
    notes: &mut Vec<(Option<u32>, Warning)>,
) -> Option<List> {
    match read {
        Ok(Read { value, warnings }) => {
            notes.extend(warnings.into_iter().map(|w| (Some(number), w)));
            value.iter().any(pdfx).then_some(Ok(value))
        }
        Err(e) => Some(Err(e)),
    }
}

/// `/S /GTS_PDFX`.
fn pdfx(intent: &OutputIntent) -> bool {
    (intent.subtype.as_ref()).is_some_and(|s| s.as_bytes() == b"GTS_PDFX")
}

/// A profile that can be used, or the reason.
type Usable = Result<(Model, Arc<[u8]>), Arc<str>>;

/// The reader of the lists of one document.
struct Lists<'d> {
    doc: &'d Document,
    no_profile: bool,
    /// Each profile object is read and checked once.
    profiles: BTreeMap<ObjId, Usable>,
    /// One budget for all profiles of the document, so that many pages with a stream each, with or
    /// without a filter, cannot take more than one profile can.
    budget: Budget,
}

impl Lists<'_> {
    fn choice(&mut self, list: List) -> Choice {
        match self.one(list) {
            Ok(Some(condition)) => Choice::Condition(Arc::new(condition)),
            Ok(None) => Choice::Nothing,
            Err(reason) => Choice::Unused(reason),
        }
    }

    fn one(&mut self, list: List) -> Result<Option<Condition>, Arc<str>> {
        let list = list.map_err(|e| format!("/OutputIntents cannot be read: {}", e.message))?;
        let mut found = list.iter().filter(|intent| pdfx(intent));
        let intent = match (found.next(), found.next()) {
            (Some(intent), None) => intent,
            (None, _) => return Err("no output intent with /S /GTS_PDFX".into()),
            (Some(_), Some(_)) => {
                return Err("more than one output intent with /S /GTS_PDFX".into());
            }
        };
        let Some(id) = intent.profile else {
            let has = |key: &[u8]| self.has(intent, key);
            return if has(b"DestOutputProfile") {
                Err(NOT_A_STREAM.into())
            } else if has(b"DestOutputProfileRef") {
                Err("the profile is not in the file: /DestOutputProfileRef".into())
            } else if self.no_profile {
                Ok(None)
            } else {
                Err("the output intent has no /DestOutputProfile".into())
            };
        };
        let Lists {
            doc,
            profiles,
            budget,
            ..
        } = self;
        let (model, bytes) = profiles
            .entry(id)
            .or_insert_with(|| decoded(doc, id, budget).map_err(Arc::from))
            .clone()?;
        Ok(Some(Condition {
            identifier: shown(intent.condition_identifier.as_deref()),
            model,
            profile: id,
            bytes,
        }))
    }

    /// The intent has the key with a value that is not null.
    fn has(&self, intent: &OutputIntent, key: &[u8]) -> bool {
        match intent.value.dict().and_then(|dict| dict.get(key)) {
            None | Some(Object::Null) => false,
            Some(Object::Ref(id)) => !matches!(self.doc.value(*id), Ok(None)),
            Some(_) => true,
        }
    }
}

const NOT_A_STREAM: &str = "/DestOutputProfile is not a stream";

/// The identifier in a one-line message: at most 64 characters, none of them a control character.
fn shown(identifier: Option<&[u8]>) -> String {
    let text = ifpdf_model::text(identifier.unwrap_or(b"no /OutputConditionIdentifier"));
    let mut chars = text.chars().filter(|c| !c.is_control());
    let mut shown: String = chars.by_ref().take(64).collect();
    if chars.next().is_some() {
        shown.push_str("...");
    }
    shown
}

/// The profile stream `id`, if it is [`usable`].
fn decoded(doc: &Document, id: ObjId, budget: &mut Budget) -> Result<(Model, Arc<[u8]>), String> {
    let bytes = match embedded(doc, id, budget) {
        Ok(Embedded::Bytes(bytes)) => bytes,
        Ok(Embedded::Missing) => return Err("the output intent has no /DestOutputProfile".into()),
        Ok(Embedded::NotStream) => return Err(NOT_A_STREAM.into()),
        Err(e) => return Err(format!("the profile does not decode: {}", e.message)),
    };
    let model = usable(&bytes)?;
    Ok((model, Arc::from(bytes)))
}

/// An output profile (class `prtr`) that is CMYK or RGB and has every direction the engine asks of
/// it, at every rendering intent, or the reason. Into a CMYK one the plates are converted; out of
/// either goes device colour. Without a direction the render would write plates through no table, or
/// leave an object out.
pub(crate) fn usable(bytes: &[u8]) -> Result<Model, String> {
    let limits = ifpdf_icc::Limits::default();
    let bad = |e: ifpdf_icc::Error| format!("the profile cannot be read: {}", e.message);
    let profile = Profile::from_bytes(bytes, &limits).map_err(bad)?;
    if profile.class() != Class::Output {
        return Err("the profile is not an output profile (class prtr)".into());
    }
    let model = match profile.color_space() {
        ColorSpace::Cmyk => Model::Cmyk,
        ColorSpace::Rgb => Model::Rgb,
        _ => return Err("the profile is neither CMYK nor RGB".into()),
    };
    // The render builds a link for the intent of each object, and a profile has a table per intent.
    // Absolute colorimetric reads those of relative (ICC.1:2022, 8.10.2, Table 25, and 6.3.2.2).
    // `Precalc::Off` builds as the default does, at a small part of the time.
    let lab = Profile::lab_d50();
    for intent in [
        Intent::RelativeColorimetric,
        Intent::Perceptual,
        Intent::Saturation,
    ] {
        let options = ifpdf_icc::Options {
            intent,
            precalc: Precalc::Off,
            ..ifpdf_icc::Options::default()
        };
        let builds = |from, from_model, to, to_model| {
            Transform::new(from, from_model, to, to_model, &options, &limits).is_ok()
        };
        if model == Model::Cmyk && !builds(&lab, Model::Lab, &profile, model) {
            return Err("the profile has no usable table into its colour (BToA)".into());
        }
        if !builds(&profile, model, &lab, Model::Lab) {
            return Err("the profile has no usable table out of its colour (AToB)".into());
        }
    }
    Ok(model)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ifpdf_model::Bytes;

    const PSO: &[u8] =
        include_bytes!("../../../ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC");
    const ISO: &[u8] = include_bytes!("../../../ifpdf-color/profiles/ISOcoated_v2_bas.ICC");
    const SRGB: &[u8] = include_bytes!("../../../ifpdf-color/profiles/sRGB.icc");
    const SGREY: &[u8] = include_bytes!("../../../ifpdf-color/profiles/sGrey-v4.icc");

    /// The two intents of [`file`], `/S /GTS_PDFX`: their profiles are its two streams.
    pub const A: &str = "/OutputIntents [5 0 R]";
    pub const B: &str = "/OutputIntents [7 0 R]";

    pub enum Carrier {
        Info,
        Xmp,
    }

    /// Two pages; `keys` go into the catalog, page 1 and page 2, `profiles` (dictionary keys and
    /// data) into the streams of the intents [`A`] and [`B`].
    pub fn file(
        claim: Option<(Carrier, &str)>,
        keys: [&str; 3],
        profiles: [(&str, &[u8]); 2],
    ) -> Document {
        let stream = |(keys, data): (&str, &[u8])| {
            let mut out = format!("<< {keys} /Length {} >>\nstream\n", data.len()).into_bytes();
            out.extend_from_slice(data);
            out.extend_from_slice(b"\nendstream");
            out
        };
        let intent = |name: &str, profile: u32| {
            format!(
                "<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier ({name}) \
                 /DestOutputProfile {profile} 0 R >>"
            )
        };
        let page = |keys: &str| {
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] {keys} >>").into_bytes()
        };
        let (mut info, mut xmp) = (String::new(), String::new());
        match claim {
            Some((Carrier::Info, value)) => info = format!("/GTS_PDFXVersion ({value})"),
            Some((Carrier::Xmp, value)) => xmp = format!("pdfxid:GTS_PDFXVersion=\"{value}\""),
            None => {}
        }
        let xmp = format!(
            "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF \
             xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description \
             rdf:about=\"\" xmlns:pdfxid=\"http://www.npes.org/pdfx/ns/id/\" {xmp}/>\
             </rdf:RDF></x:xmpmeta>"
        );
        let [catalog, first, second] = keys;
        let [a, b] = profiles;
        let objects = [
            format!("<< /Type /Catalog /Pages 2 0 R /Metadata 10 0 R {catalog} >>").into_bytes(),
            b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_vec(),
            page(first),
            page(second),
            intent("CondA", 6).into_bytes(),
            stream(a),
            intent("CondB", 8).into_bytes(),
            stream(b),
            format!("<< {info} >>").into_bytes(),
            stream(("/Type /Metadata /Subtype /XML", xmp.as_bytes())),
        ];
        let mut out = b"%PDF-2.0\n".to_vec();
        let mut table = String::new();
        for (i, object) in objects.iter().enumerate() {
            table.push_str(&format!("{:010} 00000 n \n", out.len()));
            out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
            out.extend_from_slice(object);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        out.extend_from_slice(
            format!(
                "xref\n0 11\n0000000000 65535 f \n{table}trailer\n<< /Size 11 /Root 1 0 R \
                 /Info 9 0 R >>\nstartxref\n{xref}\n%%EOF\n"
            )
            .as_bytes(),
        );
        Document::open_gs_reading(
            Bytes::from(out),
            &ifpdf_model::Limits::default(),
            ifpdf_model::Repair::off(),
        )
        .expect("the file opens")
    }

    /// The profile with another class in its header (ICC.1:2022, 7.2.5: bytes 12 to 15).
    fn class(profile: &[u8], class: &[u8; 4]) -> Vec<u8> {
        let mut out = profile.to_vec();
        out[12..16].copy_from_slice(class);
        out
    }

    /// The profile without the tags whose names begin with `name`: renamed in the tag table
    /// (ICC.1:2022, 7.3: a count at byte 128, then entries of 12 bytes).
    fn without(profile: &[u8], name: &[u8]) -> Vec<u8> {
        let mut out = profile.to_vec();
        let count = u32::from_be_bytes([out[128], out[129], out[130], out[131]]);
        let mut renamed = 0;
        for entry in out[132..]
            .as_chunks_mut::<12>()
            .0
            .iter_mut()
            .take(count as usize)
        {
            if entry.starts_with(name) {
                entry[0] = b'x';
                renamed += 1;
            }
        }
        assert!(renamed > 0, "the profile has the tags");
        out
    }

    /// The profile whose tag `name` holds data of no known type (ICC.1:2022, 7.3: the offset of the
    /// data follows the name; 10.1: they begin with the signature of the type).
    fn damaged(profile: &[u8], name: &[u8; 4]) -> Vec<u8> {
        let mut out = profile.to_vec();
        let entry = (out[132..].as_chunks::<12>().0.iter())
            .find(|entry| entry.starts_with(name))
            .expect("the profile has the tag");
        let at = u32::from_be_bytes([entry[4], entry[5], entry[6], entry[7]]) as usize;
        out[at..at + 4].copy_from_slice(b"xxxx");
        out
    }

    #[derive(Clone, Copy)]
    enum Want {
        Nothing,
        /// The profile of [`A`] or [`B`] by its index, and whether the list is the page's own.
        Takes(usize, bool),
        /// A part of the reason, and whether the list is the page's own.
        Told(&'static str, bool),
    }

    type Row<'a> = (
        &'static str,
        Option<(Carrier, &'static str)>,
        [&'static str; 3],
        [(&'static str, &'a [u8]); 2],
        [Want; 2],
        bool,
    );

    /// The last column: the claim makes the file one for print.
    ///
    ///
    #[test]
    fn condition_of_each_page() {
        use Carrier::{Info, Xmp};
        use Want::{Nothing, Takes, Told};
        const AFTER_PDFA: &str =
            "/OutputIntents [<< /S /GTS_PDFA1 /DestOutputProfile 8 0 R >> 5 0 R]";
        const NO_PROFILE: &str = "/OutputIntents [<< /S /GTS_PDFX >>]";
        const BY_REFERENCE: &str =
            "/OutputIntents [<< /S /GTS_PDFX /DestOutputProfileRef << >> >>]";
        let display = class(PSO, b"mntr");
        let gray = class(SGREY, b"prtr");
        let rgb = class(SRGB, b"prtr");
        // ICC.1:2022, 7.2.6: bytes 16 to 19 are the colour space, here one of six colorants.
        let mut colorants = PSO.to_vec();
        colorants[16..20].copy_from_slice(b"6CLR");
        let (into, out_of) = (without(PSO, b"B2A"), without(PSO, b"A2B"));
        let (perceptual, saturation) = (damaged(PSO, b"B2A0"), damaged(PSO, b"A2B2"));
        let (a, b) = (("", PSO), ("", ISO));
        // The profile takes the whole budget of the document; bytes after its end are allowed.
        let mut full = PSO.to_vec();
        full.resize(super::super::cond::PROFILE_BUDGET, 0);
        let x4 = || Some((Xmp, "PDF/X-4"));
        let x6 = || Some((Xmp, "PDF/X-6"));
        let document = [Takes(0, false); 2];
        let told = |reason| [Told(reason, false); 2];
        let rows: [Row<'_>; 24] = [
            ("no claim", None, [A, "", B], [a, b], [Nothing; 2], false),
            (
                "Info",
                Some((Info, "PDF/X-3:2002")),
                [A, "", ""],
                [a, b],
                document,
                true,
            ),
            ("XMP", x4(), [A, "", ""], [a, b], document, true),
            ("X-6", x6(), [A, "", ""], [a, b], document, true),
            (
                "after PDF/A",
                x4(),
                [AFTER_PDFA, "", ""],
                [a, ("", SRGB)],
                document,
                true,
            ),
            (
                "two",
                x4(),
                ["/OutputIntents [5 0 R 7 0 R]", "", ""],
                [a, b],
                told("more than one"),
                true,
            ),
            (
                "X-6, pages only",
                x6(),
                ["", A, B],
                [a, b],
                [Takes(0, true), Takes(1, true)],
                true,
            ),
            (
                "X-6, page over document",
                x6(),
                [A, "", B],
                [a, b],
                [Takes(0, false), Takes(1, true)],
                true,
            ),
            (
                "X-6, broken page",
                x6(),
                [A, "", B],
                [a, ("", &display)],
                [Takes(0, false), Told("class prtr", true)],
                true,
            ),
            (
                "X-6, no filter, over the budget together",
                x6(),
                [A, "", B],
                [("", &full), b],
                [Takes(0, false), Told("does not decode", true)],
                true,
            ),
            ("X-4, page", x4(), [A, "", B], [a, b], document, true),
            (
                "mntr",
                x4(),
                [A, "", ""],
                [("", &display), b],
                told("class prtr"),
                true,
            ),
            (
                "gray prtr",
                x4(),
                [A, "", ""],
                [("", &gray), b],
                told("neither CMYK nor RGB"),
                false,
            ),
            ("RGB", x4(), [A, "", ""], [("", &rgb), b], document, false),
            (
                "n-colour",
                x4(),
                [A, "", ""],
                [("", &colorants), b],
                told("neither CMYK nor RGB"),
                true,
            ),
            (
                "X-6, RGB but on page 2",
                x6(),
                [A, "", B],
                [("", &rgb), b],
                [Takes(0, false), Takes(1, true)],
                true,
            ),
            (
                "Flate",
                x4(),
                [A, "", ""],
                [("/Filter /FlateDecode", b"no zlib data"), b],
                told("does not decode"),
                true,
            ),
            (
                "B2A",
                x4(),
                [A, "", ""],
                [("", &into), b],
                told("BToA"),
                true,
            ),
            (
                "A2B",
                x4(),
                [A, "", ""],
                [("", &out_of), b],
                told("AToB"),
                true,
            ),
            (
                "B2A0, Perceptual alone",
                x4(),
                [A, "", ""],
                [("", &perceptual), b],
                told("BToA"),
                true,
            ),
            (
                "A2B2, Saturation alone",
                x4(),
                [A, "", ""],
                [("", &saturation), b],
                told("AToB"),
                true,
            ),
            (
                "by reference",
                x4(),
                [BY_REFERENCE, "", ""],
                [a, b],
                told("DestOutputProfileRef"),
                true,
            ),
            (
                "X-1a, no profile",
                Some((Info, "PDF/X-1a:2003")),
                [NO_PROFILE, "", ""],
                [a, b],
                [Nothing; 2],
                true,
            ),
            (
                "X-3, no intent",
                Some((Info, "PDF/X-3:2002")),
                ["", "", ""],
                [a, b],
                told("no output intent"),
                true,
            ),
        ];
        for (name, claim, keys, profiles, want, print) in rows {
            let doc = file(claim, keys, profiles);
            assert_eq!(for_print(&doc), print, "{name}: a file for print");
            let found = conditions(&doc, &[1, 2]);
            for (number, want) in [1, 2].into_iter().zip(want) {
                let page = found.page(number);
                let right = match (want, &page.choice) {
                    (Nothing, Choice::Nothing) => true,
                    (Takes(index, own), Choice::Condition(c)) => {
                        page.own == own
                            && (c.model == Model::Cmyk) == (profiles[index].1[16..20] == *b"CMYK")
                            && c.identifier == ["CondA", "CondB"][index]
                            && *c.bytes == *profiles[index].1
                    }
                    (Told(part, own), Choice::Unused(reason)) => {
                        page.own == own && reason.contains(part)
                    }
                    _ => false,
                };
                let shown = match &page.choice {
                    Choice::Condition(c) => c.identifier.clone(),
                    other => format!("{other:?}"),
                };
                assert!(right, "{name}, page {number}: own {}, {shown}", page.own);
            }
        }
    }

    /// The plan of a device and its keys.
    pub fn plan_of(keys: &[&str]) -> Plan {
        let mut args: Vec<String> = keys.iter().map(|k| (*k).to_owned()).collect();
        // Capitals: a lower-case `name.ext` literal reads as a message code to `cargo xtask check`.
        args.extend(["-o", "Out", "In.pdf"].map(str::to_owned));
        let items = super::super::parse::parse(&args, &mut |_| Err(String::new()));
        super::super::plan::plan(&items.expect("the line parses"), None).expect("the plan builds")
    }

    /// A profile longer than a JPEG file can embed is told and leaves the built-in set, one of the
    /// limit is taken; with an output profile given by a key the long one is still the source.
    #[test]
    fn a_profile_too_long_for_jpeg_is_not_its_condition() {
        const LIMIT: usize = ifpdf_jpeg::ICC_CHUNK * ifpdf_jpeg::ICC_CHUNKS_MAX;
        let iso = concat!(
            "-sOutputICCProfile=",
            env!("CARGO_MANIFEST_DIR"),
            "/../ifpdf-color/profiles/ISOcoated_v2_bas.ICC"
        );
        let builtin = ifpdf_render::Profiles::default();
        let b = builtin.bytes();
        for (len, keys, taken) in [
            (LIMIT, &["-sDEVICE=jpegcmyk"][..], true),
            (LIMIT + 1, &["-sDEVICE=jpegcmyk"], false),
            (LIMIT + 1, &["-sDEVICE=jpegcmyk", iso], true),
            (LIMIT + 1, &["-sDEVICE=pamcmyk32"], true),
        ] {
            let mut long = PSO.to_vec();
            long.resize(len, 0);
            let claim = Some((Carrier::Xmp, "PDF/X-4"));
            let doc = file(claim, [A, "", ""], [("", &long), ("", ISO)]);
            let found = conditions(&doc, &[1]);
            let plan = plan_of(keys);
            let set = raster::profiles(&plan, &doc, &found.page(1).choice).expect("profiles");
            let (cmyk, code) = match taken {
                true => (&long[..], "pdf.by_standard"),
                false => (b.cmyk, REASON),
            };
            assert!(set.bytes().cmyk == cmyk, "{len} {keys:?}");
            let lines = lines(&plan, "In.pdf", &found, &[1]);
            assert!(lines.len() == 1 && lines[0].contains(code), "{lines:?}");
        }
    }

    /// T1, the last row: an RGB condition is the source of DeviceRGB (ISO 15930-7, 6.4.2.3) on a
    /// CMYK device and on the print proof, whose target is a slot of its own, and leaves the CMYK
    /// profiles.
    #[test]
    fn rgb_condition_stays_out_of_the_cmyk_profiles() {
        let rgb = class(SRGB, b"prtr");
        let claim = Some((Carrier::Xmp, "PDF/X-4"));
        let doc = file(claim, [A, "", ""], [("", &rgb), ("", ISO)]);
        let found = conditions(&doc, &[1]);
        let builtin = ifpdf_render::Profiles::default();
        let b = builtin.bytes();
        let proof = format!("-d{}Proof", crate::PREFIX);
        for keys in [&["-sDEVICE=tiff32nc"][..], &["-sDEVICE=png16m", &proof]] {
            let plan = plan_of(keys);
            let set = raster::profiles(&plan, &doc, &found.page(1).choice).expect("profiles");
            let set = set.bytes();
            assert!(*set.rgb == rgb[..], "{keys:?}: the source of DeviceRGB");
            assert!(set.cmyk == b.cmyk && set.output == b.output, "{keys:?}");
            let lines = lines(&plan, "In.pdf", &found, &[1]);
            assert_eq!(lines.len(), 1, "{lines:?}");
            assert!(
                lines[0].starts_with("Warning: pdf.by_standard: "),
                "{lines:?}"
            );
        }
    }

    /// A file with the PDF/X claim `claim`: the keys `catalog` in object 1, `objects` from 4 on, then
    /// `count` pages, each with `keys` of its number.
    pub(crate) fn paged(
        claim: &str,
        catalog: &str,
        objects: &[Vec<u8>],
        count: usize,
        keys: impl Fn(usize) -> String,
    ) -> Document {
        let xmp = format!(
            "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF \
             xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description \
             rdf:about=\"\" xmlns:pdfxid=\"http://www.npes.org/pdfx/ns/id/\" \
             pdfxid:GTS_PDFXVersion=\"{claim}\"/></rdf:RDF></x:xmpmeta>"
        );
        let first = 4 + objects.len();
        let kids: String = (0..count).map(|n| format!("{} 0 R ", first + n)).collect();
        let mut all = vec![
            format!("<< /Type /Catalog /Pages 2 0 R /Metadata 3 0 R {catalog} >>").into_bytes(),
            format!("<< /Type /Pages /Kids [{kids}] /Count {count} >>").into_bytes(),
            stream(xmp.as_bytes()),
        ];
        all.extend(objects.iter().cloned());
        all.extend((1..=count).map(|n| {
            let keys = keys(n);
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] {keys} >>").into_bytes()
        }));
        let file = ifpdf_cos::testing::document(&all);
        Document::open(file.into(), &ifpdf_model::Limits::default()).expect("the file opens")
    }

    pub(crate) fn stream(data: &[u8]) -> Vec<u8> {
        ifpdf_cos::testing::stream_object(data, "")
    }

    /// A hundred pages share a list of a hundred intents, which is listed once for the conditions
    /// and once for the question whether the file is for print; both go on to the last page. A
    /// note of the list is told once, with the first page.
    #[test]
    fn a_shared_list_is_judged_once() {
        use crate::pdfwrite::join::names::steps;

        const MANY: usize = 100;
        let mut rgb = [b'x'; 64];
        rgb[16..20].copy_from_slice(b"RGB ");
        rgb[36..40].copy_from_slice(b"acsp");
        let objects = [
            format!("[{} 6 0 R]", "5 0 R ".repeat(MANY - 1)).into_bytes(),
            b"<< /Type /OutputIntent >>".to_vec(),
            b"<< /Type /OutputIntent /S /GTS_PDFX /DestOutputProfile 7 0 R >>".to_vec(),
            stream(&rgb),
        ];
        let shared = |_| "/OutputIntents 4 0 R".to_owned();
        let doc = paged("PDF/X-6", "", &objects, MANY, shared);
        let pages: Vec<u32> = (1..).take(MANY).collect();
        steps::take();
        let found = conditions(&doc, &pages);
        let for_conditions = steps::take();
        assert!(!for_print(&doc));
        let for_print = steps::take();
        for number in pages {
            let page = found.page(number);
            assert!(page.own && matches!(page.choice, Choice::Unused(_)));
        }
        assert!(
            for_conditions < 10 * MANY,
            "the conditions: {for_conditions}"
        );
        assert!(for_print < 10 * MANY, "for print: {for_print}");
        let of_one = conditions(&doc, &[1]).notes;
        assert!(
            !of_one.is_empty() && found.notes == of_one,
            "{:?}",
            found.notes
        );
    }

    /// The list of a page is judged once for each place it stands at: the end of the reference,
    /// or the page dictionary by its holder and its path. An error is an answer too.
    #[test]
    fn a_list_is_judged_by_its_place() {
        const TIMES: usize = 50;
        let item = "<< /S /X >>";
        let direct = |items: usize| {
            let list = item.repeat(items);
            format!("<< /Type /Page /Parent 4 0 R /MediaBox [0 0 9 9] /OutputIntents [{list}] >>")
        };
        let page =
            |keys: &str| format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] {keys} >>");
        // A page object and a node that stand many times in the tree, pages that share a list with
        // a number at its end, and a page whose list is the first page object.
        let kids = ["3 0 R ", "4 0 R ", "7 0 R 8 0 R "]
            .map(|kids| kids.repeat(TIMES))
            .concat();
        let count = 5 * TIMES + 1;
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            format!("<< /Type /Pages /Kids [{kids} 6 0 R] /Count {count} >>"),
            page(&format!("/OutputIntents [{item} {item} {item}]")),
            format!(
                "<< /Type /Pages /Parent 2 0 R /Kids [{} {}] /Count 2 >>",
                direct(1),
                direct(2)
            ),
            format!("[{item} 7]"),
            page("/OutputIntents 3 0 R"),
            page("/OutputIntents 5 0 R"),
            page("/OutputIntents 5 0 R"),
        ];
        let file = ifpdf_cos::testing::document(&objects.map(String::into_bytes));
        let doc = Document::open(file.into(), &ifpdf_model::Limits::default()).expect("opens");
        assert_eq!(doc.page_count(), count);
        let mut answers = Answers::default();
        let mut judged = Vec::new();
        let answer = |number: usize| {
            let judge = |read: Listed, _: &Dict| {
                judged.push(number);
                read.ok().map(|read| read.value.len())
            };
            answers.page(&doc, u32::try_from(number).expect("small"), judge)
        };
        let found: Vec<Option<Option<usize>>> = (1..=count).map(answer).collect();
        let (node, shared) = (TIMES + 1, 3 * TIMES + 1);
        assert_eq!(judged, [1, node, node + 1, shared, count]);
        let mut expected = vec![Some(Some(3)); TIMES];
        expected.extend([Some(Some(1)), Some(Some(2))].repeat(TIMES));
        expected.extend(vec![Some(None); 2 * TIMES]);
        expected.push(found[count - 1]);
        assert_eq!(found, expected);
        assert_ne!(
            found[count - 1],
            Some(Some(3)),
            "not the list of the page object"
        );
    }
}
