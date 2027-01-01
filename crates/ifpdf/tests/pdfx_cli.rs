//! `-dPDFX` through the process, debug binary, `-r72`, an own definition file
//! (`pdfx_cli/def-x.ps`). (a) `-dPDFX=4` with `=CMYK` on an RGB page under `/ca 0.5`: the
//! output meets PDF/X-4 by `ifpdf_pdfx::check`. (b) `-dPDFX=3`, the definition file
//! claiming PDF/X-3:2002: header 1.3, no `/ca`, the output meets PDF/X-3:2002. (c) The
//! `annot` input of `gen_pdfx2.py` under `-dPDFX=4`: policy 0 — no claim and
//! `pdfx.no_claim`, 1 — claim without both annotations, 2 — exit 1, `pdfx.cannot_conform`
//! and no file. (a) and (b) run twice: the same bytes (principle 5).
//!

mod common;

use std::path::Path;

use common::{bin, call, dir, raw_pdf, stream};
use ifpdf_conform::{Options, Part, RuleSet, Verdict};
use ifpdf_model::{Bytes, Document};
use ifpdf_pdfx::{SET, X3_2002, X4, check_bytes};

//
const DEFINITION: &str = include_str!("pdfx_cli/def-x.ps");
/// The path the definition file reads the profile from, relative to the current folder.
const PROFILE_PATH: &str = "(crates/ifpdf-color/profiles/ISOcoated_v2_bas.ICC)";
const PROFILE: &[u8] = include_bytes!("../../ifpdf-color/profiles/ISOcoated_v2_bas.ICC");
/// Dates of the inputs' `/Info`: the output's dates come from the input, not the clock.
const DATES: &str = "<< /CreationDate (D:20260101120000Z) /ModDate (D:20260102100000Z) >>";

/// In `d`: the profile and the definition file `name` with `docinfo` as its `/DOCINFO`.
fn definition(d: &Path, name: &str, docinfo: &str) {
    let profile = d.join("ISOcoated_v2_bas.ICC");
    std::fs::write(&profile, PROFILE).expect("profile");
    assert!(DEFINITION.contains(PROFILE_PATH), "the profile path moved");
    // A PostScript string: `\` and parentheses are escaped, since a Windows path has
    // backslashes (`C:\Users` unescaped reads as `C:Users`).
    let path = profile
        .display()
        .to_string()
        .replace('\\', "\\\\")
        .replace('(', "\\(")
        .replace(')', "\\)");
    let text = DEFINITION.replace(PROFILE_PATH, &format!("({path})"));
    let text = format!("{text}[ {docinfo} /DOCINFO pdfmark\n");
    std::fs::write(d.join(name), text).expect("definition file");
}

/// A PDF of `objs` with object `info` as the trailer `/Info`.
fn with_info(objs: &[String], info: usize) -> Vec<u8> {
    let bytes = String::from_utf8(raw_pdf(objs)).expect("ASCII");
    let trailer = bytes.replacen(
        "/Root 1 0 R >>",
        &format!("/Root 1 0 R /Info {info} 0 R >>"),
        1,
    );
    trailer.into_bytes()
}

/// One page 72 × 36 pt with `fill` under `/ca 0.5`, its `/Info` with [`DATES`].
fn transparent(fill: &str) -> Vec<u8> {
    let content = format!("/G0 gs {fill} 10 10 50 20 re f");
    with_info(
        &[
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents 4 0 R /Resources << /ExtGState << /G0 5 0 R >> >> >>".to_owned(),
            stream("", &content),
            "<< /Type /ExtGState /ca 0.5 >>".to_owned(),
            DATES.to_owned(),
        ],
        6,
    )
}

/// A CMYK fill, a printing Square annotation with an appearance inside the page, a
/// non-printing Text annotation; and an `/Info` with [`DATES`]: an input without data dates
/// has no edit date (`conform.date`).
fn annot() -> Vec<u8> {
    with_info(
        &[
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << >> /Contents 4 0 R /Annots [5 0 R 6 0 R] >>".to_owned(),
        stream("", "0 0.5 1 0 k 10 10 80 80 re f"),
        "<< /Type /Annot /Subtype /Square /Rect [20 20 120 120] /F 4 /C [1 0 0] /AP << /N 7 0 R >> >>".to_owned(),
        "<< /Type /Annot /Subtype /Text /Rect [150 150 170 170] /F 0 /Contents (note) >>".to_owned(),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100]",
            "0 0 0 1 K 2 w 1 1 98 98 re S",
        ),
        DATES.to_owned(),
        ],
        8,
    )
}

fn run(d: &Path, args: &[&str]) -> (i32, String) {
    let permit = format!("--permit-file-read={}/", d.display());
    let mut all = vec!["-q", "-sDEVICE=pdfwrite", "-r72", permit.as_str()];
    all.extend_from_slice(args);
    let out = call(&bin(), &all, d);
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    (out.status.code().unwrap_or(-1), err)
}

/// Runs `args` writing `out.pdf` twice; both runs give the same bytes, which are returned.
fn twice(d: &Path, args: &[&str]) -> Vec<u8> {
    let mut all = vec!["-o", "out.pdf"];
    all.extend_from_slice(args);
    let mut outputs = Vec::new();
    for _ in 0..2 {
        let (code, err) = run(d, &all);
        assert_eq!(code, 0, "{err}");
        outputs.push(std::fs::read(d.join("out.pdf")).expect("output"));
        std::fs::remove_file(d.join("out.pdf")).expect("remove output");
    }
    assert!(outputs[0] == outputs[1], "two runs, different bytes");
    outputs.pop().expect("output")
}

fn verdict(bytes: &[u8], part: &'static Part) -> Verdict {
    let options = Options {
        part: Some(part),
        limits: ifpdf_conform::Limits::default(),
    };
    let report = check_bytes(Bytes::from(bytes.to_vec()), &options).expect("check");
    assert!(report.unchecked.is_empty(), "{:?}", report.unchecked);
    report.verdict
}

fn claims_x4(bytes: &[u8]) -> bool {
    let doc =
        Document::open(Bytes::from(bytes.to_vec()), &ifpdf_model::Limits::default()).expect("open");
    SET.claims(&doc, &ifpdf_conform::Limits::default())
        .expect("claims")
        .iter()
        .any(|claim| *claim.part == X4)
}

fn holds(bytes: &[u8], needle: &[u8]) -> bool {
    bytes.windows(needle.len()).any(|w| w == needle)
}

/// (a) Catches the definition edits after the conversion (no intent at R1) and
/// `guard::save` still used (no claim).
#[test]
fn x4_from_rgb_under_ca() {
    let d = dir("s188-pdfx-x4");
    definition(&d, "def.ps", "/Title (Own title) /Trapped /False");
    std::fs::write(d.join("in.pdf"), transparent("0.2 0.4 0.8 rg")).expect("input");
    let args = [
        "-dPDFX=4",
        "-sColorConversionStrategy=CMYK",
        "def.ps",
        "in.pdf",
    ];
    let out = twice(&d, &args);
    assert!(claims_x4(&out), "no PDF/X-4 claim");
    assert_eq!(verdict(&out, &X4), Verdict::Conforms);
}

/// One page out of 20 as PDF/X-4. Catches `SaveOptions::dense` lost on the way to the PDF/X
/// write: most numbers of the output name no object.
#[test]
fn a_page_out_of_a_book_has_no_gaps_in_its_numbers() {
    let d = dir("s1430-pdfx-dense");
    definition(&d, "def.ps", "/Title (Own title) /Trapped /False");
    let kids: Vec<String> = (0..20).map(|n| format!("{} 0 R", 4 + 2 * n)).collect();
    let mut objs = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        format!("<< /Type /Pages /Kids [{}] /Count 20 >>", kids.join(" ")),
        DATES.to_owned(),
    ];
    for n in 0..20 {
        objs.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Resources << >> /Contents {} 0 R >>",
            5 + 2 * n
        ));
        objs.push(stream("", &format!("0.2 0.4 0.8 rg {n} 10 9 9 re f")));
    }
    std::fs::write(d.join("in.pdf"), with_info(&objs, 3)).expect("input");
    let args = [
        "-dPDFX=4",
        "-sColorConversionStrategy=CMYK",
        "-sPageList=20",
        "def.ps",
        "in.pdf",
    ];
    let out = twice(&d, &args);
    assert!(claims_x4(&out), "no PDF/X-4 claim");
    assert_eq!(verdict(&out, &X4), Verdict::Conforms);
    let doc = Document::open(Bytes::from(out), &ifpdf_model::Limits::default()).expect("open");
    let file = doc.store().file().expect("a file");
    let index = file.index();
    let live = index.entries.keys().filter(|number| {
        let id = ifpdf_model::ObjId::new(**number, 0);
        matches!(file.get(id), Ok(Some(_)))
    });
    let live = live.count();
    assert!(
        2 * live >= index.size as usize - 1,
        "{live} of {}",
        index.size
    );
}

/// (b) Catches the lowering skipped under `X3` and the claim of the definition file lost.
#[test]
fn x3_lowers_and_keeps_the_claim() {
    let d = dir("s188-pdfx-x3");
    let docinfo = "/Title (Own title) /Trapped /False /GTS_PDFXVersion (PDF/X-3:2002)";
    definition(&d, "def.ps", docinfo);
    std::fs::write(d.join("in.pdf"), transparent("0 0.5 1 0 k")).expect("input");
    let out = twice(&d, &["-dPDFX=3", "def.ps", "in.pdf"]);
    assert!(out.starts_with(b"%PDF-1.3"), "header");
    assert!(!holds(&out, b"/ca"), "/ca kept");
    assert_eq!(verdict(&out, &X3_2002), Verdict::Conforms);
}

/// Catches advice that does not work in the order the message gives, and the date of the edit taken
/// before `/DOCINFO` is applied.
#[test]
fn x4_names_what_the_author_states() {
    let d = dir("s1345-pdfx-author");
    let mut input = String::from_utf8(transparent("0 0.5 1 0 k")).expect("ASCII");
    let unknown = format!("{:width$}", "<< /Trapped /Unknown >>", width = DATES.len());
    assert!(input.contains(DATES));
    input = input.replace(DATES, &unknown);
    std::fs::write(d.join("in.pdf"), input).expect("input");
    let keys = "/Trapped /False /CreationDate (D:20260101120000Z)";
    definition(&d, "bare.ps", "/Title (Own title)");
    definition(&d, "author.ps", &format!("/Title (Own title) {keys}"));
    let output = |def: &str| {
        let (code, err) = run(&d, &["-dPDFX=4", "-o", "out.pdf", "in.pdf", def]);
        assert_eq!(code, 0, "{err}");
        (std::fs::read(d.join("out.pdf")).expect("output"), err)
    };
    let (out, err) = output("bare.ps");
    assert!(!claims_x4(&out), "a claim without the keys");
    let advice = "only the author can state this: /Trapped, /CreationDate in the /DOCINFO of a \
        definition file after the input";
    assert!(err.contains(advice), "{err}");
    let (out, err) = output("author.ps");
    assert!(claims_x4(&out), "{err}");
    assert_eq!(verdict(&out, &X4), Verdict::Conforms);
}

/// (c) Catches the policy not passed and a file left on refusal.
#[test]
fn x4_policy_on_annotations() {
    let d = dir("s188-pdfx-annot");
    definition(&d, "def.ps", "/Title (Own title) /Trapped /False");
    std::fs::write(d.join("annot.pdf"), annot()).expect("input");
    for policy in [0, 1, 2] {
        let output = format!("p{policy}.pdf");
        let switch = format!("-dPDFACompatibilityPolicy={policy}");
        let args = ["-dPDFX=4", &switch, "-o", &output, "def.ps", "annot.pdf"];
        let (code, err) = run(&d, &args);
        let path = d.join(&output);
        match policy {
            0 => {
                assert_eq!(code, 0, "{err}");
                let out = std::fs::read(&path).expect("output");
                assert!(!claims_x4(&out), "policy 0 claims");
                assert!(err.contains("Warning: pdfx.no_claim: annot.pdf: "), "{err}");
            }
            1 => {
                assert_eq!(code, 0, "{err}");
                let out = std::fs::read(&path).expect("output");
                assert!(claims_x4(&out), "policy 1 without claim");
                assert!(!holds(&out, b"/Subtype /Square"), "Square kept");
                assert!(!holds(&out, b"/Subtype /Text"), "Text kept");
            }
            _ => {
                assert_eq!(code, 1, "{err}");
                assert!(
                    err.contains("Error: pdfx.cannot_conform: annot.pdf: "),
                    "{err}"
                );
                assert!(!path.exists(), "policy 2 leaves a file");
            }
        }
    }
}
