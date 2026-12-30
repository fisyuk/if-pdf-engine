//! `pdfwrite`, `-dBlackText` and `-dBlackVector`: thresholds, the effective value, profiles,
//! refusals, errors. The expectations are the colour operators of the decompressed output stream,
//! written by hand; the threshold numbers are gs and lcms measurements.
//!

mod common;

use std::ffi::OsString;
use std::path::Path;

use common::{bin, call, dir, open};
use ifpdf::{GsEnv, run};
use ifpdf_content::edit::{OpTarget, operators};
use ifpdf_model::filter::Work;
use ifpdf_model::{Category, Object};

/// The outcome of an in-process run.
struct Ran {
    code: i32,
    out: String,
    err: String,
}

/// `gs -q -sDEVICE=pdfwrite -o {d}/out.pdf … {d}/in.pdf` in process; `{d}` is the test folder,
/// `{iso}`, `{srgb}` are the repository profiles.
fn pdfwrite(d: &Path, args: &[&str]) -> Ran {
    let mut all = vec!["-q", "-sDEVICE=pdfwrite", "-o", "{d}/out.pdf"];
    all.extend_from_slice(args);
    if !args.iter().any(|a| a.ends_with(".pdf")) {
        all.push("{d}/in.pdf");
    }
    raw(d, &all)
}

fn raw(d: &Path, args: &[&str]) -> Ran {
    let _ = std::fs::remove_file(d.join("out.pdf"));
    let dir = d.to_str().expect("UTF-8 path");
    let all: Vec<OsString> = args
        .iter()
        .map(|a| {
            OsString::from(
                a.replace("{d}", dir)
                    .replace("{iso}", &profile("ISOcoated_v2_bas.ICC"))
                    .replace("{srgb}", &profile("sRGB.icc")),
            )
        })
        .collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run(
        &all,
        &GsEnv::default(),
        &mut std::io::empty(),
        &mut out,
        &mut err,
    );
    Ran {
        code,
        out: String::from_utf8_lossy(&out).into_owned(),
        err: String::from_utf8_lossy(&err).into_owned(),
    }
}

fn profile(name: &str) -> String {
    format!(
        "{}/../ifpdf-color/profiles/{name}",
        env!("CARGO_MANIFEST_DIR")
    )
}

fn iso() -> Vec<u8> {
    std::fs::read(profile("ISOcoated_v2_bas.ICC")).expect("ISOcoated")
}

/// The test folder with profiles: `iso2.icc` is ISOcoated with byte 67 `^= 1` (≠ P, as
/// `other_cmyk` in `ifpdf-transform/tests/black.rs`), `cgats.icc` is CGATS (class `scnr`).
fn folder(name: &str) -> std::path::PathBuf {
    let d = dir(&format!("black_{name}"));
    let mut other = iso();
    other[67] ^= 1;
    std::fs::write(d.join("iso2.icc"), other).expect("iso2");
    let cgats = format!(
        "{}/../ifpdf-color/tests/fixtures/CGATS001Compat-v2-micro.icc",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::copy(cgats, d.join("cgats.icc")).expect("cgats");
    d
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    [
        format!("<< /Length {} {dict} >>\nstream\n", data.len()).as_bytes(),
        data,
        b"\nendstream",
    ]
    .concat()
}

const FONT: &str = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";

/// A 100 × 100 page: 1 — catalog, 2 — pages, 3 — page, 4 — content, then
/// `rest`; `resources` — the contents of the resource dictionary together with `FONT`.
fn pdf(content: &str, resources: &str, rest: Vec<Vec<u8>>) -> Vec<u8> {
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources << {FONT} {resources} >> >>"
        )
        .into_bytes(),
        stream("", content.as_bytes()),
    ];
    objects.extend(rest);
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(o);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for o in offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

fn write(d: &Path, bytes: &[u8]) {
    std::fs::write(d.join("in.pdf"), bytes).expect("synthetics");
}

fn output(d: &Path) -> Vec<u8> {
    std::fs::read(d.join("out.pdf")).expect("output")
}

fn show(object: &Object) -> String {
    match object {
        Object::Int(i) => i.to_string(),
        Object::Real(r) => format!("{}", r.value()),
        Object::Name(n) => format!("/{}", String::from_utf8_lossy(n.as_bytes())),
        other => format!("{other:?}"),
    }
}

/// The fill colour at each text show (`Tj`) and path fill (`f`) of the output page:
/// `Tj 0 g`, `f 0.8 0 0 rg` — the last fill colour operator before it.
fn marks(bytes: &[u8]) -> Vec<String> {
    marks_of(bytes, &["Tj", "f"])
}

/// Colour operators (fill and stroke).
const COLOUR: [&str; 12] = [
    "g", "G", "rg", "RG", "k", "K", "cs", "CS", "sc", "SC", "scn", "SCN",
];

/// As [`marks`], with the operators `shows` instead of `Tj` and `f`.
fn marks_of(bytes: &[u8], shows: &[&str]) -> Vec<String> {
    let doc = open(bytes);
    let page = doc.page(1).expect("page").expect("page");
    let mut fill = String::new();
    let mut marks = Vec::new();
    for op in operators(&doc, OpTarget::Page(&page)).expect("operators") {
        let name = String::from_utf8_lossy(&op.name).into_owned();
        match name.as_str() {
            "g" | "rg" | "k" | "cs" | "sc" | "scn" => {
                let mut parts: Vec<String> = op.operands.iter().map(show).collect();
                parts.push(name);
                fill = parts.join(" ");
            }
            _ if shows.contains(&name.as_str()) => marks.push(format!("{name} {fill}")),
            _ => {}
        }
    }
    marks
}

/// Colour operators in the forms of the output page resources (glyph outlines of
/// `-dNoOutputFonts`).
fn form_colours(bytes: &[u8]) -> Vec<String> {
    let doc = open(bytes);
    let page = doc.page(1).expect("page").expect("page");
    let forms = page
        .resources()
        .entries(Category::XObject)
        .expect("XObject")
        .value;
    assert!(!forms.is_empty(), "no forms");
    let mut found = Vec::new();
    for (_, form) in forms {
        let id = form.id().expect("reference to a form");
        for op in operators(&doc, OpTarget::Stream(id)).expect("operators") {
            let name = String::from_utf8_lossy(&op.name).into_owned();
            if COLOUR.contains(&name.as_str()) {
                found.push(name);
            }
        }
    }
    found
}

/// The output with the keys `args` over `content`; the keys are before the input.
fn after(
    d: &Path,
    content: &str,
    resources: &str,
    rest: Vec<Vec<u8>>,
    args: &[&str],
) -> Vec<String> {
    write(d, &pdf(content, resources, rest));
    let r = pdfwrite(d, args);
    assert_eq!(r.code, 0, "{args:?}: {}", r.err);
    marks(&output(d))
}

const TEXT_PATH: &str = "BT /F1 12 Tf 10 10 Td (a) Tj ET 10 40 20 20 re f";

/// An error with the code `code`: exit code 1, no file.
fn fails(d: &Path, args: &[&str], code: &str) -> String {
    let r = pdfwrite(d, args);
    assert_eq!(r.code, 1, "{args:?}: {}", r.err);
    assert!(
        r.err.starts_with(&format!("Error: {code}: ")),
        "{args:?}: {}",
        r.err
    );
    assert!(!d.join("out.pdf").exists(), "{args:?}: the output file");
    r.err
}

#[test]
fn iso_coated_boundary_as_gs() {
    // gs: `0 0 0 0.155 k` is white, `0.156 k` is black (§6; decision 22).
    let d = folder("iso");
    let content = "0 0 0 0.155 k BT /F1 12 Tf (a) Tj ET 0 0 0 0.156 k BT /F1 12 Tf (b) Tj ET";
    let args = ["-dBlackText", "-sDefaultCMYKProfile={iso}"];
    assert_eq!(after(&d, content, "", vec![], &args), ["Tj 1 g", "Tj 0 g"]);
}

#[test]
fn text_and_vector_switches() {
    let d = folder("kinds");
    let content = format!("0.8 0 0 rg {TEXT_PATH}");
    for (args, expected) in [
        (&["-dBlackText"][..], ["Tj 0 g", "f 0.8 0 0 rg"]),
        (&["-dBlackVector"][..], ["Tj 0.8 0 0 rg", "f 0 g"]),
        (&["-dBlackText", "-dBlackVector"][..], ["Tj 0 g", "f 0 g"]),
    ] {
        assert_eq!(after(&d, &content, "", vec![], args), expected, "{args:?}");
    }
}

#[test]
fn thresholds_from_switches() {
    let d = folder("thr");
    let content = "1 g BT /F1 12 Tf (a) Tj ET 0 g BT /F1 12 Tf (b) Tj ET";
    for (args, expected) in [
        (&["-dBlackText"][..], ["Tj 1 g", "Tj 0 g"]),
        (
            &["-dBlackText", "-dBlackThresholdL=101"][..],
            ["Tj 0 g", "Tj 0 g"],
        ),
        (
            &["-dBlackText", "-dBlackThresholdL=0"][..],
            ["Tj 1 g", "Tj 1 g"],
        ),
        (
            &["-dBlackText", "-dBlackThresholdC=-1"][..],
            ["Tj 0 g", "Tj 0 g"],
        ),
        // The last value applies.
        (
            &[
                "-dBlackText",
                "-dBlackThresholdL=0",
                "-dBlackThresholdL=101",
            ][..],
            ["Tj 0 g", "Tj 0 g"],
        ),
        (
            &["-dBlackText=false", "-dBlackText"][..],
            ["Tj 1 g", "Tj 0 g"],
        ),
    ] {
        assert_eq!(after(&d, content, "", vec![], args), expected, "{args:?}");
    }
}

#[test]
fn without_effect_output_is_unchanged() {
    let d = folder("same");
    let spot = "/ColorSpace << /S0 [/Separation /Spot /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>] >>";
    for (content, resources, args) in [
        (
            format!("0.8 0 0 rg {TEXT_PATH}"),
            "",
            &["-dBlackText", "-dBlackText=false"][..],
        ),
        (
            format!("0.8 0 0 rg {TEXT_PATH}"),
            "",
            &["-dBlackThresholdL=50", "-dBlackThresholdC=10"][..],
        ),
        // No objects of the class: the path is in a spot ink.
        (
            "/S0 cs 1 sc 10 40 20 20 re f".to_owned(),
            spot,
            &["-dBlackText"][..],
        ),
    ] {
        write(&d, &pdf(&content, resources, vec![]));
        assert_eq!(pdfwrite(&d, &[]).code, 0);
        let plain = output(&d);
        let r = pdfwrite(&d, args);
        assert_eq!(r.code, 0, "{args:?}: {}", r.err);
        assert!(
            output(&d) == plain,
            "{args:?}: the output is not equal to the output without keys"
        );
    }
}

#[test]
fn output_profile_sets_p() {
    // ICCBased ISOcoated `0 0 0 1` under OPM 1: P = ISOcoated — a DeviceCMYK record (T9 item 1),
    // P = ISOcoated' — `0 g` (T14).
    let d = folder("p");
    let resources = "/ExtGState << /GS1 << /Type /ExtGState /OP true /op true /OPM 1 >> >> /ColorSpace << /Cp [/ICCBased 5 0 R] >>";
    let content = "/GS1 gs /Cp cs 0 0 0 1 sc BT /F1 12 Tf (a) Tj ET";
    let icc = || vec![stream("/N 4", &iso())];
    let other = ["-dBlackText", "-sOutputICCProfile={d}/iso2.icc"];
    assert_eq!(after(&d, content, resources, icc(), &other), ["Tj 0 g"]);
    assert_eq!(
        after(&d, content, resources, icc(), &["-dBlackText"]),
        ["Tj 0 0 0 1 k"]
    );
}

#[test]
fn default_cmyk_profile_sets_class() {
    // K 0.14: by CGATS L* 88.72 — black, by ISOcoated 90.99 — white ('CLI, step 0').
    let d = folder("cgats");
    let content = "0 0 0 0.14 k BT /F1 12 Tf (a) Tj ET";
    let cgats = ["-dBlackText", "-sDefaultCMYKProfile={d}/cgats.icc"];
    assert_eq!(after(&d, content, "", vec![], &cgats), ["Tj 0 g"]);
    assert_eq!(after(&d, content, "", vec![], &["-dBlackText"]), ["Tj 1 g"]);
    // An earlier value of another space is not checked, only the last one acts (code 0, as
    // the last value alone).
    let twice = [
        "-dBlackText",
        "-sDefaultCMYKProfile={srgb}",
        "-sDefaultCMYKProfile={d}/cgats.icc",
    ];
    assert_eq!(after(&d, content, "", vec![], &twice), ["Tj 0 g"]);
}

#[test]
fn profile_space_checked_with_black() {
    let d = folder("space");
    write(&d, &pdf(TEXT_PATH, "", vec![]));
    for key in [
        "-sDefaultGrayProfile={d}/cgats.icc",
        "-sOutputICCProfile={srgb}",
    ] {
        fails(&d, &["-dBlackText", key], "profile.space");
        assert_eq!(pdfwrite(&d, &[key]).code, 0, "{key}");
    }
}

#[test]
fn threshold_values() {
    let d = folder("values");
    write(&d, &pdf(TEXT_PATH, "", vec![]));
    fails(
        &d,
        &["-dBlackText", "-dBlackThresholdL=abc"],
        "switch.value",
    );
    for value in ["-dBlackThresholdL=1e13", "-dBlackThresholdL=10000000000000"] {
        let err = fails(&d, &["-dBlackText", value], "switch.unsupported");
        assert!(err.contains("this value is not supported"), "{err}");
    }
}

/// A key after the first input is not applied: code 0, `switch.ignored`, the output byte for
/// byte as without the key.
#[test]
fn after_first_input() {
    let d = folder("after");
    write(&d, &pdf(TEXT_PATH, "", vec![]));
    for (before, key) in [
        (None, "-dBlackText"),
        (None, "-dBlackText=false"),
        (None, "-dBlackThresholdL=50"),
        (None, "-sDefaultCMYKProfile={iso}"),
        (Some("-dBlackText"), "-sDefaultCMYKProfile={iso}"),
    ] {
        let mut args: Vec<&str> = before.into_iter().collect();
        args.push("{d}/in.pdf");
        let r = pdfwrite(&d, &args);
        assert_eq!(r.code, 0, "{args:?}: {}", r.err);
        let want = output(&d);
        args.push(key);
        let r = pdfwrite(&d, &args);
        assert_eq!(r.code, 0, "{args:?}: {}", r.err);
        let name = key.split('=').next().unwrap_or(key);
        assert!(
            r.err
                .starts_with(&format!("Warning: switch.ignored: {name}")),
            "{args:?}: {}",
            r.err
        );
        assert!(
            output(&d) == want,
            "{args:?}: the output is not as without the key"
        );
    }
}

#[test]
fn transform_error_code() {
    // `form_inherited_color_context` (`ifpdf-transform/tests/black.rs`): a form from two places,
    // the caller has RGB and a spot ink — `transform.context`.
    let d = folder("ctx");
    let form = stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << {FONT} >>"),
        b"BT /F1 12 Tf (a) Tj ET 0 0 5 5 re f",
    );
    let resources = "/XObject << /X 5 0 R >> /ColorSpace << /S0 [/Separation /Spot /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>] >>";
    write(
        &d,
        &pdf("0.8 0 0 rg /X Do /S0 cs 1 sc /X Do", resources, vec![form]),
    );
    let err = fails(&d, &["-dBlackText"], "transform.context");
    // One code in the line, then the input label (`<label>: <text without the code>`).
    //
    assert_eq!(err.matches("transform.").count(), 1, "{err}");
    assert!(err.contains("/in.pdf: "), "input label: {err}");
}

#[test]
fn outlines_after_black() {
    // `-dNoOutputFonts` with `-dBlackText` or `-dBlackVector` (CLI, step 0: in gs the glyph
    // outlines are `0 g` at `-dBlackText`, the text colour at `-dBlackVector`). `run` goes before
    // text to outlines, the outlines are forms without their own colour: at their `Do` the fill
    // colour is the same as at `Tj` without `-dNoOutputFonts`.
    let d = folder("outlines");
    let content = format!("0.8 0 0 rg {TEXT_PATH}");
    for key in ["-dBlackText", "-dBlackVector"] {
        let text = after(&d, &content, "", vec![], &[key]);
        let r = pdfwrite(&d, &[key, "-dNoOutputFonts"]);
        assert_eq!(r.code, 0, "{key}: {}", r.err);
        let bytes = output(&d);
        let outlines: Vec<String> = marks_of(&bytes, &["Do", "f"])
            .into_iter()
            .map(|m| m.replacen("Do", "Tj", 1))
            .collect();
        assert_eq!(outlines, text, "{key}");
        assert_eq!(form_colours(&bytes), Vec::<String>::new(), "{key}");
    }
}

#[test]
fn unreadable_form_refused_with_black() {
    // A form stream with a filter that the engine does not unpack, under `black` —
    // `pdf.unsupported` ('a refusal, not half'); without keys the stream is copied as is, code 0.
    //
    let d = folder("filter");
    let form = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Filter /XXXDecode",
        b"0.8 0 0 rg 0 0 5 5 re f",
    );
    write(&d, &pdf("/X Do", "/XObject << /X 5 0 R >>", vec![form]));
    for key in ["-dBlackText", "-dBlackVector"] {
        fails(&d, &[key], "pdf.unsupported");
    }
    let r = pdfwrite(&d, &[]);
    assert_eq!(r.code, 0, "{}", r.err);
}

/// The decoded samples of the image `/I` of the output page.
fn image(bytes: &[u8]) -> Vec<u8> {
    let doc = open(bytes);
    let page = doc.page(1).expect("page").expect("page");
    let objects = page.resources().entries(Category::XObject);
    let (_, image) = objects.expect("XObject").value.remove(0);
    let id = image.id().expect("a reference to the image");
    let parsed = doc.get(id).expect("reads").expect("the image");
    let ifpdf_model::Body::Stream(stream) = &parsed.body else {
        panic!("an image is a stream");
    };
    let budget = 1 << 20;
    let mut out = Vec::new();
    doc.decode(stream, budget, &mut Work::new(budget), |b| {
        out.extend_from_slice(b)
    })
    .expect("decodes");
    out
}

/// The keys of colour management beside the black keys: those with a measured effect pass, the
/// others refuse; `-dOverrideICC` and `-dKPreserve` by the last value. Catches a refusal without a
/// cause and a key accepted without its effect.
#[test]
fn colour_management_refused_with_black() {
    let d = folder("cm");
    write(&d, &pdf(TEXT_PATH, "", vec![]));
    for key in ["-dOverrideICC", "-sICCProfilesDir={d}/", "-dTextBlackPt=0"] {
        let err = fails(&d, &["-dBlackText", key], "switch.unsupported");
        assert!(
            err.contains("with -dBlackText or -dBlackVector: not supported"),
            "{err}"
        );
        assert_eq!(pdfwrite(&d, &[key]).code, 0, "{key}");
    }
    for keys in [
        &["-dRenderIntent=1"][..],
        &["-dKPreserve=1"],
        &["-dVectorIntent=3"],
        &["-dTextIntent=3"],
        &["-dImageIntent=3"],
        &["-dUseFastColor=true"],
        &["-dOverrideICC=true", "-dOverrideICC=false"],
    ] {
        let r = pdfwrite(&d, &[&["-dBlackText"], keys].concat());
        assert_eq!(r.code, 0, "{keys:?}: {}", r.err);
    }
    // Under a conversion the kept black acts on what the black step leaves.
    let picture = stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 \
         /ColorSpace [/ICCBased 6 0 R]",
        &[0, 0, 0, 200, 120, 60, 30, 90],
    );
    let other = std::fs::read(d.join("iso2.icc")).expect("iso2");
    let content = "0.1 0.1 0.1 rg 0 0 9 9 re f q 9 0 0 9 20 20 cm /I Do Q";
    let input = pdf(
        content,
        "/XObject << /I 5 0 R >>",
        vec![picture, stream("/N 4", &other)],
    );
    write(&d, &input);
    let of = |keys: &[&str]| -> Vec<u8> {
        let r = pdfwrite(&d, &[&["-sColorConversionStrategy=CMYK"], keys].concat());
        assert_eq!(r.code, 0, "{keys:?}: {}", r.err);
        output(&d)
    };
    let both = of(&["-dKPreserve=2", "-dBlackVector"]);
    // The black of the step: 0, 0, 0, 255 on the plates (`eng_black`), not a converted 0.1.
    assert_eq!(marks(&both), ["f 0 g"]);
    assert_eq!(image(&both), image(&of(&["-dKPreserve=2"])));
    assert_ne!(image(&both), image(&of(&["-dBlackVector"])));
}

#[test]
fn overprint_cmyk_stays_cmyk() {
    // Difference (a): DeviceCMYK `0 0 0 1 k` under OPM 1 stays DeviceCMYK, the background is not
    // knocked out.
    let d = folder("op");
    let resources = "/ExtGState << /GS1 << /Type /ExtGState /OP true /op true /OPM 1 >> >>";
    let content = "/GS1 gs 0 0 0 1 k BT /F1 12 Tf (a) Tj ET";
    assert_eq!(
        after(&d, content, resources, vec![], &["-dBlackText"]),
        ["Tj 0 0 0 1 k"]
    );
}

#[test]
fn two_processes_same_bytes() {
    let d = folder("twice");
    write(&d, &pdf(&format!("0.8 0 0 rg {TEXT_PATH}"), "", vec![]));
    let mut outputs = Vec::new();
    for name in ["a.pdf", "b.pdf"] {
        let out = d.join(name);
        let o = call(
            &bin(),
            &[
                "-q",
                "-sDEVICE=pdfwrite",
                "-dBlackText",
                "-dBlackVector",
                "-o",
                out.to_str().expect("UTF-8"),
                d.join("in.pdf").to_str().expect("UTF-8"),
            ],
            &d,
        );
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        outputs.push(std::fs::read(out).expect("output"));
    }
    assert!(outputs[0] == outputs[1], "two processes — different bytes");
    assert_eq!(marks(&outputs[0]), ["Tj 0 g", "f 0 g"]);
}

#[test]
fn help_names_differences() {
    let d = folder("help");
    let r = raw(&d, &["-h"]);
    assert_eq!(r.code, 0);
    for part in [
        "under overprint with /OPM 1",
        "under /DefaultGray",
        "the white area is centred on a* = b* = 0",
        "without -sDefault*Profile",
        "transform.context",
        "a stream with a filter the engine cannot decode is pdf.unsupported",
        "-dBlackThresholdL (value: -999999999999.999 to 999999999999.999)",
    ] {
        assert!(r.out.contains(part), "-h: no '{part}'");
    }
}
