//! `-dPDFA` through the process. (d) A definition file before and after the input: both
//! outputs meet PDF/A-2b by veraPDF. (e) The policy on a hidden annotation: 0 — no claim
//! and `pdfa.no_claim`, 1 — claim without the annotation, 2 — exit 1, `pdfa.cannot_conform`
//! and no file.

mod common;

use std::path::Path;

use common::{bin, call, dir, page_pdf, pdf};
use ifpdf_conform::testing::verapdf::{Flavour, Outcome, VeraPdf};

/// The own definition sample.
const SAMPLE: &[u8] = include_bytes!("pdfa_cli/def-sample.ps");
/// The profile the sample names, relative to the current folder.
const PROFILE: &[u8] = include_bytes!("../../ifpdf-color/profiles/sRGB.icc");
const PROFILE_DIR: &str = "crates/ifpdf-color/profiles";

/// The sample as `def.ps` and the profile where its path names it, in `d`.
fn definition(d: &Path) {
    std::fs::write(d.join("def.ps"), SAMPLE).expect("sample");
    std::fs::create_dir_all(d.join(PROFILE_DIR)).expect("profile folder");
    std::fs::write(d.join(PROFILE_DIR).join("sRGB.icc"), PROFILE).expect("profile");
}

fn run(d: &Path, args: &[&str]) -> (i32, String) {
    let permit = format!("--permit-file-read={PROFILE_DIR}/");
    let mut all = vec!["-q", "-sDEVICE=pdfwrite", "-sColorConversionStrategy=RGB"];
    all.push(&permit);
    all.extend_from_slice(args);
    let out = call(&bin(), &all, d);
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    (out.status.code().unwrap_or(-1), err)
}

fn holds(path: &Path, needle: &[u8]) -> bool {
    let bytes = std::fs::read(path).expect("output");
    bytes.windows(needle.len()).any(|w| w == needle)
}

fn claims(path: &Path) -> bool {
    holds(path, b"pdfaid:part>2<")
}

/// (d) Catches `guard::save` still used (no claim) and a definition file ignored after
/// the input.
#[test]
fn definition_file_before_and_after_the_input() {
    let d = dir("s186-pdfa-def");
    definition(&d);
    std::fs::write(d.join("in.pdf"), pdf(&["0.2 0.4 0.8 rg 10 10 50 40 re f"])).expect("input");
    std::fs::create_dir_all(d.join("out")).expect("out");
    let policy = ["-dPDFA=2", "-dPDFACompatibilityPolicy=1", "-o"];
    for (name, inputs) in [
        ("before", ["def.ps", "in.pdf"]),
        ("after", ["in.pdf", "def.ps"]),
    ] {
        let output = format!("out/{name}.pdf");
        let mut args = policy.to_vec();
        args.push(&output);
        args.extend_from_slice(&inputs);
        let (code, err) = run(&d, &args);
        assert_eq!(code, 0, "{name}: {err}");
        assert!(claims(&d.join(&output)), "{name}: no claim");
    }
    let Some(vera) = VeraPdf::find() else {
        return;
    };
    let report = vera.validate(&d.join("out"), Flavour::A2b);
    assert_eq!(report.files.len(), 2, "{report:?}");
    for (file, outcome) in &report.files {
        assert!(
            matches!(
                outcome,
                Outcome::Validated {
                    compliant: true,
                    ..
                }
            ),
            "{file}: {outcome:?}"
        );
    }
}

/// (d) Under `-q` the sample's failure text (its two `print` strings, `def-sample.ps`
/// lines 56–57) is on stdout when the profile cannot be opened, as gs prints it under
/// `-q`. Catches the text sent the progress way.
#[test]
fn definition_file_failure_text_under_quiet() {
    let d = dir("s186-pdfa-def-quiet");
    std::fs::write(d.join("def.ps"), SAMPLE).expect("sample");
    std::fs::write(d.join("in.pdf"), pdf(&["0.2 0.4 0.8 rg 10 10 50 40 re f"])).expect("input");
    let permit = format!("--permit-file-read={PROFILE_DIR}/");
    let args = [
        "-q",
        "-sDEVICE=pdfwrite",
        "-sColorConversionStrategy=RGB",
        &permit,
        "-o",
        "out.pdf",
        "def.ps",
        "in.pdf",
    ];
    let out = call(&bin(), &args, &d);
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "Own sample: cannot open the profile named by OwnProfilePath;\nthe output intent is not written.\n",
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// An NChannel of a process and a spot ink over DeviceCMYK with a CMYK `/Process` goes to RGB and
/// the claim is written. Catches a Device space that the PDF/A check walks and the conversion does
/// not.
#[test]
fn nchannel_with_cmyk_process_claims_at_rgb() {
    let d = dir("s1341-pdfa-nchannel");
    definition(&d);
    let space = "/ColorSpace << /CS0 [/DeviceN [/Cyan /Spot] /DeviceCMYK 5 0 R << /Subtype \
                 /NChannel /Process << /ColorSpace /DeviceCMYK /Components [/Cyan /Magenta \
                 /Yellow /Black] >> /Colorants << /Spot [/Separation /Spot /DeviceCMYK << \
                 /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.6 1 0] /N 1 >>] >> >>] >>";
    let body = "{ pop pop 0.4 0.3 0.5 0 }";
    let tint = format!(
        "<< /FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1] /Length {} >>\nstream\n\
         {body}\nendstream",
        body.len()
    );
    let input = page_pdf(
        "/CS0 cs 0.4 0.5 scn 10 10 30 20 re f",
        space,
        "",
        "",
        &[tint],
    );
    std::fs::write(d.join("in.pdf"), input).expect("input");
    let (code, err) = run(&d, &["-dPDFA=2", "-o", "out.pdf", "def.ps", "in.pdf"]);
    assert_eq!(code, 0, "{err}");
    assert!(claims(&d.join("out.pdf")), "no claim: {err}");
}

/// (e) Catches the policy not passed and a file left behind on refusal.
#[test]
fn policy_on_a_hidden_annotation() {
    let d = dir("s186-pdfa-policy");
    definition(&d);
    let annot = "<< /Type /Annot /Subtype /Text /Rect [10 10 20 20] /F 0 /Contents (x) >>";
    let input = page_pdf(
        "0.2 0.7 0.1 rg 10 10 30 20 re f",
        "",
        "/Annots [5 0 R]",
        "",
        &[annot.to_owned()],
    );
    std::fs::write(d.join("in.pdf"), input).expect("input");
    let has_annot = |path: &Path| holds(path, b"/Subtype /Text");
    for policy in [0, 1, 2] {
        let output = format!("p{policy}.pdf");
        let switch = format!("-dPDFACompatibilityPolicy={policy}");
        let args = [
            "-dPDFA=2",
            switch.as_str(),
            "-o",
            &output,
            "def.ps",
            "in.pdf",
        ];
        let (code, err) = run(&d, &args);
        let path = d.join(&output);
        match policy {
            0 => {
                assert_eq!(code, 0, "{err}");
                assert!(!claims(&path), "policy 0 claims");
                assert!(has_annot(&path), "policy 0 drops the annotation");
                assert!(err.contains("Warning: pdfa.no_claim: in.pdf: "), "{err}");
            }
            1 => {
                assert_eq!(code, 0, "{err}");
                assert!(claims(&path), "policy 1 without claim");
                assert!(!has_annot(&path), "policy 1 keeps the annotation");
            }
            _ => {
                assert_eq!(code, 1, "{err}");
                assert!(
                    err.contains("Error: pdfa.cannot_conform: in.pdf: "),
                    "{err}"
                );
                assert!(!path.exists(), "policy 2 leaves a file");
            }
        }
    }
}

/// Under `-dPDFA=1` a title behind the input reaches Info and XMP, though the input has a title
/// in its packet, whose value the conversion takes before that of Info.
#[test]
fn title_mark_wins_over_the_packet() {
    let d = dir("s1396-pdfa-title");
    let xmp = "<rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'>\
        <rdf:Description rdf:about='' xmlns:dc='http://purl.org/dc/elements/1.1/'><dc:title>\
        <rdf:Alt><rdf:li xml:lang='x-default'>Old title</rdf:li></rdf:Alt></dc:title>\
        </rdf:Description></rdf:RDF>";
    let input = common::raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R /Metadata 4 0 R >>".into(),
        "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Resources << >> >>".into(),
        common::stream("/Type /Metadata /Subtype /XML", xmp),
    ]);
    std::fs::write(d.join("in.pdf"), input).expect("input");
    let mark = "[ /Title (New title) /DOCINFO pdfmark";
    let (code, err) = run(&d, &["-dPDFA=1", "-o", "o.pdf", "in.pdf", "-c", mark]);
    assert_eq!(code, 0, "{err}");
    let output = d.join("o.pdf");
    assert!(holds(&output, b"/Title (New title)") || holds(&output, b"/Title(New title)"));
    assert!(holds(&output, b">New title<"));
    assert!(!holds(&output, b"Old title"));
}
