//! PDF/X and PDF/A claims at `output_intent: Drop`. The input is synthetic: a page `0 0 0
//! 1 k 0 0 10 10 re f`, an intent `/S /GTS_PDFX` or `/S /GTS_PDFA1` with a CMYK profile
//! from the test data, the claim in its own carrier.
use std::sync::Arc;

use ifpdf_conform::{Date, Guard, OnBreak, Part, Preserve, Preserved, RuleSet};
use ifpdf_model::{Bytes, Document, Limits as OpenLimits, Object, Put, SaveOptions};
use ifpdf_transform::{
    ColorTarget, Error, Limits, Model, OutputIntentRule, Plan, Report, Sources, code, run,
};

/// Parts whose breakage by removing intents the guard sees; equals `GUARDED` in `src/run.rs`.
const GUARDED_PARTS: [&Part; 15] = [
    &ifpdf_pdfx::X4,
    &ifpdf_pdfx::X4p,
    &ifpdf_pdfa::A1B,
    &ifpdf_pdfa::A1A,
    &ifpdf_pdfa::A2B,
    &ifpdf_pdfa::A2A,
    &ifpdf_pdfa::A2U,
    &ifpdf_pdfa::A3B,
    &ifpdf_pdfa::A3A,
    &ifpdf_pdfa::A3U,
    &ifpdf_pdfx::X1_2001,
    &ifpdf_pdfx::X1a2001,
    &ifpdf_pdfx::X3_2002,
    &ifpdf_pdfx::X1a2003,
    &ifpdf_pdfx::X3_2003,
];

/// Parts that the guard removes only if the catalog has exactly one `/S /GTS_PDFX`; a copy
/// of the private `ONE_GTS_PDFX` in `src/run.rs`.
const ONE_GTS_PDFX_PARTS: [&Part; 7] = [
    &ifpdf_pdfx::X4,
    &ifpdf_pdfx::X4p,
    &ifpdf_pdfx::X1_2001,
    &ifpdf_pdfx::X1a2001,
    &ifpdf_pdfx::X3_2002,
    &ifpdf_pdfx::X1a2003,
    &ifpdf_pdfx::X3_2003,
];

/// The guard's sets.
const SETS: [&'static dyn RuleSet; 2] = [&ifpdf_pdfx::SET, &ifpdf_pdfa::SET];

const PSO: &str = "ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC";
const SGREY: &str = "ifpdf-color/profiles/sGrey-v4.icc";
const SRGB: &str = "ifpdf-color/profiles/sRGB.icc";
const ISO: &str = "ifpdf-color/profiles/ISOcoated_v2_bas.ICC";
const MODELS: [Model; 3] = [Model::Cmyk, Model::Gray, Model::Rgb];

/// Texts of the kinds.
const CLAIM: &str = "output intent Drop with a PDF/X or PDF/A claim: write through the conformance guard and set claims_guarded";
const CANNOT: &str =
    "not supported yet: output intent Drop with a claim the conformance guard cannot drop yet";
const BROKEN: &str = "not supported yet: output intent Drop with a PDF/X claim already broken by its output intents: the conformance guard keeps it";
const PDFXID: &str = "http://www.npes.org/pdfx/ns/id/";
const PDFAID: &str = "http://www.aiim.org/pdfa/ns/id/";

fn profile(rel: &str) -> Arc<[u8]> {
    let path = format!("{}/../{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .into()
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    [
        format!("<< /Length {} {dict} >>\nstream\n", data.len()).as_bytes(),
        data,
        b"\nendstream",
    ]
    .concat()
}

/// An intent `/S /<subtype>` with the CMYK profile of object 5.
fn intent(subtype: &str) -> String {
    format!(
        "<< /Type /OutputIntent /S /{subtype} /OutputConditionIdentifier (FOGRA39) /DestOutputProfile 5 0 R >>"
    )
}

/// An XMP packet with the attributes `attributes` on `rdf:Description`.
fn xmp(attributes: &str) -> String {
    format!(
        "<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description rdf:about='' {attributes}/></rdf:RDF></x:xmpmeta>"
    )
}

/// Synthetic: the catalog and page intents, the catalog XMP attributes, the `/Info` keys.
#[derive(Clone, Default)]
struct Synth {
    catalog: Vec<String>,
    page: Vec<String>,
    xmp: Option<String>,
    info: String,
    /// Page keys beyond the intents, an addition to the content and objects 8…
    resources: String,
    content: String,
    extra: Vec<Vec<u8>>,
    /// Content instead of `0 0 0 1 k 0 0 10 10 re f`.
    body: Option<String>,
    /// The profile of object 5 instead of CMYK (path from the root `crates`).
    profile: Option<&'static str>,
}

impl Synth {
    /// Bytes: 1 — catalog, 2 — pages, 3 — page, 4 — content, 5 — CMYK profile,
    /// 6 — XMP (or an empty dictionary), 7 — `/Info` in the trailer, then `extra`.
    fn bytes(&self) -> Vec<u8> {
        let list = |items: &[String]| {
            if items.is_empty() {
                String::new()
            } else {
                format!("/OutputIntents [{}]", items.join(" "))
            }
        };
        let metadata = if self.xmp.is_some() {
            "/Metadata 6 0 R"
        } else {
            ""
        };
        let cmyk = profile(self.profile.unwrap_or(PSO));
        let n = if self.profile.is_some() { 3 } else { 4 };
        let body = self.body.as_deref().unwrap_or("0 0 0 1 k 0 0 10 10 re f");
        let content = format!("{body}{}", self.content);
        let mut objects = vec![
            format!(
                "<< /Type /Catalog /Pages 2 0 R {} {metadata} >>",
                list(&self.catalog)
            )
            .into_bytes(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R {} {} >>",
                list(&self.page),
                self.resources
            )
            .into_bytes(),
            stream("", content.as_bytes()),
            stream(&format!("/N {n}"), &cmyk),
            match &self.xmp {
                Some(attributes) => {
                    stream("/Type /Metadata /Subtype /XML", xmp(attributes).as_bytes())
                }
                None => b"<< >>".to_vec(),
            },
            format!("<< /Producer (synth) {} >>", self.info).into_bytes(),
        ];
        objects.extend(self.extra.iter().cloned());
        let mut bytes = ifpdf_cos::testing::document(&objects);
        let root = b"/Root 1 0 R >>";
        let at = bytes
            .windows(root.len())
            .rposition(|w| w == root)
            .expect("trailer");
        bytes.splice(at..at + root.len(), *b"/Root 1 0 R /Info 7 0 R >>");
        bytes
    }

    fn open(&self) -> Document {
        Document::open(Bytes::from(self.bytes()), &OpenLimits::default()).expect("open")
    }

    /// Two claims in one file: intents, XMP attributes and `/Info` keys together.
    fn and(mut self, other: Synth) -> Synth {
        self.catalog.extend(other.catalog);
        self.xmp = match (self.xmp, other.xmp) {
            (Some(a), Some(b)) => Some(format!("{a} {b}")),
            (a, b) => a.or(b),
        };
        self.info = format!("{} {}", self.info, other.info);
        self
    }
}

/// A claim of the part `part` in its own carrier with an intent of its set in the catalog: the old
/// PDF/X parts — `/Info` (X-1a:2001 — with `/GTS_PDFXConformance`), X-4, X-4p, X-5* — XMP `pdfxid`,
/// PDF/A — XMP `pdfaid:part`, `pdfaid:conformance`.
fn claimed(part: &Part) -> Synth {
    if part.set == "pdfa" {
        let rest = part.name.strip_prefix("PDF/A-").expect("PDF/A");
        let (number, level) = rest.split_at(1);
        let conformance = if level.is_empty() {
            String::new()
        } else {
            format!(" pdfaid:conformance='{}'", level.to_ascii_uppercase())
        };
        return Synth {
            catalog: vec![intent("GTS_PDFA1")],
            xmp: Some(format!(
                "xmlns:pdfaid='{PDFAID}' pdfaid:part='{number}'{conformance}"
            )),
            ..Synth::default()
        };
    }
    let catalog = vec![intent("GTS_PDFX")];
    if part.name.starts_with("PDF/X-4") || part.name.starts_with("PDF/X-5") {
        return Synth {
            catalog,
            xmp: Some(format!(
                "xmlns:pdfxid='{PDFXID}' pdfxid:GTS_PDFXVersion='{}'",
                part.name
            )),
            ..Synth::default()
        };
    }
    let info = if *part == ifpdf_pdfx::X1a2001 {
        "/GTS_PDFXVersion (PDF/X-1:2001) /GTS_PDFXConformance (PDF/X-1a:2001)".to_string()
    } else {
        format!("/GTS_PDFXVersion ({})", part.name)
    };
    Synth {
        catalog,
        info,
        ..Synth::default()
    }
}

/// Whether `identify` of the set recognizes the part `part` on the document.
fn identified(doc: &Document, part: &Part) -> bool {
    SETS.iter().any(|set| {
        set.identify(doc, &ifpdf_conform::Limits::default())
            .expect("identify")
            .claims
            .iter()
            .any(|claim| *claim.part == *part)
    })
}

fn date() -> Date {
    Date::new(2027, 3, 4, 15, 30, 0, Some(180)).expect("date")
}

/// The guard with `Limits::default()`: `begin`, the edit `edit`, `save` with `OnBreak::Drop`.
fn guarded<T>(
    doc: &mut Document,
    edit: impl FnOnce(&mut Document) -> T,
) -> (T, Result<Preserved, ifpdf_conform::Error>) {
    let guard = Guard::begin(doc, &SETS, &ifpdf_conform::Limits::default()).expect("begin");
    let value = edit(doc);
    let options = *doc.save_options();
    let preserve = Preserve {
        date: date(),
        on_break: OnBreak::Drop,
    };
    let saved = guard.save(doc, &preserve, &options);
    (value, saved)
}

/// Remove the catalog's `/OutputIntents` by a catalog edit, without `run`.
fn drop_catalog_intents(doc: &mut Document) {
    let root = doc.store().root().expect("root");
    doc.batch(|batch| {
        batch.edit(root, |put| {
            if let Put::Object(Object::Dict(catalog)) = put {
                catalog.remove(b"OutputIntents");
            }
            Ok(())
        })
    })
    .expect("batch");
}

/// T5. Agreement with the guard: removing the catalog intents by an edit — a claim in `dropped` ⇔
/// the part in `GUARDED_PARTS`; a `GUARDED_PARTS` part with two `/GTS_PDFX` — the claim is not
/// removed (line 4 of item 4).
#[test]
fn guard_agrees() {
    let parts = ifpdf_pdfx::SET
        .parts()
        .iter()
        .chain(ifpdf_pdfa::SET.parts())
        .copied();
    let mut checked = Vec::new();
    for part in parts {
        let synth = claimed(part);
        let mut doc = synth.open();
        if !identified(&doc, part) {
            continue;
        }
        let ((), saved) = guarded(&mut doc, drop_catalog_intents);
        let saved = saved.unwrap_or_else(|e| panic!("{}: {e:?}", part.name));
        let dropped = saved.dropped.iter().any(|claim| *claim.part == *part);
        let guarded = GUARDED_PARTS.iter().any(|g| **g == *part);
        checked.push(part.name);
        assert_eq!(
            dropped, guarded,
            "{}: dropped — {dropped}; fix: the part goes into `GUARDED` (`ifpdf-transform/src/run.rs`) and `GUARDED_PARTS` (`tests/claims.rs`); for PDF/A also `ifpdf_pdfa::SET` into `SETS` of the CLI guard",
            part.name
        );
    }
    for part in GUARDED_PARTS {
        assert!(
            checked.contains(&part.name),
            "{}: not identified",
            part.name
        );
    }

    for part in ONE_GTS_PDFX_PARTS {
        let mut twice = claimed(part);
        twice.catalog.push(intent("GTS_PDFX"));
        let mut doc = twice.open();
        assert!(identified(&doc, part), "{}", part.name);
        let ((), saved) = guarded(&mut doc, drop_catalog_intents);
        let saved = saved.expect("save");
        assert!(
            saved.dropped.is_empty(),
            "{} with two /GTS_PDFX: {:?}",
            part.name,
            saved.dropped
        );
    }
}

/// A plan of the model `model` (P: sGrey-v4, sRGB, ISO Coated v2), `output_intent` and the
/// confirmation.
fn plan(model: Model, rule: Option<OutputIntentRule>, guarded: bool) -> Plan {
    let sources = Sources::new(profile(SGREY), profile(SRGB), profile(ISO));
    let p = match model {
        Model::Gray => profile(SGREY),
        Model::Rgb => profile(SRGB),
        _ => profile(ISO),
    };
    let mut target = ColorTarget::new(p, sources);
    target.model = model;
    target.output_intent = rule;
    target.claims_guarded = guarded;
    let mut plan = Plan::default();
    plan.colors = Some(target);
    plan
}

fn dropping(model: Model, guarded: bool) -> Plan {
    plan(model, Some(OutputIntentRule::Drop), guarded)
}

fn saved(doc: &Document) -> Vec<u8> {
    doc.save(&SaveOptions::default())
        .expect("save")
        .bytes
        .to_vec()
}

/// A refusal with the code `code` and the places `places` (exactly); the saved bytes are the old
/// ones.
fn refused(name: &str, synth: &Synth, plan: &Plan, code: &str, places: &[&str]) -> Error {
    let mut doc = synth.open();
    let before = saved(&doc);
    let error = run(&mut doc, plan, &Limits::default()).expect_err(name);
    assert_eq!(error.code, code, "{name}: {error}");
    assert_eq!(error.places, places, "{name}: {error}");
    assert_eq!(saved(&doc), before, "{name}: the document is changed");
    error
}

/// The `transform.claim` warnings of the report.
fn claim_warnings(report: &Report) -> Vec<&ifpdf_transform::Warning> {
    report
        .warnings
        .iter()
        .filter(|w| w.code == code::CLAIM)
        .collect()
}

fn x4() -> Synth {
    claimed(&ifpdf_pdfx::X4)
}

fn a2b() -> Synth {
    claimed(&ifpdf_pdfa::A2B)
}

/// T1. Without confirmation: the refusal `transform.claim` with the places of all claims, the
/// document is the old one; a claim together with the cause `transform.not_ready` (a DeviceCMYK
/// image, P1a) at `Gray` and `Rgb` — a refusal of that cause, as without a claim.
///
///
#[test]
fn t1_unconfirmed() {
    let cases: [(&str, Synth, &[&str]); 4] = [
        ("X-4", x4(), &["PDF/X-4 XMP"]),
        (
            "X-1a:2001",
            claimed(&ifpdf_pdfx::X1a2001),
            &["PDF/X-1a:2001 /Info"],
        ),
        ("A-2b", a2b(), &["PDF/A-2b XMP"]),
        (
            "X-4 + A-2b",
            x4().and(a2b()),
            &["PDF/A-2b XMP", "PDF/X-4 XMP"],
        ),
    ];
    for model in MODELS {
        for (name, synth, places) in &cases {
            let name = format!("{model:?} {name}");
            let error = refused(&name, synth, &dropping(model, false), code::CLAIM, places);
            assert_eq!(error.message, CLAIM, "{name}");
        }
    }

    let image = |synth: Synth| Synth {
        resources: "/Resources << /XObject << /Im 8 0 R >> >>".to_string(),
        content: " /Im Do".to_string(),
        extra: vec![stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceCMYK",
            &[10, 20, 30, 40],
        )],
        ..synth
    };
    for model in [Model::Gray, Model::Rgb] {
        let plan = dropping(model, false);
        let bare = Synth {
            catalog: vec![intent("GTS_PDFX")],
            ..Synth::default()
        };
        let mut doc = image(bare).open();
        let alone = run(&mut doc, &plan, &Limits::default()).expect_err("no claim");
        // P2: the image converts only with `image_encode`; without it the refusal is
        // `transform.image_encode`, still ahead of the claim.
        assert_eq!(alone.code, code::IMAGE_ENCODE, "{model:?}: {alone}");
        assert!(alone.message.contains("image"), "{model:?}: {alone}");
        let places: Vec<&str> = alone.places.iter().map(String::as_str).collect();
        let error = refused(
            &format!("{model:?} X-4 + image"),
            &image(x4()),
            &plan,
            code::IMAGE_ENCODE,
            &places,
        );
        assert_eq!(error, alone, "{model:?}");
    }
}

/// The reread output: no intents in the catalog or on the pages; no claims in any
/// set; `/Info` without `GTS_PDFXVersion`, XMP without `pdfxid` properties.
fn assert_no_claims(name: &str, bytes: &[u8], part: &Part) {
    let doc = Document::open(Bytes::from(bytes.to_vec()), &OpenLimits::default()).expect("open");
    assert!(doc.catalog().get(b"OutputIntents").is_none(), "{name}");
    for number in 1..=doc.page_count() {
        let page = doc.page(number).expect("page").expect("page");
        assert!(page.dict().get(b"OutputIntents").is_none(), "{name}");
    }
    for set in SETS {
        let identified = set
            .identify(&doc, &ifpdf_conform::Limits::default())
            .expect("identify");
        assert!(
            identified.claims.is_empty(),
            "{name}: {:?}",
            identified.claims
        );
    }
    assert!(
        doc.info()
            .is_none_or(|info| info.get(b"GTS_PDFXVersion").is_none()),
        "{name}: /Info"
    );
    // The old parts carry the claim in `/Info` (T1) and often have no XMP: no `/Metadata` is
    // no `pdfxid`. X-4, X-4p and the PDF/A parts claim in XMP, so their `/Metadata` stays
    // required.
    let Some(id) = doc.catalog().get(b"Metadata").and_then(Object::as_ref_id) else {
        assert!(!claims_in_xmp(part), "{name}: Metadata");
        return;
    };
    let Some(ifpdf_model::Body::Stream(stream)) = doc.get(id).expect("XMP").map(|p| p.body.clone())
    else {
        panic!("{name}: XMP is not a stream");
    };
    let mut packet = Vec::new();
    let mut work = ifpdf_model::filter::Work::new(ifpdf_xmp::XMP_BUDGET);
    doc.decode(&stream, ifpdf_xmp::XMP_BUDGET, &mut work, |block| {
        packet.extend_from_slice(block)
    })
    .expect("decode");
    let packet = ifpdf_xmp::parse(&packet).expect("parse");
    assert!(
        packet.properties().iter().all(|p| p.uri != PDFXID),
        "{name}: pdfxid"
    );
}

/// Where a guarded part carries its claim: X-4, X-4p and the PDF/A parts — in XMP; the old
/// PDF/X parts — in `/Info`.
fn claims_in_xmp(part: &Part) -> bool {
    [ifpdf_pdfx::X4, ifpdf_pdfx::X4p].contains(part)
        || ifpdf_pdfa::SET.parts().iter().any(|p| **p == *part)
}

/// T2. Confirmation, the parts of `GUARDED_PARTS`, X-4 with a copy in `/Info` and X-4 + PDF/A-2b
/// (both claims are removed): `run` — `Ok` with the warning `transform.claim`, `Guard::save`
/// removes exactly these claims.
#[test]
fn t2_confirmed() {
    let mut cases: Vec<(String, Synth, Vec<&Part>)> = GUARDED_PARTS
        .iter()
        .map(|part| (part.name.to_string(), claimed(part), vec![*part]))
        .collect();
    let mut copy = x4();
    copy.info = "/GTS_PDFXVersion (PDF/X-4)".to_string();
    cases.push((
        "X-4 + копия в /Info".to_string(),
        copy,
        vec![&ifpdf_pdfx::X4],
    ));
    cases.push((
        "X-4 + A-2b".to_string(),
        x4().and(a2b()),
        vec![&ifpdf_pdfx::X4, &ifpdf_pdfa::A2B],
    ));
    for model in MODELS {
        for (name, synth, parts) in &cases {
            let name = format!("{model:?} {name}");
            let mut doc = synth.open();
            let (report, preserved) = guarded(&mut doc, |doc| {
                run(doc, &dropping(model, true), &Limits::default())
            });
            let report = report.unwrap_or_else(|e| panic!("{name}: {e}"));
            let mut places: Vec<String> = parts
                .iter()
                .map(|part| {
                    format!(
                        "{} {}",
                        part.name,
                        if claims_in_xmp(part) { "XMP" } else { "/Info" }
                    )
                })
                .collect();
            places.sort();
            let warnings = claim_warnings(&report);
            assert_eq!(warnings.len(), 1, "{name}: {:?}", report.warnings);
            let mut got = warnings[0].places.clone();
            got.sort();
            assert_eq!(got, places, "{name}");
            assert_eq!(
                warnings[0].message,
                "output intent dropped: these claims become false; the conformance guard must drop them",
                "{name}"
            );
            assert!(report.removed_refs > 0, "{name}");
            let preserved = preserved.unwrap_or_else(|e| panic!("{name}: {e:?}"));
            assert_eq!(
                preserved.dropped.len(),
                parts.len(),
                "{name}: {:?}",
                preserved.dropped
            );
            for part in parts {
                assert!(
                    preserved.dropped.iter().any(|claim| *claim.part == **part),
                    "{name}: {}",
                    part.name
                );
            }
            assert!(
                preserved
                    .warnings
                    .iter()
                    .any(|w| w.code == ifpdf_conform::DROPPED),
                "{name}: {:?}",
                preserved.warnings
            );
            for part in parts {
                assert_no_claims(&name, &preserved.saved.bytes, part);
            }
        }
    }
}

/// T3. Confirmation, refusals `transform.not_ready`; the document is the old one. (a) parts outside
/// `GUARDED_PARTS`, recognized on the synthetic; (b) parts of `ONE_GTS_PDFX_PARTS` that do not have
/// exactly one `/S /GTS_PDFX` in the catalog.
#[test]
fn t3_confirmed_refusals() {
    let mut cases: Vec<(String, Synth, Vec<String>)> = Vec::new();
    let parts = ifpdf_pdfx::SET
        .parts()
        .iter()
        .chain(ifpdf_pdfa::SET.parts())
        .copied()
        .filter(|part| !GUARDED_PARTS.iter().any(|g| **g == **part));
    for part in parts {
        let synth = claimed(part);
        if !identified(&synth.open(), part) {
            continue;
        }
        let carrier = if synth.xmp.is_some() { "XMP" } else { "/Info" };
        let place = format!("{} {carrier}", part.name);
        cases.push((part.name.to_string(), synth, vec![place]));
    }
    for model in MODELS {
        for (name, synth, places) in &cases {
            let places: Vec<&str> = places.iter().map(String::as_str).collect();
            let name = format!("{model:?} {name}");
            let error = refused(
                &name,
                synth,
                &dropping(model, true),
                code::NOT_READY,
                &places,
            );
            assert_eq!(error.message, CANNOT, "{name}");
        }
    }

    for part in ONE_GTS_PDFX_PARTS {
        let mut twice = claimed(part);
        twice.catalog.push(intent("GTS_PDFX"));
        let pdfa_only = Synth {
            catalog: vec![intent("GTS_PDFA1")],
            ..claimed(part)
        };
        let page_only = Synth {
            catalog: Vec::new(),
            page: vec![intent("GTS_PDFX")],
            ..claimed(part)
        };
        let carrier = if twice.xmp.is_some() { "XMP" } else { "/Info" };
        let place = format!("{} {carrier}", part.name);
        for model in MODELS {
            for (name, synth) in [
                ("два /GTS_PDFX", &twice),
                ("только /GTS_PDFA1", &pdfa_only),
                ("намерение страницы", &page_only),
            ] {
                let name = format!("{model:?} {}, {name}", part.name);
                let error = refused(
                    &name,
                    synth,
                    &dropping(model, true),
                    code::NOT_READY,
                    &[place.as_str()],
                );
                assert_eq!(error.message, BROKEN, "{name}");
            }
        }
    }
}

/// T4. Unrecognized claims: the guard does not see them — with confirmation `transform.not_ready`;
/// namespace declarations without properties are not claims.
#[test]
fn t4_unidentified() {
    let unknown_info = Synth {
        catalog: vec![intent("GTS_PDFX")],
        info: "/GTS_PDFXVersion (PDF/X-9)".to_string(),
        ..Synth::default()
    };
    let doc = unknown_info.open();
    for set in SETS {
        let identified = set
            .identify(&doc, &ifpdf_conform::Limits::default())
            .expect("identify");
        assert!(identified.claims.is_empty(), "PDF/X-9 is identified");
    }
    for model in MODELS {
        for (guarded, code) in [(false, code::CLAIM), (true, code::NOT_READY)] {
            let name = format!("{model:?} PDF/X-9 {guarded}");
            let mut doc = unknown_info.open();
            let before = saved(&doc);
            let error =
                run(&mut doc, &dropping(model, guarded), &Limits::default()).expect_err(&name);
            assert_eq!(error.code, code, "{name}: {error}");
            assert_eq!(error.places.len(), 1, "{name}: {error}");
            assert!(
                error.places[0].contains("/Info") && error.places[0].contains("PDF/X-9"),
                "{name}: {error}"
            );
            assert_eq!(saved(&doc), before, "{name}");
        }

        let mut mixed = x4();
        mixed.info = "/GTS_PDFXVersion (PDF/X-9)".to_string();
        let name = format!("{model:?} X-4 + PDF/X-9");
        let mut doc = mixed.open();
        let error = run(&mut doc, &dropping(model, true), &Limits::default()).expect_err(&name);
        assert_eq!(error.code, code::NOT_READY, "{name}: {error}");
        assert_eq!(error.places.len(), 1, "{name}: {error}");
        assert!(
            error.places[0].contains("/Info") && error.places[0].contains("PDF/X-9"),
            "{name}: {error}"
        );

        let unknown_part = Synth {
            catalog: vec![intent("GTS_PDFA1")],
            xmp: Some(format!(
                "xmlns:pdfaid='{PDFAID}' pdfaid:part='9' pdfaid:conformance='B'"
            )),
            ..Synth::default()
        };
        assert!(
            !SETS.iter().any(|set| !set
                .identify(&unknown_part.open(), &ifpdf_conform::Limits::default())
                .expect("identify")
                .claims
                .is_empty()),
            "pdfaid:part 9 is identified"
        );
        refused(
            &format!("{model:?} pdfaid:part 9"),
            &unknown_part,
            &dropping(model, true),
            code::NOT_READY,
            &["XMP pdfaid:part"],
        );

        let declared = Synth {
            catalog: vec![intent("GTS_PDFX")],
            xmp: Some(format!("xmlns:pdfxid='{PDFXID}' xmlns:pdfaid='{PDFAID}'")),
            ..Synth::default()
        };
        for guarded in [false, true] {
            let name = format!("{model:?} declarations {guarded}");
            let mut doc = declared.open();
            let report = run(&mut doc, &dropping(model, guarded), &Limits::default())
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(claim_warnings(&report).is_empty(), "{name}");
            assert!(doc.catalog().get(b"OutputIntents").is_none(), "{name}");
        }
    }
}

/// A PDF/A Device colour when the intents are removed by a catalog edit is a claim already false
/// on input (the same rule is broken before the edit), it stays; a new violation removes it. The
/// open item on ISO 19005-1, 6.5.3: A-1b with an annotation `/C` and an RGB intent without a
/// Device colour — the claim is removed.
#[test]
fn t67_device_color_claims() {
    let dropped = |synth: &Synth| -> Vec<&'static str> {
        let mut doc = synth.open();
        let ((), saved) = guarded(&mut doc, drop_catalog_intents);
        saved
            .expect("save")
            .dropped
            .iter()
            .map(|claim| claim.part.name)
            .collect()
    };
    let rg_only = Synth {
        body: Some("1 0 0 rg 0 0 10 10 re f".to_string()),
        ..a2b()
    };
    assert!(
        dropped(&rg_only).is_empty(),
        "A-2b, rg and a CMYK intent: {:?}",
        dropped(&rg_only)
    );
    let rg_and_k = Synth {
        content: " 1 0 0 rg 0 0 5 5 re f".to_string(),
        ..a2b()
    };
    assert_eq!(dropped(&rg_and_k), ["PDF/A-2b"], "A-2b, rg and k");
    let annotation = Synth {
        body: Some(String::new()),
        profile: Some(SRGB),
        resources: "/Annots [8 0 R]".to_string(),
        extra: vec![
            b"<< /Type /Annot /Subtype /Square /Rect [0 0 5 5] /F 4 /C [1 0 0] >>".to_vec(),
        ],
        ..claimed(&ifpdf_pdfa::A1B)
    };
    assert_eq!(
        dropped(&annotation),
        ["PDF/A-1b"],
        "A-1b, /C of an annotation"
    );
}

/// T6. No action: confirmation at `None` and at `Drop` without intents gives the same as without
/// it; `ColorTarget::new` — `false`.
#[test]
fn t6_no_effect() {
    let x1a = claimed(&ifpdf_pdfx::X1a2001);
    let rules: [Option<OutputIntentRule>; 1] = [None];
    let bare = Synth {
        catalog: Vec::new(),
        ..x1a.clone()
    };
    // An empty list element gives `/OutputIntents []`: the key is there, no intents.
    let empty_catalog = Synth {
        catalog: vec![String::new()],
        ..x1a.clone()
    };
    let empty_page = Synth {
        page: vec![String::new()],
        ..bare.clone()
    };
    for model in MODELS {
        for rule in &rules {
            let outcome = |guarded: bool| {
                let mut doc = x1a.open();
                let result = run(
                    &mut doc,
                    &plan(model, rule.clone(), guarded),
                    &Limits::default(),
                );
                (result, saved(&doc))
            };
            assert_eq!(outcome(true), outcome(false), "{model:?} {rule:?}");
        }
        for (name, synth) in [
            ("without intents", &bare),
            ("пустой /OutputIntents каталога", &empty_catalog),
            ("пустой /OutputIntents страницы", &empty_page),
        ] {
            let outcome = |guarded: bool| {
                let mut doc = synth.open();
                let report = run(&mut doc, &dropping(model, guarded), &Limits::default())
                    .unwrap_or_else(|e| panic!("{model:?} {name}: {e}"));
                assert!(claim_warnings(&report).is_empty(), "{model:?} {name}");
                (report, saved(&doc))
            };
            assert_eq!(outcome(true), outcome(false), "{model:?} {name}");
        }
    }
    let target = ColorTarget::new(
        profile(ISO),
        Sources::new(profile(SGREY), profile(SRGB), profile(ISO)),
    );
    assert!(!target.claims_guarded);
}
