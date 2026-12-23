//! The `run` API — an empty plan, the destination profile, atomicity of a refusal (T14).
//!
use std::sync::Arc;

use ifpdf_model::{Bytes, Document, Limits as OpenLimits, SaveOptions};
use ifpdf_transform::{ColorTarget, Limits, Plan, Report, Sources, code, run};

fn profile(rel: &str) -> Arc<[u8]> {
    let path = format!("{}/../{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .into()
}

fn p() -> Arc<[u8]> {
    profile("ifpdf-color/profiles/ISOcoated_v2_bas.ICC")
}

fn sources() -> Sources {
    Sources::new(
        profile("ifpdf-color/profiles/sGrey-v4.icc"),
        profile("ifpdf-color/profiles/sRGB.icc"),
        p(),
    )
}

fn rgb_page() -> Document {
    let content = b"1 0 0 rg 0 0 10 10 re f";
    let objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R >>".to_vec(),
        [
            format!("<< /Length {} >>\nstream\n", content.len()).as_bytes(),
            &content[..],
            b"\nendstream",
        ]
        .concat(),
    ];
    let bytes = ifpdf_cos::testing::document(&objects);
    Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
}

fn saved(doc: &Document) -> Vec<u8> {
    doc.save(&SaveOptions::default())
        .expect("save")
        .bytes
        .to_vec()
}

#[test]
fn empty_plan_changes_nothing() {
    let mut doc = rgb_page();
    let before = saved(&doc);
    let report = run(&mut doc, &Plan::default(), &Limits::default()).expect("run");
    assert_eq!(report, Report::default());
    assert_eq!(saved(&doc), before);
}

/// A destination profile that is not CMYK or of a class other than `prtr` —
/// `transform.destination`, the document is the old one.
#[test]
fn destination_must_be_cmyk_output() {
    let mut scnr = p().to_vec();
    scnr[12..16].copy_from_slice(b"scnr");
    let cases: [(&str, Arc<[u8]>); 4] = [
        ("rgb", profile("ifpdf-color/profiles/sRGB.icc")),
        ("scnr", scnr.into()),
        ("short", Arc::from(&p()[..64])),
        ("empty", Arc::from(&b""[..])),
    ];
    for (name, destination) in cases {
        let mut doc = rgb_page();
        let before = saved(&doc);
        let mut plan = Plan::default();
        plan.colors = Some(ColorTarget::new(destination, sources()));
        let error = run(&mut doc, &plan, &Limits::default()).expect_err(name);
        assert_eq!(error.code, code::DESTINATION, "{name}: {error}");
        assert!(
            error.to_string().starts_with("transform.destination: "),
            "{name}"
        );
        assert_eq!(saved(&doc), before, "{name}");
    }
}

/// `ColorTarget::new` sets the values by the standard.
#[test]
fn color_target_defaults() {
    let target = ColorTarget::new(p(), sources());
    assert!(!target.override_embedded);
    assert!(target.intent.is_none());
    assert!(!target.bpc);
    assert!(target.blend.is_none());
    assert_eq!(target.overprint, ifpdf_transform::Overprint::Visible);
    assert!(target.output_intent.is_none());
    assert!(target.image_encode.is_none());
}
