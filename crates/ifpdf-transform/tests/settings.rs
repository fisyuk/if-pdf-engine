//! `Plan::settings`, the removal of device settings from the graphics states, alone and before the
//! other steps of `run`.
use std::sync::Arc;

use ifpdf_color::Profiles;
use ifpdf_cos::testing::{document, stream_object};
use ifpdf_flatten::{Annotations, Color, Flatten, Target};
use ifpdf_model::{Body, Bytes, Document, Limits as OpenLimits, ObjId, SaveOptions};
use ifpdf_transform::{BlackPaint, ColorTarget, Limits, Plan, Settings, Sources, run};

fn open(objects: &[Vec<u8>]) -> Document {
    Document::open(Bytes::from(document(objects)), &OpenLimits::default()).expect("open")
}

fn saved(doc: &Document, strip: bool) -> Vec<u8> {
    let options = SaveOptions {
        strip_unreachable: strip,
        ..SaveOptions::default()
    };
    doc.save(&options).expect("save").bytes.to_vec()
}

fn holds(bytes: &[u8], text: &str) -> bool {
    bytes.windows(text.len()).any(|w| w == text.as_bytes())
}

/// One page: catalog 1, tree 2, page 3 with the resources `resources`, `content` 4, then `rest`.
fn page(resources: &str, content: &str, rest: &[&str]) -> Vec<Vec<u8>> {
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R \
             /Resources << {resources} >> >>"
        )
        .into_bytes(),
        stream_object(content.as_bytes(), ""),
    ];
    objects.extend(rest.iter().map(|text| text.as_bytes().to_vec()));
    objects
}

fn with(edit: impl FnOnce(&mut Settings)) -> Plan {
    let mut plan = Plan::default();
    edit(&mut plan.settings);
    plan
}

/// T2: each field takes its own entries of ISO 32000-2, Table 57, and nothing else; the halftone
/// only a state named leaves the file. Catches an entry missing from or added to a row, an object
/// written without a change, removed halftones left as orphans.
#[test]
fn each_field_takes_its_entries() {
    const OTHER: &str = "<<  /Type /ExtGState   /LW  3 >>";
    let objects = page(
        "/ExtGState << /G 5 0 R /N 6 0 R >>",
        "/G gs /N gs",
        &[
            "<< /Type /ExtGState /OP true /op false /OPM 1 /BG 7 0 R /BG2 /Default /UCR 7 0 R \
             /UCR2 /Default /TR 7 0 R /TR2 /Default /HT 8 0 R /LW 2 \
             /SMask << /S /Luminosity /G 9 0 R /TR 7 0 R >> >>",
            OTHER,
            "<< /FunctionType 2 /Domain [0 1] /N 1 >>",
            "<< /Type /Halftone /HalftoneType 1 /Frequency 60 /Angle 45 /SpotFunction /Round >>",
            "<< /Type /XObject /Subtype /Form /BBox [0 0 1 1] /Length 0 >>\nstream\n\nendstream",
        ],
    );
    let whole = [
        "Type", "OP", "op", "OPM", "BG", "BG2", "UCR", "UCR2", "TR", "TR2", "HT", "LW", "SMask",
    ];
    let cases: [(&str, Plan, &[&str]); 4] = [
        ("overprint", with(|s| s.overprint = true), &["OP", "op"]),
        (
            "black generation",
            with(|s| s.black_generation = true),
            &["BG", "BG2", "UCR", "UCR2"],
        ),
        ("transfer", with(|s| s.transfer = true), &["TR", "TR2"]),
        ("halftone", with(|s| s.halftone = true), &["HT"]),
    ];
    for (name, plan, gone) in cases {
        let mut doc = open(&objects);
        let report = run(&mut doc, &plan, &Limits::default()).expect("run");
        assert_eq!(report.states, 1, "{name}");
        let state = doc.get(ObjId::new(5, 0)).expect("reads").expect("exists");
        let Body::Object(ifpdf_model::Object::Dict(state)) = &state.body else {
            panic!("{name}: not a dictionary");
        };
        let left: Vec<String> = state
            .iter()
            .map(|(key, _)| String::from_utf8_lossy(key.as_bytes()).into_owned())
            .collect();
        let want: Vec<&str> = whole.into_iter().filter(|k| !gone.contains(k)).collect();
        assert_eq!(left, want, "{name}");
        let bytes = saved(&doc, report.strip_unreachable());
        assert!(
            holds(&bytes, OTHER),
            "{name}: an untouched object keeps its bytes"
        );
        assert!(
            holds(&bytes, "/Luminosity") && holds(&bytes, "/G 9 0 R /TR 7 0 R"),
            "{name}: the mask keeps its /TR"
        );
        assert_eq!(holds(&bytes, "/HalftoneType"), name != "halftone", "{name}");
    }
}

/// A black page text in DeviceCMYK under overprint with `/OPM 1`, then half-transparent paint.
fn overprinted() -> Vec<Vec<u8>> {
    page(
        "/Font << /F << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> \
         /ExtGState << /G 5 0 R /A << /Type /ExtGState /ca 0.5 >> >>",
        "/G gs BT /F 10 Tf 0 0 0 1 k 10 10 Td (a) Tj ET /A gs 0 0 20 20 re f",
        &["<< /Type /ExtGState /OP true /op true /OPM 1 >>"],
    )
}

fn black() -> BlackPaint {
    BlackPaint {
        text: true,
        vector: false,
        threshold_l: 90.0,
        threshold_c: 3.0,
        sources: Profiles::builtin(),
    }
}

/// T3: the removal comes before the black step, which asks for overprint. Catches the reverse
/// order: then the text is written `0 0 0 1 k`, as under overprint.
#[test]
fn removal_comes_before_black_paint() {
    let mut apart = open(&overprinted());
    let off = with(|s| s.overprint = true);
    run(&mut apart, &off, &Limits::default()).expect("the removal");
    let mut paint = Plan::default();
    paint.black = Some(black());
    run(&mut apart, &paint, &Limits::default()).expect("the black step");
    let mut together = open(&overprinted());
    let mut both = with(|s| s.overprint = true);
    both.black = Some(black());
    run(&mut together, &both, &Limits::default()).expect("both");
    assert_eq!(saved(&together, true), saved(&apart, true));
    // The two orders differ on this page.
    let mut kept = open(&overprinted());
    run(&mut kept, &paint, &Limits::default()).expect("without the removal");
    let mut late = Plan::default();
    late.settings.overprint = true;
    run(&mut kept, &late, &Limits::default()).expect("the removal after");
    assert_ne!(saved(&kept, true), saved(&together, true));
}

/// T3: the removal shares the transaction of the conversion and the flattening, and a refusal
/// takes it back. Catches one transaction inside another and a removal that survives a refusal.
#[test]
fn removal_with_conversion_and_flattening() {
    let builtin = ifpdf_render::Profiles::default();
    let b = builtin.bytes();
    let sources = Sources::new(Arc::from(b.gray), Arc::from(b.rgb), Arc::from(b.cmyk));
    let output: Arc<[u8]> = Arc::from(b.output);
    let plan = |ppi| {
        let mut plan = with(|s| s.overprint = true);
        plan.colors = Some(ColorTarget::new(output.clone(), sources.clone()));
        plan.flatten = Some(Flatten {
            ppi,
            color: Color {
                gray: sources.gray.clone(),
                rgb: sources.rgb.clone(),
                cmyk: output.clone(),
                target: Target::Cmyk,
                bpc: false,
                management: Default::default(),
            },
            annotations: Annotations::Render,
            unavailable: Vec::new(),
            force: Vec::new(),
            max_channels: 32,
        });
        plan
    };
    let mut doc = open(&overprinted());
    let report = run(&mut doc, &plan(72), &Limits::default()).expect("run");
    assert_eq!(report.states, 1);
    assert_eq!(report.flatten.map(|f| f.pages.len()), Some(1));
    let mut doc = open(&overprinted());
    let before = saved(&doc, false);
    let error = run(&mut doc, &plan(0), &Limits::default()).expect_err("ppi 0");
    assert_eq!(error.code, "flatten.ppi");
    assert_eq!(saved(&doc, false), before);
}
