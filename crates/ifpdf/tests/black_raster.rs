//! `-dBlackText`, `-dBlackVector`, `-dBlackThresholdL`, `-dBlackThresholdC` on the CMYK
//! raster devices (brief S1-78-P3, item 8; check K10 and the rows of K8 for these keys).
//!
//! The step is the black step of the `pdfwrite` path, run on the document before the
//! render: (a) compares the two paths of the engine, (b) compares with gs on the pages of
//! the request `docs/tasks/S1-78-P3/method/p4_black.json`. K10 (h) is a unit test of
//! `src/gs/black.rs`.

mod common;

use std::path::Path;

use common::slots::{Case, KINDS, case_pdf, closed_absent, equals_gs, profile_keys, repo, run};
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

/// The engine with the profiles of the repository at `-r72`: `keys`, then `tail` as it is.
fn ours(d: &Path, device: &str, keys: &[&str], tail: &[&str]) -> std::process::Output {
    let mut args: Vec<String> = vec!["-q".into(), "-r72".into(), format!("-sDEVICE={device}")];
    if device.starts_with("tiff") {
        args.push("-sCompression=none".into());
    }
    args.extend(profile_keys());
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
    let first = &["-dFirstPage=1", "-dLastPage=1", "-dBlackText"];
    refused(
        &d,
        "tiff32nc",
        first,
        &["-o", "o.tif", "two.pdf"],
        "transform.context",
    );
    tif(&d, &[], "one.pdf", "plain1.tif");
    tif(
        &d,
        &["-dFirstPage=1", "-dLastPage=1"],
        "two.pdf",
        "plain2.tif",
    );
}

/// K10 (f): the keys the step is refused with — `switch.unsupported`, no file.
#[test]
fn k10f_refused_together_with_the_step() {
    if closed_absent("docs/tasks/S1-78-P3/method/link_swap.icc") {
        return;
    }
    let d = dir("k10f");
    std::fs::write(d.join("in.pdf"), case_pdf(&BLACKT)).unwrap();
    let iso = repo("crates/ifpdf-color/profiles/ISOcoated_v2_bas.ICC");
    let link = repo("docs/tasks/S1-78-P3/method/link_swap.icc");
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
/// without a key; the keys on the RGB and gray families (with `-difPDFProof`) — refused
/// as before; on `nullpage` — code 0.
#[test]
fn k8_values_and_other_families() {
    let d = dir("k8black");
    std::fs::write(d.join("in.pdf"), case_pdf(&BLACKT)).unwrap();
    for bad in ["-dBlackThresholdL=true", "-dBlackThresholdC=/x"] {
        let out = &["-o", "o.tif", "in.pdf"];
        refused(&d, "tiff32nc", &[bad], out, "switch.value");
        refused(&d, "tiff32nc", &["-dBlackText", bad], out, "switch.value");
    }
    for key in [
        "-dBlackText",
        "-dBlackVector",
        "-dBlackText=false",
        "-dBlackThresholdL=80",
        "-dBlackThresholdC=30",
    ] {
        for device in ["png16m", "pnggray"] {
            refused(
                &d,
                device,
                &["-difPDFProof", key],
                &["-o", "o.png", "in.pdf"],
                "switch.unsupported",
            );
        }
        let done = run(&d, false, "nullpage", &[key], "null.out");
        assert_eq!(done.status.code(), Some(0), "{key} on nullpage");
    }
}

/// T8 (brief S1-109 P2, E8, and the coordinator's ruling of 2026-12-09 on the 'draft'): a page
/// with a print `Link` without `/AP` and `/C [1 0 0]` (`ln_c` of measure `s1109_link`) on
/// `tiffsep`. gs converts that border with `-dBlackVector` as the same border in content (measure
/// `s1109_p2_black`), and the black step does not see it: the run is refused with the line of the
/// render. Under `-difPDFDraft=true` the border is left out: since S1-263 P5-7 the page render
/// leaves out an annotation gs draws by its own means, with its `render.unmodelled` note, so the
/// draft has nothing to skip and writes no `render.draft` kind for it; the raster is the one of
/// the run with `-dShowAnnots=false`, which is what the engine drew there before (measured with
/// the base engine, block K4 of `measurements.md`). With
/// `-dShowAnnots=false` and without the step the run ends with code 0. Catches the border drawn
/// in its `/C` colour after the black step, with or without the 'draft', a refusal under the
/// 'draft', the census with annotations on whatever the run asks, and the condition firing
/// without the step.
#[test]
fn s1109_link_border_is_not_drawn_after_the_black_step() {
    const BV_ON: &str = "-dBlackVector=true";
    const PLATES: [&str; 5] = ["", "(Cyan)", "(Magenta)", "(Yellow)", "(Black)"];
    let d = dir("s1109_black_link");
    let pdf = raw(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Annots [5 0 R] >>"
            .to_vec(),
        stream_bytes("", b"0.2 0 0 0 k 0 0 200 200 re f"),
        b"<< /Type /Annot /Subtype /Link /Rect [40 40 160 160] /F 4 /C [1 0 0] >>".to_vec(),
    ]);
    std::fs::write(d.join("in.pdf"), pdf).unwrap();
    let tail = |out: &'static str| ["-o", out, "in.pdf"];
    let done = |keys: &[&str], out: &'static str| {
        let done = ours(&d, "tiffsep", keys, &tail(out));
        let err = String::from_utf8_lossy(&done.stderr).into_owned();
        assert_eq!(done.status.code(), Some(0), "{keys:?}: {err}");
        err
    };
    let err = refused(&d, "tiffsep", &[BV_ON], &tail("a.tif"), "render.not_ready");
    assert!(
        err.contains(
            "page 1: not supported yet: annotation_synth; draft mode draws the page \
             (-difPDFDraft on the command line)\n"
        ),
        "{err}"
    );
    done(&[BV_ON, "-dShowAnnots=false"], "off.tif");
    let err = done(&[BV_ON, "-difPDFDraft=true"], "draft.tif");
    assert!(
        err.contains(
            "Warning: render.unmodelled: in.pdf: page 1: not drawn yet: an annotation appearance \
             a reader draws by its own means\n"
        ) && !err.contains("annotation_synth"),
        "{err}"
    );
    for plate in PLATES {
        assert_eq!(
            read(&d, &format!("draft{plate}.tif")),
            read(&d, &format!("off{plate}.tif")),
            "draft{plate}.tif"
        );
    }
    done(&[], "plain.tif");
}
