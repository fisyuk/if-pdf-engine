//! Inputs are outputs of `convert` and `write` (a claim the set itself judged `Conforms`), and one
//! synthetic file with a PDF/X and a PDF/A claim. Relations: an engine edit that breaks the claim
//! is refused (`OnBreak::Refuse`, nothing written) or the claim is dropped (`OnBreak::Drop`, the
//! output has no claim, for our check and for veraPDF); an edit that breaks nothing keeps the claim
//! and veraPDF accepts the output.
//!
mod common;

use ifpdf_conform::testing::verapdf::{Flavour, Outcome, VeraPdf};
use ifpdf_conform::{
    BROKEN, Date, Guard, Limits, OnBreak, Options, Part, Preserve, Preserved, RuleSet, Verdict,
};
use ifpdf_cos::Bytes;
use ifpdf_model::{Dict, Document, EditOptions, Object, Put, StreamData};
use ifpdf_pdfa::{A1B, A2B, PdfaTarget, Policy};
use ifpdf_pdfx::output_intents::{self, IntentEdit, IntentLimits};

/// sRGB, ICC v2.3, class `mntr` (`ifpdf-color` profiles, README beside it).
const SRGB: &[u8] = include_bytes!("../../ifpdf-color/profiles/sRGB.icc");
/// A CMYK output profile (`ifpdf-color` profiles, README beside it).
const CMYK: &[u8] = include_bytes!("../../ifpdf-color/profiles/ISOcoated_v2_bas.ICC");

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &ifpdf_model::Limits::default()).expect("opens")
}

/// The date the guard maintains claims with.
fn date() -> Date {
    Date::new(2027, 3, 4, 15, 30, 0, Some(180)).expect("date")
}

/// `input` converted to `part` under `Remove` (with the `output_intent` field when
/// `intent` is given) and written with the claim; the output conforms by our check.
fn claimed(input: &[u8], part: &'static Part, intent: Option<&[u8]>) -> Vec<u8> {
    let target = PdfaTarget {
        part,
        policy: Policy::Remove,
        output_intent: intent.map(|profile| ifpdf_pdfa::PdfaIntent {
            profile: Bytes::from(profile.to_vec()),
            condition_identifier: "Custom".into(),
            condition: None,
            registry_name: None,
            info: Some("test profile".into()),
        }),
        device_defaults: None,
        date: None,
        flatten: None,
        fonts: None,
    };
    let mut doc = open(input);
    let converted = ifpdf_pdfa::convert(&mut doc, &target, &Limits::default()).expect("converts");
    assert!(converted.claimable, "{:?}", converted.kept);
    let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
    let bytes = written.saved.bytes.to_vec();
    let report = ifpdf_pdfa::check(&open(&bytes), &Options::default()).expect("checks");
    assert_eq!(report.claims.first().map(|claim| claim.part), Some(part));
    assert_eq!(report.verdict, Verdict::Conforms, "{:?}", report.findings);
    bytes
}

/// A PDF/A-2b file painting DeviceRGB under its sRGB output intent.
fn rgb_2b() -> Vec<u8> {
    let input = common::content::catalogued("", "", "", b"1 0 0 rg 0 0 10 10 re f", vec![]);
    claimed(&input, &A2B, Some(SRGB))
}

/// `edit` under a guard of `sets` with `on_break`.
fn guarded(
    input: &[u8],
    sets: &[&'static dyn RuleSet],
    on_break: OnBreak,
    edit: impl FnOnce(&mut Document),
) -> Result<Preserved, ifpdf_conform::Error> {
    let mut doc = open(input);
    let guard = Guard::begin(&doc, sets, &Limits::default()).expect("begins");
    edit(&mut doc);
    let options = *doc.save_options();
    let preserve = Preserve {
        date: date(),
        on_break,
    };
    guard.save(&mut doc, &preserve, &options)
}

/// Output intents removed by the engine (`output_intents::edit`).
fn remove_intents(doc: &mut Document) {
    output_intents::edit(doc, &IntentEdit::Remove(None), &IntentLimits::default())
        .expect("intents removed");
}

/// A new dictionary that nothing references, added through `Document::batch`: an edit that
/// breaks no rule.
fn new_dictionary(doc: &mut Document) {
    doc.batch(|batch| batch.add(Put::Object(Object::Dict(Dict::default()))))
        .expect("dictionary added");
}

/// Claims of `bytes` by `set`.
fn claims(bytes: &[u8], set: &dyn RuleSet) -> Vec<&'static Part> {
    set.identify(&open(bytes), &Limits::default())
        .expect("identifies")
        .claims
        .iter()
        .map(|claim| claim.part)
        .collect()
}

/// The clauses veraPDF fails on `bytes` validated as `flavour`; no veraPDF — `None`.
fn verapdf_clauses(
    vera: &Option<VeraPdf>,
    dir: &std::path::Path,
    flavour: Flavour,
    bytes: &[u8],
) -> Option<Vec<String>> {
    let vera = vera.as_ref()?;
    std::fs::create_dir_all(dir).expect("folder");
    std::fs::write(dir.join("out.pdf"), bytes).expect("file");
    let run = vera.validate(dir, flavour);
    let Some(Outcome::Validated { rules, .. }) = run.files.get("out.pdf") else {
        panic!("{:?}", run.files);
    };
    Some(
        rules
            .iter()
            .filter(|rule| rule.status == "failed")
            .map(|rule| rule.clause.clone())
            .collect(),
    )
}

/// PDF/A-2b, the intents removed (6.2.4.3 breaks): `Refuse` — `conform.broken`, nothing
/// written; `Drop` — the claim is dropped with `conform.dropped`, the output has no
/// `pdfaid` for our check, and veraPDF fails the identification clause 6.6.4 on it.
#[test]
fn breaking_edit_is_refused_or_dropped() {
    let input = rgb_2b();
    let sets: [&'static dyn RuleSet; 1] = [&ifpdf_pdfa::SET];
    let refused = guarded(&input, &sets, OnBreak::Refuse, remove_intents).expect_err("refuses");
    assert_eq!(refused.code, BROKEN);
    assert!(refused.message.contains("PDF/A-2b"), "{}", refused.message);
    let dropped = guarded(&input, &sets, OnBreak::Drop, remove_intents).expect("drops");
    assert_eq!(
        dropped.dropped.iter().map(|c| c.part).collect::<Vec<_>>(),
        [&A2B]
    );
    assert!(
        dropped
            .warnings
            .iter()
            .any(|n| n.code == ifpdf_conform::DROPPED)
    );
    let out = dropped.saved.bytes.to_vec();
    assert!(claims(&out, &ifpdf_pdfa::SET).is_empty());
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-guard-{}", std::process::id()));
    let vera = common::verapdf::verapdf_utc(&root);
    if let Some(failed) = verapdf_clauses(&vera, &root.join("drop"), Flavour::A2b, &out) {
        assert!(failed.iter().any(|clause| clause == "6.6.4"), "{failed:?}");
    }
}

/// PDF/A-2b, an edit that breaks no rule (a new unreferenced dictionary): the claim stays, nothing
/// is dropped, veraPDF accepts the output.
#[test]
fn edit_that_breaks_nothing_keeps_the_claim() {
    let input = rgb_2b();
    for on_break in [OnBreak::Refuse, OnBreak::Drop] {
        let kept = guarded(&input, &[&ifpdf_pdfa::SET], on_break, new_dictionary).expect("keeps");
        assert!(kept.dropped.is_empty());
        let out = kept.saved.bytes.to_vec();
        assert_eq!(claims(&out, &ifpdf_pdfa::SET), [&A2B]);
        let report = ifpdf_pdfa::check(&open(&out), &Options::default()).expect("checks");
        assert_eq!(report.verdict, Verdict::Conforms, "{:?}", report.findings);
        let root = std::env::temp_dir().join(format!("pdfe-pdfa-guard-{}", std::process::id()));
        let vera = common::verapdf::verapdf_utc(&root);
        if let Some(failed) = verapdf_clauses(&vera, &root.join("keep"), Flavour::A2b, &out) {
            assert!(failed.is_empty(), "{failed:?}");
        }
    }
}

/// A file claiming PDF/X-4 and PDF/A-2b with one CMYK profile in both intents, painting
/// DeviceCMYK: the guard watches both claims; the intents removed — `Refuse` names both
/// parts, `Drop` drops both and the output claims neither.
#[test]
fn guard_watches_pdfx_and_pdfa_claims() {
    let packet = common::packet(
        "<rdf:Description rdf:about=\"\" xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\" \
         xmlns:pdfxid=\"http://www.npes.org/pdfx/ns/id/\" pdfaid:part=\"2\" \
         pdfaid:conformance=\"B\" pdfxid:GTS_PDFXVersion=\"PDF/X-4\"/>",
    );
    let intent = |s: &str| {
        format!(
            "<< /Type /OutputIntent /S /{s} /OutputConditionIdentifier (Custom) \
             /DestOutputProfile 5 0 R >>"
        )
    };
    let input = common::content::catalogued(
        &format!(
            "/OutputIntents [{} {}] /Metadata 6 0 R",
            intent("GTS_PDFX"),
            intent("GTS_PDFA1")
        ),
        "",
        "",
        b"0 0 0 1 k 0 0 10 10 re f",
        vec![
            common::content::stream("/N 4", CMYK),
            common::metadata(&packet),
        ],
    );
    let sets: [&'static dyn RuleSet; 2] = [&ifpdf_pdfx::SET, &ifpdf_pdfa::SET];
    assert_eq!(claims(&input, &ifpdf_pdfa::SET), [&A2B]);
    assert_eq!(claims(&input, &ifpdf_pdfx::SET), [&ifpdf_pdfx::X4]);
    let refused = guarded(&input, &sets, OnBreak::Refuse, remove_intents).expect_err("refuses");
    assert_eq!(refused.code, BROKEN);
    for name in ["PDF/A-2b", "PDF/X-4"] {
        assert!(
            refused.message.contains(name),
            "{name}: {}",
            refused.message
        );
    }
    let dropped = guarded(&input, &sets, OnBreak::Drop, remove_intents).expect("drops");
    let mut parts: Vec<&str> = dropped.dropped.iter().map(|c| c.part.name).collect();
    parts.sort_unstable();
    assert_eq!(parts, ["PDF/A-2b", "PDF/X-4"]);
    let out = dropped.saved.bytes.to_vec();
    assert!(claims(&out, &ifpdf_pdfa::SET).is_empty());
    assert!(claims(&out, &ifpdf_pdfx::SET).is_empty());
}

/// PDF/A-1b with a catalog `/PieceInfo`: `touch_contents` writes `/Info /ModDate` and not
/// XMP, the set's `maintain` is empty, so 6.7.3 breaks: `Refuse` — `conform.broken`
/// naming 6.7.3; `Drop` — the claim is dropped, the output has no `pdfaid`, and veraPDF
/// fails the identification clause 6.7.11 on it.
#[test]
fn part_one_piece_info_touch_breaks_the_claim() {
    let input = common::content::catalogued(
        "/PieceInfo << /X << /LastModified (D:20240102030405Z) /Private 1 >> >>",
        "",
        "",
        b"0 0 m 9 9 l n",
        vec![],
    );
    let input = claimed(&input, &A1B, None);
    let touch = |doc: &mut Document| {
        doc.edit_pages(|edit| {
            let id = edit.batch().add(Put::Stream {
                dict: Dict::default(),
                data: StreamData::Plain(Bytes::from(b"q Q".to_vec())),
            })?;
            edit.set_contents(1, &[id])?;
            edit.touch_contents(&[1], &[], &EditOptions { modified: None })
        })
        .expect("touched");
    };
    let sets: [&'static dyn RuleSet; 1] = [&ifpdf_pdfa::SET];
    let refused = guarded(&input, &sets, OnBreak::Refuse, touch).expect_err("refuses");
    assert_eq!(refused.code, BROKEN);
    assert!(refused.message.contains("6.7.3"), "{}", refused.message);
    let dropped = guarded(&input, &sets, OnBreak::Drop, touch).expect("drops");
    assert_eq!(
        dropped.dropped.iter().map(|c| c.part).collect::<Vec<_>>(),
        [&A1B]
    );
    let out = dropped.saved.bytes.to_vec();
    assert!(claims(&out, &ifpdf_pdfa::SET).is_empty());
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-guard1-{}", std::process::id()));
    let vera = common::verapdf::verapdf_utc(&root);
    if let Some(failed) = verapdf_clauses(&vera, &root.join("drop"), Flavour::A1b, &out) {
        assert!(failed.iter().any(|clause| clause == "6.7.11"), "{failed:?}");
    }
}
