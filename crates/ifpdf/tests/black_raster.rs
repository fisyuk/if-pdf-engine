//! `-dBlackText`, `-dBlackVector`, `-dBlackThresholdL`, `-dBlackThresholdC` on the CMYK
//! raster devices (check K10 and the rows of K8 for these keys) and on the RGB and gray ones.
//!
//!
//! K10 (h) is a unit test of `src/gs/black.rs`.
//!
//!
//!

mod common;

use std::path::Path;

use common::slots::{Case, KINDS, case_pdf, equals_gs, profile_keys, repo, run};
use common::{bin, call, dir, raw, stream_bytes};

const FONT: &str = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";
const SPOT: &str = "/ColorSpace << /CS0 [/Separation /Spot /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.5 1 0] /N 1 >>] >>";

/// Case `blackt` of `p4_black`: text over a 30 % cyan image. Slot colours: 0 `0.8 0 0 rg`;
/// 1 `1 1 1 rg`; 2 `0.95 g`; 3 `0.85 g`; 4 `1 1 0.9 rg`; 5 `0.2 0.4 0 0 k`; 6 Separation
/// `/Spot` 1; 7 `0 0 0 0.05 k`.
const BLACKT: Case = Case {
    name: "blackt",
    resources: "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> /ColorSpace << /CS0 [/Separation /Spot /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.5 1 0] /N 1 >>] >>",
    content: "q 240 0 0 100 0 0 cm BI /W 1 /H 1 /CS /CMYK /BPC 8 /F /AHx ID 4D000000> EI Q\n0.8 0 0 rg BT /F1 100 Tf 1 0 0 1 0 15 Tm (I) Tj ET\n1 1 1 rg BT /F1 100 Tf 1 0 0 1 30 15 Tm (I) Tj ET\n0.95 g BT /F1 100 Tf 1 0 0 1 60 15 Tm (I) Tj ET\n0.85 g BT /F1 100 Tf 1 0 0 1 90 15 Tm (I) Tj ET\n1 1 0.9 rg BT /F1 100 Tf 1 0 0 1 120 15 Tm (I) Tj ET\n0.2 0.4 0 0 k BT /F1 100 Tf 1 0 0 1 150 15 Tm (I) Tj ET\n/CS0 cs 1 scn BT /F1 100 Tf 1 0 0 1 180 15 Tm (I) Tj ET\n0 0 0 0.05 k BT /F1 100 Tf 1 0 0 1 210 15 Tm (I) Tj ET",
    extra: &[],
};

/// Case `blackv` of `p4_black`: the same colours as fills.
const BLACKV: Case = Case {
    name: "blackv",
    resources: SPOT,
    content: "q 240 0 0 100 0 0 cm BI /W 1 /H 1 /CS /CMYK /BPC 8 /F /AHx ID 4D000000> EI Q\n0.8 0 0 rg 4 15 20 70 re f\n1 1 1 rg 34 15 20 70 re f\n0.95 g 64 15 20 70 re f\n0.85 g 94 15 20 70 re f\n1 1 0.9 rg 124 15 20 70 re f\n0.2 0.4 0 0 k 154 15 20 70 re f\n/CS0 cs 1 scn 184 15 20 70 re f\n0 0 0 0.05 k 214 15 20 70 re f",
    extra: &[],
};

const BT: &[&str] = &["-dBlackText"];
const BV: &[&str] = &["-dBlackVector"];

/// The engine with the profiles of the repository at `-r72`: `keys`, then `tail` as it is. The
/// output profile, a CMYK one, is left out on an RGB or gray device, and the print proof takes
/// its own profiles.
fn ours(d: &Path, device: &str, keys: &[&str], tail: &[&str]) -> std::process::Output {
    let mut args: Vec<String> = vec!["-q".into(), "-r72".into(), format!("-sDEVICE={device}")];
    if device.starts_with("tiff") {
        args.push("-sCompression=none".into());
    }
    let (png, proof) = (device.starts_with("png"), keys.contains(&"-difPDFProof"));
    let of_run = |key: &String| !png || !(proof || key.starts_with("-sOutputICCProfile="));
    args.extend(profile_keys().into_iter().filter(of_run));
    args.extend(keys.iter().chain(tail).map(|s| (*s).to_owned()));
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    call(&bin(), &args, d)
}

fn read(d: &Path, name: &str) -> Vec<u8> {
    std::fs::read(d.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// The run writes `out` and gives its bytes.
fn tif(d: &Path, keys: &[&str], input: &str, out: &str) -> Vec<u8> {
    let done = ours(d, "tiff32nc", keys, &["-o", out, input]);
    assert!(
        done.status.success(),
        "{keys:?} {input}: {}",
        String::from_utf8_lossy(&done.stderr)
    );
    read(d, out)
}

/// The run ends with code 1 and `code`, and no file is written into `d` beside the inputs.
fn refused(d: &Path, device: &str, keys: &[&str], tail: &[&str], code: &str) -> String {
    let before = std::fs::read_dir(d).unwrap().count();
    let done = ours(d, device, keys, tail);
    let err = String::from_utf8_lossy(&done.stderr).into_owned();
    assert_eq!(done.status.code(), Some(1), "{keys:?}: {err}");
    assert!(err.contains(&format!("Error: {code}: ")), "{keys:?}: {err}");
    assert_eq!(
        std::fs::read_dir(d).unwrap().count(),
        before,
        "{keys:?}: a file is written"
    );
    err
}

/// A page the black step refuses with `transform.context` (`pdfwrite_black.rs`,
/// `transform_error_code`): one form drawn under an RGB colour and under a spot colour.
/// `two` — it is page 2, after a page with one fill.
fn context_pdf(two: bool) -> Vec<u8> {
    let page = |contents: u32| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents {contents} 0 R \
             /Resources << {FONT} /XObject << /X 5 0 R >> /ColorSpace << /S0 [/Separation \
             /Spot /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N \
             1 >>] >> >> >>"
        )
        .into_bytes()
    };
    let refusing = stream_bytes("", b"0.8 0 0 rg /X Do /S0 cs 1 sc /X Do");
    let form = stream_bytes(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << {FONT} >>"),
        b"BT /F1 12 Tf (a) Tj ET 0 0 5 5 re f",
    );
    let catalog = b"<< /Type /Catalog /Pages 2 0 R >>".to_vec();
    if !two {
        let pages = b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec();
        return raw(&[catalog, pages, page(4), refusing, form]);
    }
    let pages = b"<< /Type /Pages /Kids [3 0 R 6 0 R] /Count 2 >>".to_vec();
    let plain = stream_bytes("", b"0.8 0 0 rg 10 10 50 50 re f");
    raw(&[catalog, pages, page(4), plain, form, page(7), refusing])
}

/// K10 (a): the raster with `-dBlackText` equals the raster of the engine's own
/// `pdfwrite` output with it, byte for byte; the key changes the raster.
#[test]
fn k10a_raster_equals_the_raster_of_own_pdfwrite() {
    let d = dir("k10a");
    for (case, keys) in [(&BLACKT, BT), (&BLACKV, BV)] {
        let input = format!("{}.pdf", case.name);
        std::fs::write(d.join(&input), case_pdf(case)).unwrap();
        let direct = tif(&d, keys, &input, "direct.tif");
        let written = format!("{}_pw.pdf", case.name);
        let done = ours(&d, "pdfwrite", keys, &["-o", &written, &input]);
        assert!(
            done.status.success(),
            "{}",
            String::from_utf8_lossy(&done.stderr)
        );
        assert_eq!(
            direct,
            tif(&d, &[], &written, "through.tif"),
            "{}",
            case.name
        );
        assert_ne!(
            direct,
            tif(&d, &[], &input, "plain.tif"),
            "{}: the key acts",
            case.name
        );
    }
}

/// K10 (b) = gs, `tiff32nc`: every slot of `blackt`, `blackv`, `kinds` with each key, both,
/// and the two thresholds.
#[test]
fn k10b_equals_gs() {
    let sets: &[&[&str]] = &[
        BT,
        BV,
        &["-dBlackText", "-dBlackVector"],
        &["-dBlackText", "-dBlackThresholdL=80"],
        &["-dBlackText", "-dBlackThresholdC=30"],
        &["-dBlackVector", "-dBlackThresholdL=80"],
        &["-dBlackVector", "-dBlackThresholdC=30"],
    ];
    equals_gs("k10b", &BLACKT, "tiff32nc", sets, 8, &[]);
    equals_gs("k10b", &BLACKV, "tiff32nc", sets, 8, &[]);
    equals_gs("k10b", &KINDS, "tiff32nc", sets, 8, &[]);
}

/// K10 (b) = gs, `tiffsep`: every plate, the Spot plate among them, with both keys.
#[test]
fn k10b_equals_gs_on_tiffsep() {
    let sets: &[&[&str]] = &[&["-dBlackText", "-dBlackVector"]];
    equals_gs("k10bs", &BLACKT, "tiffsep", sets, 8, &[]);
    equals_gs("k10bs", &BLACKV, "tiffsep", sets, 8, &[]);
}

/// K10 (c), K8: the thresholds without a key, the keys `=false`, and a key then `=false`
/// give the bytes of the run without them; `=false` then the key gives the key.
#[test]
fn k10c_no_action_values_change_nothing() {
    let d = dir("k10c");
    std::fs::write(d.join("in.pdf"), case_pdf(&BLACKT)).unwrap();
    let plain = tif(&d, &[], "in.pdf", "plain.tif");
    let sets: &[&[&str]] = &[
        &["-dBlackThresholdL=80", "-dBlackThresholdC=30"],
        &["-dBlackText=false"],
        &["-dBlackVector=false"],
        &["-dBlackText=false", "-dBlackVector=false"],
        &["-dBlackText", "-dBlackText=false"],
    ];
    for keys in sets {
        assert_eq!(tif(&d, keys, "in.pdf", "o.tif"), plain, "{keys:?}");
    }
    let key = tif(&d, BT, "in.pdf", "key.tif");
    assert_ne!(key, plain);
    assert_eq!(
        tif(&d, &["-dBlackText=false", "-dBlackText"], "in.pdf", "o.tif"),
        key
    );
}

/// K10 (d): with two input files each page equals the page of its file run alone with the
/// key, and differs from the page without it.
#[test]
fn k10d_every_input_is_changed() {
    let d = dir("k10d");
    std::fs::write(d.join("a.pdf"), case_pdf(&BLACKT)).unwrap();
    std::fs::write(d.join("b.pdf"), case_pdf(&KINDS)).unwrap();
    let done = ours(&d, "tiff32nc", BT, &["-o", "two%d.tif", "a.pdf", "b.pdf"]);
    assert!(
        done.status.success(),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );
    for (n, input) in [(1, "a.pdf"), (2, "b.pdf")] {
        let page = read(&d, &format!("two{n}.tif"));
        assert_eq!(page, tif(&d, BT, input, "alone.tif"), "{input}");
        assert_ne!(page, tif(&d, &[], input, "plain.tif"), "{input}");
    }
}

/// K10 (e), (g): a page the `pdfwrite` path refuses with `transform.context` refuses the
/// raster run with the same code and text, no file — also as page 2 of a file whose page 1
/// alone is selected. Without the key both files render.
#[test]
fn k10e_refusal_of_the_step_refuses_the_run() {
    let d = dir("k10e");
    std::fs::write(d.join("one.pdf"), context_pdf(false)).unwrap();
    std::fs::write(d.join("two.pdf"), context_pdf(true)).unwrap();
    let raster = refused(
        &d,
        "tiff32nc",
        BT,
        &["-o", "o.tif", "one.pdf"],
        "transform.context",
    );
    let written = refused(
        &d,
        "pdfwrite",
        BT,
        &["-o", "o.pdf", "one.pdf"],
        "transform.context",
    );
    assert_eq!(raster, written, "the text of the pdfwrite path");
    // A page that is not selected refuses nothing.
    tif(&d, FIRST, "two.pdf", "o.tif");
    tif(&d, &[], "one.pdf", "plain1.tif");
    tif(
        &d,
        &["-dFirstPage=1", "-dLastPage=1"],
        "two.pdf",
        "plain2.tif",
    );
}

/// Page 1 selected, with the black step.
const FIRST: &[&str] = &["-dFirstPage=1", "-dLastPage=1", "-dBlackText"];

/// Page 1 draws the form of object 5 under an RGB colour; `kids` are the pages after it, `objects`
/// the objects from 6 on.
fn first_page_and(kids: &str, objects: &[Vec<u8>]) -> Vec<u8> {
    let count = 1 + kids.matches(" 0 R").count();
    let mut all = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        format!("<< /Type /Pages /Kids [3 0 R {kids}] /Count {count} >>").into_bytes(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources << \
          /XObject << /X 5 0 R >> >> >>"
            .to_vec(),
        stream_bytes("", b"0.8 0 0 rg /X Do"),
        stream_bytes(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << {FONT} >>"),
            b"BT /F1 40 Tf 10 30 Td (a) Tj ET 0 0 50 20 re f",
        ),
    ];
    all.extend_from_slice(objects);
    raw(&all)
}

/// The step works on the selected pages: page 1 is drawn as from a file of its own, whatever
/// stands on the pages after it and whatever it shares with them. gs reads the selected pages
/// only.
#[test]
fn pages_not_selected_do_not_reach_the_step() {
    let d = dir("s1438_black_pages");
    let page = |contents: &str, resources: &str| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents {contents} \
             /Resources << {resources} >> >>"
        )
        .into_bytes()
    };
    let unread = b"BT /F1 12 Tf (a) Tj ET";
    let unread = stream_bytes(
        "/Type /XObject /Subtype /Form /BBox [0 0 9 9] /Filter /Unknown",
        unread,
    );
    let shares = format!("/XObject << /X 5 0 R >> {SPOT}");
    let cases = [
        ("content", "6 0 R", vec![page("7 0 R", ""), b"7".to_vec()]),
        (
            "resources",
            "6 0 R",
            vec![
                page("7 0 R", "/XObject << /Y 8 0 R >>"),
                stream_bytes("", b"0 0 9 9 re f"),
                unread,
            ],
        ),
        (
            "context",
            "6 0 R",
            vec![
                page("7 0 R", &shares),
                stream_bytes("", b"/CS0 cs 1 sc /X Do"),
            ],
        ),
        (
            "twice",
            "6 0 R 6 0 R",
            vec![
                page("7 0 R", ""),
                stream_bytes("", b"1 0 0 rg 0 0 9 9 re f"),
            ],
        ),
    ];
    std::fs::write(d.join("alone.pdf"), first_page_and("", &[])).unwrap();
    let alone = tif(&d, BT, "alone.pdf", "alone.tif");
    assert_ne!(alone, tif(&d, &[], "alone.pdf", "plain.tif"), "the step");
    for (name, kids, objects) in cases {
        let input = format!("{name}.pdf");
        std::fs::write(d.join(&input), first_page_and(kids, &objects)).unwrap();
        let first = tif(&d, FIRST, &input, "first.tif");
        assert!(first == alone, "{name}: page 1 differs");
    }
    let both = &["-o", "o%d.tif", "context.pdf"];
    refused(&d, "tiff32nc", BT, both, "transform.context");
}

/// A `/Link` without `/AP` and with Print set is drawn alike on print and on screen, so
/// `-dPrinted=false` stands beside the step.
#[test]
fn a_link_border_under_the_rule_of_the_screen() {
    let d = dir("s1438_black_link");
    let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << >> /Annots [ \
                << /Type /Annot /Subtype /Link /Rect [20 20 80 80] /F 4 /Border [0 0 6] \
                /C [1 0 0] >> ] >>";
    let file = raw(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        page.as_bytes().to_vec(),
    ]);
    std::fs::write(d.join("in.pdf"), file).unwrap();
    let print = tif(&d, BV, "in.pdf", "print.tif");
    assert_ne!(
        print,
        tif(&d, &[], "in.pdf", "red.tif"),
        "the border is red"
    );
    let screen = tif(&d, &["-dBlackVector", "-dPrinted=false"], "in.pdf", "o.tif");
    assert!(screen == print, "the screen differs");
}

/// K10 (f): the keys the step is refused with — `switch.unsupported`, no file.
#[test]
fn k10f_refused_together_with_the_step() {
    let d = dir("k10f");
    std::fs::write(d.join("in.pdf"), case_pdf(&BLACKT)).unwrap();
    let iso = repo("crates/ifpdf-color/profiles/ISOcoated_v2_bas.ICC");
    let link = repo("crates/ifpdf-separate/tests/data/link_swap.icc");
    let with: &[String] = &[
        format!("-sTextICCProfile={iso}"),
        "-dVectorIntent=1".into(),
        "-dImageBlackPt=0".into(),
        "-dTextKPreserve=1".into(),
        "-dKPreserve=1".into(),
        format!("-sDeviceLinkProfile={link}"),
        format!("-sProofProfile={iso}"),
        "-sICCProfilesDir=.".into(),
    ];
    for other in with {
        for keys in [[other.as_str(), "-dBlackText"], ["-dBlackVector", other]] {
            refused(
                &d,
                "tiff32nc",
                &keys,
                &["-o", "o.tif", "in.pdf"],
                "switch.unsupported",
            );
        }
    }
    // `-dKPreserve=0` is no refusal: the last value acts.
    let plain = tif(&d, BT, "in.pdf", "plain.tif");
    assert_eq!(
        tif(
            &d,
            &["-dKPreserve=1", "-dKPreserve=0", "-dBlackText"],
            "in.pdf",
            "o.tif"
        ),
        plain
    );
}

/// K8: a threshold that is not a number — code 1, `switch.value`, no file, with and
/// without a key, on `png16m` too; on `nullpage` — code 0.
#[test]
fn k8_values_and_other_families() {
    let d = dir("k8black");
    std::fs::write(d.join("in.pdf"), case_pdf(&BLACKT)).unwrap();
    for bad in ["-dBlackThresholdL=true", "-dBlackThresholdC=/x"] {
        let out = &["-o", "o.tif", "in.pdf"];
        refused(&d, "tiff32nc", &[bad], out, "switch.value");
        refused(&d, "tiff32nc", &["-dBlackText", bad], out, "switch.value");
        refused(&d, "png16m", &["-dBlackText", bad], out, "switch.value");
    }
    for key in [
        "-dBlackText",
        "-dBlackVector",
        "-dBlackText=false",
        "-dBlackThresholdL=80",
        "-dBlackThresholdC=30",
    ] {
        let done = run(&d, false, "nullpage", &[key], "null.out");
        assert_eq!(done.status.code(), Some(0), "{key} on nullpage");
    }
}

/// On an RGB and a gray device the black is that of the device, with a profile of the command
/// line too; under the print proof the step acts on the inks.
#[test]
fn black_text_on_rgb_and_gray() {
    const PAGE: Case = Case {
        name: "opm",
        resources: "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> /ExtGState << /O1 << /OP true /op true /OPM 1 >> >>",
        content: "/O1 gs 0 0 0 0.5 k BT /F1 100 Tf 1 0 0 1 0 15 Tm (I) Tj ET",
        extra: &[],
    };
    let d = dir("s1389_black");
    std::fs::write(d.join("in.pdf"), case_pdf(&PAGE)).unwrap();
    let made = |device: &str, keys: &[&str]| -> Vec<u8> {
        let done = ours(&d, device, keys, &["-o", "o.png", "in.pdf"]);
        let err = String::from_utf8_lossy(&done.stderr).into_owned();
        assert_eq!(done.status.code(), Some(0), "{device} {keys:?}: {err}");
        read(&d, "o.png")
    };
    // The inks, 255 − v, of the pixel in the letter.
    let probe = |png: &[u8]| -> Vec<u8> {
        let at = 50 * 240 + 14;
        match gsref::read::png(png, 1 << 20).expect("PNG") {
            gsref::read::PngImage::Rgb { channels, .. } => channels.iter().map(|c| c[at]).collect(),
            gsref::read::PngImage::Gray(gray) => match gray.ink {
                gsref::Samples::U8(ink) => vec![ink[at]],
                gsref::Samples::U16(_) => panic!("16 bit"),
            },
        }
    };
    let rgb = format!(
        "-sOutputICCProfile={}",
        repo("crates/ifpdf-color/profiles/sRGB.icc")
    );
    // The state is one of print: the device path is asked for.
    let device =
        |name: &str, keys: &[&str]| probe(&made(name, &[&["-difPDFProof=false"], keys].concat()));
    assert_eq!(device("png16m", BT), [255; 3]);
    assert_eq!(device("png16m", &["-dBlackText", &rgb]), [255; 3]);
    assert_eq!(device("pnggray", BT), [255]);
    let proof = made("png16m", &["-difPDFProof"]);
    assert!(made("png16m", &["-difPDFProof", "-dBlackText"]) != proof);
}

/// What the engine draws for an annotation without `/AP` is page content for the black step, as in
/// gs (measure `p2_black`), and each page is decided alone. Page 1: a red `Link` border beside a
/// `Link` whose `/C [1 0]` draws nothing and a `Square` on a layer switched off, over page content
/// that ends in an open path. Page 2: a red border beside a field whose value the render cannot
/// show, so the page is left as it was: refused, and in the draft drawn without the border, as
/// with `-dShowAnnots=false`. Page 3: a red border with a looping `/CA`. The frame is read at one
/// pixel of its left side. Catches the border left in its colour, lines about a file nobody
/// writes, the record of the object left out lost with its annotation, a page refused for what it
/// does not show, the note on the end of the content lost with the fault, the border drawn though
/// switched off, one refused page taking the others with it, and a note or a stop gone with the
/// annotation.
///
#[test]
fn s1308_annotations_drawn_by_the_engine_are_content_of_the_black_step() {
    const BLACK: [u8; 4] = [0, 0, 0, 255];
    const PAPER: [u8; 4] = [0; 4];
    let d = dir("s1308_black_annots");
    let page = |annots: &str| {
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Annots [{annots}] >>")
            .into_bytes()
    };
    let link = |more: &str| {
        format!(
            "<< /Type /Annot /Subtype /Link /Rect [40 40 160 160] /F 4 /Border [0 0 8] {more} >>"
        )
        .into_bytes()
    };
    let pdf = raw(&[
        b"<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [9 0 R] /NeedAppearances true >> \
          /OCProperties << /OCGs [14 0 R] /D << /OFF [14 0 R] >> >> >>"
            .to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 /Resources << >> >>".to_vec(),
        page("6 0 R 7 0 R 15 0 R] /Contents [13 0 R"),
        page("8 0 R 10 0 R"),
        page("11 0 R"),
        link("/C [1 0 0]"),
        link("/C [1 0]"),
        link("/C [1 0 0]"),
        b"<< /FT /Tx /T (f) /V (Abc) /Kids [10 0 R] >>".to_vec(),
        b"<< /Type /Annot /Subtype /Widget /Rect [80 80 120 120] /F 4 /Parent 9 0 R \
          /DA (/Pattern cs /Helv 10 Tf) >>"
            .to_vec(),
        link("/C [1 0 0] /CA 12 0 R"),
        b"12 0 R".to_vec(),
        b"<< /Length 15 >>\nstream\n10 10 m 20 20 l\nendstream".to_vec(),
        b"<< /Type /OCG /Name (off) >>".to_vec(),
        b"<< /Type /Annot /Subtype /Square /Rect [80 80 120 120] /F 4 /C [1 0 0] /OC 14 0 R >>"
            .to_vec(),
    ]);
    std::fs::write(d.join("in.pdf"), pdf).unwrap();
    // The frame of page `n` of the list and the lines of the run.
    let done = |pages: &str, keys: &[&str], out: &str| {
        let list = format!("-sPageList={pages}");
        let keys: Vec<&str> = ["-dBlackVector", list.as_str()]
            .into_iter()
            .chain(keys.iter().copied())
            .collect();
        let done = ours(
            &d,
            "pamcmyk32",
            &keys,
            &["-o", &format!("{out}%d.pam"), "in.pdf"],
        );
        let err = String::from_utf8_lossy(&done.stderr).into_owned();
        assert_eq!(done.status.code(), Some(0), "{keys:?}: {err}");
        assert!(!err.contains("annots."), "{keys:?}: {err}");
        err
    };
    let frame = |out: &str| -> [u8; 4] {
        let pam = read(&d, out);
        let at = pam.len() - 200 * 200 * 4 + (100 * 200 + 44) * 4;
        pam[at..at + 4].try_into().unwrap()
    };
    let lines = |err: &str, code: &str| {
        err.lines()
            .filter(|line| line.starts_with(&format!("Warning: {code}: ")))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };

    let err = done("1", &[], "a");
    assert_eq!(frame("a1.pam"), BLACK);
    assert_eq!(lines(&err, "pdf.gs_repair").len(), 1, "{err}");
    let content = lines(&err, "pdf.content");
    assert!(
        content.len() == 1 && content[0].contains("unclosed path"),
        "{err}"
    );
    let omitted = lines(&err, "render.omitted");
    assert!(
        omitted.len() == 1 && omitted[0].contains("page 1: 1 object"),
        "{err}"
    );
    done("1", &["-dShowAnnots=false"], "b");
    assert_eq!(frame("b1.pam"), PAPER);

    let keys = ["-dBlackVector", "-sPageList=1,2"];
    let err = refused(
        &d,
        "pamcmyk32",
        &keys,
        &["-o", "c%d.pam", "in.pdf"],
        "render.not_ready",
    );
    assert!(err.contains("page 2: "), "{err}");
    // The page loop of the RGB and gray devices reads the answer of the step too: the same refusal,
    // the notes of page 1 once each.
    let tail = ["-o", "p%d.png", "in.pdf"];
    let err = refused(&d, "png16m", &keys, &tail, "render.not_ready");
    assert!(err.contains("page 2: "), "{err}");
    let png = ours(&d, "png16m", &["-dBlackVector", "-sPageList=1"], &tail);
    let err = String::from_utf8_lossy(&png.stderr).into_owned();
    assert_eq!(png.status.code(), Some(0), "{err}");
    assert_eq!(lines(&err, "pdf.gs_repair").len(), 1, "{err}");
    assert_eq!(lines(&err, "pdf.content").len(), 1, "{err}");
    done("1,2", &["-difPDFDraft=true"], "e");
    done("2", &["-dShowAnnots=false"], "f");
    assert_eq!(frame("e1.pam"), BLACK);
    assert_eq!(read(&d, "e2.pam"), read(&d, "f1.pam"));

    let err = done("3", &[], "g");
    assert_eq!(frame("g1.pam"), BLACK);
    assert_eq!(lines(&err, "pdf.gs_repair").len(), 1, "{err}");
    let keys = ["-dBlackVector", "-sPageList=3", "-dPDFSTOPONERROR"];
    refused(
        &d,
        "pamcmyk32",
        &keys,
        &["-o", "h%d.pam", "in.pdf"],
        "render.not_ready",
    );
}

/// The operands a page leaves at its end meet the first operator the step writes after them, `Q`,
/// `ET` or `q`: no line about that operator, the line about the end of the content stays. The same
/// text of the page's own content in another place, of the same stream or of another, is its fault
/// and stays, once. Catches the line of the engine's own operator, and a filter by the text, by the
/// stream, or after equal lines are merged.
#[test]
fn s1316_leftover_operands_are_no_fault_of_the_operator_the_step_adds() {
    let d = dir("s1316_black_operands");
    for (name, content, own) in [
        ("q open", "q 5 6", 0),
        ("BT open", "BT 5 6", 0),
        ("nothing open", "5 6", 0),
        ("a colour the step rewrites", "1 0 0 rg q 5 6", 0),
        ("an own extra operand", "q 1 Q q 5 6", 1),
        ("one across two streams", "q 1|Q q 5 6", 1),
        ("one in an earlier stream", "q 1 Q|q 5 6", 1),
    ] {
        let (first, second) = content.split_once('|').unwrap_or((content, ""));
        let list = if second.is_empty() {
            "4 0 R"
        } else {
            "4 0 R 6 0 R"
        };
        let part = |text: &str| {
            format!("<< /Length {} >>\nstream\n{text}\nendstream", text.len()).into_bytes()
        };
        let pdf = raw(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 /Resources << >> >>".to_vec(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents [{list}] \
                 /Annots [5 0 R] >>"
            )
            .into_bytes(),
            part(first),
            b"<< /Type /Annot /Subtype /Link /Rect [40 40 160 160] /F 4 /Border [0 0 8] \
              /C [1 0 0] >>"
                .to_vec(),
            part(second),
        ]);
        std::fs::write(d.join("in.pdf"), pdf).unwrap();
        let tail = ["-o", "a%d.pam", "in.pdf"];
        let done = ours(&d, "pamcmyk32", &["-dBlackVector"], &tail);
        let err = String::from_utf8_lossy(&done.stderr).into_owned();
        assert_eq!(done.status.code(), Some(0), "{name}: {err}");
        let lines = |text: &str| err.lines().filter(|line| line.contains(text)).count();
        assert_eq!(lines("extra operands for"), own, "{name}: {err}");
        assert_eq!(
            lines("operands without an operator at the end of the stream"),
            1,
            "{name}: {err}"
        );
    }
}
